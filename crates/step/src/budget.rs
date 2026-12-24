//! Keeps count of what all threads together have set aside.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::error::{StepError, What};
use crate::limits;

/// Points of splines that are in memory at the same time, at 32 bytes each.
const CONTROL_POINTS: usize = 12 << 20;

#[derive(Default)]
pub struct Budget {
    control_points: AtomicUsize,
    triangles: AtomicUsize,
}

impl Budget {
    /// Asks for triangles before they are made. They are never given back.
    pub fn triangles(&self, count: usize) -> Result<(), StepError> {
        if self.triangles.fetch_add(count, Relaxed).saturating_add(count) > limits::TRIANGLES {
            return Err(StepError::TooLarge("the number of triangles"));
        }
        Ok(())
    }

    /// Whether that many would still be allowed.
    pub fn check(&self, count: usize) -> Result<(), StepError> {
        if self.triangles.load(Relaxed).saturating_add(count) > limits::TRIANGLES {
            return Err(StepError::TooLarge("the number of triangles"));
        }
        Ok(())
    }

    pub fn share(&self) -> Share<'_> {
        Share { budget: self, taken: AtomicUsize::new(0) }
    }
}

/// What one body uses until it is done.
pub struct Share<'a> {
    budget: &'a Budget,
    taken: AtomicUsize,
}

impl Share<'_> {
    pub fn control_points(&self, count: usize) -> Result<(), What> {
        self.taken.fetch_add(count, Relaxed);
        if self.budget.control_points.fetch_add(count, Relaxed).saturating_add(count) > CONTROL_POINTS {
            return Err(What::TooLarge("the number of points of splines"));
        }
        Ok(())
    }
}

impl Drop for Share<'_> {
    fn drop(&mut self) {
        self.budget.control_points.fetch_sub(*self.taken.get_mut(), Relaxed);
    }
}
