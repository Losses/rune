//! How far across a draped hand reaches, for hands that touch.

use super::cage::Cage;
use super::topology::Topology;

/// A control point with its neighbours, and how much each of them counts in where the cloth is.
struct Corner {
    point: u16,
    own: f32,
    edge: f32,
    diagonal: f32,
    edges: Vec<u16>,
    diagonals: Vec<u16>,
}

/// The points of the cloth over the control points of the hand. The hem of the cuff is left out.
pub struct Reach {
    corners: Vec<Corner>,
}

impl Reach {
    pub fn new(topology: &Topology) -> Self {
        let count = topology.point_count();
        let mut edges = vec![Vec::new(); count];
        let mut diagonals = vec![Vec::new(); count];
        for face in &topology.faces {
            for k in 0..4 {
                let v = usize::from(face[k]);
                for next in [face[(k + 1) & 3], face[(k + 3) & 3]] {
                    if !edges[v].contains(&next) {
                        edges[v].push(next);
                    }
                }
                diagonals[v].push(face[(k + 2) & 3]);
            }
        }
        let corners = edges
            .into_iter()
            .zip(diagonals)
            .enumerate()
            .filter(|(v, (e, d))| {
                topology.row(*v).is_none_or(|r| r < topology.hem)
                    && !d.is_empty()
                    && e.len() == d.len()
            })
            .map(|(v, (edges, diagonals))| {
                let n = diagonals.len() as f32;
                let w = 1.0 / (n * (n + 5.0));
                Corner {
                    point: v as u16,
                    own: n * n * w,
                    edge: 4.0 * w,
                    diagonal: w,
                    edges,
                    diagonals,
                }
            })
            .collect();
        Self { corners }
    }

    /// The largest x of the cloth of a draped cage, in metres.
    pub fn across(&self, cage: &Cage) -> f32 {
        let x = |i: u16| cage.points()[usize::from(i)][0];
        let sum = |points: &[u16]| points.iter().map(|&i| x(i)).sum::<f32>();
        self.corners
            .iter()
            .map(|c| x(c.point) * c.own + sum(&c.edges) * c.edge + sum(&c.diagonals) * c.diagonal)
            .fold(f32::MIN, f32::max)
    }
}
