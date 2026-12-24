//! How many beads go across a thickness, and how wide they are.

use std::ops::Range;

use rslicer_geometry::UNITS_PER_MM;

/// Thresholds and widths, in units, for dividing a thickness into beads.
///
/// The outer beads keep their width as long as they can and the inner ones share what is left. At most `max_beads` are
/// made; beyond them, a bead of width zero marks where the remaining area begins.
// Orca: Arachne/BeadingStrategy/*. The five strategies that wrap each other there are one formula here.
#[derive(Clone, Debug)]
pub struct Beading {
    pub outer_width: f64,
    pub inner_width: f64,
    /// Nothing thinner is printed.
    pub min_feature: f64,
    /// Single beads are made at least this wide.
    pub min_bead: f64,
    /// By how much of a bead the thickness has to exceed an odd number of beads before the middle one is split.
    pub split_middle: f64,
    /// The same for adding a bead in the middle of an even number.
    pub add_middle: f64,
    /// Even.
    pub max_beads: i32,
    /// How far the outer bead is moved inwards.
    pub outer_inset: f64,
    /// The number of beads around the middle that take up the difference.
    pub distribution: i32,
    pub transition_length: f64,
}

/// A bead across the thickness: where its middle lies, measured from one side, and its width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bead {
    pub at: f64,
    pub width: f64,
}

/// Beads that divide a thickness, from one side to the other, as a range of [`Beads`].
#[derive(Clone, Debug, PartialEq)]
pub struct Division {
    pub thickness: f64,
    pub beads: Range<u32>,
}

/// Storage for divisions.
#[derive(Debug, Default)]
pub struct Beads(Vec<Bead>);

const TEN_MICRONS: f64 = 0.01 * UNITS_PER_MM;

impl Beading {
    fn threshold(&self, beads: i32) -> f64 {
        if beads % 2 == 1 { self.split_middle } else { self.add_middle }
    }

    fn optimal_thickness(&self, beads: i32) -> f64 {
        f64::from(beads.min(2)) * self.outer_width + f64::from((beads - 2).max(0)) * self.inner_width
    }

    /// The thickness at which `lower` beads turn into one more.
    pub fn transition_thickness(&self, lower: i32) -> f64 {
        match lower {
            _ if lower == self.max_beads => self.optimal_thickness(lower + 1) - TEN_MICRONS,
            _ if lower > self.max_beads => f64::INFINITY,
            0 => self.min_feature,
            1 => (1.0 + self.split_middle) * self.outer_width,
            _ => self.optimal_thickness(lower) + self.threshold(lower) * self.inner_width,
        }
    }

    pub fn optimal_count(&self, thickness: f64) -> i32 {
        if thickness < self.min_feature {
            return 0;
        }
        if thickness <= 2.0 * self.outer_width {
            return if thickness > (1.0 + self.split_middle) * self.outer_width { 2 } else { 1 };
        }
        let beads = (thickness - 2.0 * self.outer_width) / self.inner_width;
        let whole = beads.floor();
        let mut count = whole as i32 + 2;
        if beads - whole >= self.threshold(count) {
            count = count.saturating_add(1);
        }
        if count == self.max_beads + 1 && thickness < self.transition_thickness(self.max_beads) {
            return self.max_beads;
        }
        count.min(self.max_beads + 1)
    }

    /// The length over which `lower` beads turn into one more.
    pub fn transition_length(&self, lower: i32) -> f64 {
        if lower == 0 { TEN_MICRONS } else { self.transition_length }
    }

    /// How much of that length lies before the point where the thickness is [`Self::transition_thickness`].
    pub fn transition_anchor(&self, lower: i32) -> f64 {
        1.0 - self.threshold(lower)
    }

    pub fn divide(&self, thickness: f64, count: i32, out: &mut Beads) -> Division {
        let start = out.0.len();
        if count <= self.max_beads {
            self.divide_all(thickness, count, &mut out.0);
            let beads = out.0.len() - start;
            if beads as i32 == self.max_beads {
                let inner = out.0[start + beads / 2 - 1];
                out.0.insert(start + beads / 2, Bead { at: inner.at + inner.width / 2.0, width: 0.0 });
            }
        } else {
            self.divide_all(self.optimal_thickness(self.max_beads), self.max_beads, &mut out.0);
            out.0.truncate(start + self.max_beads as usize / 2);
            let inner = out.0[out.0.len() - 1];
            out.0.push(Bead { at: inner.at + inner.width / 2.0, width: 0.0 });
            for i in (start..out.0.len()).rev() {
                let bead = out.0[i];
                out.0.push(Bead { at: thickness - bead.at, ..bead });
            }
        }
        Division { thickness, beads: start as u32..out.0.len() as u32 }
    }

    fn divide_all(&self, thickness: f64, count: i32, out: &mut Vec<Bead>) {
        let start = out.len();
        if count <= 1 && thickness < self.transition_thickness(1) {
            if thickness >= self.min_feature {
                out.push(Bead { at: thickness / 2.0, width: thickness.max(self.min_bead) });
            }
            return;
        }
        if count == 0 {
            return;
        }
        let outer =
            if count > 2 { self.outer_width.min(thickness / 2.0) } else { thickness / f64::from(count) };
        out.push(Bead { at: outer / 2.0, width: outer });
        let (inner_count, inner_thickness) = (count - 2, thickness - 2.0 * self.outer_width);
        if inner_count > 0 && inner_thickness > 0.0 {
            let middle = f64::from(inner_count - 1) / 2.0;
            let reach = f64::from((self.distribution - 1).max(1));
            let weight = |i: i32| (1.0 - ((f64::from(i) - middle) / reach).powi(2)).max(0.0);
            // Fewer than three always share alike.
            let weight = |i: i32| if inner_count > 2 { weight(i) } else { 1.0 };
            let total: f64 = (0..inner_count).map(weight).sum();
            let excess = inner_thickness - f64::from(inner_count) * self.inner_width;
            let mut edge = self.outer_width;
            for i in 0..inner_count {
                let width = self.inner_width + excess * weight(i) / total;
                out.push(Bead { at: edge + width / 2.0, width });
                edge += width;
            }
        }
        if count > 1 {
            out.push(Bead { at: thickness - outer / 2.0, width: outer });
            let first = &mut out[start];
            first.at = (first.at + self.outer_inset).min(thickness / 2.0);
        }
    }
}

impl Beads {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn of(&self, division: &Division) -> &[Bead] {
        &self.0[division.beads.start as usize..division.beads.end as usize]
    }

    /// The division between two others, `ratio` of it `a`. It has the beads of the thicker one.
    pub fn mix(&mut self, a: &Division, ratio: f64, b: &Division) -> Division {
        let start = self.0.len();
        let thicker = if a.thickness > b.thickness { a } else { b };
        let shared = a.beads.len().min(b.beads.len());
        for i in 0..thicker.beads.len() {
            let mut bead = self.of(thicker)[i];
            if i < shared {
                let (a, b) = (self.of(a)[i], self.of(b)[i]);
                bead.at = ratio * a.at + (1.0 - ratio) * b.at;
                bead.width = if a.width == 0.0 || b.width == 0.0 {
                    0.0
                } else {
                    ratio * a.width + (1.0 - ratio) * b.width
                };
            }
            self.0.push(bead);
        }
        Division { thickness: thicker.thickness, beads: start as u32..self.0.len() as u32 }
    }

    /// [`mix`](Self::mix) for a place `radius` from the outline. If the bead of `upper` that ends before `radius` would
    /// come to lie beyond it, takes more of `upper` so that the bead does not vanish.
    // Orca: SkeletalTrapezoidation.cpp::interpolate
    pub fn mix_at(&mut self, upper: &Division, ratio: f64, lower: &Division, radius: f64) -> Division {
        let mixed = self.mix(upper, ratio, lower);
        let next = self.of(upper).iter().rposition(|bead| radius > bead.at);
        let Some(next) = next.filter(|&i| i + 1 < upper.beads.len() && i < mixed.beads.len()) else {
            return mixed;
        };
        if self.of(&mixed)[next].at <= radius || next >= lower.beads.len() {
            return mixed;
        }
        let (above, below) = (self.of(upper)[next].at, self.of(lower)[next].at);
        let ratio = ((radius - below) / (above - below) + 0.1).min(1.0);
        self.0.truncate(mixed.beads.start as usize);
        self.mix(upper, ratio, lower)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beading(walls: i32) -> Beading {
        Beading {
            outer_width: 40_000.0,
            inner_width: 45_000.0,
            min_feature: 10_000.0,
            min_bead: 34_000.0,
            split_middle: 0.6,
            add_middle: 0.7,
            max_beads: 2 * walls,
            outer_inset: 0.0,
            distribution: 1,
            transition_length: 40_000.0,
        }
    }

    #[test]
    fn beads_fill_the_thickness() {
        let beading = beading(4);
        let mut beads = Beads::default();
        for thickness in (34_000..330_000).step_by(1000).map(f64::from) {
            let count = beading.optimal_count(thickness);
            let division = beading.divide(thickness, count, &mut beads);
            let beads = beads.of(&division);
            let total: f64 = beads.iter().map(|b| b.width).sum();
            assert!((total - thickness).abs() < 1e-6, "{thickness}: {beads:?}");
            assert!(beads.is_sorted_by(|a, b| a.at < b.at || b.width == 0.0));
            assert!(beads.iter().all(|b| b.width == 0.0 || (25_000.0..80_000.0).contains(&b.width)));
        }
    }

    #[test]
    fn count_changes_at_the_transitions() {
        let beading = beading(3);
        for lower in 0..=6 {
            let at = beading.transition_thickness(lower);
            assert_eq!(beading.optimal_count(at - 1.0), lower);
            assert_eq!(beading.optimal_count(at + 1.0), lower + 1);
        }
        assert_eq!(beading.optimal_count(1e7), 7);
    }

    #[test]
    fn thin_parts_get_one_wide_bead() {
        let beading = beading(2);
        let mut beads = Beads::default();
        let thin = beading.divide(12_000.0, 1, &mut beads);
        assert_eq!(beads.of(&thin), [Bead { at: 6_000.0, width: 34_000.0 }]);
        let none = beading.divide(9_000.0, 0, &mut beads);
        assert!(beads.of(&none).is_empty());
    }

    // Orca: test_arachne_walls.cpp, "Arachne widening keeps two beads in transition band (#14376)"
    #[test]
    fn two_beads_stay_two_below_the_transition() {
        let split_middle = 2.0 * 34.0 / 42.0 - 1.0;
        let beading = Beading { outer_width: 42_000.0, split_middle, add_middle: 34.0 / 45.0, ..beading(2) };
        assert!(beading.transition_thickness(1) > 50_000.0);
        let mut beads = Beads::default();
        let division = beading.divide(50_000.0, 2, &mut beads);
        let beads = beads.of(&division);
        assert!(beads.len() == 2 && beads.iter().all(|b| b.width <= 45_000.0), "{beads:?}");
    }

    #[test]
    fn markers_bound_the_infill() {
        let beading = Beading { outer_inset: 1000.0, ..beading(1) };
        let mut beads = Beads::default();
        let wide = beading.divide(500_000.0, 3, &mut beads);
        let marker = |at| Bead { at, width: 0.0 };
        assert_eq!(
            beads.of(&wide),
            [
                Bead { at: 21_000.0, width: 40_000.0 },
                marker(41_000.0),
                marker(459_000.0),
                Bead { at: 479_000.0, width: 40_000.0 }
            ]
        );
    }
}
