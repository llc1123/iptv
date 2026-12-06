use super::*;

fn trim_playlist(text: &str, offset: Duration) -> Result<String, TokenStoreError> {
    super::trim_playlist(
        text,
        offset,
        &Url::parse("http://upstream.test/index.m3u8").unwrap(),
    )
}

#[test]
fn nonzero_seek_removes_master_hint_but_zero_offset_preserves_it() {
    let master =
        "#EXTM3U\n#EXT-X-START:TIME-OFFSET=600\n#EXT-X-STREAM-INF:BANDWIDTH=1\nmedia.m3u8\n";
    assert_eq!(trim_playlist(master, Duration::ZERO).unwrap(), master);
    let rewritten = trim_playlist(master, Duration::from_secs(601)).unwrap();
    assert!(!rewritten.contains("#EXT-X-START:"));
    assert!(rewritten.contains("media.m3u8"));
}

#[test]
fn endlist_may_precede_segments_and_trailing_comments() {
    for text in [
        "#EXTM3U\n#EXT-X-ENDLIST\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\na\n#EXTINF:10,\nb\n#trailer\n",
        "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\na\n#EXTINF:10,\nb\n#EXT-X-ENDLIST\n#trailer\n",
    ] {
        let result = trim_playlist(text, Duration::from_secs(11)).unwrap();
        assert_eq!(uris(&result), ["b"]);
        assert!(result.contains("#trailer\n"));
        assert_eq!(
            trim_playlist(&format!("{text}#EXT-X-ENDLIST\n"), Duration::from_secs(11)),
            Err(Invalid)
        );
    }
}

#[test]
fn aes_iv_accepts_both_hexadecimal_prefixes() {
    for prefix in ["0x", "0X"] {
        let text = format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\",IV={prefix}01\n#EXTINF:10,\na\n#EXTINF:10,\nb\n#EXT-X-ENDLIST\n"
        );
        let result = trim_playlist(&text, Duration::from_secs(10)).unwrap();
        assert_eq!(uris(&result), ["b"]);
        assert!(result.contains(&format!("IV={prefix}01")));
    }
}

#[test]
fn implicit_ranges_accept_equivalent_resource_references() {
    for uri in ["./file", "http://upstream.test/file", "other/../file"] {
        let text = format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\n#EXT-X-BYTERANGE:100@7\nfile\n#EXTINF:10,\n#EXT-X-BYTERANGE:50\n{uri}\n#EXT-X-ENDLIST\n"
        );
        let result = trim_playlist(&text, Duration::from_secs(10)).unwrap();
        assert!(result.contains(&format!("#EXT-X-BYTERANGE:50@107\n{uri}\n")));
    }
}

#[test]
fn skipped_date_anchor_is_advanced_to_first_retained_segment() {
    for (anchor, expected) in [
        ("2026-01-01T00:00:00Z", "2026-01-01T00:00:10.125Z"),
        ("2026-01-01T08:00:00+08:00", "2026-01-01T08:00:10.125+08:00"),
        ("2026-01-01T00:00:00", "2026-01-01T00:00:10.125"),
        ("2026-01-01T23:59:59.999", "2026-01-02T00:00:10.124"),
    ] {
        let text = format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:11\n#EXT-X-PROGRAM-DATE-TIME:{anchor}\n#EXTINF:10.125,\na\n#EXTINF:10,\nb\n#EXTINF:10,\nc\n#EXT-X-ENDLIST\n"
        );
        let result = trim_playlist(&text, Duration::from_secs(11)).unwrap();
        assert_eq!(uris(&result), ["b", "c"]);
        assert!(
            result.contains(&format!("#EXT-X-PROGRAM-DATE-TIME:{expected}\n")),
            "{result}"
        );
        assert_eq!(result.matches("#EXT-X-PROGRAM-DATE-TIME:").count(), 1);
        let reset = text.replace(
            "#EXTINF:10,\nb",
            "#EXT-X-PROGRAM-DATE-TIME:2026-01-02T00:00:00Z\n#EXTINF:10,\nb",
        );
        let result = trim_playlist(&reset, Duration::from_secs(11)).unwrap();
        assert!(result.contains("#EXT-X-PROGRAM-DATE-TIME:2026-01-02T00:00:00Z\n"));
        assert_eq!(result.matches("#EXT-X-PROGRAM-DATE-TIME:").count(), 1);
        let unanchored = text.replace(&format!("#EXT-X-PROGRAM-DATE-TIME:{anchor}\n"), "");
        assert!(
            !trim_playlist(&unanchored, Duration::from_secs(11))
                .unwrap()
                .contains("#EXT-X-PROGRAM-DATE-TIME:")
        );
    }
}

const MEDIA: &str = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:41\n#EXT-X-START:TIME-OFFSET=-2\n#EXTINF:10,\na.ts\n#EXT-X-PROGRAM-DATE-TIME:2026-01-01T00:00:10Z\n#EXTINF:10,\nb.ts\n#EXTINF:5,\nc.ts\n#EXT-X-ENDLIST\n";

fn uris(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .collect()
}

#[test]
fn containing_segment_preserves_pdt_sequence_and_residual() {
    let result = trim_playlist(MEDIA, Duration::from_millis(12_125)).unwrap();
    assert_eq!(uris(&result), ["b.ts", "c.ts"]);
    assert!(result.contains("#EXT-X-MEDIA-SEQUENCE:42\n"));
    assert!(result.contains("#EXT-X-PROGRAM-DATE-TIME:2026-01-01T00:00:10Z\n"));
    assert!(result.contains("#EXT-X-START:TIME-OFFSET=2.125000000,PRECISE=YES\n"));
    assert_eq!(result.matches("#EXT-X-START:").count(), 1);
    assert!(result.contains("#EXT-X-VERSION:3\n"));
    assert!(result.ends_with("#EXT-X-ENDLIST\n"));
}

#[test]
fn exact_boundary_selects_next_segment_without_float_drift() {
    let media = "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:0.1,\na\n#EXTINF:0.2,\nb\n#EXTINF:0.000000001,\nc\n#EXT-X-ENDLIST\n";
    let result = trim_playlist(media, Duration::from_millis(300)).unwrap();
    assert_eq!(uris(&result), ["c"]);
    assert!(result.contains("#EXT-X-MEDIA-SEQUENCE:2\n"));
    assert!(result.contains("TIME-OFFSET=0.000000000,PRECISE=YES"));
}

#[test]
fn zero_offset_and_master_playlists_are_byte_identical() {
    for text in ["invalid\r\n", MEDIA] {
        assert_eq!(trim_playlist(text, Duration::ZERO).unwrap(), text);
    }
    for text in [
        "#EXTM3U\r\n#EXT-X-STREAM-INF:BANDWIDTH=1\r\nnested.m3u8\r\n",
        "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,URI=\"audio.m3u8\",GROUP-ID=\"a\"\n#EXT-X-STREAM-INF:BANDWIDTH=1,AUDIO=\"a\"\nvideo.m3u8\n",
        "#EXTM3U\n#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=1,URI=\"i.m3u8\"\n",
    ] {
        assert_eq!(trim_playlist(text, Duration::from_secs(600)).unwrap(), text);
    }
}

#[test]
fn key_rotation_and_method_none_survive_skipping() {
    let media = "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXT-X-KEY:METHOD=AES-128,URI=\"old\"\n#EXTINF:10,\na\n#EXT-X-KEY:METHOD=AES-128,URI=\"new\"\n#EXTINF:10,\nb\n#EXT-X-KEY:METHOD=NONE\n#EXTINF:10,\nc\n#EXT-X-ENDLIST\n";
    let result = trim_playlist(media, Duration::from_secs(11)).unwrap();
    assert!(!result.contains("URI=\"old\""));
    assert!(result.find("URI=\"new\"").unwrap() < result.find("\nb\n").unwrap());
    assert!(result.find("METHOD=NONE").unwrap() < result.find("\nc\n").unwrap());
    let clear = trim_playlist(media, Duration::from_secs(21)).unwrap();
    assert!(!clear.contains("AES-128"));
    assert!(clear.contains("#EXT-X-KEY:METHOD=NONE\n"));
}

#[test]
fn clear_map_precedes_encrypted_segment_key_and_later_map_changes() {
    let media = "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXT-X-MAP:URI=\"init\",BYTERANGE=\"16@0\"\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n#EXTINF:10,\na\n#EXTINF:10,\nb\n#EXT-X-KEY:METHOD=NONE\n#EXT-X-MAP:URI=\"next-init\"\n#EXTINF:10,\nc\n#EXT-X-ENDLIST\n";
    let result = trim_playlist(media, Duration::from_secs(11)).unwrap();
    assert!(result.find("URI=\"init\"").unwrap() < result.find("METHOD=AES-128").unwrap());
    assert!(result.find("METHOD=NONE").unwrap() < result.find("URI=\"next-init\"").unwrap());
    assert_eq!(uris(&result), ["b", "c"]);
}

#[test]
fn quoted_uri_commas_preserve_decoding_context_at_nanosecond_seek() {
    let media = "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MAP:URI=\"init,one\",BYTERANGE=\"16@0\"\n#EXT-X-KEY:METHOD=AES-128,URI=\"key,one\",IV=0x01\n#EXTINF:0.1,\na\n#EXTINF:0.2,\nb\n#EXT-X-ENDLIST\n";

    let result = trim_playlist(media, Duration::from_nanos(100_000_001)).unwrap();

    assert_eq!(uris(&result), ["b"]);
    assert!(result.contains("#EXT-X-MAP:URI=\"init,one\",BYTERANGE=\"16@0\"\n"));
    assert!(result.contains("#EXT-X-KEY:METHOD=AES-128,URI=\"key,one\",IV=0x01\n"));
    assert!(result.contains("#EXT-X-START:TIME-OFFSET=0.000000001,PRECISE=YES\n"));
}

#[test]
fn implicit_byte_ranges_resolve_through_skipped_segments() {
    let media = "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\n#EXT-X-BYTERANGE:100@7\nfile\n#EXTINF:10,\n#EXT-X-BYTERANGE:50\nfile\n#EXTINF:10,\n#EXT-X-BYTERANGE:25\nfile\n#EXT-X-ENDLIST\n";
    let result = trim_playlist(media, Duration::from_secs(20)).unwrap();
    assert!(result.contains("#EXT-X-BYTERANGE:25@157\nfile\n"));
    assert_eq!(uris(&result), ["file"]);
}

#[test]
fn effective_map_replaces_skipped_map_and_ordinary_metadata_survives() {
    let media = "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#VENDOR-HEADER:yes\n#EXT-X-MAP:URI=\"old\"\n#EXTINF:10,\na\n#EXT-X-MAP:URI=\"new\"\n#VENDOR-SEGMENT:yes\n#EXTINF:10,\nb\n#EXT-X-ENDLIST\n";
    let result = trim_playlist(media, Duration::from_secs(10)).unwrap();
    assert!(!result.contains("URI=\"old\""));
    assert!(result.contains("#EXT-X-MAP:URI=\"new\"\n"));
    assert!(result.contains("#VENDOR-HEADER:yes\n"));
    assert!(result.contains("#VENDOR-SEGMENT:yes\n"));
}

#[test]
fn dropped_discontinuities_increment_base_without_dropping_retained_boundary() {
    let media = "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXT-X-DISCONTINUITY-SEQUENCE:7\n#EXT-X-DISCONTINUITY\n#EXTINF:10,\na\n#EXT-X-DISCONTINUITY\n#EXTINF:10,\nb\n#EXT-X-ENDLIST\n";
    let result = trim_playlist(media, Duration::from_secs(10)).unwrap();
    assert!(result.contains("#EXT-X-DISCONTINUITY-SEQUENCE:8\n"));
    assert_eq!(
        result
            .lines()
            .filter(|line| *line == "#EXT-X-DISCONTINUITY")
            .count(),
        1
    );
    assert!(result.contains("#EXT-X-DISCONTINUITY\n#EXTINF:10,\nb\n"));
}

#[test]
fn malformed_and_unsupported_manifests_are_invalid_even_after_selected_segment() {
    let bodies = [
        "#EXTINF:NaN,\na",
        "#EXTINF:-1,\na",
        "#EXTINF:1e1,\na",
        "#EXTINF:1.,\na",
        "#EXTINF:18446744073709551616,\na",
        "#EXTINF:0,\na",
        "#EXTINF:0.0000000001,\na",
        "#EXTINF:10,\na\n#EXTINF:bad,\nb",
        "#EXTINF:10,\na\n#EXTINF:10,",
        "#EXTINF:10,\n#EXT-X-BYTERANGE:1\na",
        "#EXTINF:10,\n#EXT-X-BYTERANGE:0@0\na",
        "#EXTINF:10,\n#EXT-X-BYTERANGE:1@18446744073709551615\na",
        "#EXTINF:10,\n#EXT-X-BYTERANGE:1@0\na\n#EXTINF:10,\n#EXT-X-BYTERANGE:1\nb",
        "#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n#EXT-X-MAP:URI=\"init\",BYTERANGE=\"2@0\"\n#EXTINF:10,\na",
        "#EXT-X-MAP:URI=\"init\",BYTERANGE=\"2\"\n#EXTINF:10,\na",
        "#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"key\"\n#EXTINF:10,\na",
        "#EXT-X-KEY:METHOD=AES-128,URI=key\n#EXTINF:10,\na",
        "#EXT-X-KEY:METHOD=AES-128,URI=\"key\",IV=0xwrong\n#EXTINF:10,\na",
        "#EXT-X-KEY:METHOD=AES-128,URI=\"key\",KEYFORMAT=\"other\"\n#EXTINF:10,\na",
        "#EXT-X-KEY:METHOD=AES-128,URI=\"unterminated\n#EXTINF:10,\na",
        "#EXT-X-KEY:METHOD=NONE,URI=\"key\"\n#EXTINF:10,\na",
        "#EXT-X-MAP:URI=\"init\",BYTERANGE=\"2@bad\"\n#EXTINF:10,\na",
        "#EXTINF:10,\na\n#EXT-X-MEDIA-SEQUENCE:2",
        "#EXT-X-SKIP:SKIPPED-SEGMENTS=1\n#EXTINF:10,\na",
        "#EXT-X-PART:DURATION=1,URI=\"part\"\n#EXTINF:10,\na",
        "#EXT-X-STREAM-INF:BANDWIDTH=1\n#EXTINF:10,\na",
        "#EXT-X-MEDIA-SEQUENCE:18446744073709551615\n#EXTINF:1,\na\n#EXTINF:10,\nb",
        "a",
        "#EXTINF:10,\na\n#EXTINF:10,\n#EXTINF:10,\nb",
    ];
    for body in bodies {
        for ending in ["", "#EXT-X-ENDLIST\n"] {
            let text = format!("#EXTM3U\n#EXT-X-TARGETDURATION:10\n{body}\n{ending}");
            assert_eq!(
                trim_playlist(&text, Duration::from_secs(1)),
                Err(Invalid),
                "{body}"
            );
        }
    }
}

#[test]
fn empty_and_out_of_range_playlists_are_invalid() {
    for text in [
        "#EXTM3U\n#EXT-X-TARGETDURATION:10\n".to_owned(),
        "#EXTM3U\n#EXT-X-ENDLIST\n".to_owned(),
    ] {
        assert_eq!(trim_playlist(&text, Duration::from_secs(1)), Err(Invalid));
    }
    for seconds in [25, 26, u64::MAX] {
        for text in [MEDIA.to_owned(), MEDIA.replace("#EXT-X-ENDLIST\n", "")] {
            assert_eq!(
                trim_playlist(&text, Duration::from_secs(seconds)),
                Err(Invalid)
            );
        }
    }
}
