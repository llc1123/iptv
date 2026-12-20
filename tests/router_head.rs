mod support;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
    response::Response,
};
use std::time::Duration;
use support::{fixture, get};
use tower::ServiceExt;

async fn head(app: &axum::Router, uri: &str) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method(Method::HEAD)
                .uri(uri)
                .header(header::HOST, "localhost")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn assert_probe(app: &axum::Router, uri: &str, content_type: &str) {
    let response = head(app, uri).await;
    assert_eq!(response.status(), StatusCode::OK, "{uri}");
    assert_eq!(response.headers()[header::CONTENT_TYPE], content_type);
    assert!(
        to_bytes(response.into_body(), 1024)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn playback_heads_validate_locally_without_provider_requests() {
    let fixture = fixture().await;
    let before = fixture.requests.lock().unwrap().len();
    for uri in [
        "/stream/channel.m3u8",
        "/replay/channel/programme.m3u8",
        "/stream/channel.m3u8?utc=1700000000",
        "/catchup/channel.m3u8?utc=1700000000",
    ] {
        assert_probe(&fixture.app, uri, "application/vnd.apple.mpegurl").await;
    }
    for uri in [
        "/stream/unknown.m3u8",
        "/stream/live.m3u8",
        "/replay/unknown/programme.m3u8",
        "/replay/channel/unknown.m3u8",
        "/stream/channel.m3u8?utc=invalid",
        "/catchup/channel.m3u8?utc=invalid",
        "/catchup/unknown.m3u8?utc=1700000000",
        "/catchup/channel.m3u8",
        "/catchup/channel.m3u8?utc=1700001000",
        "/_hls/unknown",
    ] {
        let response = head(&fixture.app, uri).await;
        assert!(!response.status().is_success(), "{uri}");
        assert!(
            to_bytes(response.into_body(), 1024)
                .await
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(fixture.requests.lock().unwrap().len(), before);
    fixture.stop();
}

async fn nested_uri(response: Response) -> String {
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    std::str::from_utf8(&body)
        .unwrap()
        .lines()
        .find(|line| line.starts_with("/_hls/"))
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn resource_heads_do_not_fetch_or_renew_live_tokens_or_replay_sessions() {
    let fixture = fixture().await;
    for entry in ["/stream/channel.m3u8", "/replay/channel/programme.m3u8"] {
        let playlist = nested_uri(get(&fixture.app, &fixture.host, entry).await).await;
        let resources = if entry.starts_with("/replay/") {
            let segment = nested_uri(get(&fixture.app, &fixture.host, &playlist).await).await;
            vec![
                (playlist, "application/vnd.apple.mpegurl"),
                (segment, "video/mp2t"),
            ]
        } else {
            vec![(playlist, "video/mp2t")]
        };
        let before = fixture.requests.lock().unwrap().len();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(299)).await;
        for (uri, content_type) in &resources {
            assert_probe(&fixture.app, uri, content_type).await;
        }
        tokio::time::advance(Duration::from_secs(1)).await;
        for (uri, _) in &resources {
            let response = head(&fixture.app, uri).await;
            assert!(!response.status().is_success());
            assert!(
                to_bytes(response.into_body(), 1024)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
        assert_eq!(fixture.requests.lock().unwrap().len(), before);
        tokio::time::resume();
    }
    fixture.stop();
}
