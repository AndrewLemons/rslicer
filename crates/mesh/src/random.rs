//! The random numbers of the C++ standard library, so that sampling picks what the reference picks.

const N: usize = 312;

/// `std::mt19937_64`.
pub(crate) struct Mt64 {
    state: [u64; N],
    next: usize,
}

impl Mt64 {
    pub fn new(seed: u64) -> Self {
        let mut state = [seed; N];
        for i in 1..N {
            let last = state[i - 1];
            state[i] = (last ^ (last >> 62)).wrapping_mul(6_364_136_223_846_793_005).wrapping_add(i as u64);
        }
        Self { state, next: N }
    }

    pub fn u64(&mut self) -> u64 {
        if self.next == N {
            for i in 0..N {
                let x = (self.state[i] & (!0 << 31)) | (self.state[(i + 1) % N] & 0x7FFF_FFFF);
                let twist = if x & 1 == 1 { 0xB502_6F5A_A966_19E9 } else { 0 };
                self.state[i] = self.state[(i + 156) % N] ^ (x >> 1) ^ twist;
            }
            self.next = 0;
        }
        let mut x = self.state[self.next];
        self.next += 1;
        x ^= (x >> 29) & 0x5555_5555_5555_5555;
        x ^= (x << 17) & 0x71D6_7FFF_EDA6_0000;
        x ^= (x << 37) & 0xFFF7_EEE0_0000_0000;
        x ^ (x >> 43)
    }

    /// `std::uniform_real_distribution<double>` over 0..1.
    pub fn unit(&mut self) -> f64 {
        self.u64() as f64 / 2f64.powi(64)
    }

    /// `std::shuffle` as in libc++, which the reference's macOS builds use.
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        let count = items.len();
        for i in 0..count.saturating_sub(1) {
            let range = (count - i) as u64;
            let mask = range.next_power_of_two() - 1;
            let offset = loop {
                let drawn = self.u64() & mask;
                if drawn < range {
                    break drawn as usize;
                }
            };
            items.swap(i, i + offset);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_standard() {
        // The value the C++ standard requires of a default constructed engine.
        let mut random = Mt64::new(5489);
        assert_eq!((0..10_000).map(|_| random.u64()).last(), Some(9_981_545_732_273_789_042));
    }
}
