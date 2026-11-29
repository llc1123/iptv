mod support;

use axum::{body::to_bytes, http::StatusCode};
use iptv_media_server::{guide::GuideZone, snapshot::Snapshot};
use std::{collections::HashMap, str::FromStr};
use support::{fixture, get};

#[tokio::test]
async fn catchup_preserves_seek_position_within_the_same_programme() {
    let fixture = fixture().await;
    fixture
        .provider_state
        .seek_media
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let mut programme = fixture.snapshot.programmes()[0].clone();
    programme.end_time_ms = 1_700_001_800_000;
    *fixture.snapshots.write().await = Snapshot::new(
        fixture.snapshot.channels().to_vec(),
        vec![programme],
        GuideZone::from_str("UTC").unwrap(),
        1,
    );

    for (uri, expected) in [
        ("/replay/channel/programme.m3u8", "first-bytes"),
        (
            "/catchup/channel.m3u8?utc=1700000600&lutc=1700001800",
            "second-bytes",
        ),
        ("/catchup/channel.m3u8?utc=1700001200", "last-bytes"),
        ("/catchup/channel.m3u8?utc=1700001200000", "last-bytes"),
        ("/catchup/channel.m3u8?utc=1700000600001", "second-bytes"),
        ("/catchup/channel.m3u8?utc=1700001799", "last-bytes"),
        (
            "/catchup/channel.m3u8?start=2023-11-14T22:23:20%2B00:00",
            "second-bytes",
        ),
        ("/stream/channel.m3u8?utc=1700000900", "second-bytes"),
    ] {
        let response = get(&fixture.app, &fixture.host, uri).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        let mut media = String::from_utf8(
            to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        for _ in 0..2 {
            let media_uri = media
                .lines()
                .find(|line| line.starts_with("/_hls/"))
                .unwrap();
            let response = get(&fixture.app, &fixture.host, media_uri).await;
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            media = String::from_utf8(
                to_bytes(response.into_body(), 1 << 20)
                    .await
                    .unwrap()
                    .to_vec(),
            )
            .unwrap();
        }
        let first_uri = media
            .lines()
            .find(|line| line.starts_with("/_hls/"))
            .unwrap();
        let response = get(&fixture.app, &fixture.host, first_uri).await;
        assert_eq!(
            to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap()
                .as_ref(),
            expected.as_bytes(),
            "{uri}"
        );
        let requests = fixture.requests.lock().unwrap();
        let request = requests
            .iter()
            .rev()
            .find(|request| request.body.contains("action=getTvodPlayUrl"))
            .unwrap();
        let url = reqwest::Url::parse(&format!("http://provider/?{}", request.body)).unwrap();
        let fields: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(fields["startTime"], "1700000000", "{uri}");
        assert_eq!(fields["endTime"], "1700001800", "{uri}");
        assert_eq!(fields["playbillID"], "programme", "{uri}");
        assert_eq!(fields["channelID"], "channel", "{uri}");
    }
    fixture.stop();
}
