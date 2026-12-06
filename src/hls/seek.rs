//! Media playlist seeking without changing segment bytes.

use super::tokens::TokenStoreError::{self, Invalid};
use reqwest::Url;
use std::time::Duration;

#[path = "seek/date.rs"]
mod date;
#[path = "seek/parse.rs"]
mod parse;
#[path = "seek/segments.rs"]
mod segments;

use parse::{decimal, number, set_sequence, tag};
use segments::Segments;

/// Retains the segment containing `offset`, preserving its decoding context.
pub(super) fn trim_playlist(
    text: &str,
    offset: Duration,
    base: &Url,
) -> Result<String, TokenStoreError> {
    if offset.is_zero() {
        return Ok(text.to_owned());
    }
    let lines: Vec<_> = text.lines().map(str::trim).collect();
    if lines.first() != Some(&"#EXTM3U") {
        return Err(Invalid);
    }
    if is_master(&lines)? {
        return Ok(text
            .split_inclusive('\n')
            .filter(|line| tag(line.trim()) != "#EXT-X-START")
            .collect());
    }
    let mut header = Vec::new();
    let (mut sequence, mut discontinuity) = (None, None);
    let mut segments = Segments::default();
    let (mut ended, mut target, mut vod) = (false, false, false);
    for line in lines {
        let (name, value) = line.split_once(':').unwrap_or((line, ""));
        if matches!(
            name,
            "#EXT-X-MEDIA-SEQUENCE" | "#EXT-X-DISCONTINUITY-SEQUENCE"
        ) && (!segments.elapsed.is_zero() || segments.duration.is_some())
        {
            return Err(Invalid);
        }
        match name {
            "#EXTM3U" if header.is_empty() => header.push(line.to_owned()),
            "#EXT-X-START" => {}
            "#EXT-X-MEDIA-SEQUENCE" => set_sequence(&mut sequence, value)?,
            "#EXT-X-DISCONTINUITY-SEQUENCE" => set_sequence(&mut discontinuity, value)?,
            "#EXT-X-TARGETDURATION" => {
                if target || number(value)? == 0 {
                    return Err(Invalid);
                }
                target = true;
                header.push(line.to_owned());
            }
            "#EXT-X-VERSION" => {
                if number(value)? == 0 {
                    return Err(Invalid);
                }
                header.push(line.to_owned());
            }
            "#EXT-X-PLAYLIST-TYPE" if !matches!(value, "VOD" | "EVENT") => return Err(Invalid),
            "#EXT-X-PLAYLIST-TYPE" => {
                vod |= value == "VOD";
                header.push(line.to_owned());
            }
            "#EXT-X-INDEPENDENT-SEGMENTS" => {
                header.push(line.to_owned());
            }
            "#EXTINF" => {
                if segments.duration.is_some() {
                    return Err(Invalid);
                }
                segments.duration = Some(decimal(value.split_once(',').ok_or(Invalid)?.0)?);
                segments.pending.push(line.to_owned());
            }
            "#EXT-X-BYTERANGE" => {
                if segments.range.is_some() {
                    return Err(Invalid);
                }
                segments.range = Some(value);
            }
            "#EXT-X-KEY" | "#EXT-X-MAP" => segments.initialization(line)?,
            "#EXT-X-PROGRAM-DATE-TIME" => segments.date(line, value)?,
            "#EXT-X-ENDLIST" => {
                if ended {
                    return Err(Invalid);
                }
                ended = true;
            }
            "#EXTM3U"
            | "#EXT-X-SKIP"
            | "#EXT-X-PART"
            | "#EXT-X-PART-INF"
            | "#EXT-X-PRELOAD-HINT"
            | "#EXT-X-SERVER-CONTROL"
            | "#EXT-X-RENDITION-REPORT"
            | "#EXT-X-I-FRAMES-ONLY"
            | "#EXT-X-DATERANGE"
            | "#EXT-X-DEFINE" => return Err(Invalid),
            _ if line.is_empty() || line.starts_with('#') => {
                segments.metadata(line, &mut header);
            }
            _ => segments.push(line, offset, base)?,
        }
    }
    if !target || (vod && !ended) {
        return Err(Invalid);
    }
    let mut output = segments.finish(header, sequence, discontinuity)?;
    if ended {
        output.push_str("#EXT-X-ENDLIST\n");
    }
    Ok(output)
}

fn is_master(lines: &[&str]) -> Result<bool, TokenStoreError> {
    let master = lines.iter().any(|line| {
        matches!(
            tag(line),
            "#EXT-X-STREAM-INF"
                | "#EXT-X-I-FRAME-STREAM-INF"
                | "#EXT-X-MEDIA"
                | "#EXT-X-SESSION-DATA"
                | "#EXT-X-SESSION-KEY"
        )
    });
    if master
        && lines.iter().any(|line| {
            matches!(
                tag(line),
                "#EXTINF"
                    | "#EXT-X-TARGETDURATION"
                    | "#EXT-X-MEDIA-SEQUENCE"
                    | "#EXT-X-ENDLIST"
                    | "#EXT-X-MAP"
                    | "#EXT-X-KEY"
                    | "#EXT-X-BYTERANGE"
                    | "#EXT-X-PROGRAM-DATE-TIME"
                    | "#EXT-X-DISCONTINUITY"
                    | "#EXT-X-DISCONTINUITY-SEQUENCE"
                    | "#EXT-X-SKIP"
                    | "#EXT-X-PART"
            )
        })
    {
        return Err(Invalid);
    }
    Ok(master)
}

#[cfg(test)]
#[path = "seek_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "seek_growing_tests.rs"]
mod growing_tests;
