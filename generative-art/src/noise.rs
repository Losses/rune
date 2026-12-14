//! Seeded 2D gradient noise and its fractal sum.

use crate::math::FastFloor;
use crate::random::Rng;

/// Perlin noise over a permutation drawn from the cover's random stream.
pub(crate) struct Noise {
    perm: [u8; 512],
}

macro_rules! noise_fns {
    ($n:ident, $fbm:ident, $t:ty) => {
        /// Noise at a point, about -0.7 to 0.7.
        #[inline]
        pub(crate) fn $n(&self, x: $t, y: $t) -> $t {
            let fx = x.fast_floor();
            let fy = y.fast_floor();
            let (x, y) = (x - fx, y - fy);
            let xi = (fx as i64 & 255) as usize;
            let yi = (fy as i64 & 255) as usize;
            let p = &self.perm;
            let g = |h: u8, x: $t, y: $t| -> $t {
                match h & 7 {
                    0 => x + y,
                    1 => y - x,
                    2 => x - y,
                    3 => -x - y,
                    4 => x,
                    5 => -x,
                    6 => y,
                    _ => -y,
                }
            };
            let u = x * x * x * (x * (x * 6.0 - 15.0) + 10.0);
            let v = y * y * y * (y * (y * 6.0 - 15.0) + 10.0);
            let a = g(p[p[xi] as usize + yi], x, y);
            let b = g(p[p[xi + 1] as usize + yi], x - 1.0, y);
            let c = g(p[p[xi] as usize + yi + 1], x, y - 1.0);
            let d = g(p[p[xi + 1] as usize + yi + 1], x - 1.0, y - 1.0);
            let ab = a + (b - a) * u;
            0.7 * (ab + ((c + (d - c) * u) - ab) * v)
        }

        /// A sum of `octaves` layers of noise, each at about twice the frequency and half the
        /// weight of the one before.
        #[inline]
        pub(crate) fn $fbm(&self, mut x: $t, mut y: $t, octaves: u32) -> $t {
            let mut s = 0.0;
            let mut a = 0.5;
            for _ in 0..octaves {
                s += a * self.$n(x, y);
                x = x * 2.02 + 17.3;
                y = y * 2.02 + 9.1;
                a *= 0.5;
            }
            s
        }
    };
}

impl Noise {
    /// Shuffles the permutation with 255 values from the stream.
    pub(crate) fn new(rng: &mut Rng) -> Self {
        let mut q: [u8; 256] = std::array::from_fn(|i| i as u8);
        for i in (1..256).rev() {
            let j = (rng.next() * (i + 1) as f64).floor() as usize;
            q.swap(i, j);
        }
        let perm = std::array::from_fn(|i| q[i & 255]);
        Self { perm }
    }

    noise_fns!(at, fbm, f32);
    noise_fns!(at64, fbm64, f64);
}
