use super::{Invalid, TokenStoreError};
use std::time::Duration;

pub(super) fn tag(line: &str) -> &str {
    line.split_once(':').map_or(line, |(name, _)| name)
}

pub(super) fn number(value: &str) -> Result<u64, TokenStoreError> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Invalid);
    }
    value.parse().map_err(|_| Invalid)
}

pub(super) fn set_sequence(slot: &mut Option<u64>, value: &str) -> Result<(), TokenStoreError> {
    if slot.is_some() {
        return Err(Invalid);
    }
    *slot = Some(number(value)?);
    Ok(())
}

pub(super) fn decimal(value: &str) -> Result<Duration, TokenStoreError> {
    let (seconds, fraction) = value.split_once('.').unwrap_or((value, ""));
    let seconds = number(seconds)?;
    let nanos = if fraction.is_empty() {
        if value.contains('.') {
            return Err(Invalid);
        }
        0
    } else {
        if fraction.len() > 9 {
            return Err(Invalid);
        }
        let digits = u32::try_from(fraction.len()).map_err(|_| Invalid)?;
        u32::try_from(number(fraction)?).map_err(|_| Invalid)? * 10_u32.pow(9 - digits)
    };
    let duration = Duration::new(seconds, nanos);
    if duration.is_zero() {
        return Err(Invalid);
    }
    Ok(duration)
}

pub(super) fn byte_range(value: &str) -> Result<(u64, Option<u64>), TokenStoreError> {
    let (length, start) = value
        .split_once('@')
        .map_or((value, None), |(n, o)| (n, Some(o)));
    let length = number(length)?;
    if length == 0 {
        return Err(Invalid);
    }
    Ok((length, start.map(number).transpose()?))
}

pub(super) fn attributes(value: &str) -> Result<Vec<(&str, &str)>, TokenStoreError> {
    let mut result = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    for (index, byte) in value.bytes().chain(std::iter::once(b',')).enumerate() {
        if byte == b'"' {
            quoted = !quoted;
        }
        if byte == b',' && !quoted {
            let (name, value) = value[start..index].split_once('=').ok_or(Invalid)?;
            if name.is_empty() || value.is_empty() || result.iter().any(|(key, _)| *key == name) {
                return Err(Invalid);
            }
            result.push((name, value));
            start = index + 1;
        }
    }
    if quoted {
        return Err(Invalid);
    }
    Ok(result)
}

pub(super) fn attribute<'a>(attrs: &[(&str, &'a str)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| *value)
}

pub(super) fn quoted(value: &str) -> Result<&str, TokenStoreError> {
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .ok_or(Invalid)?;
    if value.is_empty() || value.contains('"') {
        return Err(Invalid);
    }
    Ok(value)
}
