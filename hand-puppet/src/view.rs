//! Draws the puppet as it is at a moment.

use crate::camera::{ABOVE, Camera, Framing, LOOKS_AT};
use crate::glove::{Cage, Surface, SurfacePoint, Topology};
use crate::hand::{LEFT, RIGHT};
use crate::ink::{Contour, Drawing, Marks, dress_pattern, toon_pattern};
use crate::math::vec3;
use crate::props::{Easel, Faces};
use crate::puppet::Puppet;
use crate::raster::{Body, Facet, Palette, Picture, Rgb};
use crate::rig::Rig;
use crate::skin::{CLASSIC, Skin};
use crate::style::Style;

/// How wide the outline is, in metres, and the least it is in pixels.
const LINE: f32 = 0.00118;
const THINNEST_LINE: f32 = 1.6;
/// How many times as wide it is on the toon glove.
const TOON_LINE: f32 = 1.55;
/// How bright its lining is, which is only seen deep in the cuff, beside that of the dress glove.
const TOON_LINING: f32 = 0.47;
/// How long the cuff is, in metres.
const CUFF: f32 = 0.05;
/// How far to each side of the middle and how far up the acts reach, in metres. What the stage says
/// comes on top of that.
const BESIDE: f32 = 0.193;
const UPWARD: f32 = 0.166;
/// What becomes of white cloth in the dark.
const DARK: Rgb = [0.36, 0.33, 0.28];

/// Which part of the world is in the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// In pixels.
    pub width: usize,
    pub height: usize,
    /// The middle of the picture, in metres. Beside a hand that is alone it is where that hangs.
    pub middle: [f32; 2],
    /// Half the height of the picture, in metres.
    pub half_height: f32,
}

/// Everything that is needed to draw and does not change from frame to frame, and the picture.
pub struct View {
    surface: Surface,
    cage: Cage,
    marks: Marks,
    contour: Contour,
    cloths: [Vec<SurfacePoint>; 2],
    drawing: Drawing,
    facets: Vec<Facet>,
    picture: Picture,
    /// What the hands wear.
    pub skin: Skin,
}

impl View {
    /// `style` is the glove of the puppets that it draws.
    pub fn new(style: Style) -> Self {
        let topology = Topology::new(style);
        let mut cage = Cage::new(&topology);
        let surface = Surface::new(&topology, &cage);
        let rig = Rig::new(style);
        let marks = match style {
            Style::Dress => dress_pattern(&topology, &surface, &mut cage, &rig),
            Style::Toon => toon_pattern(&topology, &surface, &mut cage, &rig),
        };
        Self {
            surface,
            cage,
            marks,
            contour: Contour::new(style),
            cloths: [Vec::new(), Vec::new()],
            drawing: Drawing::default(),
            facets: Vec::new(),
            picture: Picture::new(style, 1, 1),
            skin: CLASSIC,
        }
    }

    /// Draws the hands and what they hold, on nothing.
    pub fn draw(&mut self, puppet: &Puppet, window: &Window) -> &Picture {
        let stage = &puppet.stage;
        let aspect = window.width as f32 / window.height as f32;
        let [across, up] = window.middle;
        // Only what the window does not show anyway makes the picture smaller.
        let lacks = |room: f32, shown: f32, reached: f32| room - (shown - reached).max(0.0);
        let above = lacks(stage.above.now, up + window.half_height, UPWARD).max(0.0) * 0.5;
        let beside = lacks(stage.beside.now, window.half_height * aspect, BESIDE).max(0.0);
        let half_height = window.half_height + above.max(beside / aspect);
        let line = LINE * window.height as f32 * 0.5 / half_height;
        let mut camera = Camera::new(&Framing {
            width: window.width,
            height: window.height,
            at: LOOKS_AT,
            aside: [stage.across.now + across, up + above - LOOKS_AT.y],
            half_height,
            yaw: stage.yaw.now,
            pitch: ABOVE + stage.pitch.now,
            line: line.max(THINNEST_LINE) * puppet.style.pick(1.0, TOON_LINE),
        });
        let lead = &puppet.hands[puppet.lead];
        if lead.swing.flat != 0.0 {
            let cuff = lead.forearm();
            let foot = cuff.at + cuff.z * CUFF;
            camera.flatten(
                lead.swing.flat,
                vec3(foot.x * lead.mirror(), foot.y, foot.z),
            );
        }
        let mut palette = lit(&self.skin.palette, puppet.light.now);
        if puppet.style == Style::Toon {
            palette.lining = palette.lining.map(|v| v * TOON_LINING);
        }
        let paper = Palette {
            cloth: CLASSIC.palette.cloth,
            ..self.skin.palette
        };
        let paper = lit(&paper, puppet.light.now);
        self.drawing.samples.clear();
        self.picture.clear(window.width, window.height);
        for h in [LEFT, RIGHT] {
            let hand = &puppet.hands[h];
            let side = hand.mirror();
            self.cage.drape_for(&hand.bones, side, camera.eye);
            if hand.meeting.sink > 0.0 {
                self.cage.press_flat(side);
            }
            if !in_sight(&self.cage, &camera) {
                continue;
            }
            let cloth = &mut self.cloths[h];
            self.surface
                .lay(self.cage.points(), side, camera.eye, cloth);
            let mut groove = self
                .marks
                .draw(&self.cage, cloth, &camera, &mut self.drawing);
            let drawing = &mut self.drawing;
            self.contour
                .draw(&self.surface, cloth, &camera, h, groove.as_mut(), drawing);
            if let Some(groove) = &groove {
                groove.draw(camera.line, drawing);
            }
            self.picture
                .cloth(&self.surface, cloth, &camera, h, side, &palette);
        }
        self.facets.clear();
        let mut easel = Easel {
            camera: &camera,
            palette: &paper,
            faces: Faces::Picture(&mut self.facets),
            body: Body::Decoration,
            drawing: &mut self.drawing,
        };
        puppet.decorations.draw(&mut easel, puppet);
        let covered = [LEFT, RIGHT].map(|h| puppet.decorations.covers_tip(h));
        puppet.props.draw(&mut easel, &puppet.hands, covered);
        self.picture.facets(&self.facets);
        match puppet.style {
            Style::Dress => {
                self.picture.shell(&camera, &palette);
                self.picture.seams(camera.line, &palette);
            }
            Style::Toon => {
                self.picture.seams(camera.line, &palette);
                self.picture.fill_slits(camera.line, &palette);
            }
        }
        self.picture.ink(&self.drawing, camera.line, &palette);
        &self.picture
    }
}

impl View {
    /// Fades the lower edge of what was drawn last, `part` of its height, and gives the picture.
    pub fn fade_below(&mut self, part: f32) -> &Picture {
        let rows = (self.picture.height as f32 * part).round() as usize;
        self.picture.fade_below(rows);
        &self.picture
    }
}

/// The cloth gets darker with the light in the room.
fn lit(palette: &Palette, light: f32) -> Palette {
    let mut out = *palette;
    if light < 0.0 {
        for (c, dark) in out.cloth.iter_mut().zip(DARK) {
            *c *= 1.0 + light * dark;
        }
    }
    out
}

/// Whether anything of a hand is in the picture.
fn in_sight(cage: &Cage, camera: &Camera) -> bool {
    let half = [camera.width as f32 * 0.5, camera.height as f32 * 0.5];
    let mut low = [f32::MAX; 2];
    let mut high = [f32::MIN; 2];
    for p in cage.points() {
        let seen = camera.see(vec3(p[0], p[1], p[2]));
        for (k, v) in [seen.x, seen.y].into_iter().enumerate() {
            low[k] = low[k].min(v);
            high[k] = high[k].max(v);
        }
    }
    let line = camera.line;
    (0..2).all(|k| low[k] < half[k] + line && high[k] > -half[k] - line)
}
