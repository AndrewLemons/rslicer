//! Exact integers and wide-exponent floats for the few predicates that `f64` cannot decide.
//!
//! Sums of square roots are evaluated without cancellation: when the terms have opposite signs, `a + b` becomes
//! `(a² - b²) / (a - b)`, whose numerator needs one square root less and is computed in integers. The result therefore has
//! a relative error of a few ulps, and its sign, zero included, is exact.

use std::ops::{Add, Mul, Neg, Sub};

/// Enough for the largest intermediate value of `circle::pss` (about 2100 bits) at the coordinate limit.
const LIMBS: usize = 36;

/// A signed integer of up to 2304 bits.
#[derive(Clone)]
pub struct Int {
    negative: bool,
    len: usize,
    limbs: [u64; LIMBS],
}

impl Int {
    const ZERO: Self = Self { negative: false, len: 0, limbs: [0; LIMBS] };

    fn magnitude(&self) -> &[u64] {
        &self.limbs[..self.len]
    }

    pub fn is_zero(&self) -> bool {
        self.len == 0
    }

    fn trimmed(mut self) -> Self {
        while self.len > 0 && self.limbs[self.len - 1] == 0 {
            self.len -= 1;
        }
        self.negative &= self.len > 0;
        self
    }

    fn cmp_magnitude(&self, other: &Self) -> std::cmp::Ordering {
        self.len
            .cmp(&other.len)
            .then_with(|| self.magnitude().iter().rev().cmp(other.magnitude().iter().rev()))
    }

    fn add_magnitude(&self, other: &Self, negative: bool) -> Self {
        let (long, short) = if self.len >= other.len { (self, other) } else { (other, self) };
        let mut out = Self { negative, ..long.clone() };
        let mut carry = false;
        for i in 0..long.len {
            let rhs = if i < short.len { short.limbs[i] } else { 0 };
            let (sum, c1) = long.limbs[i].overflowing_add(rhs);
            let (sum, c2) = sum.overflowing_add(u64::from(carry));
            out.limbs[i] = sum;
            carry = c1 | c2;
        }
        if carry {
            out.limbs[out.len] = 1;
            out.len += 1;
        }
        out
    }

    /// `self - other` on magnitudes; `self` must be the larger one.
    fn sub_magnitude(&self, other: &Self, negative: bool) -> Self {
        let mut out = Self { negative, ..self.clone() };
        let mut borrow = false;
        for i in 0..self.len {
            let rhs = if i < other.len { other.limbs[i] } else { 0 };
            let (diff, b1) = self.limbs[i].overflowing_sub(rhs);
            let (diff, b2) = diff.overflowing_sub(u64::from(borrow));
            out.limbs[i] = diff;
            borrow = b1 | b2;
        }
        out.trimmed()
    }

    fn add_signed(&self, other: &Self, other_negative: bool) -> Self {
        if self.negative == other_negative {
            self.add_magnitude(other, self.negative)
        } else if self.cmp_magnitude(other).is_lt() {
            other.sub_magnitude(self, other_negative)
        } else {
            self.sub_magnitude(other, self.negative)
        }
    }

    pub fn to_wide(&self) -> Wide {
        let Some(top) = self.len.checked_sub(1) else {
            return Wide::ZERO;
        };
        let mut value = self.limbs[top] as f64;
        if top > 0 {
            value += self.limbs[top - 1] as f64 / 2f64.powi(64);
        }
        Wide::new(if self.negative { -value } else { value }, 64 * top as i32)
    }
}

impl From<i128> for Int {
    fn from(v: i128) -> Self {
        let mut out = Self::ZERO;
        let magnitude = v.unsigned_abs();
        out.negative = v < 0;
        out.len = 2;
        out.limbs[0] = magnitude as u64;
        out.limbs[1] = (magnitude >> 64) as u64;
        out.trimmed()
    }
}

impl From<i64> for Int {
    fn from(v: i64) -> Self {
        Self::from(i128::from(v))
    }
}

impl Add for &Int {
    type Output = Int;
    fn add(self, other: Self) -> Int {
        self.add_signed(other, other.negative)
    }
}

impl Sub for &Int {
    type Output = Int;
    fn sub(self, other: Self) -> Int {
        self.add_signed(other, !other.negative)
    }
}

impl Mul for &Int {
    type Output = Int;
    fn mul(self, other: Self) -> Int {
        let mut out = Int::ZERO;
        if self.is_zero() || other.is_zero() {
            return out;
        }
        out.negative = self.negative != other.negative;
        out.len = (self.len + other.len).min(LIMBS);
        debug_assert!(self.len + other.len <= LIMBS + 1, "integer overflow");
        for (i, &a) in self.magnitude().iter().enumerate() {
            let mut carry = 0u128;
            for (j, &b) in other.magnitude().iter().enumerate().take(LIMBS - i) {
                let t = u128::from(a) * u128::from(b) + u128::from(out.limbs[i + j]) + carry;
                out.limbs[i + j] = t as u64;
                carry = t >> 64;
            }
            if let Some(limb) = out.limbs.get_mut(i + other.len) {
                *limb = carry as u64;
            }
        }
        out.trimmed()
    }
}

impl Neg for Int {
    type Output = Int;
    fn neg(mut self) -> Int {
        self.negative = !self.negative && self.len > 0;
        self
    }
}

macro_rules! forward_owned {
    ($($trait:ident $method:ident),*) => {$(
        impl $trait for Int {
            type Output = Int;
            fn $method(self, other: Int) -> Int {
                (&self).$method(&other)
            }
        }
        impl $trait<&Int> for Int {
            type Output = Int;
            fn $method(self, other: &Int) -> Int {
                (&self).$method(other)
            }
        }
    )*};
}
forward_owned!(Add add, Sub sub, Mul mul);

impl Mul<i64> for &Int {
    type Output = Int;
    fn mul(self, k: i64) -> Int {
        self * &Int::from(k)
    }
}

/// A float with the precision of `f64` and practically unlimited exponent range: `mantissa * 2^exponent`.
#[derive(Clone, Copy, Debug)]
pub struct Wide {
    /// Zero, not finite, or a magnitude in `[1, 2)`.
    mantissa: f64,
    exponent: i32,
}

impl Wide {
    const ZERO: Self = Self { mantissa: 0.0, exponent: 0 };

    /// `value` must not be subnormal. An infinity or NaN sticks.
    fn new(value: f64, exponent: i32) -> Self {
        if value == 0.0 || !value.is_finite() {
            return Self { mantissa: value, exponent: 0 };
        }
        let bits = value.to_bits();
        let shift = ((bits >> 52) & 0x7ff) as i32 - 1023;
        Self { mantissa: f64::from_bits(bits & !(0x7ff << 52) | 1023 << 52), exponent: exponent + shift }
    }

    pub fn to_f64(self) -> f64 {
        // Two steps, so that the scale itself does not overflow before the result does.
        let half = (self.exponent / 2).clamp(-1000, 1000);
        self.mantissa * 2f64.powi(half) * 2f64.powi((self.exponent - half).clamp(-1000, 1000))
    }

    pub fn signum(self) -> i32 {
        if self.mantissa == 0.0 { 0 } else { self.mantissa.signum() as i32 }
    }

    pub fn sqrt(self) -> Self {
        let odd = self.exponent & 1;
        Self::new((self.mantissa * f64::from(1 + odd)).sqrt(), (self.exponent - odd) / 2)
    }

    pub fn div(self, other: Self) -> Self {
        Self::new(self.mantissa / other.mantissa, self.exponent - other.exponent)
    }

    fn same_side(self, other: Self) -> bool {
        self.signum() * other.signum() >= 0
    }
}

impl Mul for Wide {
    type Output = Self;
    fn mul(self, other: Self) -> Self {
        Self::new(self.mantissa * other.mantissa, self.exponent + other.exponent)
    }
}

impl Add for Wide {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        let (big, small) =
            if other.mantissa == 0.0 || (self.mantissa != 0.0 && self.exponent >= other.exponent) {
                (self, other)
            } else {
                (other, self)
            };
        let gap = big.exponent - small.exponent;
        if small.mantissa == 0.0 || gap > 64 {
            return big;
        }
        Self::new(big.mantissa + small.mantissa * 2f64.powi(-gap), big.exponent)
    }
}

impl Neg for Wide {
    type Output = Self;
    fn neg(self) -> Self {
        Self { mantissa: -self.mantissa, ..self }
    }
}

/// `a √b`
fn root1(a: &Int, b: &Int) -> Wide {
    a.to_wide() * b.to_wide().sqrt()
}

/// `a0 √b0 + a1 √b1`
pub fn root2(a: [&Int; 2], b: [&Int; 2]) -> Wide {
    let (l, r) = (root1(a[0], b[0]), root1(a[1], b[1]));
    if l.same_side(r) {
        return l + r;
    }
    (a[0] * a[0] * b[0] - a[1] * a[1] * b[1]).to_wide().div(l + -r)
}

/// `a0 √b0 + a1 √b1 + a2 √b2`
pub fn root3(a: [&Int; 3], b: [&Int; 3]) -> Wide {
    let l = root2([a[0], a[1]], [b[0], b[1]]);
    let r = root1(a[2], b[2]);
    if l.same_side(r) {
        return l + r;
    }
    let rational = a[0] * a[0] * b[0] + a[1] * a[1] * b[1] - a[2] * a[2] * b[2];
    let mixed = &(a[0] * a[1]) * 2;
    root2([&rational, &mixed], [&Int::from(1i64), &(b[0] * b[1])]).div(l + -r)
}

/// `a0 √b0 + a1 √b1 + a2 √b2 + a3 √b3`
pub fn root4(a: [&Int; 4], b: [&Int; 4]) -> Wide {
    let l = root2([a[0], a[1]], [b[0], b[1]]);
    let r = root2([a[2], a[3]], [b[2], b[3]]);
    if l.same_side(r) {
        return l + r;
    }
    let rational = a[0] * a[0] * b[0] + a[1] * a[1] * b[1] - a[2] * a[2] * b[2] - a[3] * a[3] * b[3];
    let (left, right) = (&(a[0] * a[1]) * 2, &(a[2] * a[3]) * -2);
    root3([&rational, &left, &right], [&Int::from(1i64), &(b[0] * b[1]), &(b[2] * b[3])]).div(l + -r)
}

/// `a0 √b0 + a1 √b1 + a2 √(b3 (√(b0 b1) + b2)) + a3`
pub fn nested_root(a: [&Int; 4], b: [&Int; 4]) -> Wide {
    let one = Int::from(1i64);
    let product = b[0] * b[1];
    let r = root1(a[2], b[3]) * root2([&one, b[2]], [&product, &one]).sqrt();
    let l = root3([a[0], a[1], a[3]], [b[0], b[1], &one]);
    if l.same_side(r) {
        return l + r;
    }
    let square = a[2] * a[2] * b[3];
    let rational = a[0] * a[0] * b[0] + a[1] * a[1] * b[1] + a[3] * a[3] - &square * b[2];
    let mixed = &(a[0] * a[1]) * 2 - &square;
    let numerator = if a[3].is_zero() {
        root2([&rational, &mixed], [&one, &product])
    } else {
        let twice = a[3] * 2;
        root_product([&(&twice * a[0]), &(&twice * a[1]), &rational, &mixed], b[0], b[1])
    };
    numerator.div(l + -r)
}

/// `a0 √b0 + a1 √b1 + a2 + a3 √(b0 b1)`
fn root_product(a: [&Int; 4], b0: &Int, b1: &Int) -> Wide {
    let one = Int::from(1i64);
    let product = b0 * b1;
    let l = root2([a[0], a[1]], [b0, b1]);
    let r = root2([a[2], a[3]], [&one, &product]);
    if l.same_side(r) {
        return l + r;
    }
    let rational = a[0] * a[0] * b0 + a[1] * a[1] * b1 - a[2] * a[2] - a[3] * a[3] * &product;
    let mixed = &(a[0] * a[1] - a[2] * a[3]) * 2;
    root2([&rational, &mixed], [&one, &product]).div(l + -r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(v: i128) -> Int {
        Int::from(v)
    }

    #[test]
    fn integer_ring_laws() {
        let values: Vec<Int> =
            [0, 1, -1, 7, i128::MAX, i128::MIN + 1, 1 << 64, -(1 << 63), 0xffff_ffff_ffff_ffff]
                .into_iter()
                .map(int)
                .collect();
        for a in &values {
            assert!((a - a).is_zero());
            for b in &values {
                for c in &values {
                    assert!((&(a + b) * c - (a * c + b * c)).is_zero());
                    assert!(((a + b) - b - a).is_zero());
                }
            }
        }
        assert_eq!((&int(1 << 100) * &int(-3)).to_wide().to_f64(), -3.0 * 2f64.powi(100));
    }

    #[test]
    fn root_sums_survive_cancellation() {
        // √(n²+1) - n = 1 / (√(n²+1) + n)
        let n = 1i128 << 60;
        let v = root2([&int(1), &int(-n)], [&int(n * n + 1), &int(1)]).to_f64();
        assert!((v * 2.0 * n as f64 - 1.0).abs() < 1e-14);
        // √2 + √8 - √18 = 0
        assert_eq!(root3([&int(1); 3], [&int(2), &int(8), &int(18)]).signum(), 1);
        assert_eq!(root3([&int(1), &int(1), &int(-1)], [&int(2), &int(8), &int(18)]).signum(), 0);
        // √2 + √3 - √5 - 1
        let v = root4([&int(1), &int(1), &int(-1), &int(-1)], [&int(2), &int(3), &int(5), &int(1)]).to_f64();
        assert!((v - (2f64.sqrt() + 3f64.sqrt() - 5f64.sqrt() - 1.0)).abs() < 1e-14);
        // √2 + √3 - √(2 (√6 + 5/2)) = 0, scaled by two inside the root.
        let v =
            nested_root([&int(1), &int(1), &int(-1), &int(0)], [&int(2), &int(3), &int(2), &int(2)]).to_f64();
        assert!((v - (2f64.sqrt() + 3f64.sqrt() - (2.0 * (6f64.sqrt() + 2.0)).sqrt())).abs() < 1e-14);
        let v = nested_root([&int(1), &int(1), &int(-1), &int(-7)], [&int(2), &int(3), &int(2), &int(2)])
            .to_f64();
        assert!((v - (2f64.sqrt() + 3f64.sqrt() - 7.0 - (2.0 * (6f64.sqrt() + 2.0)).sqrt())).abs() < 1e-13);
    }
}
