//! Three jobs that each go through a print in order, side by side.

use std::panic::resume_unwind;
use std::sync::mpsc::{IntoIter, sync_channel};
use std::thread::{ScopedJoinHandle, scope};

/// Items that may wait between two jobs. One is enough for the slower job to go on at once; more only take memory.
const WAITING: usize = 2;

/// Hands what `make` yields to `change`, and what that returns to `finish`, whose result is returned.
///
/// `make` stays on this thread, and the others get threads of their own. In the end, `change` is called with `None` for what it
/// held back. An error of `make` ends everything and is returned. A panic goes on here.
///
/// Must not be called from a worker of `rayon`: it blocks, and the others may wait for that worker.
pub(crate) fn relay<A: Send, B: Send, C: Send, E>(
    make: impl IntoIterator<Item = Result<A, E>>,
    mut change: impl FnMut(Option<A>) -> B + Send,
    finish: impl FnOnce(IntoIter<B>) -> C + Send,
) -> Result<C, E> {
    scope(|scope| {
        let (made, to_change) = sync_channel::<Option<A>>(WAITING);
        let (changed, to_finish) = sync_channel(WAITING);
        // Sending fails only if the next job has ended early by a panic. Joining it tells.
        let changer = scope.spawn(move || {
            for item in to_change {
                if changed.send(change(item)).is_err() {
                    break;
                }
            }
        });
        let finisher = scope.spawn(move || finish(to_finish.into_iter()));
        let send_all = move || {
            for item in make {
                if made.send(Some(item?)).is_err() {
                    return Ok(());
                }
            }
            let _ = made.send(None);
            Ok(())
        };
        let result = send_all();
        join(changer);
        let finished = join(finisher);
        result.map(|()| finished)
    })
}

fn join<T>(thread: ScopedJoinHandle<T>) -> T {
    thread.join().unwrap_or_else(|panic| resume_unwind(panic))
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;

    /// Adds pairs of numbers, with those that are left in the end.
    fn sums(make: impl Iterator<Item = Result<u32, String>>) -> Result<Vec<u32>, String> {
        let mut held = Vec::new();
        let pairs = |item: Option<u32>| {
            held.extend(item);
            if held.len() == 2 || item.is_none() { std::mem::take(&mut held) } else { Vec::new() }
        };
        relay(make, pairs, |items| items.filter(|i| !i.is_empty()).map(|i| i.iter().sum()).collect())
    }

    #[test]
    fn everything_arrives_in_order() {
        for count in [0, 1, 2, 5, 1000] {
            let expected: Vec<u32> =
                (0..count).step_by(2).map(|i| i + if i + 1 < count { i + 1 } else { 0 }).collect();
            assert_eq!(sums((0..count).map(Ok)), Ok(expected));
        }
    }

    #[test]
    fn errors_end_it() {
        for at in [0, 1, 50] {
            let make = (0..).map(|i| if i == at { Err(format!("no {i}")) } else { Ok(i) });
            assert_eq!(sums(make), Err(format!("no {at}")));
        }
    }

    #[test]
    fn panics_go_on() {
        let check = |at: [Option<u32>; 3]| {
            let fail = |job: usize, i: u32| assert!(at[job] != Some(i), "job {job}");
            let run = || {
                relay(
                    (0..1000).map(|i| {
                        fail(0, i);
                        Ok::<_, ()>(i)
                    }),
                    |item| {
                        item.into_iter().for_each(|i| fail(1, i));
                        item
                    },
                    |items| items.flatten().for_each(|i| fail(2, i)),
                )
            };
            let panic = catch_unwind(AssertUnwindSafe(run)).unwrap_err();
            panic.downcast_ref::<String>().unwrap().clone()
        };
        for at in [0, 500, 999] {
            assert_eq!(check([Some(at), None, None]), "job 0");
            assert_eq!(check([None, Some(at), None]), "job 1");
            assert_eq!(check([None, None, Some(at)]), "job 2");
        }
    }
}
