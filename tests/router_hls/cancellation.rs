use crate::support::{Fixture, fixture_with_intercept, get};
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use futures_util::StreamExt;
use std::{future::Future, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tower::ServiceExt;

const LIMIT: Duration = Duration::from_secs(3);
const LOOKUP: &str = "/EPG/jsp/jkjiaoyutest/en/epg4ChannelPlayByAjax.jsp";
const PLAYLIST: &str = "/live.m3u8";
const MEDIA: &str = "/segment.ts";

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, future)
        .await
        .expect("cancellation event exceeded deadline")
}

async fn controlled(path: &'static str) -> (Fixture, mpsc::Receiver<TcpStream>) {
    let (sender, receiver) = mpsc::channel(1);
    (fixture_with_intercept(Some((path, sender))).await, receiver)
}

async fn eof(stream: &mut TcpStream) {
    let mut byte = [0];
    assert_eq!(bounded(stream.read(&mut byte)).await.unwrap(), 0);
}

async fn partial(stream: &mut TcpStream, playlist: bool) {
    let content_type = if playlist {
        "application/vnd.apple.mpegurl"
    } else {
        "video/mp2t"
    };
    // An unfinished chunked response cannot be returned to the idle pool.
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nTransfer-Encoding: chunked\r\n\r\n4\r\ndata\r\n"
    );
    bounded(stream.write_all(headers.as_bytes())).await.unwrap();
}

async fn abort_handler(path: &'static str) {
    let (fixture, mut upstreams) = controlled(path).await;
    let request = Request::builder()
        .uri("/stream/channel.m3u8")
        .header("host", "localhost")
        .body(Body::empty())
        .unwrap();
    let handler = tokio::spawn(fixture.app.clone().oneshot(request));
    let mut upstream = bounded(upstreams.recv()).await.unwrap();
    if path == PLAYLIST {
        partial(&mut upstream, true).await;
    }
    handler.abort();
    assert!(bounded(handler).await.unwrap_err().is_cancelled());
    eof(&mut upstream).await;
    fixture.stop();
}

#[tokio::test]
async fn abort_during_playback_url_lookup_closes_upstream() {
    abort_handler(LOOKUP).await;
}

#[tokio::test]
async fn abort_during_incomplete_playlist_closes_upstream() {
    abort_handler(PLAYLIST).await;
}

async fn media_uri(fixture: &Fixture) -> String {
    let response = get(&fixture.app, &fixture.host, "/stream/channel.m3u8").await;
    let bytes = bounded(to_bytes(response.into_body(), 4096)).await.unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    text.lines()
        .find(|line| line.starts_with("/_hls/"))
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn dropping_partially_consumed_media_body_closes_upstream() {
    let (fixture, mut upstreams) = controlled(MEDIA).await;
    let uri = media_uri(&fixture).await;
    let app = fixture.app.clone();
    let host = fixture.host.clone();
    let handler = tokio::spawn(async move { get(&app, &host, &uri).await });
    let mut upstream = bounded(upstreams.recv()).await.unwrap();
    partial(&mut upstream, false).await;
    let mut body = bounded(handler)
        .await
        .unwrap()
        .into_body()
        .into_data_stream();
    let data = bounded(body.next()).await.unwrap().unwrap();
    assert_eq!(data.as_ref(), b"data");
    drop(body);
    eof(&mut upstream).await;
    fixture.stop();
}

async fn disconnect_tcp(path: &'static str) {
    let (fixture, mut upstreams) = controlled(path).await;
    let uri = if path == MEDIA {
        media_uri(&fixture).await
    } else {
        "/stream/channel.m3u8".to_owned()
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = fixture.app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut client = bounded(TcpStream::connect(address)).await.unwrap();
    bounded(client.write_all(format!("GET {uri} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes()))
        .await
        .unwrap();
    let mut upstream = bounded(upstreams.recv()).await.unwrap();
    if path != LOOKUP {
        partial(&mut upstream, path == PLAYLIST).await;
    }
    if path == MEDIA {
        // Receipt of the data proves the server has begun polling the body.
        let mut received = Vec::new();
        bounded(async {
            while !received.windows(4).any(|bytes| bytes == b"data") {
                let mut bytes = [0; 1024];
                let size = client.read(&mut bytes).await.unwrap();
                assert_ne!(size, 0);
                received.extend_from_slice(&bytes[..size]);
            }
        })
        .await;
    }
    // Drop the actual downstream socket; no application future is aborted.
    drop(client);
    eof(&mut upstream).await;
    server.abort();
    assert!(bounded(server).await.unwrap_err().is_cancelled());
    fixture.stop();
}

#[tokio::test]
async fn tcp_disconnect_during_lookup_closes_upstream() {
    disconnect_tcp(LOOKUP).await;
}

#[tokio::test]
async fn tcp_disconnect_during_playlist_closes_upstream() {
    disconnect_tcp(PLAYLIST).await;
}

#[tokio::test]
async fn tcp_disconnect_during_media_closes_upstream() {
    disconnect_tcp(MEDIA).await;
}
