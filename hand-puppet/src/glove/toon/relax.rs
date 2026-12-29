//! Lays the cloth between the palm and the hole of the thumb so that it bends as evenly as it can.
//! The answer is a weighted sum of the points round it that does not depend on where the thumb is,
//! so it is worked out once.

use std::collections::BTreeMap;

use super::topology::{COLUMNS, HOLE_COLUMN, PALM_ROWS, palm};
use crate::glove::topology::{Quad, Ring, Topology};

type Weights = BTreeMap<u16, f64>;

/// The points that lie by themselves, and the points that each of them is a weighted sum of.
#[derive(Default)]
pub struct Relaxed {
    points: Vec<(u16, Vec<(u16, f32)>)>,
    laid: Vec<[f32; 4]>,
}

pub fn faces_round(topology: &Topology, point: u16) -> impl Iterator<Item = &Quad> {
    topology.faces.iter().filter(move |f| f.contains(&point))
}

/// The points that are free: those round the thumb and those beside the outermost fingers.
fn free_points(hole: &Ring) -> Vec<u16> {
    let mut out: Vec<u16> = [22, 23, 0, 1, 10, 11, 12, 13].map(|c| palm(0, c)).to_vec();
    out.extend([19, 20, 21, 22, 23, 0, 1, 10, 11, 12, 13].map(|c| palm(1, c)));
    for r in 2..=6 {
        out.extend((HOLE_COLUMN - 5..=HOLE_COLUMN + 6).map(|c| palm(r, c)));
    }
    out.retain(|i| !hole.contains(i));
    out
}

/// How much every point pulls at its neighbours, and how large the cloth round it is.
#[derive(Default)]
struct Stiffness {
    pulls: BTreeMap<u16, Weights>,
    areas: Weights,
}

impl Stiffness {
    fn pull(&mut self, a: u16, b: u16, weight: f64) {
        *self.pulls.entry(a).or_default().entry(b).or_default() += weight;
    }

    fn triangle(&mut self, corners: [u16; 3], at: &[[f64; 3]]) {
        let sub = |a: [f64; 3], b: [f64; 3]| [0, 1, 2].map(|k| a[k] - b[k]);
        for k in 0..3 {
            let [own, i, j] = [0, 1, 2].map(|n| corners[(k + n) % 3]);
            let from = at[usize::from(own)];
            let (u, w) = (sub(at[usize::from(i)], from), sub(at[usize::from(j)], from));
            let along = u[0] * w[0] + u[1] * w[1] + u[2] * w[2];
            let turned = [
                u[1] * w[2] - u[2] * w[1],
                u[2] * w[0] - u[0] * w[2],
                u[0] * w[1] - u[1] * w[0],
            ];
            let area = turned[0].hypot(turned[1]).hypot(turned[2]) + 1e-3;
            let pull = (along / area).clamp(0.05, 4.0) / 4.0;
            self.pull(i, j, -pull);
            self.pull(j, i, -pull);
            self.pull(i, i, pull);
            self.pull(j, j, pull);
            *self.areas.entry(own).or_default() += area / 12.0;
        }
    }
}

/// Solves `rows` for the first `rows.len()` columns; the others become the answers.
fn eliminate(rows: &mut [Vec<f64>]) {
    let n = rows.len();
    for i in 0..n {
        let best = (i..n)
            .max_by(|&a, &b| rows[a][i].abs().total_cmp(&rows[b][i].abs()))
            .unwrap_or(i);
        rows.swap(i, best);
        let own = rows[i][i];
        rows[i][i..].iter_mut().for_each(|v| *v /= own);
        let pivot = rows[i].clone();
        for (r, row) in rows.iter_mut().enumerate() {
            let share = row[i];
            if r != i && share != 0.0 {
                for (v, p) in row[i..].iter_mut().zip(&pivot[i..]) {
                    *v -= share * p;
                }
            }
        }
    }
}

impl Relaxed {
    /// `points` is the cage of the open hand.
    pub fn new(topology: &Topology, points: &[[f32; 4]], hole: &Ring) -> Self {
        /// Each round measures the cloth as the one before has laid it.
        const ROUNDS: usize = 7;
        /// Shares under this one do not count.
        const LEAST: f64 = 0.0015;
        let free = free_points(hole);
        let place: BTreeMap<u16, usize> = free.iter().enumerate().map(|(i, &p)| (p, i)).collect();
        let mut at: Vec<[f64; 3]> = points
            .iter()
            .map(|p| [0, 1, 2].map(|k| f64::from(p[k]) * 1000.0))
            .collect();
        let touches = |f: &&Quad, some: &[u16]| f.iter().any(|p| some.contains(p));
        let mut near = free.clone();
        for face in topology.faces.iter().filter(|f| touches(f, &free)) {
            for p in face {
                if !near.contains(p) {
                    near.push(*p);
                }
            }
        }
        let faces: Vec<&Quad> = topology
            .faces
            .iter()
            .filter(|f| touches(f, &near))
            .collect();
        // The cloth may fold where the cuff begins.
        let folds = |p: u16| {
            (usize::from(p) < topology.rows * COLUMNS)
                && usize::from(p) / COLUMNS >= PALM_ROWS.len() - 1
        };
        near.retain(|&p| !folds(p));
        let mut out = Vec::new();
        for _ in 0..ROUNDS {
            let mut stiff = Stiffness::default();
            for &&[a, b, c, d] in &faces {
                for corners in [[a, b, c], [a, c, d], [a, b, d], [b, c, d]] {
                    stiff.triangle(corners, &at);
                }
            }
            let mut inner = vec![vec![0.0; free.len()]; free.len()];
            let mut outer: Vec<Weights> = vec![Weights::new(); free.len()];
            for p in &near {
                let pulls = &stiff.pulls[p];
                let scale = 1.0 / (stiff.areas[p] + 4.0);
                for (a, x) in pulls {
                    let Some(&i) = place.get(a) else {
                        continue;
                    };
                    for (b, y) in pulls {
                        match place.get(b) {
                            Some(&j) => inner[i][j] += x * y * scale,
                            None => *outer[i].entry(*b).or_default() -= x * y * scale,
                        }
                    }
                }
            }
            let mut fixed: Vec<u16> = outer.iter().flat_map(|w| w.keys().copied()).collect();
            fixed.sort_unstable();
            fixed.dedup();
            for (row, weights) in inner.iter_mut().zip(&outer) {
                row.extend(fixed.iter().map(|p| weights.get(p).copied().unwrap_or(0.0)));
            }
            eliminate(&mut inner);
            out = inner
                .iter()
                .map(|row| {
                    let kept: Vec<(u16, f64)> = fixed
                        .iter()
                        .copied()
                        .zip(row[free.len()..].iter().copied())
                        .filter(|(_, w)| w.abs() > LEAST)
                        .collect();
                    let sum: f64 = kept.iter().map(|(_, w)| w).sum();
                    kept.into_iter().map(|(p, w)| (p, w / sum)).collect()
                })
                .collect::<Vec<Vec<(u16, f64)>>>();
            for (&p, weights) in free.iter().zip(&out) {
                at[usize::from(p)] = [0, 1, 2].map(|k| {
                    weights
                        .iter()
                        .map(|(q, w)| at[usize::from(*q)][k] * w)
                        .sum()
                });
            }
        }
        let points = free
            .into_iter()
            .zip(out)
            .map(|(p, weights)| (p, weights.iter().map(|&(q, w)| (q, w as f32)).collect()))
            .collect();
        Self {
            points,
            laid: Vec::new(),
        }
    }

    /// Lays the free points of a cage where they bend least.
    pub fn lay(&mut self, points: &mut [[f32; 4]]) {
        self.laid.clear();
        for (_, weights) in &self.points {
            let mut p = [0.0, 0.0, 0.0, 1.0];
            for &(from, weight) in weights {
                let q = points[usize::from(from)];
                for k in 0..3 {
                    p[k] += q[k] * weight;
                }
            }
            self.laid.push(p);
        }
        for ((point, _), p) in self.points.iter().zip(&self.laid) {
            points[usize::from(*point)] = *p;
        }
    }
}
