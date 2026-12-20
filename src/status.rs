use serde::Serialize;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[derive(Default, Serialize)]
pub struct GuideStatus {
    pub last_attempt_at: Option<String>,
    pub last_success_at: Option<String>,
    pub last_error: Option<&'static str>,
    pub failed_windows: usize,
}

#[derive(Default)]
pub struct PlaybackStatus {
    in_flight: AtomicU64,
    upstream_failures: AtomicU64,
}

impl PlaybackStatus {
    pub fn failure(&self) {
        self.upstream_failures.fetch_add(1, Ordering::Relaxed);
    }

    pub fn counts(&self) -> (u64, u64) {
        (
            self.in_flight.load(Ordering::Relaxed),
            self.upstream_failures.load(Ordering::Relaxed),
        )
    }

    pub fn begin(self: &Arc<Self>) -> MediaGuard {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        MediaGuard(Arc::clone(self))
    }
}

pub struct MediaGuard(Arc<PlaybackStatus>);
impl Drop for MediaGuard {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::Relaxed);
    }
}
