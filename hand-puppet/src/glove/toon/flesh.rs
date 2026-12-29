//! The flesh of the palm and of the base of the thumb. The palm is an egg, the base of the thumb a
//! cone that gets thinner towards the tip, and the two melt into each other with a round fillet, so
//! that the flesh swells wherever the thumb turns. Everything here is in millimetres of the palm.

use super::topology::PALM_ROWS;
use crate::math::{Vec3, lerp, vec3};

/// How thick the base of the thumb is at its first sections.
const THUMB: [f32; ROOTS] = [19.5, 16.4, 14.6, 13.4, 13.4];
/// How many sections of the thumb its base is made of.
pub const ROOTS: usize = 5;
/// How wide the fillet is.
const MELT: f32 = 28.0;
/// The table of the cross-sections of the palm starts here and has one a millimetre.
const FIRST: i32 = -62;
const SECTIONS: usize = 80;

/// What the flesh is like at a place.
#[derive(Clone, Copy, Debug)]
pub struct Felt {
    /// How far the place is outside, and under 0 inside.
    pub above: f32,
    /// The way out. It is not a unit vector.
    pub out: Vec3,
    /// How much of the flesh here belongs to the thumb.
    pub thumb: f32,
}

impl Felt {
    /// How far to go along [`Self::out`] to be on the surface.
    pub fn to_surface(self, longest: f32) -> Vec3 {
        let steep = self.out.dot(self.out) + 0.05;
        self.out * (-self.above.clamp(-longest, longest) / steep)
    }
}

pub struct Flesh {
    /// Half the width, half the thickness and the height of the middle.
    palm: [[f32; 3]; SECTIONS],
    /// The middle of the first sections of the thumb.
    pub thumb: [Vec3; ROOTS],
}

/// The smooth curve through the rows of the palm at `z`.
fn palm_section(z: f32) -> [f32; 3] {
    let rows = &PALM_ROWS;
    let last = rows.len() - 1;
    let k = (0..last - 1)
        .find(|&k| rows[k + 1][0] >= z)
        .unwrap_or(last - 1);
    let (b, c) = (&rows[k], &rows[k + 1]);
    let long = c[0] - b[0];
    let t = ((z - b[0]) / long).clamp(0.0, 1.0);
    let slope = |from: usize, to: usize, j: usize| {
        (rows[to][j] - rows[from][j]) / (rows[to][0] - rows[from][0]) * long
    };
    let (t2, t3) = (t * t, t * t * t);
    [1, 2, 3].map(|j| {
        let start = slope(k.saturating_sub(1), k + 1, j);
        let end = slope(k, (k + 2).min(last), j);
        (2.0 * t3 - 3.0 * t2 + 1.0) * b[j]
            + (t3 - 2.0 * t2 + t) * start
            + (3.0 * t2 - 2.0 * t3) * c[j]
            + (t3 - t2) * end
    })
}

impl Flesh {
    pub fn new() -> Self {
        Self {
            palm: std::array::from_fn(|i| palm_section((i as i32 + FIRST) as f32)),
            thumb: [Vec3::ZERO; ROOTS],
        }
    }

    pub fn at(&self, p: Vec3) -> Felt {
        let along = (p.z - FIRST as f32).clamp(0.0, SECTIONS as f32 - 1.001);
        let i = along as usize;
        let t = along - i as f32;
        let (a, b) = (&self.palm[i], &self.palm[i + 1]);
        let [wide, thick, high] = [0, 1, 2].map(|j| lerp(a[j], b[j], t));
        let (u, v) = (p.x / wide, (p.y - high) / thick);
        let q = u.hypot(v).max(1e-6);
        let narrows = u * u * (b[0] - a[0]) / wide + v * v * (b[1] - a[1]) / thick;
        let out = vec3(u / wide, v / thick, -narrows) * (1.0 / q);
        let scale = 1.0 / out.len();
        let from_palm = (q - 1.0) * scale;

        let (mut from_thumb, mut aside) = (f32::MAX, Vec3::ZERO);
        for k in 0..ROOTS - 1 {
            let (a, b) = (self.thumb[k], self.thumb[k + 1]);
            let way = b - a;
            let m = ((p - a).dot(way) / way.dot(way)).clamp(0.0, 1.0);
            let away = p - a - way * m;
            let far = away.len().max(1e-6);
            let above = far - lerp(THUMB[k], THUMB[k + 1], m);
            if above < from_thumb {
                (from_thumb, aside) = (above, away * (1.0 / far));
            }
        }
        let h = (MELT - (from_palm - from_thumb).abs()).max(0.0) / MELT;
        let thumb = if from_palm < from_thumb {
            h * h / 2.0
        } else {
            1.0 - h * h / 2.0
        };
        Felt {
            above: from_palm.min(from_thumb) - h * h * h * MELT / 6.0,
            out: out * (scale * (1.0 - thumb)) + aside * thumb,
            thumb,
        }
    }
}
