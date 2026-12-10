//! Synthetic Chromaprint fingerprints for duplicate-detection tests.

/// A deterministic fingerprint of `len` pseudo-random items.
pub fn fingerprint(seed: u64, len: usize) -> Vec<u32> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u32
        })
        .collect()
}

/// A copy of `fingerprint` in which every `every`-th item has its `bits` low bits flipped.
///
/// Like a re-encode, the copy keeps the other items identical. With `bits = 4` and `every = 2`
/// the copy scores about 0.94 against the original.
pub fn noisy_copy(fingerprint: &[u32], every: usize, bits: u32) -> Vec<u32> {
    let mask = (1u32 << bits) - 1;
    fingerprint
        .iter()
        .enumerate()
        .map(|(index, item)| {
            if index % every == 0 {
                item ^ mask
            } else {
                *item
            }
        })
        .collect()
}
