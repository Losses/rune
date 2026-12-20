#![forbid(unsafe_code)]
//! Hardware 3D rasterized Emoji Tunnel scene pipeline.
//!
//! Renders Emoji Tunnel into a 2-attachment `RGBA16F` + `RGBA16F` + `DEPTH24`
//! MRT target (`rest` in attachment 0, ungraded `emoji` in attachment 1) with
//! strict opaque-first draw order:
//! - Pass 1a: Near opaque `BADGE` hex prisms and `FLAKE` boxes (`dist + bound <= 55.0`),
//!   sorted front-to-back, `DepthTest::Less`, `DepthWrite::Enabled`, `CullFace::Back`,
//!   zero `discard`.
//! - Pass 1b: Infinite tunnel `backdrop` at `z_ndc = 1.0` with `DepthTest::LessEqual`,
//!   `DepthWrite::Disabled` so Early-Z skips all pixels covered by Pass 1a.
//! - Pass 1c: Far-fogged `BADGE` and `FLAKE` solids (`55.0 < dist < 95.0`), sorted
//!   back-to-front, `BlendMode::Alpha`, zero `discard`.
//! - Pass 1d: Flat `EMOJI` cards (one 2-triangle quad per instance, the burst close-up
//!   included), one draw sorted far to near, `DepthTest::Less`, `DepthWrite::Enabled`,
//!   `CullFace::Disabled`, `BlendMode::Alpha` across both MRT attachments
//!   (`outRest = (0,0,0,k)`, `outEmoji = (lit, k)`). Texels with `k < 0.004` are
//!   discarded, so transparent card area writes neither colour nor depth.
//! - Pass 1e: Additive `SPARK` and `LIGHT` screen-aligned billboards with
//!   `DepthTest::Less`, `DepthWrite::Disabled`, `BlendMode::Additive`, zero `discard`.
//! - Pass 2: Fullscreen `resolve` / `resolve_lite` grading `rest` via `grade()`
//!   and adding ungraded `emoji` before `rvFinishScene` + tier-aware bloom/post.

use std::f32::consts::{PI, SQRT_2, TAU};

use anyhow::Result;
use visualizer::DeviceTier;

use crate::fbo::{TextureFormat, TextureSampling};
use crate::mesh::{
    BlendMode, CullFace, DepthTest, DepthWrite, GlMeshCtx, InstanceBuffer, RenderPass3d,
    RenderState, StaticMesh, VertexAttrib,
};
use crate::renderer::{GlOps, ProgramId, RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

const ITEMS: usize = 193;
const MIN_STATE_LEN: usize = 3992;

const POS_OFFSET: usize = 132;
const RX_OFFSET: usize = 904;
const RY_OFFSET: usize = 1676;
const RZ_OFFSET: usize = 2448;
const SCR_OFFSET: usize = 3220;

const BADGE_THICK: f32 = 0.12;
const FLAKE_THICK: f32 = 0.08;

/// Maximum local-space radius of a unit hex prism (`circumradius = 2/sqrt(3)`, `z = 0.12`).
const BADGE_BOUND_R: f32 = 1.161;
/// Maximum local-space radius of a unit flake box (`[-1, 1]^2 x [-0.08, 0.08]`).
const FLAKE_BOUND_R: f32 = 1.417;
/// Max local radius of the unit card quad `[-1, 1]^2`.
const EMOJI_BOUND_R: f32 = SQRT_2;

/// Index of the burst close-up in the state arrays (`visualizer` builtin_states `HERO`).
const HERO: usize = 192;
const _: () = assert!(HERO + 1 == ITEMS);
/// `aInstRy.w = pop + HERO_FLAG * is_hero`; `emoji.vert` decodes `>= 1.5` as the hero.
const HERO_FLAG: f32 = 2.0;
/// A non-hero emoji at or inside this camera depth is fully faded out (CPU `EMOJI_NEAR_FADE`).
const EMOJI_NEAR_FADE: f32 = 1.2;
/// Mip chain cap of the 2048^2 atlas with 256 px cells (GLSL `ET_MAX_LOD`).
pub(crate) const EMOJI_ATLAS_MAX_LOD: i32 = 3;
/// Brightness gain of the four-point sparkle stars.
const SPARK_GAIN: f32 = 1.0;

const FAR_FOG_START: f32 = 55.0;
const FAR_FOG_END: f32 = 95.0;
const ET_Z_NEAR: f32 = 0.05;

const VERTEX_POS_NORM_STRIDE: i32 = 24;
const VERTEX_POS_NORM: &[VertexAttrib] = &[
    VertexAttrib {
        location: 0,
        components: 3,
        offset_bytes: 0,
    },
    VertexAttrib {
        location: 1,
        components: 3,
        offset_bytes: 12,
    },
];

const VERTEX_2F_STRIDE: i32 = 8;
const VERTEX_2F: &[VertexAttrib] = &[VertexAttrib {
    location: 0,
    components: 2,
    offset_bytes: 0,
}];

const SOLID_INST_ATTRIBS: &[VertexAttrib] = &[
    VertexAttrib {
        location: 2,
        components: 4,
        offset_bytes: 0,
    },
    VertexAttrib {
        location: 3,
        components: 4,
        offset_bytes: 16,
    },
    VertexAttrib {
        location: 4,
        components: 4,
        offset_bytes: 32,
    },
    VertexAttrib {
        location: 5,
        components: 4,
        offset_bytes: 48,
    },
];

const EMOJI_INST_ATTRIBS: &[VertexAttrib] = &[
    VertexAttrib {
        location: 1,
        components: 4,
        offset_bytes: 0,
    },
    VertexAttrib {
        location: 2,
        components: 4,
        offset_bytes: 16,
    },
    VertexAttrib {
        location: 3,
        components: 4,
        offset_bytes: 32,
    },
    VertexAttrib {
        location: 4,
        components: 4,
        offset_bytes: 48,
    },
];

const FX_INST_ATTRIBS: &[VertexAttrib] = &[
    VertexAttrib {
        location: 1,
        components: 4,
        offset_bytes: 0,
    },
    VertexAttrib {
        location: 2,
        components: 4,
        offset_bytes: 16,
    },
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct EmojiTunnelShaders {
    pub badge: (&'static str, &'static str),
    pub flake: (&'static str, &'static str),
    pub backdrop: (&'static str, &'static str),
    pub emoji: (&'static str, &'static str),
    pub fx: (&'static str, &'static str),
    pub resolve: &'static str,
    pub scale: f32,
    /// Whether the emoji fragment shader reads the distance-field atlas (`uEmojiSdf`).
    pub uses_sdf: bool,
}

pub(crate) fn shaders_for_tier(tier: DeviceTier) -> EmojiTunnelShaders {
    match tier {
        DeviceTier::T0 => EmojiTunnelShaders {
            badge: ("emoji_tunnel/badge.vert", "emoji_tunnel/badge.frag"),
            flake: ("emoji_tunnel/flake.vert", "emoji_tunnel/flake.frag"),
            backdrop: (
                "emoji_tunnel/backdrop.vert",
                "emoji_tunnel/backdrop_t0.frag",
            ),
            emoji: ("emoji_tunnel/emoji.vert", "emoji_tunnel/emoji_t0.frag"),
            fx: ("emoji_tunnel/fx.vert", "emoji_tunnel/fx.frag"),
            resolve: "emoji_tunnel/resolve_lite.frag",
            scale: 1.0,
            uses_sdf: false,
        },
        DeviceTier::T1 => EmojiTunnelShaders {
            badge: ("emoji_tunnel/badge.vert", "emoji_tunnel/badge.frag"),
            flake: ("emoji_tunnel/flake.vert", "emoji_tunnel/flake.frag"),
            backdrop: (
                "emoji_tunnel/backdrop.vert",
                "emoji_tunnel/backdrop_lite.frag",
            ),
            emoji: ("emoji_tunnel/emoji.vert", "emoji_tunnel/emoji_t1.frag"),
            fx: ("emoji_tunnel/fx.vert", "emoji_tunnel/fx.frag"),
            resolve: "emoji_tunnel/resolve_lite.frag",
            scale: 1.0,
            uses_sdf: true,
        },
        DeviceTier::T2 | DeviceTier::T3 => EmojiTunnelShaders {
            badge: ("emoji_tunnel/badge.vert", "emoji_tunnel/badge.frag"),
            flake: ("emoji_tunnel/flake.vert", "emoji_tunnel/flake.frag"),
            backdrop: ("emoji_tunnel/backdrop.vert", "emoji_tunnel/backdrop.frag"),
            emoji: ("emoji_tunnel/emoji.vert", "emoji_tunnel/emoji.frag"),
            fx: ("emoji_tunnel/fx.vert", "emoji_tunnel/fx.frag"),
            resolve: "emoji_tunnel/resolve.frag",
            scale: 1.0,
            uses_sdf: true,
        },
    }
}

/// Per-instance payload for `BADGE`, `FLAKE`, and `EMOJI` (64 bytes = 4 vec4s).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SolidInstance {
    pos_sz: [f32; 4],
    rx_w: [f32; 4],
    ry_w: [f32; 4],
    rz_w: [f32; 4],
}

/// Per-instance payload for `SPARK` and `LIGHT` billboards (32 bytes = 2 vec4s).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct FxInstance {
    scr: [f32; 4],   // (cx, cy, rad, zCam)
    style: [f32; 4], // (isLight, scale, cos(tilt), sin(tilt))
}

pub(crate) struct EmojiTunnelMeshes {
    badge_mesh: StaticMesh,
    badge_instances: InstanceBuffer<SolidInstance>,
    flake_mesh: StaticMesh,
    flake_instances: InstanceBuffer<SolidInstance>,
    emoji_mesh: StaticMesh,
    emoji_instances: InstanceBuffer<SolidInstance>,
    fx_mesh: StaticMesh,
    fx_instances: InstanceBuffer<FxInstance>,

    lists: InstanceLists,
}

/// Per-frame draw lists extracted from the scene state (pure CPU, no GL objects).
struct InstanceLists {
    badge_near: Vec<SolidInstance>,
    badge_far: Vec<SolidInstance>,
    flake_near: Vec<SolidInstance>,
    flake_far: Vec<SolidInstance>,
    emojis: Vec<SolidInstance>,
    fx_items: Vec<FxInstance>,
}

impl InstanceLists {
    fn new() -> Self {
        Self {
            badge_near: Vec::with_capacity(64),
            badge_far: Vec::with_capacity(32),
            flake_near: Vec::with_capacity(64),
            flake_far: Vec::with_capacity(32),
            emojis: Vec::with_capacity(64),
            fx_items: Vec::with_capacity(64),
        }
    }
}

impl EmojiTunnelMeshes {
    pub(crate) fn new(ctx: GlMeshCtx<'_>) -> Result<Self> {
        let (badge_verts, badge_indices) = build_hex_prism_mesh(BADGE_THICK);
        let badge_instances = InstanceBuffer::<SolidInstance>::new(ctx)?;
        let badge_mesh = StaticMesh::new_with_shared_instances(
            ctx,
            &badge_verts,
            &badge_indices,
            VERTEX_POS_NORM_STRIDE,
            VERTEX_POS_NORM,
            &badge_instances,
            SOLID_INST_ATTRIBS,
        )?;

        let (flake_verts, flake_indices) = build_box_mesh_with_normals(1.0, 1.0, FLAKE_THICK);
        let flake_instances = InstanceBuffer::<SolidInstance>::new(ctx)?;
        let flake_mesh = StaticMesh::new_with_shared_instances(
            ctx,
            &flake_verts,
            &flake_indices,
            VERTEX_POS_NORM_STRIDE,
            VERTEX_POS_NORM,
            &flake_instances,
            SOLID_INST_ATTRIBS,
        )?;

        let (quad_verts, quad_indices) = build_quad_mesh();
        let emoji_instances = InstanceBuffer::<SolidInstance>::new(ctx)?;
        let emoji_mesh = StaticMesh::new_with_shared_instances(
            ctx,
            &quad_verts,
            &quad_indices,
            VERTEX_2F_STRIDE,
            VERTEX_2F,
            &emoji_instances,
            EMOJI_INST_ATTRIBS,
        )?;

        let fx_instances = InstanceBuffer::<FxInstance>::new(ctx)?;
        let fx_mesh = StaticMesh::new_with_shared_instances(
            ctx,
            &quad_verts,
            &quad_indices,
            VERTEX_2F_STRIDE,
            VERTEX_2F,
            &fx_instances,
            FX_INST_ATTRIBS,
        )?;

        Ok(Self {
            badge_mesh,
            badge_instances,
            flake_mesh,
            flake_instances,
            emoji_mesh,
            emoji_instances,
            fx_mesh,
            fx_instances,
            lists: InstanceLists::new(),
        })
    }

    pub(crate) fn destroy(&mut self, ctx: GlMeshCtx<'_>) {
        self.badge_mesh.destroy(ctx);
        self.badge_instances.destroy(ctx);
        self.flake_mesh.destroy(ctx);
        self.flake_instances.destroy(ctx);
        self.emoji_mesh.destroy(ctx);
        self.emoji_instances.destroy(ctx);
        self.fx_mesh.destroy(ctx);
        self.fx_instances.destroy(ctx);
    }
}

impl InstanceLists {
    fn extract_instances(&mut self, state: &[f32], aspect: f32) {
        self.badge_near.clear();
        self.badge_far.clear();
        self.flake_near.clear();
        self.flake_far.clear();
        self.emojis.clear();
        self.fx_items.clear();

        if state.len() < MIN_STATE_LEN {
            return;
        }

        let phase = state[0];
        let cam_pos = [state[4], state[5], state[6]];
        let cam_fwd = [state[8], state[9], state[10]];
        let half_w = 0.5 * aspect;

        for i in 0..ITEMS {
            let p_off = POS_OFFSET + i * 4;
            let sz = state[p_off + 3];
            if sz <= 0.0 {
                continue;
            }
            let sc_off = SCR_OFFSET + i * 4;
            let sc_x = state[sc_off];
            let sc_y = state[sc_off + 1];
            let sc_r = state[sc_off + 2];
            let sc_w = state[sc_off + 3];
            if sc_r <= 0.0 || sc_w <= ET_Z_NEAR {
                continue;
            }
            if sc_x + sc_r < -half_w
                || sc_x - sc_r > half_w
                || sc_y + sc_r < -0.5
                || sc_y - sc_r > 0.5
            {
                continue;
            }

            let rx_off = RX_OFFSET + i * 4;
            let ry_off = RY_OFFSET + i * 4;
            let rz_off = RZ_OFFSET + i * 4;

            let kind = (state[rx_off + 3] / 10.0).floor() as i32;

            if kind == 2 || kind == 4 {
                if sc_w >= FAR_FOG_END {
                    continue;
                }
                let fade = 1.0 - smoothstep(FAR_FOG_START, FAR_FOG_END, sc_w);
                if fade <= 0.0 {
                    continue;
                }
                let (is_light, scale) = if kind == 4 {
                    let bright = state[ry_off + 3];
                    let area = (sc_r / 0.15).max(0.0).powf(0.3).clamp(0.3, 1.3);
                    (1.0_f32, bright * area * fade)
                } else {
                    // Keyed by world place, not by array index: the window slides.
                    let seed = spark_seed(state[p_off], state[p_off + 1]);
                    let h1 = et_hash(seed[0], seed[1] + 1.0);
                    let h2 = et_hash(seed[0], seed[1] + 2.0);
                    let twinkle = 0.55 + 0.45 * (phase * (6.0 + 8.0 * h1) + h2 * 6.283_185_5).sin();
                    (0.0_f32, twinkle * fade * SPARK_GAIN)
                };
                if scale <= 1e-6 {
                    continue;
                }
                self.fx_items.push(FxInstance {
                    scr: [sc_x, sc_y, sc_r, sc_w],
                    style: fx_style(spark_seed(state[p_off], state[p_off + 1]), is_light, scale),
                });
                continue;
            }

            let px = state[p_off];
            let py = state[p_off + 1];
            let pz = state[p_off + 2];
            let dx = px - cam_pos[0];
            let dy = py - cam_pos[1];
            let dz = pz - cam_pos[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();

            let rx = [state[rx_off], state[rx_off + 1], state[rx_off + 2]];
            let ry = [state[ry_off], state[ry_off + 1], state[ry_off + 2]];
            let rz = [state[rz_off], state[rz_off + 1], state[rz_off + 2]];

            match kind {
                0 => {
                    // BADGE (hex prism)
                    let bound = sz * BADGE_BOUND_R;
                    if dist - bound >= FAR_FOG_END {
                        continue;
                    }
                    let inst = SolidInstance {
                        pos_sz: [px, py, pz, sz],
                        rx_w: [rx[0], rx[1], rx[2], state[rx_off + 3]],
                        ry_w: [ry[0], ry[1], ry[2], state[ry_off + 3]],
                        rz_w: [rz[0], rz[1], rz[2], state[rz_off + 3]],
                    };
                    if dist + bound <= FAR_FOG_START {
                        self.badge_near.push(inst);
                    } else {
                        self.badge_far.push(inst);
                    }
                }
                1 => {
                    // CUBE / FLAKE
                    let bound = sz * FLAKE_BOUND_R;
                    if dist - bound >= FAR_FOG_END {
                        continue;
                    }
                    let inst = SolidInstance {
                        pos_sz: [px, py, pz, sz],
                        rx_w: [rx[0], rx[1], rx[2], state[rx_off + 3]],
                        ry_w: [ry[0], ry[1], ry[2], state[ry_off + 3]],
                        rz_w: [rz[0], rz[1], rz[2], state[rz_off + 3]],
                    };
                    if dist + bound <= FAR_FOG_START {
                        self.flake_near.push(inst);
                    } else {
                        self.flake_far.push(inst);
                    }
                }
                3 => {
                    // EMOJI (flat card; the burst close-up is the same card)
                    if !emoji_visible(i, sc_w) {
                        continue;
                    }
                    let bound = sz * EMOJI_BOUND_R;
                    if dist - bound >= FAR_FOG_END {
                        continue;
                    }
                    self.emojis.push(SolidInstance {
                        pos_sz: [px, py, pz, sz],
                        rx_w: [rx[0], rx[1], rx[2], sc_w],
                        ry_w: [
                            ry[0],
                            ry[1],
                            ry[2],
                            encode_emoji_ry_w(state[ry_off + 3], i == HERO),
                        ],
                        rz_w: [rz[0], rz[1], rz[2], state[rz_off + 3]],
                    });
                }
                _ => {}
            }
        }

        let z_cam = |s: &SolidInstance| -> f32 {
            (s.pos_sz[0] - cam_pos[0]) * cam_fwd[0]
                + (s.pos_sz[1] - cam_pos[1]) * cam_fwd[1]
                + (s.pos_sz[2] - cam_pos[2]) * cam_fwd[2]
        };

        // Front-to-back sort for near opaque solids maximizes Early-Z rejection.
        self.badge_near
            .sort_by(|a, b| z_cam(a).total_cmp(&z_cam(b)));
        self.flake_near
            .sort_by(|a, b| z_cam(a).total_cmp(&z_cam(b)));

        // Back-to-front sort for alpha-blended far solids and emojis.
        self.badge_far.sort_by(|a, b| z_cam(b).total_cmp(&z_cam(a)));
        self.flake_far.sort_by(|a, b| z_cam(b).total_cmp(&z_cam(a)));
        // Far to near by camera depth; `sort_by` is stable.
        self.emojis.sort_by(|a, b| b.rx_w[3].total_cmp(&a.rx_w[3]));
    }
}

/// Packs the burst flag with the wave pop into `aInstRy.w` (`pop` in [0, 1], hero adds 2).
#[inline]
fn encode_emoji_ry_w(pop: f32, is_hero: bool) -> f32 {
    pop.clamp(0.0, 1.0) + if is_hero { HERO_FLAG } else { 0.0 }
}

/// Non-hero cards at or inside the near-fade depth are invisible; the hero stays at any depth.
#[inline]
fn emoji_visible(i: usize, sc_w: f32) -> bool {
    i == HERO || sc_w > EMOJI_NEAR_FADE
}

/// Hash seed of a SPARK from its world position `(x, y)`. The CPU places a spark from its
/// `(slot, q)` alone, so `pos.xy` (bounded, within about 13) never changes while the slot
/// window slides; the array index does. The two mixes use different weights so the hashes
/// taken from them do not follow each other.
fn spark_seed(px: f32, py: f32) -> [f32; 2] {
    [px * 43.7 + py * 17.3 + 100.0, py * 29.1 - px * 11.9 + 200.0]
}

/// `(isLight, scale, cos(tilt), sin(tilt))`: sparks carry a tilt from their seed, lights none.
fn fx_style(seed: [f32; 2], is_light: f32, scale: f32) -> [f32; 4] {
    if is_light > 0.5 {
        [1.0, scale, 1.0, 0.0]
    } else {
        let tilt = (et_hash(seed[0], seed[1] + 5.5) - 0.5) * 0.4;
        [0.0, scale, tilt.cos(), tilt.sin()]
    }
}

/// Unit card `[-1, 1]^2` as 4 corners and 2 counter-clockwise triangles.
fn build_quad_mesh() -> ([f32; 8], [u16; 6]) {
    (
        [-1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0],
        [0, 1, 2, 0, 2, 3],
    )
}

#[inline]
fn fract(x: f32) -> f32 {
    x - x.floor()
}

/// Exact CPU match of `etHash(vec2 p)` in `emoji_tunnel_body.glsl`.
#[inline]
fn et_hash(px: f32, py: f32) -> f32 {
    let mut x = fract(px * 0.1031);
    let mut y = fract(py * 0.1031);
    let mut z = fract(px * 0.1031);
    let d = x * (y + 33.33) + y * (z + 33.33) + z * (x + 33.33);
    x += d;
    y += d;
    z += d;
    fract((x + y) * z)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Builds a regular hexagonal prism with apothem `1.0` (matching `sideDir(k, 6.0)`
/// normals at angles `(2k+1)*pi/6`, vertices at angles `2k*pi/6` with radius
/// `2/sqrt(3)`) and `z in [-thick, +thick]`. Outward-CCW winding projects CCW in NDC.
fn build_hex_prism_mesh(thick: f32) -> (Vec<f32>, Vec<u16>) {
    let r = 2.0_f32 / 3.0_f32.sqrt();
    let mut ring = [(0.0_f32, 0.0_f32); 6];
    for (k, slot) in ring.iter_mut().enumerate() {
        let a = (k as f32) * TAU / 6.0;
        *slot = (a.cos() * r, a.sin() * r);
    }

    let mut verts = Vec::with_capacity((6 * 4 + 7 * 2) * 6);
    let mut indices = Vec::with_capacity(6 * 6 + 6 * 3 * 2);

    let push_v = |verts: &mut Vec<f32>, p: [f32; 3], n: [f32; 3]| -> u16 {
        let idx = (verts.len() / 6) as u16;
        verts.extend_from_slice(&p);
        verts.extend_from_slice(&n);
        idx
    };

    // +Z cap (outward normal (0, 0, +1)): CCW when viewed from +Z -> (center, k, k+1).
    let c_pos = push_v(&mut verts, [0.0, 0.0, thick], [0.0, 0.0, 1.0]);
    let mut cap_pos = [0u16; 6];
    for k in 0..6 {
        cap_pos[k] = push_v(&mut verts, [ring[k].0, ring[k].1, thick], [0.0, 0.0, 1.0]);
    }
    for k in 0..6 {
        let kn = (k + 1) % 6;
        indices.extend_from_slice(&[c_pos, cap_pos[k], cap_pos[kn]]);
    }

    // -Z cap (outward normal (0, 0, -1)): CCW when viewed from -Z -> (center, k+1, k).
    let c_neg = push_v(&mut verts, [0.0, 0.0, -thick], [0.0, 0.0, -1.0]);
    let mut cap_neg = [0u16; 6];
    for k in 0..6 {
        cap_neg[k] = push_v(&mut verts, [ring[k].0, ring[k].1, -thick], [0.0, 0.0, -1.0]);
    }
    for k in 0..6 {
        let kn = (k + 1) % 6;
        indices.extend_from_slice(&[c_neg, cap_neg[kn], cap_neg[k]]);
    }

    // 6 side faces: edge from ring[k] to ring[k+1] has outward normal at (2k+1)*pi/6.
    for k in 0..6 {
        let kn = (k + 1) % 6;
        let na = ((k as f32) * 2.0 + 1.0) * PI / 6.0;
        let n = [na.cos(), na.sin(), 0.0];
        let p0 = [ring[k].0, ring[k].1, -thick];
        let p1 = [ring[kn].0, ring[kn].1, -thick];
        let p2 = [ring[kn].0, ring[kn].1, thick];
        let p3 = [ring[k].0, ring[k].1, thick];
        let i0 = push_v(&mut verts, p0, n);
        let i1 = push_v(&mut verts, p1, n);
        let i2 = push_v(&mut verts, p2, n);
        let i3 = push_v(&mut verts, p3, n);
        // (p1 - p0) x (p2 - p0) points outward along n.
        indices.extend_from_slice(&[i0, i1, i2, i0, i2, i3]);
    }

    (verts, indices)
}

/// Builds an axis-aligned box `[-hx, hx] x [-hy, hy] x [-hz, hz]` with per-face
/// flat outward normals and outward-CCW triangle winding.
fn build_box_mesh_with_normals(hx: f32, hy: f32, hz: f32) -> (Vec<f32>, Vec<u16>) {
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        // +Z
        (
            [0.0, 0.0, 1.0],
            [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]],
        ),
        // -Z
        (
            [0.0, 0.0, -1.0],
            [
                [-hx, hy, -hz],
                [hx, hy, -hz],
                [hx, -hy, -hz],
                [-hx, -hy, -hz],
            ],
        ),
        // +X
        (
            [1.0, 0.0, 0.0],
            [[hx, -hy, hz], [hx, -hy, -hz], [hx, hy, -hz], [hx, hy, hz]],
        ),
        // -X
        (
            [-1.0, 0.0, 0.0],
            [
                [-hx, -hy, -hz],
                [-hx, -hy, hz],
                [-hx, hy, hz],
                [-hx, hy, -hz],
            ],
        ),
        // +Y
        (
            [0.0, 1.0, 0.0],
            [[-hx, hy, hz], [hx, hy, hz], [hx, hy, -hz], [-hx, hy, -hz]],
        ),
        // -Y
        (
            [0.0, -1.0, 0.0],
            [
                [-hx, -hy, -hz],
                [hx, -hy, -hz],
                [hx, -hy, hz],
                [-hx, -hy, hz],
            ],
        ),
    ];

    let mut verts = Vec::with_capacity(24 * 6);
    let mut indices = Vec::with_capacity(36);
    for (n, corners) in faces {
        let base = (verts.len() / 6) as u16;
        for p in corners {
            verts.extend_from_slice(&p);
            verts.extend_from_slice(&n);
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (verts, indices)
}

/// Render the hardware-rasterized Emoji Tunnel scene followed by tier-aware post.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Emoji Tunnel");
    let shaders = shaders_for_tier(prep.profile.tier);

    let prog_badge = ctx.get_or_compile_program_pair(shaders.badge.0, shaders.badge.1)?;
    let prog_flake = ctx.get_or_compile_program_pair(shaders.flake.0, shaders.flake.1)?;
    let prog_backdrop = ctx.get_or_compile_program_pair(shaders.backdrop.0, shaders.backdrop.1)?;
    let prog_emoji = ctx.get_or_compile_program_pair(shaders.emoji.0, shaders.emoji.1)?;
    let prog_fx = ctx.get_or_compile_program_pair(shaders.fx.0, shaders.fx.1)?;
    let prog_resolve = ctx.get_or_compile_program(shaders.resolve)?;

    // The picture atlas (mips capped at `EMOJI_ATLAS_MAX_LOD`) and its distance-field atlas
    // load together; see `get_or_load_emoji_atlas_pair`.
    let (emoji_tex, emoji_sdf_tex) = ctx.get_or_load_emoji_atlas_pair();
    let crests_tex =
        ctx.get_or_load_asset_texture("emoji_tunnel/crests.png", TextureSampling::linear_clamp());
    let noise_tex = ctx.get_or_load_asset_texture("noise.png", TextureSampling::linear_clamp());

    let (out_w, out_h) = pass_size(width, height, shaders.scale);
    let (mrt_fbo, rest_tex, emoji_mrt_tex, _depth_tex) = ctx
        .ensure_depth_mrt_scene_target_with_formats(
            "emoji_tunnel:hdr_mrt",
            out_w,
            out_h,
            TextureFormat::Rgba16f,
            TextureFormat::Rgba16f,
        )?;
    let (out_fbo, out_tex) = ctx.ensure_target("emoji_tunnel:out", out_w, out_h)?;

    let mut meshes = ctx.take_or_init_emoji_tunnel_meshes()?;
    let aspect = (out_w as f32) / (out_h.max(1) as f32);
    meshes.lists.extract_instances(&prep.snapshot.state, aspect);

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        let bind_common = |ops: &GlOps<'_>, prog: ProgramId| {
            bind_scene_uniforms(
                *ops,
                prog,
                &prep.snapshot,
                packed,
                out_w,
                out_h,
                prep.profile,
                prep.state_height,
            );
        };

        // Pass 1: 3D hardware rasterization into RGBA16F + RGBA16F + DEPTH24 MRT.
        ops.bind_framebuffer(Some(mrt_fbo));
        ops.invalidate_current_fbo(2);
        ops.viewport(out_w, out_h);

        {
            let mut pass = RenderPass3d::begin(ops, 2);
            pass.clear_color_zero();
            pass.clear_depth(1.0);

            // 1a. Near opaque BADGE & FLAKE solids (dist + bound <= 55.0),
            // front-to-back, writing depth and Attachment 0 (`rest`) only.
            pass.set_color_attachments(1);
            pass.set_state(RenderState {
                depth_test: DepthTest::Less,
                depth_write: DepthWrite::Enabled,
                cull_face: CullFace::Back,
                blend: BlendMode::Disabled,
            });

            if !meshes.lists.badge_near.is_empty() {
                ops.use_program(prog_badge);
                bind_common(&ops, prog_badge);
                ops.bind_sampler_2d(prog_badge, "uCrests", 0, crests_tex);
                pass.upload_instance_buffer(&mut meshes.badge_instances, &meshes.lists.badge_near);
                pass.draw_instanced(&meshes.badge_mesh, meshes.lists.badge_near.len());
            }

            if !meshes.lists.flake_near.is_empty() {
                ops.use_program(prog_flake);
                bind_common(&ops, prog_flake);
                pass.upload_instance_buffer(&mut meshes.flake_instances, &meshes.lists.flake_near);
                pass.draw_instanced(&meshes.flake_mesh, meshes.lists.flake_near.len());
            }

            // 1b. Infinite tunnel backdrop at z_ndc = 1.0 (Early-Z skips Pass 1a).
            pass.set_state(RenderState {
                depth_test: DepthTest::LessEqual,
                depth_write: DepthWrite::Disabled,
                cull_face: CullFace::Disabled,
                blend: BlendMode::Disabled,
            });
            ops.use_program(prog_backdrop);
            bind_common(&ops, prog_backdrop);
            ops.bind_sampler_2d(prog_backdrop, "uNoise", 0, noise_tex);
            pass.draw_arrays(handles.vao, 0, 3);

            // 1c. Far-fogged BADGE & FLAKE solids (55.0 < dist < 95.0), back-to-front,
            // blending into Attachment 0 (`rest`) with alpha = 1 - far.
            if !meshes.lists.badge_far.is_empty() || !meshes.lists.flake_far.is_empty() {
                pass.set_state(RenderState {
                    depth_test: DepthTest::Less,
                    depth_write: DepthWrite::Enabled,
                    cull_face: CullFace::Back,
                    blend: BlendMode::Alpha,
                });

                if !meshes.lists.badge_far.is_empty() {
                    ops.use_program(prog_badge);
                    bind_common(&ops, prog_badge);
                    ops.bind_sampler_2d(prog_badge, "uCrests", 0, crests_tex);
                    pass.upload_instance_buffer(
                        &mut meshes.badge_instances,
                        &meshes.lists.badge_far,
                    );
                    pass.draw_instanced(&meshes.badge_mesh, meshes.lists.badge_far.len());
                }

                if !meshes.lists.flake_far.is_empty() {
                    ops.use_program(prog_flake);
                    bind_common(&ops, prog_flake);
                    pass.upload_instance_buffer(
                        &mut meshes.flake_instances,
                        &meshes.lists.flake_far,
                    );
                    pass.draw_instanced(&meshes.flake_mesh, meshes.lists.flake_far.len());
                }
            }

            // 1d. Flat EMOJI cards (burst close-up included), one draw far to near across
            // both MRT attachments. `discard` keeps transparent card area out of the depth
            // buffer, so the fx pass below is occluded only by visible card texels.
            if !meshes.lists.emojis.is_empty() {
                pass.set_color_attachments(2);
                pass.set_state(RenderState {
                    depth_test: DepthTest::Less,
                    depth_write: DepthWrite::Enabled,
                    cull_face: CullFace::Disabled,
                    blend: BlendMode::Alpha,
                });
                ops.use_program(prog_emoji);
                bind_common(&ops, prog_emoji);
                ops.bind_sampler_2d(prog_emoji, "uEmoji", 0, emoji_tex);
                if shaders.uses_sdf {
                    ops.bind_sampler_2d(prog_emoji, "uEmojiSdf", 1, emoji_sdf_tex);
                }
                pass.upload_instance_buffer(&mut meshes.emoji_instances, &meshes.lists.emojis);
                pass.draw_instanced(&meshes.emoji_mesh, meshes.lists.emojis.len());
            }

            // 1e. Additive SPARK & LIGHT billboards into Attachment 0 (`rest`),
            // depth-tested against solids & emojis (`DepthTest::Less`, `DepthWrite::Disabled`).
            if !meshes.lists.fx_items.is_empty() {
                pass.set_color_attachments(1);
                pass.set_state(RenderState {
                    depth_test: DepthTest::Less,
                    depth_write: DepthWrite::Disabled,
                    cull_face: CullFace::Disabled,
                    blend: BlendMode::Additive,
                });
                ops.use_program(prog_fx);
                bind_common(&ops, prog_fx);
                pass.upload_instance_buffer(&mut meshes.fx_instances, &meshes.lists.fx_items);
                pass.draw_instanced(&meshes.fx_mesh, meshes.lists.fx_items.len());
            }
        }

        // Pass 2: Fullscreen resolve: grade(rest, ET_COLOUR) + emoji -> rvFinishScene.
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(out_w, out_h);
        ops.use_program(prog_resolve);
        bind_common(&ops, prog_resolve);
        ops.bind_sampler_2d(prog_resolve, "uRest", 0, rest_tex);
        ops.bind_sampler_2d(prog_resolve, "uEmoji", 1, emoji_mrt_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Discard transient MRT color attachments after resolve.
        ops.bind_framebuffer(Some(mrt_fbo));
        ops.invalidate_current_fbo(2);
    }

    ctx.put_emoji_tunnel_meshes(meshes);

    ctx.finish_hdr_post(
        &prep.snapshot,
        prep.profile,
        out_fbo,
        out_tex,
        out_w,
        out_h,
        width,
        height,
        1.0,
        destination,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn et_project_ndc(p: [f32; 3], cam_pos: [f32; 3], focal: f32, aspect: f32) -> [f32; 2] {
        let rel = [p[0] - cam_pos[0], p[1] - cam_pos[1], p[2] - cam_pos[2]];
        let z_cam = rel[2];
        let clip_x = (2.0 * focal / aspect) * rel[0];
        let clip_y = (-2.0 * focal) * rel[1];
        [clip_x / z_cam, clip_y / z_cam]
    }

    fn assert_front_faces_ccw_in_ndc(verts: &[f32], stride: usize, indices: &[u16]) {
        let cam_pos = [0.0_f32, 0.0, -5.0];
        let focal = 1.4_f32;
        let aspect = 4.0 / 3.0;
        let mut front_count = 0usize;
        let mut back_count = 0usize;

        for tri in indices.as_chunks::<3>().0 {
            let p = |idx: u16| -> [f32; 3] {
                let off = (idx as usize) * stride;
                [verts[off], verts[off + 1], verts[off + 2]]
            };
            let v0 = p(tri[0]);
            let v1 = p(tri[1]);
            let v2 = p(tri[2]);
            let e1 = [v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]];
            let e2 = [v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]];
            let n = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            let center = [
                (v0[0] + v1[0] + v2[0]) / 3.0,
                (v0[1] + v1[1] + v2[1]) / 3.0,
                (v0[2] + v1[2] + v2[2]) / 3.0,
            ];
            let to_cam = [
                cam_pos[0] - center[0],
                cam_pos[1] - center[1],
                cam_pos[2] - center[2],
            ];
            let facing = n[0] * to_cam[0] + n[1] * to_cam[1] + n[2] * to_cam[2];

            let a = et_project_ndc(v0, cam_pos, focal, aspect);
            let b = et_project_ndc(v1, cam_pos, focal, aspect);
            let c = et_project_ndc(v2, cam_pos, focal, aspect);
            let area2 = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);

            if facing > 1e-4 {
                assert!(
                    area2 > 0.0,
                    "front-facing triangle must be CCW in NDC (area2 = {area2})"
                );
                front_count += 1;
            } else if facing < -1e-4 {
                assert!(
                    area2 < 0.0,
                    "back-facing triangle must be CW in NDC (area2 = {area2})"
                );
                back_count += 1;
            }
        }
        assert!(front_count > 0 && back_count > 0);
    }

    #[test]
    fn emoji_tunnel_meshes_are_ccw_in_ndc_under_et_project_world() {
        let (bv, bi) = build_hex_prism_mesh(BADGE_THICK);
        assert_front_faces_ccw_in_ndc(&bv, 6, &bi);

        let (fv, fi) = build_box_mesh_with_normals(1.0, 1.0, FLAKE_THICK);
        assert_front_faces_ccw_in_ndc(&fv, 6, &fi);
    }

    #[test]
    fn emoji_quad_mesh_covers_unit_square() {
        let (v, i) = build_quad_mesh();
        assert_eq!(v.len(), 8);
        assert_eq!(i.len(), 6);
        for k in 0..4 {
            assert!(v[2 * k].abs() == 1.0 && v[2 * k + 1].abs() == 1.0);
        }
        for t in 0..2 {
            let p = |k: u16| [v[k as usize * 2], v[k as usize * 2 + 1]];
            let (a, b, c) = (p(i[3 * t]), p(i[3 * t + 1]), p(i[3 * t + 2]));
            let area2 = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            assert!(area2 > 0.0, "both triangles share one winding");
        }
    }

    #[test]
    fn emoji_ry_w_round_trips_pop_and_hero() {
        // The same decode as `emoji.vert`.
        let decode = |w: f32| {
            let hero = w >= 1.5;
            (
                (w - if hero { HERO_FLAG } else { 0.0 }).clamp(0.0, 1.0),
                hero,
            )
        };
        for pop in [-0.5_f32, 0.0, 0.37, 1.0, 1.7] {
            for hero in [false, true] {
                let (p, h) = decode(encode_emoji_ry_w(pop, hero));
                assert!((p - pop.clamp(0.0, 1.0)).abs() < 1e-6);
                assert_eq!(h, hero);
            }
        }
    }

    fn put_item(state: &mut [f32], i: usize, kind: i32, sc_w: f32, ry_w: f32) {
        state[POS_OFFSET + i * 4..POS_OFFSET + i * 4 + 4].copy_from_slice(&[0.0, 0.0, sc_w, 1.0]);
        state[RX_OFFSET + i * 4..RX_OFFSET + i * 4 + 4].copy_from_slice(&[
            1.0,
            0.0,
            0.0,
            kind as f32 * 10.0,
        ]);
        state[RY_OFFSET + i * 4..RY_OFFSET + i * 4 + 4].copy_from_slice(&[0.0, 1.0, 0.0, ry_w]);
        state[RZ_OFFSET + i * 4..RZ_OFFSET + i * 4 + 4].copy_from_slice(&[0.0, 0.0, 1.0, 5.0]);
        state[SCR_OFFSET + i * 4..SCR_OFFSET + i * 4 + 4].copy_from_slice(&[0.0, 0.0, 0.1, sc_w]);
    }

    fn test_state() -> Vec<f32> {
        let mut s = vec![0.0_f32; MIN_STATE_LEN];
        // Camera at the origin looking along +z.
        s[8..11].copy_from_slice(&[0.0, 0.0, 1.0]);
        s
    }

    #[test]
    fn extract_sorts_emojis_far_to_near_and_culls_near_non_hero() {
        let mut state = test_state();
        for (i, w) in [30.0, 5.0, 1.0, 12.0].into_iter().enumerate() {
            put_item(&mut state, i, 3, w, 0.5);
        }
        put_item(&mut state, HERO, 3, 0.9, 0.25);
        let mut lists = InstanceLists::new();
        lists.extract_instances(&state, 1.0);
        let depths: Vec<f32> = lists.emojis.iter().map(|e| e.rx_w[3]).collect();
        assert_eq!(depths, vec![30.0, 12.0, 5.0, 0.9]);
        for e in &lists.emojis {
            assert_eq!(e.ry_w[3] >= 1.5, e.rx_w[3] == 0.9);
        }
    }

    #[test]
    fn spark_style_carries_its_tilt() {
        for (px, py) in [(0.0_f32, 0.0_f32), (1.5, -2.25), (-7.0, 3.0), (12.9, 12.1)] {
            let seed = spark_seed(px, py);
            let tilt = (et_hash(seed[0], seed[1] + 5.5) - 0.5) * 0.4;
            let st = fx_style(seed, 0.0, 0.8);
            assert_eq!(st, [0.0, 0.8, tilt.cos(), tilt.sin()]);
            assert!(tilt.abs() <= 0.2);
        }
        assert_eq!(
            fx_style(spark_seed(1.0, 2.0), 1.0, 0.6),
            [1.0, 0.6, 1.0, 0.0]
        );
    }

    /// The three hashes of a spark (twinkle rate, twinkle phase, tilt) spread over `[0, 1)` and
    /// do not follow each other.
    #[test]
    fn spark_hashes_are_uniform_and_independent() {
        let mut cols: [Vec<f32>; 3] = Default::default();
        for ix in 0..40 {
            for iy in 0..40 {
                let seed = spark_seed(-13.0 + ix as f32 * 0.65, -13.0 + iy as f32 * 0.65);
                cols[0].push(et_hash(seed[0], seed[1] + 1.0));
                cols[1].push(et_hash(seed[0], seed[1] + 2.0));
                cols[2].push(et_hash(seed[0], seed[1] + 5.5));
            }
        }
        let n = cols[0].len() as f32;
        let mean = |c: &[f32]| c.iter().sum::<f32>() / n;
        for c in &cols {
            assert!(c.iter().all(|h| (0.0..1.0).contains(h)));
            assert!((mean(c) - 0.5).abs() < 0.05, "mean {}", mean(c));
            let mut bins = [0u32; 10];
            for h in c {
                bins[(h * 10.0) as usize] += 1;
            }
            assert!(bins.iter().all(|&b| b as f32 > 0.5 * n / 10.0), "{bins:?}");
        }
        for (a, b) in [(0, 1), (0, 2), (1, 2)] {
            let (ma, mb) = (mean(&cols[a]), mean(&cols[b]));
            let cov: f32 = cols[a]
                .iter()
                .zip(&cols[b])
                .map(|(x, y)| (x - ma) * (y - mb))
                .sum::<f32>()
                / n;
            let corr = cov / ((1.0 / 12.0) as f32);
            assert!(corr.abs() < 0.1, "hashes {a} and {b} correlate: {corr}");
        }
    }

    /// A SPARK drawn from array slot `i`, at world position `pos`, as extracted.
    fn spark_style_at(i: usize, pos: [f32; 3], phase: f32) -> [f32; 4] {
        let mut state = test_state();
        state[0] = phase;
        put_item(&mut state, i, 2, 10.0, 0.0);
        state[POS_OFFSET + i * 4..POS_OFFSET + i * 4 + 3].copy_from_slice(&pos);
        let mut lists = InstanceLists::new();
        lists.extract_instances(&state, 1.0);
        assert_eq!(lists.fx_items.len(), 1);
        lists.fx_items[0].style
    }

    /// The window of slots slides several times a second, so a spark moves to another array
    /// index; its tilt and twinkle must follow its place in the world, not its index.
    #[test]
    fn spark_style_is_stable_when_the_window_slides() {
        for (n, pos) in [[1.5, -2.25, 40.5], [-7.0, 3.0, 12.25], [12.9, 12.1, 77.0]]
            .into_iter()
            .enumerate()
        {
            for phase in [0.0_f32, 3.7, 91.25] {
                let a = spark_style_at(20 + n, pos, phase);
                let b = spark_style_at(17 + n, pos, phase);
                let bits = |s: [f32; 4]| s.map(f32::to_bits);
                assert_eq!(bits(a), bits(b), "pos {pos:?} phase {phase}");
            }
        }
    }
}
