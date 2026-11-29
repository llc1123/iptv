use super::parse::{attribute, attributes, byte_range, quoted, tag};
use super::{Invalid, TokenStoreError};
use chrono::{DateTime, FixedOffset, SecondsFormat, TimeDelta};
use reqwest::Url;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Segments<'a> {
    pub(super) pending: Vec<String>,
    output: Vec<String>,
    pub(super) duration: Option<Duration>,
    pub(super) elapsed: Duration,
    residual: Option<Duration>,
    skipped: u64,
    dropped_discontinuities: u64,
    key: Option<(&'a str, bool)>,
    map: Option<&'a str>,
    pub(super) range: Option<&'a str>,
    previous_range: Option<(Url, u64)>,
    date: Option<DateTime<FixedOffset>>,
}

impl<'a> Segments<'a> {
    pub(super) fn date(&mut self, line: &str, value: &str) -> Result<(), TokenStoreError> {
        self.date = Some(DateTime::parse_from_rfc3339(value).map_err(|_| Invalid)?);
        self.pending.push(line.to_owned());
        Ok(())
    }
    pub(super) fn metadata(&mut self, line: &str, header: &mut Vec<String>) {
        if self.duration.is_none()
            && self.pending.is_empty()
            && self.elapsed.is_zero()
            && !matches!(
                tag(line),
                "#EXT-X-PROGRAM-DATE-TIME" | "#EXT-X-DISCONTINUITY" | "#EXT-X-GAP"
            )
        {
            header.push(line.to_owned());
        } else {
            self.pending.push(line.to_owned());
        }
    }

    pub(super) fn initialization(&mut self, line: &'a str) -> Result<(), TokenStoreError> {
        let (name, value) = line.split_once(':').unwrap_or((line, ""));
        let attrs = attributes(value)?;
        if let Some(uri) = attribute(&attrs, "URI") {
            quoted(uri)?;
        }
        match name {
            "#EXT-X-KEY" => {
                let method = attribute(&attrs, "METHOD").ok_or(Invalid)?;
                if !matches!(method, "NONE" | "AES-128")
                    || attribute(&attrs, "KEYFORMAT").is_some_and(|v| v != "\"identity\"")
                    || (method == "AES-128" && attribute(&attrs, "URI").is_none())
                    || (method == "NONE" && attrs.len() != 1)
                {
                    return Err(Invalid);
                }
                if let Some(iv) = attribute(&attrs, "IV") {
                    let hex = iv
                        .strip_prefix("0x")
                        .or_else(|| iv.strip_prefix("0X"))
                        .ok_or(Invalid)?;
                    if hex.is_empty()
                        || hex.len() > 32
                        || !hex.bytes().all(|b| b.is_ascii_hexdigit())
                    {
                        return Err(Invalid);
                    }
                }
                self.key = Some((line, method != "NONE"));
            }
            "#EXT-X-MAP" => {
                if self.key.is_some_and(|(_, encrypted)| encrypted)
                    || attribute(&attrs, "URI").is_none()
                {
                    return Err(Invalid);
                }
                if let Some(value) = attribute(&attrs, "BYTERANGE") {
                    let (length, start) = byte_range(quoted(value)?)?;
                    start.ok_or(Invalid)?.checked_add(length).ok_or(Invalid)?;
                }
                self.map = Some(line);
            }
            _ => return Err(Invalid),
        }
        self.pending.push(line.to_owned());
        Ok(())
    }

    pub(super) fn finish(
        self,
        mut header: Vec<String>,
        sequence: Option<u64>,
        discontinuity: Option<u64>,
    ) -> Result<String, TokenStoreError> {
        if self.duration.is_some()
            || self.range.is_some()
            || self.pending.iter().any(|line| {
                matches!(
                    tag(line),
                    "#EXT-X-PROGRAM-DATE-TIME" | "#EXT-X-DISCONTINUITY"
                )
            })
        {
            return Err(Invalid);
        }
        let residual = self.residual.ok_or(Invalid)?;
        header.push(format!(
            "#EXT-X-START:TIME-OFFSET={}.{:09},PRECISE=YES",
            residual.as_secs(),
            residual.subsec_nanos()
        ));
        header.push(format!(
            "#EXT-X-MEDIA-SEQUENCE:{}",
            sequence
                .unwrap_or(0)
                .checked_add(self.skipped)
                .ok_or(Invalid)?
        ));
        if discontinuity.is_some() || self.dropped_discontinuities > 0 {
            header.push(format!(
                "#EXT-X-DISCONTINUITY-SEQUENCE:{}",
                discontinuity
                    .unwrap_or(0)
                    .checked_add(self.dropped_discontinuities)
                    .ok_or(Invalid)?
            ));
        }
        header.extend(self.output);
        header.extend(self.pending);
        header.push("#EXT-X-ENDLIST".to_owned());
        Ok(header.join("\n") + "\n")
    }

    pub(super) fn push(
        &mut self,
        uri: &'a str,
        offset: Duration,
        base: &Url,
    ) -> Result<(), TokenStoreError> {
        let duration = self.duration.take().ok_or(Invalid)?;
        let end = self.elapsed.checked_add(duration).ok_or(Invalid)?;
        if let Some(value) = self.range.take() {
            let mut resolved = base.join(uri).map_err(|_| Invalid)?;
            resolved.set_fragment(None);
            let (length, start) = byte_range(value)?;
            let start = match start {
                Some(start) => start,
                None => {
                    self.previous_range
                        .as_ref()
                        .filter(|(previous, _)| *previous == resolved)
                        .ok_or(Invalid)?
                        .1
                }
            };
            self.previous_range = Some((resolved, start.checked_add(length).ok_or(Invalid)?));
            self.pending
                .push(format!("#EXT-X-BYTERANGE:{length}@{start}"));
        } else {
            self.previous_range = None;
        }
        if offset < end {
            if self.residual.is_none() {
                if let Some(map) = self.map {
                    self.output.push(map.to_owned());
                }
                if let Some((key, _)) = self.key {
                    self.output.push(key.to_owned());
                }
                self.pending
                    .retain(|line| !matches!(tag(line), "#EXT-X-KEY" | "#EXT-X-MAP"));
                if !self
                    .pending
                    .iter()
                    .any(|line| tag(line) == "#EXT-X-PROGRAM-DATE-TIME")
                    && let Some(date) = self.date
                {
                    self.output.push(format!(
                        "#EXT-X-PROGRAM-DATE-TIME:{}",
                        date.to_rfc3339_opts(SecondsFormat::AutoSi, true)
                    ));
                }
                self.residual = Some(offset.checked_sub(self.elapsed).ok_or(Invalid)?);
            }
            self.output.append(&mut self.pending);
            self.output.push(uri.to_owned());
        } else {
            self.skipped = self.skipped.checked_add(1).ok_or(Invalid)?;
            for line in &self.pending {
                if line == "#EXT-X-DISCONTINUITY" {
                    self.dropped_discontinuities =
                        self.dropped_discontinuities.checked_add(1).ok_or(Invalid)?;
                }
            }
            self.pending.clear();
        }
        self.elapsed = end;
        self.date = self
            .date
            .map(|date| {
                date.checked_add_signed(TimeDelta::from_std(duration).map_err(|_| Invalid)?)
                    .ok_or(Invalid)
            })
            .transpose()?;
        Ok(())
    }
}
