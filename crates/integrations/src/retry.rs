//! Asking a Platform again, a little later each time, when it says to wait
//! or fails for a moment.

use std::time::Duration;

use mascate_kernel::PlatformError;
pub use mascate_kernel::{Pause, ThreadPause};

/// How long to wait before the first retry, doubling before each next one,
/// and how many retries to make.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Backoff {
    pub first: Duration,
    pub retries: u32,
}

/// Waits 5, 10, 20 and then 40 seconds, past a whole minute, before giving
/// up: for Platforms that limit calls per minute or publish no limit.
pub(crate) const PAST_A_MINUTE: Backoff = Backoff {
    first: Duration::from_secs(5),
    retries: 4,
};

/// Whether a request that may have reached a Platform can go again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Repeats {
    /// A read: again after a limit, a 5xx or a lost answer.
    Freely,
    /// A write: again only after a 429, which says nothing was done. After
    /// a 5xx or a lost answer it may already have gone through.
    AfterLimit,
    /// Not at all: what it carries may be out of date after a wait.
    Never,
}

/// The outcome of one attempt.
pub(crate) enum Attempt<T> {
    /// Final, whether it worked or not.
    Done(Result<T, PlatformError>),
    /// Worth trying again after a pause.
    Again(PlatformError),
}

/// Runs `attempt` until it is done or the retries run out; the last error
/// is the answer then.
pub(crate) fn retrying<T>(
    pause: &dyn Pause,
    backoff: Backoff,
    mut attempt: impl FnMut() -> Attempt<T>,
) -> Result<T, PlatformError> {
    let mut wait = backoff.first;
    let mut retries = 0;
    loop {
        match attempt() {
            Attempt::Done(answer) => return answer,
            Attempt::Again(error) if retries == backoff.retries => return Err(error),
            Attempt::Again(_) => {
                pause.pause(wait);
                wait *= 2;
                retries += 1;
            }
        }
    }
}
