//! Numeric helpers for the per-pixel loops.

/// Floor without a library call. Baseline x86-64 has no rounding instruction, so `floor`
/// becomes a call into libm; this is exact for every value inside the integer range, which
/// covers all coordinates and noise inputs here.
pub(crate) trait FastFloor {
    fn fast_floor(self) -> Self;
}

impl FastFloor for f32 {
    #[inline]
    fn fast_floor(self) -> f32 {
        let t = self as i32 as f32;
        if t > self { t - 1.0 } else { t }
    }
}

impl FastFloor for f64 {
    #[inline]
    fn fast_floor(self) -> f64 {
        let t = self as i64 as f64;
        if t > self { t - 1.0 } else { t }
    }
}

#[cfg(test)]
mod tests {
    use super::FastFloor;

    #[test]
    fn matches_floor() {
        for i in -40_000..40_000 {
            let x = f64::from(i) * 0.013_7 + 0.25;
            assert_eq!(x.fast_floor(), x.floor(), "{x}");
            let y = x as f32;
            assert_eq!(y.fast_floor(), y.floor(), "{y}");
        }
        for x in [-1.0f64, -0.5, 0.0, 0.5, 1.0, 1e15, -1e15, 2.5e9] {
            assert_eq!(x.fast_floor(), x.floor(), "{x}");
        }
    }
}
