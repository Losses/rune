//! Which things are near each pixel. Most of a hand is nowhere near anything else, and this tells
//! so for all pixels at once.

use std::iter;

use fearless_simd::{Level, Simd, dispatch, prelude::*};

use super::Area;

/// For every pixel of a part of the picture the things that are within reach of it, a bit for each.
#[derive(Default)]
pub struct Nearby {
    area: Area,
    /// How many pixels a row has here. It has twice the reach more than the area.
    stride: usize,
    near: Vec<u16>,
}

impl Nearby {
    /// Looks at `area` of a picture that is `width` pixels wide. All that is within `reach` columns
    /// and rows of a pixel is near it. `bits` has the bits for each number in `owner`.
    pub fn look(
        &mut self,
        level: Level,
        owner: &[u8],
        width: usize,
        area: Area,
        reach: usize,
        bits: &[u16; 256],
    ) {
        let [columns, rows] = [0, 1].map(|k| area.to[k].saturating_sub(area.from[k]));
        self.area = area;
        self.stride = columns + reach * 2;
        self.near.clear();
        self.near.resize(self.stride * (rows + reach * 2), 0);
        if columns == 0 || rows == 0 {
            return;
        }
        // Everything lies `reach` columns and rows too far on. Then it only has to spread back.
        let from = owner[area.from[1] * width..].chunks_exact(width);
        let into = self.near.chunks_exact_mut(self.stride).skip(reach);
        for (from, into) in from.zip(into).take(rows) {
            let from = &from[area.from[0]..area.to[0]];
            for (into, &id) in into[reach..].iter_mut().zip(from) {
                *into = bits[usize::from(id)];
            }
        }
        for apart in [1, self.stride] {
            for step in steps(reach * 2) {
                dispatch!(level, simd => spread(simd, &mut self.near, step * apart));
            }
        }
    }

    /// What is near the pixels of row `y` of the picture, from the first column of the area on.
    pub fn row(&self, y: usize) -> &[u16] {
        let columns = self.area.to[0] - self.area.from[0];
        &self.near[(y - self.area.from[1]) * self.stride..][..columns]
    }
}

/// How far to go in each round so that everything has gone `reach` in the end: 1, 2, 4 and the
/// rest.
fn steps(reach: usize) -> impl Iterator<Item = usize> {
    let mut gone = 0;
    iter::from_fn(move || {
        let step = (gone + 1).min(reach - gone);
        gone += step;
        (step > 0).then_some(step)
    })
}

/// Everything gets what is `step` after it.
#[inline(always)]
fn spread<S: Simd>(simd: S, all: &mut [u16], step: usize) {
    let lanes = S::u16s::LEN;
    let count = all.len().saturating_sub(step);
    let mut at = 0;
    while at + lanes <= count {
        let own = S::u16s::from_slice(simd, &all[at..at + lanes]);
        let next = S::u16s::from_slice(simd, &all[at + step..at + step + lanes]);
        (own | next).store_slice(&mut all[at..at + lanes]);
        at += lanes;
    }
    for at in at..count {
        all[at] |= all[at + step];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bit_goes_as_far_as_the_reach_and_no_farther() {
        let (width, height) = (40, 30);
        let mut bits = [0; 256];
        (bits[1], bits[2]) = (1, 1 << 15);
        let mut owner = vec![0u8; width * height];
        let set = [(1usize, 5usize, 7usize), (2, 21, 18), (1, 39, 29)];
        for (id, x, y) in set {
            owner[y * width + x] = id as u8;
        }
        let area = Area {
            from: [3, 2],
            to: [width, height],
        };
        let mut nearby = Nearby::default();
        for reach in 1..=12 {
            nearby.look(Level::new(), &owner, width, area, reach, &bits);
            for y in area.from[1]..height {
                for x in area.from[0]..width {
                    let wanted = set
                        .iter()
                        .filter(|(_, a, b)| a.abs_diff(x) <= reach && b.abs_diff(y) <= reach)
                        .fold(0, |all, (id, ..)| all | bits[*id]);
                    assert_eq!(nearby.row(y)[x - area.from[0]], wanted, "{reach} {x} {y}");
                }
            }
        }
    }
}
