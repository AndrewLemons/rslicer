use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use rayon::prelude::*;
use rslicer_config::Step;

use crate::{FlowError, HeightError, LayerId, Layered, ObjectId};

/// Why slicing stopped.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SliceError {
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Flow(#[from] FlowError),
    #[error(transparent)]
    Heights(#[from] HeightError),
    /// Anything a step cannot recover from.
    #[error("{step:?} failed{}: {reason}", .layer.map(|l| format!(" on layer {}", l.0 + 1)).unwrap_or_default())]
    Step { step: Step, layer: Option<LayerId>, reason: String },
}

/// Something the user should know about, although slicing goes on.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Warning {
    /// Nothing is printed between two heights in mm, so what is above floats.
    EmptyLayers {
        object: ObjectId,
        from: f64,
        to: f64,
    },
    SupportRecommended {
        object: ObjectId,
        reason: SupportReason,
    },
    /// XY compensation is off because painting would end up in the wrong place.
    CompensationIgnored {
        object: ObjectId,
        painted: Painted,
    },
    /// A zone for seams does less than it should.
    SeamZone {
        object: ObjectId,
        name: Arc<str>,
        trouble: ZoneTrouble,
    },
    /// The bed has no room for all loops of a skirt, or for any.
    SkirtCut {
        is_gone: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ZoneTrouble {
    /// No outer wall crosses it.
    Unreached,
    /// Some wall is in it all around, so there is no place to choose.
    AllAround,
    /// It repels seams from all of some wall.
    BlocksAll,
    /// Some wall crosses it more than once.
    ManyPlaces,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SupportReason {
    FloatingRegions,
    FloatingCantilevers,
    LargeOverhangs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Painted {
    Colors,
    FuzzySkin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Notice,
    /// The print is likely to fail.
    Critical,
}

impl Warning {
    pub fn object(&self) -> Option<ObjectId> {
        match *self {
            Self::EmptyLayers { object, .. }
            | Self::SupportRecommended { object, .. }
            | Self::CompensationIgnored { object, .. }
            | Self::SeamZone { object, .. } => Some(object),
            Self::SkirtCut { .. } => None,
        }
    }

    pub fn severity(&self) -> Severity {
        match self {
            Self::EmptyLayers { .. } => Severity::Critical,
            Self::SupportRecommended { .. }
            | Self::CompensationIgnored { .. }
            | Self::SeamZone { .. }
            | Self::SkirtCut { .. } => Severity::Notice,
        }
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::EmptyLayers { from, to, .. } => {
                write!(
                    f,
                    "Nothing is printed between {from:.2} mm and {to:.2} mm. Repair the model or turn on support."
                )
            }
            Self::SupportRecommended { reason, .. } => {
                let what = match reason {
                    SupportReason::FloatingRegions => "floating regions",
                    SupportReason::FloatingCantilevers => "floating cantilevers",
                    SupportReason::LargeOverhangs => "large overhangs",
                };
                write!(f, "The object has {what}. Turn on support or turn the object.")
            }
            Self::CompensationIgnored { painted, .. } => {
                let what = match painted {
                    Painted::Colors => "colors",
                    Painted::FuzzySkin => "fuzzy skin",
                };
                write!(f, "XY size compensation is ignored because the object has painted {what}.")
            }
            Self::SkirtCut { is_gone: true } => {
                f.write_str("There is no room for the skirt on the plate, so it is left out.")
            }
            Self::SkirtCut { is_gone: false } => {
                f.write_str("There is no room for all loops of the skirt on the plate, so some are left out.")
            }
            Self::SeamZone { name, trouble, .. } => match trouble {
                ZoneTrouble::Unreached => {
                    write!(
                        f,
                        "The seam zone \"{name}\" has no effect, because it does not reach any outer wall."
                    )
                }
                ZoneTrouble::AllAround => {
                    write!(f, "The seam zone \"{name}\" is ignored for walls that are all inside of it.")
                }
                ZoneTrouble::BlocksAll => {
                    write!(
                        f,
                        "The seam zone \"{name}\" blocks some walls all around, so their seams are in it."
                    )
                }
                ZoneTrouble::ManyPlaces => {
                    write!(
                        f,
                        "Some walls cross the seam zone \"{name}\" more than once. The longest part counts."
                    )
                }
            },
        }
    }
}

/// Receives what happens during slicing. Called from worker threads, so return quickly.
pub trait Listener: Send + Sync {
    /// `done` of `total` parts of a step are finished. Reported about once per percent. Calls from different threads
    /// can overtake each other.
    fn progress(&self, step: Step, done: usize, total: usize) {
        let _ = (step, done, total);
    }

    fn warning(&self, warning: Warning) {
        let _ = warning;
    }
}

impl Listener for () {}

/// Stops a job from another thread. Clones share the state.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// A running slicing job, as the algorithm crates see it.
#[derive(Clone)]
pub struct Job {
    cancel: CancelToken,
    listener: Arc<dyn Listener>,
}

impl Default for Job {
    /// Nobody listens, and nobody can cancel. For tests and tools.
    fn default() -> Self {
        Self::new(CancelToken::default(), Arc::new(()))
    }
}

impl Job {
    pub fn new(cancel: CancelToken, listener: Arc<dyn Listener>) -> Self {
        Self { cancel, listener }
    }

    /// Fails once the job is cancelled. Call it in loops that can take longer than about 50 ms.
    pub fn check(&self) -> Result<(), SliceError> {
        if self.cancel.is_cancelled() { Err(SliceError::Cancelled) } else { Ok(()) }
    }

    pub fn warn(&self, warning: Warning) {
        tracing::warn!("{warning}");
        self.listener.warning(warning);
    }

    /// Reports progress, for steps that do not go layer by layer.
    pub fn progress(&self, step: Step, done: usize, total: usize) {
        self.listener.progress(step, done, total);
    }

    /// Computes something for every layer in parallel, and returns it in layer order.
    ///
    /// Checks for cancellation before each layer and reports progress. If layers fail, the error is always that of the
    /// lowest one, whatever the threads did.
    pub fn par_layers<T: Send>(
        &self,
        step: Step,
        count: usize,
        layer: impl Fn(LayerId) -> Result<T, SliceError> + Sync,
    ) -> Result<Layered<T>, SliceError> {
        self.par_layers_with(step, count, || (), |(), id| layer(id))
    }

    /// [`par_layers`](Self::par_layers) with scratch space, such as a clipper, that is reused for many layers. Results
    /// must not depend on what earlier layers left in it.
    pub fn par_layers_with<S, T: Send>(
        &self,
        step: Step,
        count: usize,
        scratch: impl Fn() -> S + Sync + Send,
        layer: impl Fn(&mut S, LayerId) -> Result<T, SliceError> + Sync,
    ) -> Result<Layered<T>, SliceError> {
        let _span = tracing::debug_span!("layers", ?step, count).entered();
        let done = AtomicUsize::new(0);
        let lowest_failure = AtomicU32::new(u32::MAX);
        let results: Vec<Result<T, SliceError>> = (0..LayerId::from_index(count).0)
            .into_par_iter()
            .map_init(&scratch, |scratch, i| {
                self.check()?;
                if i > lowest_failure.load(Ordering::Relaxed) {
                    return Err(SliceError::Cancelled); // Hidden by the failure below.
                }
                let result = layer(scratch, LayerId(i));
                if result.is_err() {
                    lowest_failure.fetch_min(i, Ordering::Relaxed);
                }
                let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                if done * 100 / count != (done - 1) * 100 / count {
                    self.listener.progress(step, done, count);
                }
                result
            })
            .collect();
        self.check()?;
        results.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct Log(Mutex<Vec<usize>>);

    impl Listener for Log {
        fn progress(&self, _: Step, done: usize, _: usize) {
            self.0.lock().unwrap().push(done);
        }
    }

    #[test]
    fn layers_come_back_in_order() {
        let log = Arc::new(Log::default());
        let job = Job::new(CancelToken::default(), log.clone());
        let out = job.par_layers(Step::Walls, 1000, |id| Ok(id.0 * 2)).unwrap();
        assert!(out.iter().all(|(id, &v)| v == id.0 * 2) && out.len() == 1000);
        let seen = log.0.lock().unwrap();
        assert!(seen.len() == 100 && seen.contains(&1000));
        assert!(job.par_layers(Step::Walls, 0, |_| Ok(())).unwrap().is_empty());
    }

    #[test]
    fn reports_the_lowest_failure() {
        let fail =
            |id: LayerId| SliceError::Step { step: Step::Walls, layer: Some(id), reason: "broken".into() };
        for _ in 0..50 {
            let result = Job::default()
                .par_layers(Step::Walls, 500, |id| if id.0 % 7 == 3 { Err(fail(id)) } else { Ok(()) });
            assert_eq!(result.unwrap_err(), fail(LayerId(3)));
        }
        assert_eq!(fail(LayerId(3)).to_string(), "Walls failed on layer 4: broken");
    }

    #[test]
    fn cancels_between_layers() {
        let cancel = CancelToken::default();
        let job = Job::new(cancel.clone(), Arc::new(()));
        let ran = AtomicUsize::new(0);
        let result = job.par_layers(Step::Infill, 100_000, |_| {
            if ran.fetch_add(1, Ordering::Relaxed) == 10 {
                cancel.cancel();
            }
            Ok(())
        });
        assert_eq!(result.unwrap_err(), SliceError::Cancelled);
        assert!(ran.into_inner() < 100_000);
    }
}
