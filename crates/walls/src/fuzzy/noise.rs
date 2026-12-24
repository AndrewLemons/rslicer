//! Coherent noise in space, between about -1 and 1.
//!
//! The same functions as in libnoise 1.0, which the reference uses, so that the same settings give the same pattern.

use rslicer_config::RegionConfig;
use rslicer_config::enums::FuzzyNoise;

use super::directions::DIRECTIONS;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Noise {
    /// Independent of the place, from the generator handed in.
    White,
    Perlin {
        frequency: f64,
        octaves: i32,
        persistence: f64,
    },
    Billow {
        frequency: f64,
        octaves: i32,
        persistence: f64,
    },
    Ridged {
        frequency: f64,
        octaves: i32,
    },
    Voronoi {
        frequency: f64,
    },
}

const MAX_OCTAVES: i32 = 30;

impl Noise {
    /// `None` for ripples, which are no noise.
    pub fn new(config: &RegionConfig) -> Option<Self> {
        let fuzzy = &config.fuzzy;
        let frequency = 1.0 / fuzzy.fuzzy_skin_scale.max(1e-3);
        let octaves = fuzzy.fuzzy_skin_octaves.clamp(1, MAX_OCTAVES);
        let persistence = fuzzy.fuzzy_skin_persistence;
        Some(match fuzzy.fuzzy_skin_noise_type {
            FuzzyNoise::Classic => Self::White,
            FuzzyNoise::Perlin => Self::Perlin { frequency, octaves, persistence },
            FuzzyNoise::Billow => Self::Billow { frequency, octaves, persistence },
            FuzzyNoise::RidgedMulti => Self::Ridged { frequency, octaves },
            FuzzyNoise::Voronoi => Self::Voronoi { frequency },
            FuzzyNoise::Ripple => return None,
        })
    }

    pub fn at(self, p: [f64; 3], random: &mut Random) -> f64 {
        match self {
            Self::White => random.next() * 2.0 - 1.0,
            Self::Perlin { frequency, octaves, persistence } => {
                sum_octaves(p, frequency, octaves, persistence, |signal| signal)
            }
            Self::Billow { frequency, octaves, persistence } => {
                sum_octaves(p, frequency, octaves, persistence, |signal| 2.0 * signal.abs() - 1.0) + 0.5
            }
            Self::Ridged { frequency, octaves } => ridged(p, frequency, octaves),
            Self::Voronoi { frequency } => voronoi(p.map(|v| v * frequency)),
        }
    }
}

fn sum_octaves(p: [f64; 3], frequency: f64, octaves: i32, persistence: f64, shape: fn(f64) -> f64) -> f64 {
    let mut p = p.map(|v| v * frequency);
    let mut sum = 0.0;
    let mut weight = 1.0;
    for octave in 0..octaves {
        sum += shape(gradient_noise(p, octave)) * weight;
        weight *= persistence;
        p = p.map(|v| v * 2.0);
    }
    sum
}

fn ridged(p: [f64; 3], frequency: f64, octaves: i32) -> f64 {
    let mut p = p.map(|v| v * frequency);
    let mut sum = 0.0;
    let mut weight = 1.0;
    let mut scale = 1.0;
    for octave in 0..octaves {
        let signal = (1.0 - gradient_noise(p, octave).abs()).powi(2) * weight;
        weight = (signal * 2.0).clamp(0.0, 1.0);
        sum += signal * scale;
        scale /= 2.0;
        p = p.map(|v| v * 2.0);
    }
    sum * 1.25 - 1.0
}

/// The value of the nearest of points scattered one per cell.
fn voronoi(p: [f64; 3]) -> f64 {
    let cell = p.map(floor);
    let mut nearest = (f64::INFINITY, [0.0; 3]);
    for z in cell[2] - 2..=cell[2] + 2 {
        for y in cell[1] - 2..=cell[1] + 2 {
            for x in cell[0] - 2..=cell[0] + 2 {
                let site = [
                    f64::from(x) + value_noise([x, y, z], 0),
                    f64::from(y) + value_noise([x, y, z], 1),
                    f64::from(z) + value_noise([x, y, z], 2),
                ];
                let distance = (0..3).map(|i| (site[i] - p[i]).powi(2)).sum();
                if distance < nearest.0 {
                    nearest = (distance, site);
                }
            }
        }
    }
    value_noise(nearest.1.map(|v| v.floor() as i32), 0)
}

/// Rounds down, except that whole numbers up to zero go down by one.
fn floor(v: f64) -> i32 {
    if v > 0.0 { v as i32 } else { (v as i32).wrapping_sub(1) }
}

fn hash([x, y, z]: [i32; 3], seed: i32) -> i32 {
    let product = |a: i32, b: i32| a.wrapping_mul(b);
    product(1619, x)
        .wrapping_add(product(31337, y))
        .wrapping_add(product(6971, z))
        .wrapping_add(product(1013, seed))
}

fn value_noise(p: [i32; 3], seed: i32) -> f64 {
    let n = hash(p, seed) & 0x7fff_ffff;
    let n = (n >> 13) ^ n;
    let cube = n.wrapping_mul(n).wrapping_mul(60493).wrapping_add(19_990_303);
    let n = n.wrapping_mul(cube).wrapping_add(1_376_312_589) & 0x7fff_ffff;
    1.0 - f64::from(n) / 1_073_741_824.0
}

fn gradient_noise(p: [f64; 3], seed: i32) -> f64 {
    let cell = p.map(floor);
    let offset: [f64; 3] = std::array::from_fn(|i| p[i] - f64::from(cell[i]));
    let corner = |dx: i32, dy: i32, dz: i32| {
        let index = hash([cell[0] + dx, cell[1] + dy, cell[2] + dz], seed);
        let direction = DIRECTIONS[((index ^ (index >> 8)) & 0xff) as usize];
        let away = [offset[0] - f64::from(dx), offset[1] - f64::from(dy), offset[2] - f64::from(dz)];
        (direction[0] * away[0] + direction[1] * away[1] + direction[2] * away[2]) * 2.12
    };
    let [sx, sy, sz] = offset.map(|t| t * t * (3.0 - 2.0 * t));
    let mix = |a: f64, b: f64, t: f64| (1.0 - t) * a + t * b;
    let along_x = |dy, dz| mix(corner(0, dy, dz), corner(1, dy, dz), sx);
    let plane = |dz| mix(along_x(0, dz), along_x(1, dz), sy);
    mix(plane(0), plane(1), sz)
}

/// A small generator of random numbers (SplitMix64), so that the same print comes out every time.
#[derive(Clone, Debug)]
pub struct Random(u64);

impl Random {
    pub fn new(seed: impl IntoIterator<Item = u64>) -> Self {
        let mut random = Self(0);
        for part in seed {
            random.0 ^= part;
            random.0 = random.bits();
        }
        random
    }

    fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Between 0 and 1.
    pub fn next(&mut self) -> f64 {
        (self.bits() >> 11) as f64 / (1_u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values of libnoise 1.0. Its Voronoi noise overflows in ways that depend on the compiler (values down to -3), so it
    /// can't be compared.
    #[test]
    fn same_as_libnoise() {
        let frequency = 1.0 / 1.5;
        let (octaves, persistence) = (4, 0.5);
        let kinds = [
            Noise::Perlin { frequency, octaves, persistence },
            Noise::Billow { frequency, octaves, persistence },
            Noise::Ridged { frequency, octaves },
        ];
        let expected = [
            ([0.3, 1.7, 2.2], [0.291083411791, -0.773056901865, 0.657974888438]),
            ([-3.4, 12.25, 0.1], [-0.498980523383, 0.075289805130, -0.382115359260]),
            ([100.123, -57.9, 8.3], [-0.207308844863, -0.242362346771, 0.044533682617]),
            ([0.0; 3], [0.0, -1.375, 1.34375]),
        ];
        for (p, values) in expected {
            for (noise, value) in kinds.iter().zip(values) {
                let ours = noise.at(p, &mut Random::new([]));
                assert!((ours - value).abs() < 1e-9, "{noise:?} at {p:?}: {ours}, not {value}");
            }
        }
    }

    #[test]
    fn cells_have_one_value() {
        let noise = Noise::Voronoi { frequency: 0.1 };
        let at = |x: f64| noise.at([x, 0.0, 0.0], &mut Random::new([]));
        let values: Vec<_> = (0..1000).map(|i| at(f64::from(i) * 0.1)).collect();
        assert!(values.iter().all(|v| v.abs() <= 1.0));
        assert!((5..30).contains(&values.windows(2).filter(|w| w[0] != w[1]).count()));
    }

    #[test]
    fn random_numbers_are_spread_evenly() {
        let mut random = Random::new([1, 2]);
        let mean = (0..10_000).map(|_| random.next()).sum::<f64>() / 10_000.0;
        assert!((mean - 0.5).abs() < 0.01);
        assert_ne!(Random::new([1, 2]).next(), Random::new([2, 1]).next());
    }
}
