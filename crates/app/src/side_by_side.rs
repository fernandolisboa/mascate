//! Work on several Platforms at the same time (ADR 0042): the adapters
//! block while they wait for an answer, so each Platform gets a thread of
//! its own and a slow one holds back nobody.

use std::panic::resume_unwind;
use std::thread::{self, ScopedJoinHandle};

use futures::executor::block_on;

/// Does `work` on every one of `items` at once, and gives what each came
/// to in their order.
pub fn side_by_side<'a, T, R, F>(items: &'a [T], work: impl Fn(&'a T) -> F + Sync) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Future<Output = R>,
{
    let work = &work;
    thread::scope(|scope| {
        let running: Vec<_> = items
            .iter()
            .map(|item| scope.spawn(move || block_on(work(item))))
            .collect();
        running.into_iter().map(joined).collect()
    })
}

/// What a thread came to; its panic goes on in the caller.
pub fn joined<R>(running: ScopedJoinHandle<'_, R>) -> R {
    running.join().unwrap_or_else(|panic| resume_unwind(panic))
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use super::*;

    #[test]
    fn every_item_runs_at_once_and_the_results_keep_their_order() {
        // Each waits for the others, so one after the other never ends.
        let together = Barrier::new(3);

        let doubled = side_by_side(&[1, 2, 3], |number| {
            let together = &together;
            async move {
                together.wait();
                number * 2
            }
        });

        assert_eq!(doubled, [2, 4, 6]);
    }
}
