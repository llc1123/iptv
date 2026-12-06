use super::*;

#[test]
fn vod_playlist_requires_endlist_and_preserves_completion() {
    let base = Url::parse("http://upstream.test/index.m3u8").unwrap();
    let open = "#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\nfirst.ts\n#EXTINF:10,\nsecond.ts\n";
    assert_eq!(
        trim_playlist(open, Duration::from_secs(12), &base),
        Err(Invalid)
    );
    let completed = format!("{open}#EXT-X-ENDLIST\n");
    let result = trim_playlist(&completed, Duration::from_secs(12), &base).unwrap();
    assert!(result.contains("#EXT-X-PLAYLIST-TYPE:VOD\n"));
    assert!(result.ends_with("#EXT-X-ENDLIST\n"));
    assert!(!result.contains("first.ts"));
    assert!(result.contains("#EXTINF:10,\nsecond.ts\n"));
}

#[test]
fn growing_playlist_refresh_preserves_seek_and_decoding_context() {
    let base = Url::parse("http://upstream.test/index.m3u8").unwrap();
    let initial = "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:41\n#EXT-X-DISCONTINUITY-SEQUENCE:7\n#EXT-X-MAP:URI=\"init\",BYTERANGE=\"16@0\"\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n#EXT-X-PROGRAM-DATE-TIME:2026-12-06T13:00:00Z\n#EXT-X-DISCONTINUITY\n#EXTINF:10,\n#EXT-X-BYTERANGE:100@7\nfile\n#EXTINF:10,\n#EXT-X-BYTERANGE:50\nfile\n";
    for playlist_type in ["", "#EXT-X-PLAYLIST-TYPE:EVENT\n"] {
        let initial = initial.replacen("#EXTM3U\n", &format!("#EXTM3U\n{playlist_type}"), 1);
        for tail in [
            "",
            "#EXTINF:10,\n#EXT-X-BYTERANGE:25\nfile\n",
            "#EXTINF:10,\n#EXT-X-BYTERANGE:25\nfile\n#EXT-X-ENDLIST\n",
        ] {
            let result = trim_playlist(
                &format!("{initial}{tail}"),
                Duration::from_millis(12_125),
                &base,
            )
            .unwrap();
            assert!(result.contains("#EXT-X-MEDIA-SEQUENCE:42\n"));
            assert!(result.contains("#EXT-X-DISCONTINUITY-SEQUENCE:8\n"));
            assert!(result.contains("#EXT-X-START:TIME-OFFSET=2.125000000,PRECISE=YES\n"));
            assert!(result.contains("#EXT-X-PROGRAM-DATE-TIME:2026-12-06T13:00:10Z\n"));
            assert!(result.contains("#EXT-X-BYTERANGE:50@107\nfile\n"));
            assert!(result.contains("#EXT-X-MAP:URI=\"init\",BYTERANGE=\"16@0\"\n"));
            assert!(result.contains("#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n"));
            assert_eq!(
                result.contains("#EXT-X-ENDLIST"),
                tail.contains("#EXT-X-ENDLIST")
            );
            if !tail.is_empty() {
                assert!(result.contains("#EXT-X-BYTERANGE:25@157\nfile\n"));
            }
        }
    }
}
