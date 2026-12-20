use crate::{
    config::Config,
    epg::{BootChannel, EpgClient, EpgError, Programme, ProgrammeQuery},
    error::RequestError,
    guide::{GuideZone, build_windows},
    snapshot::Snapshot,
};
use futures_util::stream::{self, StreamExt};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{RwLock, mpsc, oneshot, watch},
    time::{self, Instant},
};

#[derive(Clone, Copy, Debug)]
pub struct RefreshCounts {
    pub channels: usize,
    pub guide_programmes: usize,
}

/// Concurrency for the first fetch of every window and for each retry round.
const WINDOW_ROUNDS: [usize; 4] = [8, 4, 2, 2];
const WINDOW_RETRY_DELAY: Duration = Duration::from_secs(1);

pub type RefreshReply = oneshot::Sender<Result<RefreshCounts, RequestError>>;

pub struct RefreshState {
    pub snapshot: Arc<RwLock<Arc<Snapshot>>>,
    pub guide: Arc<RwLock<crate::status::GuideStatus>>,
}

pub async fn refresh_once(
    client: &EpgClient,
    config: &Config,
    zone: GuideZone,
    previous: Option<&[Programme]>,
    status: &RwLock<crate::status::GuideStatus>,
) -> Result<(Vec<BootChannel>, Vec<Programme>), EpgError> {
    {
        let mut status = status.write().await;
        status.last_attempt_at = Some(chrono::Utc::now().to_rfc3339());
        // Keep the last completed result visible while this refresh is in
        // flight. The window fetch below replaces it only when it has a final
        // result, so polling /status cannot mistake an in-progress retry for
        // a recovered guide.
        status.last_error = None;
    }
    let result = refresh_windows(client, config, zone, previous, status).await;
    if result.is_err() {
        let mut status = status.write().await;
        if status.last_error.is_none() {
            status.last_error = Some("provider_refresh_failed");
        }
    }
    result
}

async fn refresh_windows(
    client: &EpgClient,
    config: &Config,
    zone: GuideZone,
    previous: Option<&[Programme]>,
    status: &RwLock<crate::status::GuideStatus>,
) -> Result<(Vec<BootChannel>, Vec<Programme>), EpgError> {
    let channels = client.channels().await?;
    let windows = build_windows(
        chrono::Utc::now(),
        zone,
        config.guide_past_days,
        config.guide_future_days,
    )
    .map_err(|_| EpgError::Provider("guide windows could not be built".to_owned()))?;
    let requests = channels
        .iter()
        .filter(|channel| !channel.code.is_empty())
        .flat_map(|channel| {
            windows.iter().map(move |window| ProgrammeQuery {
                channel_id: channel.channel_id.clone(),
                channel_code: channel.code.clone(),
                start_time_ms: window.start_ms,
                end_time_ms: window.end_ms.saturating_sub(1),
            })
        })
        .collect::<Vec<_>>();
    let attempted = requests.len();
    let mut programmes = Vec::new();
    let mut retained = Vec::new();
    let mut pending = requests;
    let mut fetched = 0_usize;
    let mut failed = 0_usize;
    // The provider sheds load with HTTP 503; failed windows are retried a few
    // times with backoff and lower concurrency before falling back.
    for (round, concurrency) in WINDOW_ROUNDS.iter().enumerate() {
        if round > 0 {
            if pending.is_empty() {
                break;
            }
            time::sleep(WINDOW_RETRY_DELAY * u32::try_from(round).unwrap_or(u32::MAX)).await;
        }
        let results = stream::iter(pending)
            .map(|query| async move {
                let result = client.programmes(&query).await;
                (query, result)
            })
            .buffer_unordered(*concurrency)
            .collect::<Vec<_>>()
            .await;
        pending = Vec::new();
        for (query, result) in results {
            match result {
                Ok(items) => {
                    fetched += 1;
                    programmes.extend(items);
                }
                Err(EpgError::Status(503)) => pending.push(query),
                Err(error) => {
                    failed += 1;
                    tracing::debug!(%error, channel_id = %query.channel_id, "programme window failed");
                    retain_previous(&mut retained, previous, &query);
                }
            }
        }
    }
    {
        let mut status = status.write().await;
        status.failed_windows = failed + pending.len();
        status.last_error = (status.failed_windows > 0).then_some("programme_windows_failed");
        if fetched > 0 {
            status.last_success_at = Some(chrono::Utc::now().to_rfc3339());
        }
    }
    if fetched == 0 {
        return Err(EpgError::Provider(
            "all programme windows failed".to_owned(),
        ));
    }
    if !pending.is_empty() {
        tracing::warn!(
            failed = pending.len(),
            attempted,
            "programme windows still unavailable after retries"
        );
        for query in &pending {
            retain_previous(&mut retained, previous, query);
        }
    }
    merge_retained(&mut programmes, retained);
    Ok((channels, programmes))
}

/// Appends retained programmes that `programmes` does not already hold.
///
/// Windows overlap at their boundary, so the same programme can be retained
/// for two of them; only retained entries are deduplicated, because fetched
/// ones keep the provider's own records, as in Python.
fn merge_retained(programmes: &mut Vec<Programme>, retained: Vec<Programme>) {
    let mut seen: std::collections::HashSet<_> = programmes.iter().map(identity).collect();
    programmes.extend(retained.into_iter().filter(|p| seen.insert(identity(p))));
}

/// Resolves once shutdown is requested, including a sender already dropped.
async fn shutdown_signal(shutdown: &mut watch::Receiver<bool>) {
    let _ = shutdown.wait_for(|stop| *stop).await;
}

/// What makes two programme records the same entry.
fn identity(programme: &Programme) -> (String, i64, i64, String) {
    (
        programme.channel_id.clone(),
        programme.start_time_ms,
        programme.end_time_ms,
        programme.programme_id.clone(),
    )
}

/// Keeps the previous snapshot's programmes for a window that could not be
/// fetched.
fn retain_previous(
    programmes: &mut Vec<Programme>,
    previous: Option<&[Programme]>,
    query: &ProgrammeQuery,
) {
    if let Some(previous) = previous {
        programmes.extend(
            previous
                .iter()
                .filter(|programme| {
                    programme.channel_id == query.channel_id
                        && programme.start_time_ms < query.end_time_ms
                        && programme.end_time_ms > query.start_time_ms
                })
                .cloned(),
        );
    }
}

pub async fn run_loop(
    client: EpgClient,
    config: Config,
    zone: GuideZone,
    state: RefreshState,
    mut requests: mpsc::Receiver<RefreshReply>,
    refresh_immediately: bool,
    mut shutdown: watch::Receiver<bool>,
) {
    let period = Duration::from_secs(config.refresh_interval_seconds);
    let first_tick = Instant::now()
        + if refresh_immediately {
            Duration::ZERO
        } else {
            period
        };
    let mut interval = time::interval_at(first_tick, period);
    loop {
        let mut replies = Vec::new();
        let trigger = tokio::select! {
            _ = interval.tick() => true,
            Some(reply) = requests.recv() => { replies.push(reply); while let Ok(reply) = requests.try_recv() { replies.push(reply); } true },
            result = shutdown.changed() => {
                if result.is_err() || *shutdown.borrow() {
                    while let Ok(reply) = requests.try_recv() {
                        let _ = reply.send(Err(RequestError::new("service", "service is shutting down")));
                    }
                    return;
                }
                false
            },
        };
        if !trigger {
            continue;
        }
        let previous = state.snapshot.read().await;
        let previous_programmes = previous.programmes_shared();
        drop(previous);
        let result = tokio::select! {
            result = refresh_once(&client, &config, zone, Some(&previous_programmes), &state.guide) => result,
            () = shutdown_signal(&mut shutdown) => {
                let error = RequestError::new("service", "service is shutting down");
                for reply in replies {
                    let _ = reply.send(Err(error.clone()));
                }
                return;
            }
        };
        match result {
            Ok((channels, programmes)) => {
                let snapshot = Snapshot::new(
                    channels,
                    programmes,
                    zone,
                    config.guide_past_days.saturating_add(1),
                );
                let programmes = snapshot.programmes_shared();
                let counts = RefreshCounts {
                    channels: snapshot.channels().len(),
                    guide_programmes: snapshot.programmes().len(),
                };
                *state.snapshot.write().await = snapshot;
                let cache = crate::guide::GuideCache::new(config.guide_cache.clone());
                let cache_result =
                    match tokio::task::spawn_blocking(move || cache.save(&programmes)).await {
                        Ok(result) => result,
                        Err(error) => Err(std::io::Error::other(error.to_string())),
                    };
                let result = cache_result.map_err(|error| {
                    tracing::warn!(%error, "guide cache write failed");
                    RequestError::new("guide-cache", error.to_string())
                });
                for reply in replies {
                    if reply.send(result.clone().map(|()| counts)).is_err() {
                        tracing::debug!("refresh reply receiver closed");
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "metadata refresh cycle failed; retaining snapshot");
                let request_error = RequestError::new("epg-guide", error.to_string());
                for reply in replies {
                    if reply.send(Err(request_error.clone())).is_err() {
                        tracing::debug!("refresh reply receiver closed");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn programme(channel: &str, start: i64, end: i64) -> Programme {
        Programme {
            title: "Programme".to_owned(),
            start_time_ms: start,
            end_time_ms: end,
            programme_id: String::new(),
            channel_id: channel.to_owned(),
        }
    }

    #[test]
    fn retained_programmes_are_added_once() {
        let mut programmes = vec![programme("a", 0, 1_000)];
        // Adjacent windows both retained the boundary-crossing programme.
        let retained = vec![
            programme("a", 900, 1_100),
            programme("a", 900, 1_100),
            programme("a", 0, 1_000),
            programme("b", 900, 1_100),
        ];
        merge_retained(&mut programmes, retained);
        assert_eq!(
            programmes,
            [
                programme("a", 0, 1_000),
                programme("a", 900, 1_100),
                programme("b", 900, 1_100),
            ]
        );
    }
}
