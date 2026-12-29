//! How the dress glove is cut and where it folds.
//!
//! - The palm and the back are one piece, folded at the outside of the index finger and closed at
//!   the outside of the little one. A strip goes up between every two fingers and ends in a V on the
//!   back. The thumb is a piece of its own, set into an oval hole. Three lines run down the back,
//!   and the cuff is hemmed with stitches.
//! - Folds appear at the wrist, on the inside of the joints, at the webs, across the palm and
//!   between the knuckles, as deep as the hand makes them.

use std::f32::consts::PI;

use super::cut::{curve, even, mm, on_spline};
use super::marks::{Depth, Mark, MarkStyle, Marks, Pattern};
use crate::glove::dress::{COLUMNS, DressCage, WRIST_FOLDS, column, cuff_row, palm};
use crate::glove::{Cage, Surface, Topology};
use crate::math::{Frame, Quat, Vec3, lerp, smoothstep, vec3};
use crate::rig::{Finger, Posture, Rig, Thumb};

/// Where the strip between two fingers ends, counted along it.
const STRIP_END: f32 = 5.6;
/// The cosines between which the seams of the fingers go away as they turn sideways.
const FINGER_AWAY: [f32; 2] = [0.34, 0.52];

/// The control points of a part of the glove as a grid that a point is easy to give on.
#[derive(Clone, Copy)]
enum Grid {
    /// Along a finger, and on into the palm below 0; round it.
    Finger(usize),
    Palm,
    /// Up the side of one finger, over the web and down the next.
    Web(usize),
    /// From the tip of the little finger down its outside to the cuff.
    Side,
}

struct Cutter<'a> {
    topology: &'a Topology,
    pattern: Pattern<'a>,
    marks: Vec<Mark>,
}

/// The posture the pattern is cut on: an open, relaxed hand.
fn open_hand() -> Posture {
    let finger = |mcp, yaw| Finger {
        mcp,
        pip: 6.0,
        dip: 3.0,
        yaw,
        ..Finger::default()
    };
    Posture {
        thumb: Thumb {
            base: Quat::euler(-36.0, -26.0, -71.0),
            mcp: -7.0,
            ip: -4.0,
            bow: 0.0,
        },
        fingers: [
            finger(5.0, -3.0),
            finger(5.0, 3.0),
            finger(6.0, 11.0),
            finger(8.0, 17.0),
        ],
        stretch: 1.0,
    }
}

/// All marks of the dress glove.
pub fn dress_pattern(topology: &Topology, surface: &Surface, cage: &mut Cage, rig: &Rig) -> Marks {
    let bones = rig.pose(&open_hand(), &Frame::IDENTITY, &Frame::IDENTITY);
    cage.drape(&bones, 1.0);
    let mut cutter = Cutter {
        topology,
        pattern: Pattern::new(surface, cage, vec3(0.0, 0.0, 1.0)),
        marks: Vec::new(),
    };
    cutter.fingers();
    cutter.thumb();
    cutter.back_and_cuff();
    if let Cage::Dress(cage) = &*cage {
        cutter.wrist_folds(cage);
    }
    cutter.joint_folds();
    cutter.hand_folds();
    Marks::new(cutter.marks)
}

/// Points `step` apart or a little closer, from `a` to `b`.
fn along(a: f32, b: f32, step: f32, at: impl Fn(f32) -> Vec3) -> Vec<Vec3> {
    let n = ((b - a).abs() / step).round().max(1.0);
    (0..=n as usize)
        .map(|i| at(a + (b - a) * i as f32 / n))
        .collect()
}

/// Half as wide as the strip between two fingers is `q` along it: widest at the web, nothing just
/// before the tips.
fn half_strip(q: f32) -> f32 {
    let r = q.min(23.0 - q);
    0.60 * smoothstep(0.7, 5.6, r).powf(0.9) + 0.04 * smoothstep(6.0, 9.0, r)
}

impl Cutter<'_> {
    fn ring(&self, f: usize, r: usize) -> &[u16; 8] {
        let tube = &self.topology.fingers[f];
        match r.min(tube.rings.len()) {
            0 => &tube.base,
            r => &tube.rings[r - 1],
        }
    }

    fn palm(&self, r: i32, c: i32) -> u16 {
        palm(r.clamp(0, self.topology.rows as i32 - 1) as usize, c)
    }

    fn point(&self, grid: Grid, r: i32, c: i32) -> u16 {
        let side = |k: i32| [2, 3, 4, 5][k.clamp(0, 3) as usize];
        match grid {
            Grid::Palm => self.palm(r, c),
            Grid::Finger(f) => {
                let k = c.rem_euclid(8) as usize;
                if r >= 0 || f == 0 {
                    self.ring(f, r.max(0) as usize)[k]
                } else {
                    self.palm(-r, column(f, k) as i32)
                }
            }
            Grid::Web(f) => {
                let web = |f: usize, columns: [usize; 2]| {
                    let k = columns.map(|k| column(f, k) as i32);
                    [
                        self.palm(1, k[0]),
                        k[0] as u16,
                        k[1] as u16,
                        self.palm(1, k[1]),
                    ][c.clamp(0, 3) as usize]
                };
                match r.clamp(0, 23) as usize {
                    r @ 0..=10 => self.ring(f, 11 - r)[side(c)],
                    11 => web(f, [3, 4]),
                    12 => web(f + 1, [0, 7]),
                    r => self.ring(f + 1, r - 12)[[1, 0, 7, 6][c.clamp(0, 3) as usize]],
                }
            }
            Grid::Side => match r.clamp(0, 10 + self.topology.rows as i32) {
                r @ 0..=10 => self.ring(4, 11 - r as usize)[side(c)],
                r => self.palm(r - 11, 14 + c.clamp(0, 3)),
            },
        }
    }

    /// The point `u` along a grid and `v` across it.
    fn spot(&self, grid: Grid, u: f32, v: f32) -> Vec3 {
        on_spline(u, v, |r, c| {
            self.pattern.controls[usize::from(self.point(grid, r, c))]
        })
    }

    fn mark(
        &mut self,
        path: &[Vec3],
        points: usize,
        towards: Option<Vec3>,
        style: MarkStyle,
    ) -> &mut Mark {
        let (pins, along) = self.pattern.press(even(path, points), towards);
        self.marks.push(Mark {
            pins,
            along,
            style,
            depth: Depth::Always,
            width: 1.0,
            fade: [0.0, 0.0],
        });
        let last = self.marks.len() - 1;
        &mut self.marks[last]
    }

    /// A seam through points.
    fn seam(&mut self, through: &[Vec3], points: usize, away: [f32; 2]) -> &mut Mark {
        let path = curve(through, points * 3);
        self.mark(&path, points, None, MarkStyle::Seam { away })
    }

    /// A curve given on a grid.
    fn on_grid(&self, grid: Grid, through: &[[f32; 2]], points: usize) -> Vec<Vec3> {
        let flat: Vec<Vec3> = through.iter().map(|p| vec3(p[0], p[1], 0.0)).collect();
        curve(&flat, points * 3)
            .iter()
            .map(|p| self.spot(grid, p.x, p.y))
            .collect()
    }

    /// The foremost point of a finger, and the way it points.
    fn tip(&self, f: usize) -> (Vec3, Vec3) {
        let rings = self.topology.fingers[f].rings.len();
        let middle = |r: usize| {
            let ring = self.topology.fingers[f].rings[r];
            ring.iter().fold(Vec3::ZERO, |sum, &i| {
                sum + self.pattern.controls[usize::from(i)] * 0.125
            })
        };
        let from = middle(rings - 4);
        let way = (middle(rings - 1) - from).unit();
        let mut reach = 0.0f32;
        for p in &self.pattern.cloth {
            let d = p.at - from;
            let h = d.dot(way);
            if h > reach && (d - way * h).len() < 0.016 {
                reach = h;
            }
        }
        (from + way * reach, way)
    }

    /// From one side of a finger over its tip towards the other, `far` of the way down.
    fn over_tip(&self, f: usize, a: Vec3, b: Vec3, far: f32) -> Vec<Vec3> {
        let (tip, way) = self.tip(f);
        let part = |p: Vec3, w: f32| p.lerp(tip, w) + way * (0.0012 * (PI * w).sin());
        let mut out = vec![part(a, 0.52), tip];
        if far < 1.0 {
            out.extend([part(b, 1.0 - far * 0.6), part(b, 1.0 - far)]);
        } else {
            out.push(part(b, 0.52));
        }
        out
    }

    fn back(&self, f: usize, q: f32) -> Vec3 {
        self.spot(Grid::Web(f), q, 1.5 - half_strip(q))
    }

    fn front(&self, f: usize, q: f32) -> Vec3 {
        self.spot(Grid::Web(f), q, 1.5 + half_strip(q))
    }

    fn fingers(&mut self) {
        const BACK_V: [[f32; 2]; 7] = [
            [9.9, 0.84],
            [10.5, 0.58],
            [11.0, 0.30],
            [11.5, 0.07],
            [12.0, 0.30],
            [12.5, 0.58],
            [13.1, 0.84],
        ];
        const FRONT_U: [[f32; 2]; 5] = [
            [9.9, 2.13],
            [10.8, 2.22],
            [11.5, 2.34],
            [12.2, 2.22],
            [13.1, 2.13],
        ];
        for f in 1..4 {
            let web = Grid::Web(f);
            let mut back = along(STRIP_END - 0.12, 8.7, 1.1, |q| self.back(f, q));
            back.extend(BACK_V.map(|[q, c]| self.spot(web, q, c)));
            back.extend(along(14.3, 23.12 - STRIP_END, 1.1, |q| self.back(f, q)));
            self.seam(&back, 45, FINGER_AWAY);
            let mut front = along(0.75, 8.7, 1.1, |q| self.front(f, q));
            front.extend(FRONT_U.map(|[q, c]| self.spot(web, q, c)));
            front.extend(along(14.3, 22.25, 1.1, |q| self.front(f, q)));
            self.seam(&front, 78, FINGER_AWAY).fade = [4.0, 4.0];
        }
        // Past the end of the strip the palm meets the back: the seam goes over the tip.
        let mut index = along(STRIP_END, 0.45, 1.1, |q| self.back(1, q));
        let far_side = self.spot(Grid::Finger(1), 10.1, 7.45);
        index.extend(self.over_tip(1, index[index.len() - 1], far_side, 0.62));
        self.seam(&index, 30, FINGER_AWAY).fade = [0.0, 5.0];
        for f in [2, 3] {
            let mut path = along(23.0 - STRIP_END, 22.55, 1.1, |q| self.back(f - 1, q));
            let down = along(0.45, STRIP_END, 1.1, |q| self.back(f, q));
            path.extend(self.over_tip(f, path[path.len() - 1], down[0], 1.0));
            path.extend(down);
            self.seam(&path, 44, FINGER_AWAY);
        }
        let mut little = along(23.0 - STRIP_END, 22.55, 1.1, |q| self.back(3, q));
        let cuff = 11.0 + self.topology.rows as f32 - 4.0;
        let down = along(0.45, cuff, 1.2, |q| self.spot(Grid::Side, q, 1.5));
        little.extend(self.over_tip(4, little[little.len() - 1], down[0], 1.0));
        little.extend(down);
        self.seam(&little, 98, FINGER_AWAY);
    }

    fn thumb(&mut self) {
        let hole = mm(&[
            [37.0, -25.0, -76.0],
            [31.0, -32.0, -73.0],
            [22.5, -33.5, -65.0],
            [15.5, -37.0, -54.0],
            [12.5, -38.5, -43.0],
            [14.5, -37.0, -32.5],
            [21.0, -35.0, -25.5],
            [29.5, -29.5, -23.0],
            [34.5, -20.0, -23.5],
            [34.5, -9.0, -28.0],
            [31.0, -1.5, -36.0],
            [30.0, 0.0, -47.0],
            [31.5, -1.0, -58.0],
            [34.0, -6.0, -68.5],
            [37.0, -14.0, -75.5],
            [37.0, -25.0, -76.0],
        ]);
        let thumb = Grid::Finger(0);
        let mut path = vec![hole[0]];
        path.extend(along(1.5, 9.4, 1.1, |q| {
            self.spot(thumb, q, 4.62 + 0.10 * (1.5 - q).exp())
        }));
        let far_side = self.spot(thumb, 8.9, 0.6);
        path.extend(self.over_tip(0, path[path.len() - 1], far_side, 0.35));
        self.seam(&path, 48, [0.26, 0.44]).fade = [0.0, 5.0];
        self.seam(&hole, 92, [0.0, 0.14]);
    }

    fn back_and_cuff(&mut self) {
        let lines = [
            [
                [15.8, 9.0, -81.0],
                [14.9, 9.0, -66.0],
                [13.8, 11.0, -50.0],
                [12.6, 13.0, -36.0],
                [11.6, 15.0, -25.0],
            ],
            [
                [-5.6, 10.0, -79.0],
                [-5.3, 11.0, -64.0],
                [-4.9, 12.0, -48.0],
                [-4.4, 14.0, -34.0],
                [-4.0, 15.0, -23.0],
            ],
            [
                [-24.8, 4.0, -73.0],
                [-23.4, 6.0, -59.0],
                [-21.9, 8.0, -45.0],
                [-20.4, 10.0, -32.0],
                [-19.2, 11.0, -21.0],
            ],
        ];
        let outwards = Some(vec3(0.0, 1.0, 0.0));
        for line in lines {
            let path = curve(&mm(&line), 34 * 3);
            let style = MarkStyle::Seam { away: [0.10, 0.26] };
            self.mark(&path, 34, outwards, style).fade = [5.0, 8.0];
        }
        // The hem goes all the way round, in a whole number of stitches.
        let round: Vec<[f32; 2]> = (8..=40).map(|c| [15.9, c as f32]).collect();
        let path = self.on_grid(Grid::Palm, &round, 99);
        let hem = self.mark(&path, 99, None, MarkStyle::Stitch { per_mm: 0.0 });
        let length = hem.along[hem.along.len() - 1];
        hem.style = MarkStyle::Stitch {
            per_mm: (length / 2.6).round() / length,
        };
    }

    /// The column of the wrist that is `degrees` round it.
    fn wrist_column(&self, cage: &DressCage, degrees: f32) -> f32 {
        let (mut best, mut least) = (0.0, f32::MAX);
        for c in (0..4 * COLUMNS).map(|c| c as f32 / 4.0) {
            let t = c.fract();
            let on = |k: i32| cage.local(usize::from(palm(9, c as i32 + k)));
            let p = on(0).lerp(on(1), t);
            let turn = p.y.atan2(p.x).to_degrees() - degrees;
            let d = ((turn + 540.0) % 360.0 - 180.0).abs();
            if d < least {
                (best, least) = (c, d);
            }
        }
        best
    }

    fn wrist_folds(&mut self, cage: &DressCage) {
        const LOOK: [(f32, f32); 5] = [
            (1.25, 0.040),
            (1.1, 0.034),
            (0.95, 0.018),
            (1.0, 0.026),
            (0.85, 0.014),
        ];
        const POINTS: usize = 44;
        for (n, fold) in WRIST_FOLDS.iter().enumerate() {
            let mut path: Vec<[f32; 2]> = Vec::new();
            for k in 0..10 {
                let d = (k as f32 / 4.5 - 1.0) * fold.extent;
                let mut c = self.wrist_column(cage, fold.side + d);
                if let Some(last) = path.last() {
                    c -= ((c - last[1]) / COLUMNS as f32).round() * COLUMNS as f32;
                }
                path.push([cuff_row(fold.at(d) + 0.4), c]);
            }
            let (width, reach) = LOOK[n];
            let path = self.on_grid(Grid::Palm, &path, POINTS);
            let envelope = (0..POINTS)
                .map(|i| {
                    let t = i as f32 / (POINTS - 1) as f32 - 0.5;
                    (t * PI * 0.94).cos().sqrt()
                })
                .collect();
            let style = MarkStyle::Crease {
                reach,
                one_way: false,
                envelope,
            };
            let mark = self.mark(&path, POINTS, None, style);
            mark.depth = Depth::Wrist(n);
            mark.width = width;
        }
    }

    /// On the inside of the joints: from both outlines inwards, one longer than the other.
    fn joint_folds(&mut self) {
        const LONG: [[f32; 2]; 5] = [[1.0, 0.6], [1.0, 0.45], [0.55, 0.9], [0.9, 0.5], [0.5, 1.0]];
        const FINGER: [(f32, usize, f32, f32, f32, f32); 2] = [
            (3.0, 1, 16.0, 78.0, 1.0, 0.0115),
            (7.0, 2, 14.0, 55.0, 0.85, 0.0085),
        ];
        const THUMB: [(f32, usize, f32, f32, f32, f32); 1] = [(6.0, 1, 14.0, 60.0, 0.95, 0.0110)];
        for (f, long) in LONG.iter().enumerate() {
            let joints: &[_] = if f > 0 { &FINGER } else { &THUMB };
            for &(r, joint, from, to, width, reach) in joints {
                for (s, &share) in long.iter().enumerate() {
                    let d = if s == 1 { 0.10 } else { -0.10 };
                    let columns = if s == 1 {
                        [3.2, 4.0, 5.0, 6.0, 6.8]
                    } else {
                        [7.8, 7.0, 6.0, 5.0, 4.2]
                    };
                    let rows = [1.0, 0.8, 0.2, -0.9, -1.8];
                    let through: [[f32; 2]; 5] =
                        std::array::from_fn(|i| [r + d * rows[i], columns[i]]);
                    let path = self.on_grid(Grid::Finger(f), &through, 26);
                    let short = if f == 4 { 0.86 } else { 1.0 };
                    let style = MarkStyle::Crease {
                        reach: reach * short * share,
                        one_way: true,
                        envelope: Vec::new(),
                    };
                    let mark = self.mark(&path, 26, None, style);
                    mark.depth = Depth::Joint {
                        finger: f,
                        joint,
                        from,
                        to,
                        share: 0.45 + 0.55 * share,
                    };
                    mark.width = width;
                }
            }
        }
    }

    fn hand_folds(&mut self) {
        let soft = MarkStyle::Fold {
            web: true,
            soft: true,
        };
        for (f, long, slope, most) in [
            (1, 1.75, 0.35, 0.95),
            (2, 1.25, -0.10, 0.80),
            (3, 1.55, -0.45, 0.90),
        ] {
            let c = 16.0 + 4.0 * (4.0 - f as f32) - 0.5;
            let mut through = vec![self.spot(Grid::Web(f), 11.5, 1.78)];
            through.extend((1..=5).map(|k| {
                let t = k as f32 / 5.0;
                self.spot(Grid::Palm, lerp(0.35, long, t), c + slope * t.powf(1.4))
            }));
            let mark = self.mark(&curve(&through, 28 * 3), 28, None, soft.clone());
            mark.depth = Depth::Web { finger: f, most };
        }
        let back = Some(vec3(0.0, 1.0, 0.0));
        for (f, long, slope) in [(1, 1.0, 0.18), (2, 1.15, 0.02), (3, 0.95, -0.16)] {
            let c = 4.0 * f as f32 - 0.5;
            let through: Vec<Vec3> = (0..=5)
                .map(|k| {
                    let t = k as f32 / 5.0;
                    self.spot(Grid::Palm, 1.0 + long * t, c + slope * t)
                })
                .collect();
            let mark = self.mark(&curve(&through, 24 * 3), 24, back, soft.clone());
            mark.depth = Depth::Knuckles { finger: f };
            mark.width = 0.95;
        }
        let wide = mm(&[
            [37.0, -21.5, -75.5],
            [33.0, -24.5, -78.0],
            [25.0, -25.0, -79.0],
            [16.5, -23.3, -79.0],
            [8.0, -22.0, -78.0],
        ]);
        let style = MarkStyle::Fold {
            web: false,
            soft: false,
        };
        let front = Some(vec3(0.0, -1.0, 0.0));
        let mark = self.mark(&curve(&wide, 26 * 3), 26, front, style);
        mark.depth = Depth::ThumbWide;
        mark.width = 0.9;
        let little = mm(&[
            [-40.0, -8.0, -66.0],
            [-39.5, -16.0, -68.0],
            [-32.0, -21.5, -72.0],
            [-21.0, -22.5, -76.0],
            [-9.0, -22.0, -78.5],
            [3.0, -21.7, -79.0],
        ]);
        let index = mm(&[
            [34.0, -11.0, -82.0],
            [32.5, -18.0, -84.0],
            [25.0, -23.0, -85.0],
            [15.0, -23.0, -87.0],
            [6.0, -22.0, -88.0],
        ]);
        for (through, points, fingers, width, reach) in [
            (little, 36, [4, 3], 1.1, 0.040),
            (index, 28, [1, 2], 1.0, 0.028),
        ] {
            let style = MarkStyle::Crease {
                reach,
                one_way: true,
                envelope: Vec::new(),
            };
            let mark = self.mark(&curve(&through, points * 3), points, None, style);
            mark.depth = Depth::Palm { fingers };
            mark.width = width;
        }
    }
}
