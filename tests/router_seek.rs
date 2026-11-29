mod support;

use axum::http::StatusCode;
use iptv_media_server::{guide::GuideZone, snapshot::Snapshot};
use std::{collections::HashMap, str::FromStr};
use support::{fixture, get};

#[tokio::test]
async fn catchup_preserves_seek_position_within_the_same_programme() {
    let fixture = fixture().await;
    let mut programme = fixture.snapshot.programmes()[0].clone();
    programme.end_time_ms = 1_700_001_800_000;
    *fixture.snapshots.write().await = Snapshot::new(
        fixture.snapshot.channels().to_vec(),
        vec![programme],
        GuideZone::from_str("UTC").unwrap(),
        1,
    );

    for (uri, start) in [
        ("/replay/channel/programme.m3u8", "1700000000"),
        (
            "/catchup/channel.m3u8?utc=1700000600&lutc=1700001800",
            "1700000600",
        ),
        ("/catchup/channel.m3u8?utc=1700001200", "1700001200"),
        ("/catchup/channel.m3u8?utc=1700001200000", "1700001200"),
        (
            "/catchup/channel.m3u8?start=2023-11-14T22:23:20%2B00:00",
            "1700000600",
        ),
        ("/stream/channel.m3u8?utc=1700000900", "1700000900"),
    ] {
        let response = get(&fixture.app, &fixture.host, uri).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        let requests = fixture.requests.lock().unwrap();
        let request = requests
            .iter()
            .rev()
            .find(|request| request.body.contains("action=getTvodPlayUrl"))
            .unwrap();
        let url = reqwest::Url::parse(&format!("http://provider/?{}", request.body)).unwrap();
        let fields: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(fields["startTime"], start, "{uri}");
        assert_eq!(fields["endTime"], "1700001800", "{uri}");
        assert_eq!(fields["playbillID"], "programme", "{uri}");
        assert_eq!(fields["channelID"], "channel", "{uri}");
    }
    fixture.stop();
}
