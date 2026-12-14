//! The seeded random stream every style draws from.
//!
//! mulberry32 advances its state by a fixed step, so a stream can be read from any position
//! without drawing the values before it. Per-pixel loops that draw one value per pixel use
//! that to run rows in parallel and still read the same values a sequential loop would.

use fearless_simd::{Level, dispatch, prelude::*};

const STEP: u32 = 0x6D2B_79F5;

/// A mulberry32 stream of uniform values in [0, 1).
#[derive(Clone, Debug)]
pub(crate) struct Rng {
    state: u32,
}

impl Rng {
    pub(crate) fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    #[inline]
    fn value_at(state: u32) -> f64 {
        let a = state;
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    /// The next value in [0, 1).
    #[inline]
    pub(crate) fn next(&mut self) -> f64 {
        self.state = self.state.wrapping_add(STEP);
        Self::value_at(self.state)
    }

    /// A value from `a` to `b`.
    #[inline]
    pub(crate) fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }

    /// An integer from 0 to `n - 1`.
    #[inline]
    pub(crate) fn int(&mut self, n: usize) -> usize {
        (self.next() * n as f64).floor() as usize
    }

    /// One item of a list.
    pub(crate) fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.int(items.len())]
    }

    /// True with probability `p`.
    #[inline]
    pub(crate) fn chance(&mut self, p: f64) -> bool {
        self.next() < p
    }

    /// The stream as it will be after `n` more values.
    pub(crate) fn ahead(&self, n: usize) -> Rng {
        Rng {
            state: self.state.wrapping_add(STEP.wrapping_mul(n as u32)),
        }
    }

    /// Writes the next `out.len()` values into `out`, scaled to `(v - 0.5) * scale` and
    /// rounded to `f32`, without moving the stream. Equal to calling [`next`](Self::next) for
    /// each value and scaling it in `f64`, several values at a time.
    pub(crate) fn centred_into(&self, level: Level, out: &mut [f32], scale: f64) {
        dispatch!(level, simd => self.centred_in(simd, out, scale));
    }

    #[inline(always)]
    fn centred_in<S: Simd>(&self, simd: S, out: &mut [f32], scale: f64) {
        let n = S::u32s::LEN;
        let end = out.len() / n * n;
        let mut lanes = Lanes::new(simd, self.state);
        let unit = S::f64s::splat(simd, 1.0 / 4_294_967_296.0);
        let (half, k) = (S::f64s::splat(simd, 0.5), S::f64s::splat(simd, scale));
        for i in (0..end).step_by(n) {
            let (lo, hi) = lanes.draw().widen();
            let lo = (S::f64s::float_from(lo) * unit - half) * k;
            let hi = (S::f64s::float_from(hi) * unit - half) * k;
            lo.narrow(hi).store_slice(&mut out[i..i + n]);
        }
        let mut r = self.ahead(end);
        for v in &mut out[end..] {
            *v = ((r.next() - 0.5) * scale) as f32;
        }
    }

    /// Moves the stream past `n` values.
    pub(crate) fn skip(&mut self, n: usize) {
        *self = self.ahead(n);
    }
}

/// One vector of consecutive states of a stream, one per lane, for drawing several values at
/// a time.
struct Lanes<S: Simd> {
    state: S::u32s,
    stride: S::u32s,
    one: S::u32s,
    sixty_one: S::u32s,
}

impl<S: Simd> Lanes<S> {
    /// The states of the next values after `state`, lane `i` holding value `i + 1`.
    #[inline(always)]
    fn new(simd: S, state: u32) -> Self {
        let n = S::u32s::LEN;
        let first: Vec<u32> = (1..=n as u32)
            .map(|i| state.wrapping_add(STEP.wrapping_mul(i)))
            .collect();
        Self {
            state: S::u32s::from_slice(simd, &first),
            stride: S::u32s::splat(simd, STEP.wrapping_mul(n as u32)),
            one: S::u32s::splat(simd, 1),
            sixty_one: S::u32s::splat(simd, 61),
        }
    }

    /// The raw 32-bit draws of the current states, then moves every lane on by one vector.
    #[inline(always)]
    fn draw(&mut self) -> S::u32s {
        let a = self.state;
        let mut t = (a ^ (a >> 15)) * (a | self.one);
        t = (t + ((t ^ (t >> 7)) * (t | self.sixty_one))) ^ t;
        self.state = a + self.stride;
        t ^ (t >> 14)
    }
}

/// A 32-bit seed from a text key (FNV-1a over UTF-16 code units).
pub fn seed_from_key(key: &str) -> u32 {
    let mut h: u32 = 2_166_136_261;
    for c in key.encode_utf16() {
        h ^= u32::from(c);
        h = h.wrapping_mul(16_777_619);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ahead_matches_drawing() {
        let mut a = Rng::new(seed_from_key("glow/dawn/1"));
        let b = a.ahead(37);
        for _ in 0..37 {
            a.next();
        }
        assert_eq!(a.clone().next(), b.clone().next());
    }

    #[test]
    fn centred_values_match_the_stream() {
        let r = Rng::new(0xDEAD_BEEF);
        for len in [0, 1, 7, 8, 31, 1000] {
            let mut out = vec![0.0f32; len];
            r.centred_into(Level::new(), &mut out, 3.7);
            let mut s = r.clone();
            for (i, &v) in out.iter().enumerate() {
                let want = ((s.next() - 0.5) * 3.7) as f32;
                assert_eq!(v.to_bits(), want.to_bits(), "value {i} of {len}");
            }
        }
    }
}
