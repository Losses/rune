//! The `scipy.ndimage` 1-D filters the Python analyzer uses, with scipy's default boundary mode
//! `reflect`: the signal is mirrored about the edge of its first and last sample, so that
//! `d c b a | a b c d | d c b a` (the edge sample is repeated, unlike numpy's `reflect` pad).
//!
//! A window of `size` samples around output `i` covers `i - size / 2` to
//! `i + size - size / 2 - 1`, so an even size reaches one sample further back than forward, as
//! in scipy. The filters that run over every row of a spectrogram take a scratch buffer so that
//! they allocate nothing per row.

/// The index of sample `i` of an `n`-sample signal after reflecting (`i` may lie any distance
/// outside `0..n`).
pub fn reflect(i: isize, n: usize) -> usize {
    let period = 2 * n as isize;
    let i = i.rem_euclid(period);
    if i < n as isize {
        i as usize
    } else {
        (period - 1 - i) as usize
    }
}

/// `x` with `before` samples reflected on the left and `after` on the right, in `buf`.
fn pad_reflect<T: Copy>(x: &[T], before: usize, after: usize, buf: &mut Vec<T>) {
    buf.clear();
    let n = x.len();
    buf.reserve(before + n + after);
    buf.extend((-(before as isize)..0).map(|i| x[reflect(i, n)]));
    buf.extend_from_slice(x);
    buf.extend((n..n + after).map(|i| x[reflect(i as isize, n)]));
}

/// `scipy.ndimage.maximum_filter1d(x, size)` into `out` (same length as `x`). `buf` is scratch.
pub fn maximum_filter1d<T: Copy + PartialOrd>(
    x: &[T],
    size: usize,
    buf: &mut Vec<T>,
    out: &mut [T],
) {
    if x.is_empty() {
        return;
    }
    pad_reflect(x, size / 2, size - size / 2 - 1, buf);
    for (o, window) in out.iter_mut().zip(buf.windows(size)) {
        let mut m = window[0];
        for &v in &window[1..] {
            if v > m {
                m = v;
            }
        }
        *o = m;
    }
}

// The spectrogram's 17-sample window shifts only the keys between the outgoing
// and incoming values. Both shift directions have fixed, vectorizable bounds.
fn median17(padded: &[f32], out: &mut [f32]) {
    // Flip the low 31 bits of negative numbers for signed integer comparisons
    // in f32::total_cmp order. The same transform undoes itself.
    fn flip(bits: i32) -> i32 {
        if bits < 0 { bits ^ i32::MAX } else { bits }
    }
    let key = |v: f32| flip(v.to_bits() as i32);
    let mut window: [i32; 17] = std::array::from_fn(|i| key(padded[i]));
    window.sort_unstable();
    out[0] = f32::from_bits(flip(window[8]) as u32);
    for ((&old, &new), dst) in padded.iter().zip(&padded[17..]).zip(&mut out[1..]) {
        let (old, new) = (key(old), key(new));
        if old <= new {
            for i in 0..16 {
                if old <= window[i] && window[i] < new {
                    window[i] = window[i + 1].min(new);
                }
            }
            window[16] = window[16].max(new);
        } else {
            for i in (1..17).rev() {
                if new < window[i] && window[i] <= old {
                    window[i] = window[i - 1].max(new);
                }
            }
            window[0] = window[0].min(new);
        }
        *dst = f32::from_bits(flip(window[8]) as u32);
    }
}

/// `scipy.ndimage.median_filter(x, size)` along one line into `out` (same length as `x`): the
/// middle value of the sorted window, which a sorted copy of it keeps up to date as the window
/// slides. `buf` and `sorted` are scratch.
///
/// A step swaps the sample that leaves the window for the one that enters it with one shift of
/// the values between their two places in the sorted copy, not a `remove` and an `insert` (each
/// of which moves everything after its place). Values that `total_cmp` calls equal have the same
/// bits, so the sorted copy, and so every output, is the same bit for bit as the one the
/// `remove` and `insert` make (see `tests::median_filter1d_remove_insert`, which the tests keep).
pub fn median_filter1d(
    x: &[f32],
    size: usize,
    buf: &mut Vec<f32>,
    sorted: &mut Vec<f32>,
    out: &mut [f32],
) {
    if x.is_empty() {
        return;
    }
    pad_reflect(x, size / 2, size - size / 2 - 1, buf);
    if size == 17 {
        return median17(buf, out);
    }
    sorted.clear();
    sorted.extend_from_slice(&buf[..size]);
    sorted.sort_by(f32::total_cmp);
    out[0] = sorted[size / 2];
    for i in 1..x.len() {
        let old = buf[i - 1];
        let new = buf[i + size - 1];
        // The same bits leave and enter: the window, and so its sorted copy, is unchanged.
        if old.to_bits() != new.to_bits() {
            // Both places are looked up with the leaving value still in the window.
            let from = sorted.partition_point(|v| v.total_cmp(&old).is_lt());
            let to = sorted.partition_point(|v| v.total_cmp(&new).is_lt());
            if from < to {
                // The new value is above the old one: what lies between moves down by one.
                sorted.copy_within(from + 1..to, from);
                sorted[to - 1] = new;
            } else if to < from {
                // It is below: what lies between moves up by one.
                sorted.copy_within(to..from, to + 1);
                sorted[to] = new;
            } else {
                // Nothing lies between them: it takes the place of the old one.
                sorted[from] = new;
            }
        }
        out[i] = sorted[size / 2];
    }
}

/// `scipy.ndimage.uniform_filter1d(x, size)`: the mean of the window. Empty for an empty `x`.
pub fn uniform_filter1d(x: &[f64], size: usize) -> Vec<f64> {
    if x.is_empty() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    pad_reflect(x, size / 2, size - size / 2 - 1, &mut buf);
    let mut sum: f64 = buf[..size.min(buf.len())].iter().sum();
    let mut out = Vec::with_capacity(x.len());
    for i in 0..x.len() {
        out.push(sum / size as f64);
        if i + size < buf.len() {
            sum += buf[i + size] - buf[i];
        }
    }
    out
}

/// scipy's `truncate` argument of `gaussian_filter1d`: the kernel reaches this many sigmas. The
/// default of scipy, `truncate=4.0`.
const GAUSSIAN_TRUNCATE: f64 = 4.0;

/// The kernel of `scipy.ndimage.gaussian_filter1d(x, sigma)`: weights for offsets `-r..=r`,
/// `r = int(4 sigma + 0.5)`, summing to one.
pub fn gaussian_kernel(sigma: f64) -> Vec<f64> {
    let radius = (GAUSSIAN_TRUNCATE * sigma + 0.5) as isize;
    let mut w: Vec<f64> = (-radius..=radius)
        .map(|x| (-0.5 / (sigma * sigma) * (x * x) as f64).exp())
        .collect();
    let total: f64 = w.iter().sum();
    w.iter_mut().for_each(|v| *v /= total);
    w
}

/// `scipy.ndimage.gaussian_filter1d(x, sigma)` using a precomputed `kernel` and reusable `buf`
/// scratch buffer, writing the result into `out`.
pub fn gaussian_filter1d_with_kernel(
    x: &[f64],
    kernel: &[f64],
    buf: &mut Vec<f64>,
    out: &mut Vec<f64>,
) {
    out.clear();
    if x.is_empty() || kernel.is_empty() {
        return;
    }
    let r = kernel.len() / 2;
    pad_reflect(x, r, r, buf);
    out.reserve(x.len());
    out.extend(
        buf.windows(kernel.len())
            .map(|window| window.iter().zip(kernel).map(|(a, w)| a * w).sum::<f64>()),
    );
}

/// `scipy.ndimage.gaussian_filter1d(x, sigma)`. Empty for an empty `x`.
pub fn gaussian_filter1d(x: &[f64], sigma: f64) -> Vec<f64> {
    if x.is_empty() {
        return Vec::new();
    }
    let kernel = gaussian_kernel(sigma);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    gaussian_filter1d_with_kernel(x, &kernel, &mut buf, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `remove` and `insert` version of [`median_filter1d`] that the in-place shift replaced: the
    /// oracle the tests hold it to, bit for bit.
    fn median_filter1d_remove_insert(
        x: &[f32],
        size: usize,
        buf: &mut Vec<f32>,
        sorted: &mut Vec<f32>,
        out: &mut [f32],
    ) {
        if x.is_empty() {
            return;
        }
        pad_reflect(x, size / 2, size - size / 2 - 1, buf);
        sorted.clear();
        sorted.extend_from_slice(&buf[..size]);
        sorted.sort_by(f32::total_cmp);
        out[0] = sorted[size / 2];
        for i in 1..x.len() {
            let old = buf[i - 1];
            let at = sorted.partition_point(|v| v.total_cmp(&old).is_lt());
            sorted.remove(at);
            let new = buf[i + size - 1];
            let at = sorted.partition_point(|v| v.total_cmp(&new).is_lt());
            sorted.insert(at, new);
            out[i] = sorted[size / 2];
        }
    }

    fn close(got: &[f64], want: &[f64]) {
        assert_eq!(got.len(), want.len());
        for (a, b) in got.iter().zip(want) {
            assert!((a - b).abs() < 1e-12, "{got:?} != {want:?}");
        }
    }

    #[test]
    fn reflect_repeats_the_edge_sample() {
        // d c b a | a b c d | d c b a for n = 4
        let got: Vec<usize> = (-4..8).map(|i| reflect(i, 4)).collect();
        assert_eq!(got, vec![3, 2, 1, 0, 0, 1, 2, 3, 3, 2, 1, 0]);
        // Further out than one period, and a signal shorter than the window.
        assert_eq!(reflect(-9, 4), 0);
        assert_eq!(reflect(-1, 1), 0);
    }

    const X: [f64; 9] = [3.0, 1.0, 4.0, 1.0, 5.0, 9.0, 2.0, 6.0, 5.0];

    #[test]
    fn maximum_filter_matches_scipy() {
        let (mut buf, mut out) = (Vec::new(), [0.0; 9]);
        // maximum_filter1d(X, 3), and with size 4 (an even one reaches back further)
        maximum_filter1d(&X, 3, &mut buf, &mut out);
        close(&out, &[3.0, 4.0, 4.0, 5.0, 9.0, 9.0, 9.0, 6.0, 6.0]);
        maximum_filter1d(&X, 4, &mut buf, &mut out);
        close(&out, &[3.0, 4.0, 4.0, 5.0, 9.0, 9.0, 9.0, 9.0, 6.0]);
    }

    #[test]
    fn median_filter_matches_scipy() {
        let x: Vec<f32> = X.iter().map(|&v| v as f32).collect();
        let (mut buf, mut sorted, mut out) = (Vec::new(), Vec::new(), [0.0f32; 9]);
        // median_filter(X, size=5), reflect
        median_filter1d(&x, 5, &mut buf, &mut sorted, &mut out);
        assert_eq!(out, [3.0, 3.0, 3.0, 4.0, 4.0, 5.0, 5.0, 5.0, 5.0]);
        // median_filter(X, size=3)
        median_filter1d(&x, 3, &mut buf, &mut sorted, &mut out);
        assert_eq!(out, [3.0, 3.0, 1.0, 4.0, 5.0, 5.0, 6.0, 5.0, 5.0]);
        // A window longer than the signal reflects more than once: median_filter([1, 2, 3], 7)
        let mut short = [0.0f32; 3];
        median_filter1d(&[1.0, 2.0, 3.0], 7, &mut buf, &mut sorted, &mut short);
        assert_eq!(short, [2.0, 2.0, 2.0]);
    }

    /// A small linear congruential generator: the same stream every run.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
    }

    /// A sample drawn from the awkward values a spectrogram row could hold: NaNs of several
    /// payloads and signs, both zeros, both infinities, the smallest numbers and a few values that
    /// repeat, as well as plain random ones.
    fn awkward_sample(rng: &mut Lcg) -> f32 {
        const POOL: [u32; 16] = [
            0x7fc0_0000, // quiet NaN
            0x7fc0_0001, // another payload
            0xffc0_0000, // negative quiet NaN
            0x7fa0_0000, // signalling NaN
            0xffa0_0001, // negative signalling NaN
            0x0000_0000, // +0
            0x8000_0000, // -0
            0x7f80_0000, // +inf
            0xff80_0000, // -inf
            0x0000_0001, // smallest subnormal
            0x8000_0001,
            0x3f80_0000, // 1
            0xbf80_0000, // -1
            0x3f80_0000, // 1 again: repeats are likelier
            0x4000_0000, // 2
            0x4000_0000,
        ];
        match rng.next() % 4 {
            0 => f32::from_bits(POOL[(rng.next() % 16) as usize]),
            1 => (rng.next() % 5) as f32 - 2.0, // few distinct values: many ties
            _ => (rng.next() % 2_000_001) as f32 / 1000.0 - 1000.0,
        }
    }

    #[test]
    fn median_filter1d_matches_the_remove_insert_oracle_bit_for_bit() {
        let mut rng = Lcg(0x5EED);
        let (mut buf, mut sorted) = (Vec::new(), Vec::new());
        let (mut buf2, mut sorted2) = (Vec::new(), Vec::new());
        let mut compared = 0usize;
        // Every window from 1 to 41 over lengths 0 to 300 (a stride of 7 and the ends, so that
        // lengths below, at and above the window are all met), several streams each.
        let lengths: Vec<usize> = (0..=300)
            .filter(|n| n % 7 == 0 || *n < 45 || *n > 295)
            .collect();
        for size in 1..=41usize {
            for &len in &lengths {
                for _ in 0..3 {
                    let x: Vec<f32> = (0..len).map(|_| awkward_sample(&mut rng)).collect();
                    let mut got = vec![0.0f32; len];
                    let mut want = vec![0.0f32; len];
                    median_filter1d(&x, size, &mut buf, &mut sorted, &mut got);
                    median_filter1d_remove_insert(&x, size, &mut buf2, &mut sorted2, &mut want);
                    let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<u32>>();
                    assert_eq!(bits(&got), bits(&want), "size {size}, length {len}");
                    // The scratch copy ends the same too.
                    // A size of 17 runs `median17`, which does not touch this scratch, and an empty
                    // line touches it in neither (so the stale copy of size 17 is compared next).
                    if size != 17 && len > 0 {
                        assert_eq!(bits(&sorted), bits(&sorted2), "size {size}, length {len}");
                    }
                    compared += len;
                }
            }
        }
        assert!(compared > 100_000);
        // A signal of one value, of two alternating ones and a sorted ramp (every step moves the
        // whole window or none of it).
        for x in [
            vec![1.5f32; 90],
            (0..90).map(|i| (i % 2) as f32).collect(),
            (0..90).map(|i| i as f32).collect(),
            (0..90).rev().map(|i| i as f32).collect(),
        ] {
            for size in [1usize, 2, 3, 8, 41, 89, 90, 91] {
                let mut got = vec![0.0f32; x.len()];
                let mut want = vec![0.0f32; x.len()];
                median_filter1d(&x, size, &mut buf, &mut sorted, &mut got);
                median_filter1d_remove_insert(&x, size, &mut buf2, &mut sorted2, &mut want);
                assert_eq!(
                    got.iter().map(|f| f.to_bits()).collect::<Vec<_>>(),
                    want.iter().map(|f| f.to_bits()).collect::<Vec<_>>(),
                    "size {size}"
                );
            }
        }
    }

    #[test]
    fn median17_matches_sorting_each_reflected_window() {
        let x = [4.0, 4.0, -3.0, -7.0, 0.0, -0.0, f32::NAN, -3.0, 1.0, -1.0].repeat(3);
        let mut out = vec![0.0; x.len()];
        median_filter1d(&x, 17, &mut Vec::new(), &mut Vec::new(), &mut out);
        for (i, value) in out.iter().enumerate() {
            let mut window: [f32; 17] =
                std::array::from_fn(|j| x[reflect((i + j) as isize - 8, x.len())]);
            window.sort_by(f32::total_cmp);
            assert_eq!(value.to_bits(), window[8].to_bits(), "sample {i}");
        }
    }

    #[test]
    fn uniform_filter_matches_scipy() {
        // uniform_filter1d(X, 3) and uniform_filter1d(X, 4)
        close(
            &uniform_filter1d(&X, 3),
            &[
                2.3333333333333335,
                2.6666666666666665,
                2.0,
                3.3333333333333335,
                5.0,
                5.333333333333333,
                5.666666666666667,
                4.333333333333333,
                5.333333333333333,
            ],
        );
        close(
            &uniform_filter1d(&X, 4),
            &[2.0, 2.75, 2.25, 2.75, 4.75, 4.25, 5.5, 5.5, 4.5],
        );
        // An empty signal has nothing to reflect.
        assert!(uniform_filter1d(&[], 3).is_empty());
    }

    #[test]
    fn gaussian_filter_matches_scipy() {
        // gaussian_filter1d(X, 1.0): a radius of 4
        close(
            &gaussian_filter1d(&X, 1.0),
            &[
                2.457634119646063,
                2.3370390664753,
                2.565229619417447,
                3.139961538194237,
                4.770472244207859,
                5.702918974073985,
                4.995299373734586,
                4.892488689316841,
                5.138956374933682,
            ],
        );
        // gaussian_kernel(1.0) has 9 weights, summing to one
        let k = gaussian_kernel(1.0);
        assert_eq!(k.len(), 9);
        assert!((k.iter().sum::<f64>() - 1.0).abs() < 1e-15);
        // sigma 10.02 (0.1 * FPS) reaches int(4 * 10.02 + 0.5) = 40 frames
        assert_eq!(gaussian_kernel(10.0227272727).len(), 81);
        // An empty signal has nothing to reflect.
        assert!(gaussian_filter1d(&[], 1.0).is_empty());
    }

    #[test]
    fn gaussian_filter1d_with_kernel_matches_gaussian_filter1d_bit_for_bit() {
        let k = gaussian_kernel(2.5);
        let mut buf = Vec::new();
        let mut out = vec![0.0; X.len()];
        gaussian_filter1d_with_kernel(&X, &k, &mut buf, &mut out);
        assert_eq!(out, gaussian_filter1d(&X, 2.5));
        let mut empty_out = Vec::new();
        gaussian_filter1d_with_kernel(&[], &k, &mut buf, &mut empty_out);
        assert!(empty_out.is_empty());
    }
}
