//! Vector drawing on top of tiny-skia: paths with arcs and ellipses, a stack of transforms,
//! global alpha, blend modes and clips.

use std::f32::consts::{PI, TAU};

use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, Pixmap, Rect,
    Shader, Stroke, Transform,
};

/// A path under construction. Arcs join the current point with a straight line, as on a
/// canvas.
pub(crate) struct Pen {
    pb: PathBuilder,
    open: bool,
    start: (f32, f32),
}

impl Pen {
    pub(crate) fn new() -> Self {
        Self {
            pb: PathBuilder::new(),
            open: false,
            start: (0.0, 0.0),
        }
    }

    pub(crate) fn move_to(&mut self, x: f32, y: f32) {
        self.pb.move_to(x, y);
        self.open = true;
        self.start = (x, y);
    }

    pub(crate) fn line_to(&mut self, x: f32, y: f32) {
        if self.open {
            self.pb.line_to(x, y);
        } else {
            self.move_to(x, y);
        }
    }

    pub(crate) fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        if !self.open {
            self.move_to(cx, cy);
        }
        self.pb.quad_to(cx, cy, x, y);
    }

    pub(crate) fn cubic_to(&mut self, c1: (f32, f32), c2: (f32, f32), x: f32, y: f32) {
        if !self.open {
            self.move_to(c1.0, c1.1);
        }
        self.pb.cubic_to(c1.0, c1.1, c2.0, c2.1, x, y);
    }

    pub(crate) fn close(&mut self) {
        if self.open {
            self.pb.close();
            // the next segment starts a new subpath at the start of this one
            let (x, y) = self.start;
            self.pb.move_to(x, y);
        }
    }

    /// A closed rectangle, after which a new subpath starts at its first corner.
    pub(crate) fn rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.move_to(x, y);
        self.pb.line_to(x + w, y);
        self.pb.line_to(x + w, y + h);
        self.pb.line_to(x, y + h);
        self.close();
    }

    /// A circular arc; angles run clockwise on screen from the positive x axis.
    pub(crate) fn arc(&mut self, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, ccw: bool) {
        self.ellipse(cx, cy, r, r, 0.0, a0, a1, ccw);
    }

    /// An elliptical arc with radii `rx` and `ry` and rotation `rot`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ellipse(
        &mut self,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        rot: f32,
        a0: f32,
        a1: f32,
        ccw: bool,
    ) {
        let end = adjust_end_angle(a0, a1, ccw);
        let sweep = end - a0;
        let (sr, cr) = rot.sin_cos();
        let at = |a: f32| {
            let (s, c) = a.sin_cos();
            let (x, y) = (rx * c, ry * s);
            (cx + x * cr - y * sr, cy + x * sr + y * cr)
        };
        let tangent = |a: f32| {
            let (s, c) = a.sin_cos();
            let (x, y) = (-rx * s, ry * c);
            (x * cr - y * sr, x * sr + y * cr)
        };
        let p0 = at(a0);
        if self.open {
            self.pb.line_to(p0.0, p0.1);
        } else {
            self.move_to(p0.0, p0.1);
        }
        if sweep == 0.0 {
            return;
        }
        let n = (sweep.abs() / (PI / 2.0) - 1e-4).ceil().max(1.0) as usize;
        let d = sweep / n as f32;
        let k = 4.0 / 3.0 * (d / 4.0).tan();
        for i in 0..n {
            let ta = a0 + d * i as f32;
            let tb = if i + 1 == n { end } else { ta + d };
            let (pa, pb) = (at(ta), at(tb));
            let (da, db) = (tangent(ta), tangent(tb));
            self.pb.cubic_to(
                pa.0 + k * da.0,
                pa.1 + k * da.1,
                pb.0 - k * db.0,
                pb.1 - k * db.1,
                pb.0,
                pb.1,
            );
        }
    }

    /// A rectangle with corners rounded to radius `r`, as its own closed subpath.
    pub(crate) fn round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        self.move_to(x + r, y);
        self.line_to(x + w - r, y);
        self.arc(x + w - r, y + r, r, -PI / 2.0, 0.0, false);
        self.line_to(x + w, y + h - r);
        self.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0, false);
        self.line_to(x + r, y + h);
        self.arc(x + r, y + h - r, r, PI / 2.0, PI, false);
        self.line_to(x, y + r);
        self.arc(x + r, y + r, r, PI, PI * 1.5, false);
        self.close();
    }

    pub(crate) fn finish(self) -> Option<Path> {
        self.pb.finish()
    }
}

/// The end angle an arc really sweeps to: a sweep of a full turn or more draws one full
/// circle, and an end on the wrong side of the start wraps round in the arc's direction.
fn adjust_end_angle(a0: f32, a1: f32, ccw: bool) -> f32 {
    if !ccw && a1 - a0 >= TAU {
        a0 + TAU
    } else if ccw && a0 - a1 >= TAU {
        a0 - TAU
    } else if !ccw && a0 > a1 {
        a0 + (TAU - (a0 - a1) % TAU)
    } else if ccw && a0 < a1 {
        a0 - (TAU - (a1 - a0) % TAU)
    } else {
        a1
    }
}

#[derive(Clone)]
struct State {
    t: Transform,
    alpha: f32,
    blend: BlendMode,
    clip: Option<Mask>,
}

/// A drawing surface with canvas state.
pub(crate) struct Canvas<'a> {
    pub pix: &'a mut Pixmap,
    st: State,
    stack: Vec<State>,
}

impl<'a> Canvas<'a> {
    pub(crate) fn new(pix: &'a mut Pixmap) -> Self {
        Self {
            pix,
            st: State {
                t: Transform::identity(),
                alpha: 1.0,
                blend: BlendMode::SourceOver,
                clip: None,
            },
            stack: Vec::new(),
        }
    }

    pub(crate) fn save(&mut self) {
        self.stack.push(self.st.clone());
    }

    pub(crate) fn restore(&mut self) {
        if let Some(s) = self.stack.pop() {
            self.st = s;
        }
    }

    pub(crate) fn translate(&mut self, x: f32, y: f32) {
        self.st.t = self.st.t.pre_translate(x, y);
    }

    pub(crate) fn rotate(&mut self, a: f32) {
        self.st.t = self.st.t.pre_concat(Transform::from_rotate(a.to_degrees()));
    }

    pub(crate) fn scale(&mut self, sx: f32, sy: f32) {
        self.st.t = self.st.t.pre_scale(sx, sy);
    }

    pub(crate) fn set_transform(&mut self, t: Transform) {
        self.st.t = t;
    }

    pub(crate) fn set_alpha(&mut self, a: f32) {
        self.st.alpha = a;
    }

    pub(crate) fn set_blend(&mut self, b: BlendMode) {
        self.st.blend = b;
    }

    /// Intersects the clip with a path (non-zero rule), until the next restore.
    pub(crate) fn clip(&mut self, pen: Pen) {
        let Some(path) = pen.finish() else {
            return;
        };
        let t = self.st.t;
        match &mut self.st.clip {
            Some(m) => m.intersect_path(&path, FillRule::Winding, true, t),
            None => {
                let mut m = Mask::new(self.pix.width(), self.pix.height()).expect("clip mask");
                m.fill_path(&path, FillRule::Winding, true, t);
                self.st.clip = Some(m);
            }
        }
    }

    fn paint(&self, shader: Shader<'static>) -> Paint<'static> {
        let mut p = Paint {
            shader,
            blend_mode: self.st.blend,
            anti_alias: true,
            ..Paint::default()
        };
        if self.st.alpha < 1.0 {
            p.shader.apply_opacity(self.st.alpha);
        }
        p
    }

    /// The rectangle `x, y, w, h` with its edges moved to the nearest pixel boundaries, when the
    /// transform keeps edges upright (no rotation or skew). Straight edges then come out crisp,
    /// and shapes that meet share one pixel boundary with no seam of half-covered pixels
    /// between them. A side less than a pixel long keeps its place and size: rounding would
    /// make it vanish or thicken it several times over.
    pub(crate) fn snap(&self, x: f32, y: f32, w: f32, h: f32) -> [f32; 4] {
        let t = self.st.t;
        if t.kx != 0.0 || t.ky != 0.0 {
            return [x, y, w, h];
        }
        let axis = |p: f32, len: f32, scale: f32, shift: f32| {
            let (a, b) = (p * scale + shift, (p + len) * scale + shift);
            let (ra, rb) = (a.round(), b.round());
            if (b - a).abs() < 1.0 || ra == rb || scale == 0.0 {
                (p, len)
            } else {
                ((ra - shift) / scale, (rb - ra) / scale)
            }
        };
        let (x, w) = axis(x, w, t.sx, t.tx);
        let (y, h) = axis(y, h, t.sy, t.ty);
        [x, y, w, h]
    }

    /// Fills a rectangle, its edges on pixel boundaries (see [`snap`](Self::snap)). It goes
    /// through the path filler: the pixmap's own rectangle filler trips a debug assertion on a
    /// rectangle that covers parts of two neighbouring pixels and no whole pixel between them.
    pub(crate) fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        let [x, y, w, h] = self.snap(x, y, w, h);
        let Some(r) = Rect::from_xywh(x, y, w, h) else {
            return;
        };
        let paint = self.paint(Shader::SolidColor(c));
        self.pix.fill_path(
            &PathBuilder::from_rect(r),
            &paint,
            FillRule::Winding,
            self.st.t,
            self.st.clip.as_ref(),
        );
    }

    pub(crate) fn fill(&mut self, pen: Pen, c: Color, rule: FillRule) {
        self.fill_with(pen, Shader::SolidColor(c), rule);
    }

    pub(crate) fn fill_with(&mut self, pen: Pen, shader: Shader<'static>, rule: FillRule) {
        let Some(path) = pen.finish() else {
            return;
        };
        let paint = self.paint(shader);
        self.pix
            .fill_path(&path, &paint, rule, self.st.t, self.st.clip.as_ref());
    }

    pub(crate) fn stroke(&mut self, pen: Pen, c: Color, width: f32, cap: LineCap, join: LineJoin) {
        let Some(path) = pen.finish() else {
            return;
        };
        let paint = self.paint(Shader::SolidColor(c));
        let stroke = Stroke {
            width,
            line_cap: cap,
            line_join: join,
            ..Stroke::default()
        };
        self.pix
            .stroke_path(&path, &paint, &stroke, self.st.t, self.st.clip.as_ref());
    }
}
