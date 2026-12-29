//! Deterministic doubles for [`Clock`], [`IdGenerator`] and [`Pause`].

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use chrono::TimeDelta;
use uuid::Uuid;

use crate::{Clock, IdGenerator, Pause, RecordId, Timestamp};

/// A clock that only moves when told to.
#[derive(Debug)]
pub struct ManualClock(Mutex<Timestamp>);

impl ManualClock {
    pub fn at(start: Timestamp) -> Self {
        Self(Mutex::new(start))
    }

    pub fn advance(&self, by: TimeDelta) {
        *self.0.lock().expect("clock lock poisoned") += by;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        *self.0.lock().expect("clock lock poisoned")
    }
}

/// Hands out 1, 2, 3, ... as UUIDs, so assertions can name expected ids.
#[derive(Debug, Default)]
pub struct SequentialIds(AtomicU64);

impl IdGenerator for SequentialIds {
    fn next_id(&self) -> RecordId {
        Uuid::from_u128(u128::from(self.0.fetch_add(1, Ordering::Relaxed)) + 1)
    }
}

/// Never waits, and keeps how long each wait would have been.
#[derive(Debug, Default)]
pub struct RecordedPauses(Mutex<Vec<Duration>>);

impl RecordedPauses {
    /// The waits so far, in seconds.
    pub fn seconds(&self) -> Vec<u64> {
        self.0
            .lock()
            .expect("pauses lock poisoned")
            .iter()
            .map(Duration::as_secs)
            .collect()
    }
}

impl Pause for RecordedPauses {
    fn pause(&self, duration: Duration) {
        self.0.lock().expect("pauses lock poisoned").push(duration);
    }
}
