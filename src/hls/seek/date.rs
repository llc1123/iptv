use super::{Invalid, TokenStoreError};
use chrono::{DateTime, FixedOffset, NaiveDateTime, SecondsFormat, TimeDelta};
use std::time::Duration;

#[derive(Clone, Copy)]
pub(super) enum DateAnchor {
    Offset(DateTime<FixedOffset>),
    Local(NaiveDateTime),
}

impl DateAnchor {
    pub(super) fn parse(value: &str) -> Result<Self, TokenStoreError> {
        DateTime::parse_from_rfc3339(value)
            .map(Self::Offset)
            .or_else(|_| {
                NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f")
                    .map(Self::Local)
                    .map_err(|_| Invalid)
            })
    }

    pub(super) fn advance(self, duration: Duration) -> Result<Self, TokenStoreError> {
        let delta = TimeDelta::from_std(duration).map_err(|_| Invalid)?;
        match self {
            Self::Offset(date) => date.checked_add_signed(delta).map(Self::Offset),
            Self::Local(date) => date.checked_add_signed(delta).map(Self::Local),
        }
        .ok_or(Invalid)
    }

    pub(super) fn render(self) -> String {
        match self {
            Self::Offset(date) => date.to_rfc3339_opts(SecondsFormat::AutoSi, true),
            Self::Local(date) => date.format("%Y-%m-%dT%H:%M:%S%.f").to_string(),
        }
    }
}
