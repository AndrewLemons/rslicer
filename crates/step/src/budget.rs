//! Keeps count of what all threads together have set aside and done.
//!
//! A small file can refer to the same large thing again and again, so each use counts and not only each thing.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::error::{StepError, What};
use crate::limits;

#[derive(Default)]
pub struct Budget {
    /// In memory at the moment.
    control_points: AtomicUsize,
    edge_points: AtomicUsize,
    triangles: AtomicUsize,
    work: AtomicUsize,
}

const TOO_MUCH_WORK: &str = "what the file refers to again and again";

impl Budget {
    /// Asks for triangles before they are made. They are never given back.
    pub fn triangles(&self, count: usize) -> Result<(), StepError> {
        take(&self.triangles, count, limits::TRIANGLES, "the number of triangles")
    }

    /// Asks for points of edges, which are kept until the body is done.
    pub fn edge_points(&self, count: usize) -> Result<(), StepError> {
        take(&self.edge_points, count, limits::EDGE_POINTS, "the number of points of edges")
    }

    /// Notes work. One unit is about that of finding a point on a surface.
    pub fn work(&self, count: usize) -> Result<(), StepError> {
        take(&self.work, count, limits::WORK, TOO_MUCH_WORK)
    }

    /// Fails if anything was cut short because of too much work.
    pub fn finish(&self) -> Result<(), StepError> {
        self.work(0)
    }

    pub fn share(&self) -> Share<'_> {
        Share { budget: self, taken: AtomicUsize::new(0) }
    }
}

fn take(from: &AtomicUsize, count: usize, most: usize, what: &'static str) -> Result<(), StepError> {
    if from.fetch_add(count, Relaxed).saturating_add(count) > most {
        return Err(StepError::TooLarge(what));
    }
    Ok(())
}

/// What one body uses until it is done.
pub struct Share<'a> {
    budget: &'a Budget,
    taken: AtomicUsize,
}

impl Share<'_> {
    pub fn control_points(&self, count: usize) -> Result<(), What> {
        self.work(12 * count)?;
        self.taken.fetch_add(count, Relaxed);
        let now = self.budget.control_points.fetch_add(count, Relaxed).saturating_add(count);
        if now > limits::LIVE_CONTROL_POINTS {
            return Err(What::TooLarge("the number of points of splines"));
        }
        Ok(())
    }

    pub fn work(&self, count: usize) -> Result<(), What> {
        self.budget.work(count).map_err(|_| What::TooLarge(TOO_MUCH_WORK))
    }
}

impl Drop for Share<'_> {
    fn drop(&mut self) {
        self.budget.control_points.fetch_sub(*self.taken.get_mut(), Relaxed);
    }
}
