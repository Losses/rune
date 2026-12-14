//! 1:1 CPU state simulation port of `HEAD:visualizer/scenes/growth/{state.wgsl,update.wgsl,layers.wgsl}`.

use std::f32::consts::{FRAC_PI_2, TAU};

use crate::scene::rv::{UpdateContext, V3, fract, rv_linear_to_oklab, rv_noise, rv_unit, v2, v3};

const CELL: V3 = V3(1.6, 0.9, 1.6);
const FILL_LAYERS: usize = 256;
const FILL_GIRTH: (f32, f32) = (0.55, 1.35);
const MAX_TABLE_LAYERS: usize = 128;

#[derive(Clone, Copy, Default)]
struct Theme {
    haze_up: V3,
    haze_down: V3,
    glow: V3,
    pale: V3,
    mid: V3,
    dark: V3,
    odd: V3,
    key: V3,
    sky_up: V3,
    sky_down: V3,
    rod: V3,
    dust: V3,
    sun: V3,
}

pub struct GrowthState {
    cam_pos: V3,
    roll: f32,
    look: V3,
    lens: f32,
    fov: f32,
    deep: f32,
    focus: f32,
    top: f32,
    top_to: f32,
    since_beat: f32,
    kick: f32,
    below: f32,
    dist: f32,
    tilt: f32,
    azimuth: f32,
    spin: f32,
    cuts: u32,
    view: u32,
    top_prev: f32,
    rod: f32,
    per_beat: f32,
    cam_top: f32,
    cam_rise: f32,
    aim: f32,
    fills: [f32; FILL_LAYERS],
    theme: Theme,
    first_layer: f32,
    layer_count: usize,
    layer_table: Vec<f32>,
}

impl Default for GrowthState {
    fn default() -> Self {
        Self {
            cam_pos: V3::ZERO,
            roll: 0.0,
            look: V3::ZERO,
            lens: 1.0,
            fov: 1.0,
            deep: 0.0,
            focus: 10.0,
            top: 40.0,
            top_to: 40.0,
            since_beat: 0.0,
            kick: 0.0,
            below: 14.0,
            dist: 12.0,
            tilt: 0.0,
            azimuth: 0.0,
            spin: 0.05,
            cuts: 0,
            view: 0,
            top_prev: 40.0,
            rod: 0.0,
            per_beat: 1.0,
            cam_top: 40.0,
            cam_rise: 0.0,
            aim: 4.0,
            fills: [0.65; FILL_LAYERS],
            theme: Theme::default(),
            first_layer: 0.0,
            layer_count: 0,
            layer_table: Vec::new(),
        }
    }
}

// Inputs order from growth/scene.toml:
const IN_BEAT: usize = 0;
const IN_TICK: usize = 1;
const IN_BAR_LINE: usize = 2;
const IN_TEMPO: usize = 3;
const IN_LOCKED: usize = 4;
const IN_DRIVE: usize = 5;
const IN_KICK: usize = 6;
const IN_AUDIBLE: usize = 7;
const IN_FILL: usize = 8;
const IN_ROD: usize = 9;

// Params order from growth/scene.toml (all 1-float):
const PM_HITS: usize = 0;
const PM_KICK_DECAY: usize = 1;
const PM_GLOW: usize = 2;
const PM_ZOOM: usize = 3;
const PM_GROW: usize = 4;
const PM_BAR_BOOST: usize = 5;
const PM_SNAP: usize = 6;
const PM_GIRTH: usize = 10;
const PM_VARY: usize = 11;
const PM_DENSITY: usize = 13;
const PM_KEEP_BELOW: usize = 17;
const PM_LIGHT: usize = 18;
const PM_PLAYER_COLOUR: usize = 23;
const PM_CHROMA: usize = 24;
const PM_EXPOSURE: usize = 30;

#[inline]
fn inp(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.inputs.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn prm(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.params.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn mix_v3(a: V3, b: V3, t: f32) -> V3 {
    a + (b - a) * t
}

#[inline]
fn hash3(p: V3) -> f32 {
    let mut p3 = v3(
        fract(p.0 * 0.1031),
        fract(p.1 * 0.1031),
        fract(p.2 * 0.1031),
    );
    let d = p3.dot(v3(p3.2 + 31.32, p3.1 + 31.32, p3.0 + 31.32));
    p3 += V3::splat(d);
    fract((p3.0 + p3.1) * p3.2)
}

#[allow(clippy::excessive_precision)]
fn oklch(lightness: f32, chroma: f32, hue: f32) -> V3 {
    let a = chroma * hue.cos();
    let b = chroma * hue.sin();
    let l = (lightness + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (lightness - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (lightness - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    v3(
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    )
    .max(V3::ZERO)
}

fn rehue(c: V3, hue: f32, most: f32) -> V3 {
    let lab = rv_linear_to_oklab(c);
    oklch(lab.0, v2(lab.1, lab.2).length().min(most), hue)
}

fn theme_of(m: f32) -> Theme {
    if m < 0.5 {
        Theme {
            haze_up: v3(0.05, 0.07, 0.11),
            haze_down: v3(0.2, 0.17, 0.15),
            glow: v3(0.9, 0.55, 0.28),
            pale: v3(0.42, 0.41, 0.39),
            mid: v3(0.36, 0.355, 0.345),
            dark: v3(0.26, 0.255, 0.25),
            odd: v3(0.46, 0.44, 0.41),
            key: v3(3.4, 2.7, 1.9),
            sky_up: v3(0.1, 0.13, 0.19),
            sky_down: v3(0.16, 0.12, 0.09),
            rod: v3(2.0, 1.6, 1.1),
            dust: v3(0.05, 0.045, 0.04),
            sun: v3(0.78, 0.3, 0.45).normalize(),
        }
    } else if m < 1.5 {
        Theme {
            haze_up: v3(0.1, 0.14, 0.22),
            haze_down: v3(0.32, 0.35, 0.39),
            glow: v3(0.5, 0.5, 0.45),
            pale: v3(0.42, 0.41, 0.39),
            mid: v3(0.36, 0.355, 0.345),
            dark: v3(0.26, 0.255, 0.25),
            odd: v3(0.46, 0.44, 0.41),
            key: v3(3.0, 2.95, 2.8),
            sky_up: v3(0.17, 0.19, 0.23),
            sky_down: v3(0.17, 0.16, 0.15),
            rod: v3(2.0, 1.95, 1.85),
            dust: v3(0.06, 0.06, 0.06),
            sun: v3(0.3, 0.9, 0.3).normalize(),
        }
    } else {
        Theme {
            haze_up: v3(0.015, 0.025, 0.06),
            haze_down: v3(0.09, 0.1, 0.17),
            glow: v3(0.08, 0.08, 0.15),
            pale: v3(0.42, 0.41, 0.39),
            mid: v3(0.36, 0.355, 0.345),
            dark: v3(0.26, 0.255, 0.25),
            odd: v3(0.46, 0.44, 0.41),
            key: v3(0.22, 0.28, 0.45),
            sky_up: v3(0.11, 0.15, 0.27),
            sky_down: v3(0.02, 0.025, 0.04),
            rod: v3(3.0, 2.0, 1.1),
            dust: v3(0.02, 0.02, 0.03),
            sun: v3(-0.6, 0.12, 0.5).normalize(),
        }
    }
}

fn theme_exposure(m: f32) -> f32 {
    if (m - 1.0).abs() < 0.5 {
        -0.2
    } else if (m - 2.0).abs() < 0.5 {
        0.6
    } else {
        0.0
    }
}

#[inline]
fn fill_slot(y: f32) -> usize {
    (y as i32).rem_euclid(FILL_LAYERS as i32) as usize
}

#[inline]
fn fill_count(fill: f32) -> f32 {
    mix(0.15, 1.3, fill)
}

impl GrowthState {
    fn random(ctx: &UpdateContext, n: u32) -> f32 {
        rv_unit(ctx.frame.seed.wrapping_mul(2654435761).wrapping_add(n))
    }

    fn song_random(ctx: &UpdateContext, n: u32) -> f32 {
        rv_unit(ctx.frame.song_seed.wrapping_mul(2654435761).wrapping_add(n))
    }

    fn looks_now(ctx: &UpdateContext) -> V3 {
        let light = prm(ctx, PM_LIGHT) as u32;
        if light > 0 {
            let pinned = (light - 1) as f32;
            return v3(pinned, pinned, 1.0);
        }
        v3(ctx.look.prev as f32, ctx.look.to as f32, ctx.look.mix)
    }

    fn set_theme(&mut self, ctx: &UpdateContext) {
        let now = Self::looks_now(ctx);
        let a = theme_of(now.0);
        let b = theme_of(now.1);
        let k = now.2;
        let mut th = Theme {
            haze_up: mix_v3(a.haze_up, b.haze_up, k),
            haze_down: mix_v3(a.haze_down, b.haze_down, k),
            glow: mix_v3(a.glow, b.glow, k),
            pale: mix_v3(a.pale, b.pale, k),
            mid: mix_v3(a.mid, b.mid, k),
            dark: mix_v3(a.dark, b.dark, k),
            odd: mix_v3(a.odd, b.odd, k),
            key: mix_v3(a.key, b.key, k),
            sky_up: mix_v3(a.sky_up, b.sky_up, k),
            sky_down: mix_v3(a.sky_down, b.sky_down, k),
            rod: mix_v3(a.rod, b.rod, k),
            dust: mix_v3(a.dust, b.dust, k),
            sun: mix_v3(a.sun, b.sun, k).normalize(),
        };

        if prm(ctx, PM_PLAYER_COLOUR) > 0.5 && ctx.frame.accent.3 > 0.5 {
            let lab = rv_linear_to_oklab(ctx.frame.accent.xyz());
            let h = lab.2.atan2(lab.1);
            let most = 0.12 * prm(ctx, PM_CHROMA);
            let diff = (1.0 - h).sin().atan2((1.0 - h).cos());
            let sign_diff = if diff > 0.0 {
                1.0
            } else if diff < 0.0 {
                -1.0
            } else {
                0.0
            };
            let warm = h + 0.15 * sign_diff;
            let cool = 2.0 * h - warm;
            th = Theme {
                haze_up: rehue(th.haze_up, cool, most),
                haze_down: rehue(th.haze_down, cool, most),
                glow: rehue(th.glow, warm, most),
                pale: rehue(th.pale, h, most),
                mid: rehue(th.mid, h, most),
                dark: rehue(th.dark, h, most),
                odd: rehue(th.odd, warm, most),
                key: rehue(th.key, warm, most),
                sky_up: rehue(th.sky_up, cool, most),
                sky_down: rehue(th.sky_down, cool, most),
                rod: rehue(th.rod, warm, most),
                dust: rehue(th.dust, h, most),
                sun: th.sun,
            };
        }
        self.theme = th;
    }

    fn choose_view(&mut self, ctx: &UpdateContext) {
        let v = ctx.shot.index;
        let side = if Self::random(ctx, 5) < 0.5 {
            -1.0
        } else {
            1.0
        };
        let girth = prm(ctx, PM_GIRTH);
        self.fov = 1.0;
        self.deep = 0.0;
        if v == 2 {
            self.below = 18.0;
            self.dist = 12.0 + 2.4 * girth;
            self.aim = 6.0;
            self.spin = 0.03 * side;
        } else if v == 1 {
            self.below = 10.0;
            self.dist = 8.0 + 1.6 * girth;
            self.aim = 2.0;
            self.spin = 0.04 * side;
        } else if v == 3 {
            self.below = -7.0;
            self.dist = 12.0 + 2.2 * girth;
            self.aim = 6.0;
            self.spin = 0.01 * side;
            self.azimuth = ((self.azimuth / FRAC_PI_2).floor() + 0.5) * FRAC_PI_2;
            self.deep = 45.0;
        } else if v == 4 {
            self.below = 4.0;
            self.dist = 7.0 + girth;
            self.aim = 1.0;
            self.spin = 0.05 * side;
        } else if v == 5 {
            self.below = 7.0;
            self.dist = 6.0 + 1.2 * girth;
            self.aim = 0.0;
            self.spin = 0.05 * side;
        } else if v == 6 {
            self.below = 1.5;
            self.dist = 3.0 + 0.8 * girth;
            self.aim = 1.5;
            self.spin = 0.05 * side;
            self.fov = 0.6;
        } else if v == 7 {
            self.below = -16.0;
            self.dist = 20.0 + 3.0 * girth;
            self.aim = 10.0;
            self.spin = 0.02 * side;
            self.deep = 60.0;
        } else {
            self.below = 14.0;
            self.dist = 10.0 + 2.0 * girth;
            self.aim = 4.0;
            self.spin = 0.05 * side;
        }
        if ctx.shot.fill > 0 {
            self.azimuth += 2.2 * side;
        }
        self.view = v;
        self.tilt = ctx.shot.roll;
        self.cuts = ctx.shot.cuts;
    }

    fn remember_fill(&mut self, below: f32, above: f32, fill: f32) {
        let first = (below / CELL.1 - 0.5).floor() + 1.0;
        let last = (above / CELL.1 - 0.5)
            .floor()
            .min(first + FILL_LAYERS as f32 - 1.0);
        let mut y = first;
        while y <= last {
            self.fills[fill_slot(y)] = fill;
            y += 1.0;
        }
    }

    fn layer_girth(&self, ctx: &UpdateContext, layer_y: f32) -> f32 {
        let y = (layer_y + 0.5) * CELL.1;
        let slow = rv_noise(v2(y * 0.02, 1.3));
        let layer = hash3(v3(0.0, (y / CELL.1).floor(), 41.0));
        let own = mix(0.25, 1.6, layer.powf(1.3));
        let full = mix(
            FILL_GIRTH.0,
            FILL_GIRTH.1,
            self.fills[fill_slot((y / CELL.1).floor())],
        );
        prm(ctx, PM_GIRTH) * (1.0 + 0.4 * slow) * mix(1.0, own, prm(ctx, PM_VARY)) * full + 1.0
    }

    fn build_layers_table(&mut self, ctx: &UpdateContext) {
        let kept_from =
            (self.cam_pos.1 - prm(ctx, PM_KEEP_BELOW)).min(self.top - self.deep.max(4.0));
        let first = (kept_from / CELL.1).floor() - 2.0;
        let last = ((self.top + 1.0) / CELL.1).ceil() + 2.0;
        let count = ((last - first + 1.0).max(1.0) as usize).min(MAX_TABLE_LAYERS);
        self.first_layer = first;
        self.layer_count = count;
        self.layer_table.clear();
        self.layer_table.reserve(count * 24);
        let density = prm(ctx, PM_DENSITY);

        for idx in 0..count {
            let y = first + idx as f32;
            let r_max = self.layer_girth(ctx, y);
            let fill_val = self.fills[fill_slot(y)];
            let fc = fill_count(fill_val);
            let thresh = (density * fc).min(1.0);
            let mut active = [[0.0f32; 4]; 5];
            let mut active_count = 0usize;
            for k in 0..5 {
                let id = v3(0.0, y, k as f32);
                if hash3(id + V3::splat(0.5)) <= thresh {
                    let n = 1.0 + (hash3(id + V3::splat(1.5)).powf(1.4) * 4.0).floor();
                    let room = (r_max / CELL.0 - n * 0.5).max(0.0);
                    let cx =
                        ((hash3(id + V3::splat(3.5)) * 2.0 - 1.0) * room - n * 0.5 + 0.5).floor();
                    let cy =
                        ((hash3(id + V3::splat(4.5)) * 2.0 - 1.0) * room - n * 0.5 + 0.5).floor();
                    active[active_count] = [cx, cy, n, k as f32];
                    active_count += 1;
                }
            }
            self.layer_table.extend_from_slice(&[
                r_max,
                fc,
                r_max * 1.4 + 2.0,
                active_count as f32,
            ]);
            for sq in &active {
                self.layer_table.extend_from_slice(sq);
            }
        }
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let dt = ctx.dt();
        if ctx.frame.first {
            self.top = 40.0;
            self.top_to = 40.0;
            self.lens = 1.0;
            self.per_beat = prm(ctx, PM_GROW);
            self.fills.fill(0.65);
            self.azimuth = Self::song_random(ctx, 4) * TAU + ctx.frame.song * 0.024;
            self.choose_view(ctx);
            self.cam_top = self.top;
            self.cam_rise = 0.0;
            self.top_prev = self.top;
        }

        let beat = inp(ctx, IN_BEAT) > 0.5;
        let onset = beat && inp(ctx, IN_TICK) < 0.5;
        let kin = (if beat { ctx.music.beat_weight() } else { 0.0 })
            .max(prm(ctx, PM_HITS) * inp(ctx, IN_KICK) * inp(ctx, IN_LOCKED));
        self.kick = (self.kick * (-dt / prm(ctx, PM_KICK_DECAY).max(1e-3)).exp()).max(kin);

        let pace = (inp(ctx, IN_TEMPO) / 90.0).clamp(0.25, 3.0);
        self.per_beat = prm(ctx, PM_GROW) * pace * (0.7 + 0.6 * inp(ctx, IN_DRIVE));

        let tick = inp(ctx, IN_TICK) > 0.5;
        if tick || (onset && self.since_beat > 0.5 / pace) {
            let beats = if tick { ctx.music.beats.max(1) } else { 1 };
            let bars = if tick && inp(ctx, IN_BAR_LINE) > 0.5 {
                ctx.music.bars.clamp(1, beats)
            } else {
                0
            };
            // Round per hit: crossing multiple beats in one frame should add
            // the same layers as stepping them separately.
            let layers = |boost: f32| (self.per_beat * boost).round().max(1.0);
            let step =
                (beats - bars) as f32 * layers(1.0) + bars as f32 * layers(prm(ctx, PM_BAR_BOOST));
            self.top_prev = self.top_to;
            self.top_to += step * CELL.1;
            self.remember_fill(self.top_prev, self.top_to, inp(ctx, IN_FILL));
            self.since_beat = 0.0;
        }
        self.since_beat += dt;
        self.top += (self.top_to - self.top) * (1.0 - (-dt / prm(ctx, PM_SNAP).max(0.01)).exp());

        self.rod = inp(ctx, IN_ROD);

        if ctx.shot.cuts != self.cuts {
            self.choose_view(ctx);
        }
        self.set_theme(ctx);

        self.azimuth += dt * self.spin * (0.6 + 0.4 * pace) * inp(ctx, IN_AUDIBLE);

        let a = self.azimuth;
        let w = 2.0 / prm(ctx, PM_FOLLOW_PARAM).max(0.1);
        let offset = self.cam_top - self.top;
        let slope = self.cam_rise + w * offset;
        let decay = (-w * dt).exp();
        self.cam_top = self.top + (offset + slope * dt) * decay;
        self.cam_rise = (self.cam_rise - w * slope * dt) * decay;
        let out_vec = v2(a.cos(), a.sin());
        self.cam_pos = v3(
            out_vec.0 * self.dist,
            self.cam_top - self.below,
            out_vec.1 * self.dist,
        );
        self.look = v3(
            out_vec.0 * self.dist * 0.1,
            self.cam_top - self.aim,
            out_vec.1 * self.dist * 0.1,
        );
        self.roll = self.tilt;
        self.lens = self.fov * (1.0 - prm(ctx, PM_ZOOM) * self.kick);
        self.focus = if self.view <= 2 {
            self.dist * 0.85
        } else {
            (self.look - self.cam_pos).length()
        };

        let now = Self::looks_now(ctx);
        let dim = mix(theme_exposure(now.0), theme_exposure(now.1), now.2);
        if ctx.post.len() > 1 {
            ctx.post[1] = prm(ctx, PM_GLOW);
            ctx.post[0] = prm(ctx, PM_EXPOSURE) + dim;
        }

        self.build_layers_table(ctx);
        self.to_state_vec()
    }

    fn to_state_vec(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(72 + FILL_LAYERS + self.layer_table.len());
        // 0..20: camera & scalars
        out.extend_from_slice(&[
            self.cam_pos.0,
            self.cam_pos.1,
            self.cam_pos.2,
            self.roll,
            self.look.0,
            self.look.1,
            self.look.2,
            self.lens,
            self.fov,
            self.deep,
            self.focus,
            self.top,
            self.top_to,
            self.since_beat,
            self.azimuth,
            self.top_prev,
            self.rod,
            self.first_layer,
            self.layer_count as f32,
            0.0,
        ]);
        // 20..72: Theme (13 * vec4 = 52 floats)
        let push_v3 = |out: &mut Vec<f32>, v: V3| {
            out.extend_from_slice(&[v.0, v.1, v.2, 0.0]);
        };
        push_v3(&mut out, self.theme.haze_up);
        push_v3(&mut out, self.theme.haze_down);
        push_v3(&mut out, self.theme.glow);
        push_v3(&mut out, self.theme.pale);
        push_v3(&mut out, self.theme.mid);
        push_v3(&mut out, self.theme.dark);
        push_v3(&mut out, self.theme.odd);
        push_v3(&mut out, self.theme.key);
        push_v3(&mut out, self.theme.sky_up);
        push_v3(&mut out, self.theme.sky_down);
        push_v3(&mut out, self.theme.rod);
        push_v3(&mut out, self.theme.dust);
        push_v3(&mut out, self.theme.sun);
        // 72..328: fills[0..256]
        out.extend_from_slice(&self.fills);
        // 328..: layer_table (24 floats per layer)
        out.extend_from_slice(&self.layer_table);
        out
    }
}

const PM_FOLLOW_PARAM: usize = 16;

#[cfg(test)]
mod tests {
    use crate::builtin;
    use crate::rhythm::Rhythm;
    use crate::scene::{DeviceTier, FrameInput, Scene};
    use std::time::Instant;

    #[test]
    fn a_skipped_frame_grows_the_downbeat_and_the_following_beat() {
        let play = |beats: &[f64]| {
            let b = builtin::find("Growth").unwrap();
            let mut scene = Scene::load_from(b.source, 48000).unwrap();
            let mut height = 0.0;
            for &beat in beats {
                let chart = crate::ChartState {
                    beat,
                    bpm: 120.0,
                    bar: beat / 4.0,
                    beats_per_bar: 4.0,
                    ..Default::default()
                };
                let step = scene.step(
                    &FrameInput {
                        time: beat * 0.5,
                        rhythm: &crate::chart::trusted_rhythm(Rhythm::default(), Some(&chart)),
                        chart: Some(&chart),
                        song: (beat * 0.5, true),
                        song_chart: None,
                        song_seed: Some(1),
                        accent: None,
                        resolution: [320.0, 180.0],
                        covers_count: 0,
                        wall: Instant::now(),
                        local_time: None,
                        cover_bytes: None,
                        tier: DeviceTier::T0,
                    },
                    1.0,
                );
                height = step.state[12]; // Target height before the camera catches up.
            }
            height
        };
        let separate = play(&[3.9, 4.1, 5.1]);
        assert!(separate > play(&[3.9, 4.1]));
        assert!((separate - play(&[3.9, 5.1])).abs() < 1e-4);
    }

    #[test]
    fn growth_manifest_and_120_frames() {
        let b = builtin::find("Growth").expect("Growth scene");
        let mut scene = Scene::load_from(b.source, 48000).unwrap();
        let rhythm = Rhythm::default();
        let mut last_state = Vec::new();

        for i in 0..120 {
            let t = i as f64 / 60.0;
            let step = scene.step(
                &FrameInput {
                    time: t,
                    rhythm: &rhythm,
                    chart: None,
                    song: (t, true),
                    song_chart: None,
                    song_seed: Some(0x1234_5678),
                    accent: Some([0.3, 0.6, 0.9]),
                    resolution: [1280.0, 720.0],
                    covers_count: 0,
                    wall: Instant::now(),
                    local_time: None,
                    cover_bytes: None,
                    tier: DeviceTier::T3,
                },
                1.0,
            );
            assert_eq!(step.params.len(), 31, "unexpected growth param float count");
            assert!(step.state.len() >= 328 && step.state.len() <= 64_512);
            assert!(
                step.state.iter().all(|v| v.is_finite()),
                "frame {i} non-finite"
            );
            if i == 119 {
                last_state = step.state;
            }
        }
        assert!(last_state.iter().any(|&v| v != 0.0));

        // Verify compacted layer table layout: 328 + layer_count * 24.
        let first_layer = last_state[17];
        let layer_count = last_state[18].round() as usize;
        assert_eq!(last_state.len(), 328 + layer_count * 24);
        for slot in 0..layer_count {
            let base = 328 + slot * 24;
            let r_max = last_state[base];
            let fc = last_state[base + 1];
            let bound = last_state[base + 2];
            let active_count = last_state[base + 3].round() as usize;
            let y = first_layer + slot as f32;
            let fill_val = last_state[72 + super::fill_slot(y)];
            assert!((fc - super::fill_count(fill_val)).abs() < 1e-6);
            assert!((bound - (r_max * 1.4 + 2.0)).abs() < 1e-5);
            assert!(active_count <= 5);
            let mut prev_k = -1.0f32;
            for idx in 0..active_count {
                let sq = &last_state[base + 4 + idx * 4..base + 4 + (idx + 1) * 4];
                assert!(sq[2] >= 1.0 && sq[2] <= 5.0);
                assert!(sq[3] > prev_k && sq[3] <= 4.0);
                prev_k = sq[3];
            }
            for idx in active_count..5 {
                let sq = &last_state[base + 4 + idx * 4..base + 4 + (idx + 1) * 4];
                assert_eq!(sq, &[0.0, 0.0, 0.0, 0.0]);
            }
        }
    }
}
