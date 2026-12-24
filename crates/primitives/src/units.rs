/// A coordinate in units of 10 nm.
pub type Coord = i32;

pub const UNITS_PER_MM: f64 = 100_000.0;
pub const MM_PER_UNIT: f64 = 1.0 / UNITS_PER_MM;

/// Largest magnitude produced by conversions (10 m); see the crate docs on exactness.
pub const MAX_COORD: Coord = 1_000_000_000;

/// Rounds a length in units to a coordinate. NaN becomes 0.
#[inline]
pub fn round_to_coord(units: f64) -> Coord {
    units.round().clamp(-MAX_COORD as f64, MAX_COORD as f64) as Coord
}

#[inline]
pub fn mm_to_units(mm: f64) -> Coord {
    round_to_coord(mm * UNITS_PER_MM)
}

/// Millimetres to units without rounding, for thresholds and offsets.
#[inline]
pub const fn mm_to_units_f64(mm: f64) -> f64 {
    mm * UNITS_PER_MM
}

/// Units to millimetres. Dividing keeps short decimals exact: 20 000 units print as 0.2.
#[inline]
pub fn units_to_mm(units: impl Into<f64>) -> f64 {
    units.into() / UNITS_PER_MM
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions_round_and_clamp() {
        assert_eq!(mm_to_units(0.2), 20_000);
        assert_eq!(mm_to_units(-0.000_005), -1);
        assert_eq!(mm_to_units(1e12), MAX_COORD);
        assert_eq!(mm_to_units(f64::NEG_INFINITY), -MAX_COORD);
        assert_eq!(mm_to_units(f64::NAN), 0);
        for units in (-3_000_000..3_000_000).step_by(37) {
            assert_eq!(mm_to_units(units_to_mm(units)), units);
        }
        assert_eq!(units_to_mm(20_000), 0.2);
    }
}
