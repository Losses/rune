//! How lines are laid out before they are pinned to the cloth.

use crate::math::{Vec3, vec3};

/// `n` points on the smooth curve through `points`.
pub fn curve(points: &[Vec3], n: usize) -> Vec<Vec3> {
    let last = points.len() - 1;
    (0..n)
        .map(|i| {
            let x = i as f32 / (n - 1) as f32 * last as f32;
            let k = (x as usize).min(last - 1);
            let t = x - k as f32;
            let a = points[k.saturating_sub(1)];
            let (b, c) = (points[k], points[k + 1]);
            let d = points[(k + 2).min(last)];
            (b * 2.0
                + (c - a) * t
                + (a * 2.0 - b * 5.0 + c * 4.0 - d) * (t * t)
                + (b * 3.0 - a - c * 3.0 + d) * (t * t * t))
                * 0.5
        })
        .collect()
}

/// `n` points at even distances along a path.
pub fn even(path: &[Vec3], n: usize) -> Vec<Vec3> {
    let mut lengths = vec![0.0];
    for w in path.windows(2) {
        lengths.push(lengths[lengths.len() - 1] + (w[1] - w[0]).len());
    }
    let total = lengths[lengths.len() - 1];
    let mut k = 0;
    (0..n)
        .map(|i| {
            let s = total * i as f32 / (n - 1) as f32;
            while k + 2 < path.len() && lengths[k + 1] < s {
                k += 1;
            }
            let step = lengths[k + 1] - lengths[k];
            let t = (s - lengths[k]) / if step > 0.0 { step } else { 1.0 };
            path[k].lerp(path[k + 1], t)
        })
        .collect()
}

/// The weights of a cubic B-spline `t` of the way between two points.
fn spline_weights(t: f32) -> [f32; 4] {
    let u = 1.0 - t;
    [
        u * u * u / 6.0,
        (3.0 * t * t * t - 6.0 * t * t + 4.0) / 6.0,
        (-3.0 * t * t * t + 3.0 * t * t + 3.0 * t + 1.0) / 6.0,
        t * t * t / 6.0,
    ]
}

/// The point `u` along a grid of control points and `v` across it, on the smooth cloth over them.
pub fn on_spline(u: f32, v: f32, control: impl Fn(i32, i32) -> Vec3) -> Vec3 {
    let (i, j) = (u.floor(), v.floor());
    let (a, b) = (spline_weights(u - i), spline_weights(v - j));
    let mut p = Vec3::ZERO;
    for (r, wr) in a.iter().enumerate() {
        for (c, wc) in b.iter().enumerate() {
            p += control(i as i32 - 1 + r as i32, j as i32 - 1 + c as i32) * (wr * wc);
        }
    }
    p
}

/// Points that are given in millimetres.
pub fn mm(points: &[[f32; 3]]) -> Vec<Vec3> {
    points
        .iter()
        .map(|p| vec3(p[0], p[1], p[2]) * 1e-3)
        .collect()
}
