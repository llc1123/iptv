mod support;

use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use iptv_media_server::hls::PlaybackContext;
use std::{sync::atomic::Ordering, time::Duration};
use tower::ServiceExt;

async fn status(fixture: &support::Fixture) -> serde_json::Value {
    let response = support::get(&fixture.app, &fixture.host, "/status").await;
    assert_eq!(response.status(), 200);
    serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap()
}

async fn sync(fixture: &support::Fixture) {
    let response = fixture
        .app
        .clone()
        .oneshot(Request::post("/metadata/sync").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let _ = to_bytes(response.into_body(), usize::MAX).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn token_counts_exclude_expired_entries_and_count_capacity_failures() {
    let fixture = support::fixture().await;
    let initial = status(&fixture).await;
    assert_eq!(
        initial["tokens"],
        serde_json::json!({"entries":0,"capacity":10000,"replay_sessions":0,"capacity_failures":0})
    );
    assert_eq!(initial["guide"]["last_attempt_at"], serde_json::Value::Null);
    assert_eq!(initial["guide"]["last_success_at"], serde_json::Value::Null);
    assert_eq!(initial["guide"]["channels"], 5);
    assert_eq!(initial["guide"]["programmes"], 2);
    assert_eq!(
        initial["playback"],
        serde_json::json!({"in_flight":0,"upstream_failures":0})
    );
    assert!(fixture.requests.lock().unwrap().is_empty());
    fixture
        .state
        .tokens
        .register_batch(
            &[("http://provider/live".into(), ".ts".into())],
            PlaybackContext::Live,
        )
        .unwrap();
    fixture
        .state
        .tokens
        .register_batch(
            &[("http://provider/replay".into(), ".ts".into())],
            PlaybackContext::NewReplay(Duration::ZERO),
        )
        .unwrap();
    let current = status(&fixture).await;
    assert_eq!(current["tokens"]["entries"], 2);
    assert_eq!(current["tokens"]["replay_sessions"], 1);
    let oversized = (0..10001)
        .map(|i| (format!("http://provider/{i}"), ".ts".into()))
        .collect::<Vec<_>>();
    assert_eq!(
        fixture
            .state
            .tokens
            .register_batch(&oversized, PlaybackContext::Live),
        Err(iptv_media_server::hls::tokens::TokenStoreError::Capacity)
    );
    tokio::time::advance(Duration::from_secs(301)).await;
    let expired = status(&fixture).await;
    assert_eq!(expired["tokens"]["entries"], 0);
    assert_eq!(expired["tokens"]["replay_sessions"], 0);
    assert_eq!(expired["tokens"]["capacity_failures"], 1);
    let full = (0..10000)
        .map(|i| (format!("http://provider/replay/{i}"), ".ts".into()))
        .collect::<Vec<_>>();
    fixture
        .state
        .tokens
        .register_batch(&full, PlaybackContext::NewReplay(Duration::ZERO))
        .unwrap();
    assert_eq!(
        fixture
            .state
            .tokens
            .register_batch(&oversized, PlaybackContext::Live),
        Err(iptv_media_server::hls::tokens::TokenStoreError::Capacity)
    );
    assert_eq!(status(&fixture).await["tokens"]["capacity_failures"], 2);
    fixture.stop();
}

#[tokio::test]
async fn refresh_reports_partial_and_total_failure_then_clears_error() {
    let fixture = support::fixture().await;
    fixture
        .provider_state
        .fail_bad_programmes
        .store(true, Ordering::Relaxed);
    sync(&fixture).await;
    let partial = status(&fixture).await;
    assert_eq!(partial["guide"]["failed_windows"], 1);
    assert_eq!(partial["guide"]["last_error"], "programme_windows_failed");
    assert!(partial["guide"]["last_success_at"].is_string());
    fixture
        .provider_state
        .fail_all_programmes
        .store(true, Ordering::Relaxed);
    sync(&fixture).await;
    let failed = status(&fixture).await;
    assert_eq!(failed["guide"]["failed_windows"], 5);
    assert_eq!(failed["guide"]["last_error"], "programme_windows_failed");
    assert_eq!(
        failed["guide"]["last_success_at"],
        partial["guide"]["last_success_at"]
    );
    assert_eq!(
        failed["guide"]["programmes"],
        partial["guide"]["programmes"]
    );
    fixture
        .provider_state
        .fail_all_programmes
        .store(false, Ordering::Relaxed);
    fixture
        .provider_state
        .fail_channels
        .store(true, Ordering::Relaxed);
    sync(&fixture).await;
    let channel_failure = status(&fixture).await;
    assert_eq!(channel_failure["guide"]["failed_windows"], 5);
    assert_eq!(
        channel_failure["guide"]["last_error"],
        "provider_refresh_failed"
    );
    fixture
        .provider_state
        .fail_channels
        .store(false, Ordering::Relaxed);
    fixture
        .provider_state
        .fail_bad_programmes
        .store(false, Ordering::Relaxed);
    sync(&fixture).await;
    let recovered = status(&fixture).await;
    assert_eq!(recovered["guide"]["last_error"], serde_json::Value::Null);
    assert_eq!(recovered["guide"]["failed_windows"], 0);
    fixture.stop();
}

#[tokio::test]
async fn media_body_releases_in_flight_on_eof_and_drop() {
    let fixture = support::fixture().await;
    let tokens = fixture
        .state
        .tokens
        .register_batch(
            &[(format!("http://{}/segment.ts", fixture.host), ".ts".into())],
            PlaybackContext::Live,
        )
        .unwrap();
    for consume in [true, false] {
        let response = fixture
            .app
            .clone()
            .oneshot(
                Request::get(format!("/_hls/{}", tokens[0]))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(status(&fixture).await["playback"]["in_flight"], 1);
        if consume {
            assert_eq!(
                to_bytes(response.into_body(), usize::MAX).await.unwrap(),
                "segment-bytes"
            );
        } else {
            drop(response);
        }
        assert_eq!(status(&fixture).await["playback"]["in_flight"], 0);
    }
    fixture.stop();
}

#[tokio::test]
async fn media_read_error_releases_guard_and_ends_stream() {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    let fixture = support::fixture().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (release, released) = tokio::sync::oneshot::channel();
    let provider = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let _ = support::read_request(&mut socket).await;
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nContent-Type: video/mp2t\r\n\r\n",
            )
            .await
            .unwrap();
        released.await.unwrap();
    });
    let tokens = fixture
        .state
        .tokens
        .register_batch(
            &[(format!("http://{address}/media.ts"), ".ts".into())],
            PlaybackContext::Live,
        )
        .unwrap();
    let response = fixture
        .app
        .clone()
        .oneshot(
            Request::get(format!("/_hls/{}", tokens[0]))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(status(&fixture).await["playback"]["in_flight"], 1);
    release.send(()).unwrap();
    provider.await.unwrap();
    let mut body = response.into_body().into_data_stream();
    assert!(body.next().await.unwrap().is_err());
    assert!(body.next().await.is_none());
    let current = status(&fixture).await;
    assert_eq!(current["playback"]["in_flight"], 0);
    assert_eq!(current["playback"]["upstream_failures"], 1);
    fixture.stop();
}
