//! Procedural seabed props and geological rock generators for Aquarium.
//!
//! Ported 1:1 from `e2_props.js`. All generators are pure, deterministic,
//! and stateless functions taking an explicit [`Rng`] and parameters.

#![allow(dead_code)]

use std::f64::consts::PI;

use std::f64::consts::TAU;

use super::core::{
    BiomeId, GeoKind, GeoShadeOpts, GradId, LIGHT_GOLD, LIGHT_WARM, LightColor, LightSpec, Rng,
    ShadeOpts, Spr, bayer, clamp, fbm1, geo_lump, geo_shade, hash2, hex, hsl, lerp, mask_disc,
    mask_line, mixc, pk, ramp, rgb_arr, ridge1, shade_mask, solid_mask, vn1, vn2,
};

// ---------------------------------------------------------------------------
// Geological rock archetypes (`GEO.*`)
// ---------------------------------------------------------------------------

/// Weighted geological rock choices per biome (`GEO_KINDS` in `e2_props.js`).
pub fn geo_kinds_for_biome(biome: BiomeId) -> &'static [(GeoKind, u32)] {
    match biome {
        BiomeId::Meadow => &[(GeoKind::Boulder, 4), (GeoKind::Ledge, 5)],
        BiomeId::Reef => &[(GeoKind::Ledge, 5), (GeoKind::Boulder, 4)],
        BiomeId::Kelp => &[(GeoKind::Tor, 5), (GeoKind::Boulder, 4)],
        BiomeId::Cave => &[
            (GeoKind::Ledge, 4),
            (GeoKind::Tor, 3),
            (GeoKind::Boulder, 2),
        ],
        BiomeId::Vents => &[(GeoKind::Basalt, 5), (GeoKind::Pillow, 5)],
        BiomeId::Ruins => &[(GeoKind::Boulder, 5), (GeoKind::Ledge, 4)],
        BiomeId::Zen => &[(GeoKind::Boulder, 7), (GeoKind::Tor, 2)],
        BiomeId::Wreck => &[(GeoKind::Boulder, 5), (GeoKind::Ledge, 4)],
        BiomeId::Abyss => &[(GeoKind::Pillow, 5), (GeoKind::Basalt, 4)],
        BiomeId::Toon => &[(GeoKind::Boulder, 1)],
    }
}

/// Choose a rock weathering archetype for a biome (`geoPick` in `e2_props.js`).
pub fn geo_pick(rng: &mut Rng, biome: Option<BiomeId>, tall: bool) -> GeoKind {
    const FALLBACK: &[(GeoKind, u32)] = &[
        (GeoKind::Boulder, 5),
        (GeoKind::Ledge, 3),
        (GeoKind::Tor, 2),
    ];
    let base = biome.map_or(FALLBACK, geo_kinds_for_biome);
    let mut list: Vec<(GeoKind, u32)> = if tall {
        let mut filtered: Vec<(GeoKind, u32)> = base
            .iter()
            .copied()
            .filter(|(k, _)| *k != GeoKind::Boulder && *k != GeoKind::Pillow)
            .collect();
        filtered.push((GeoKind::Ledge, 2));
        filtered
    } else {
        base.to_vec()
    };
    if list.is_empty() {
        list.push((GeoKind::Tor, 1));
    }
    let tot: u32 = list.iter().map(|(_, v)| *v).sum();
    let mut q = rng.next() * f64::from(tot);
    for (k, v) in &list {
        q -= f64::from(*v);
        if q <= 0.0 {
            return *k;
        }
    }
    list[0].0
}

/// Spheroidal weathering: rounded corestones (`GEO.boulder`).
pub fn geo_boulder(rng: &mut Rng, w: usize, h: usize, z: &mut [f64], t: &mut [f64], sm: bool) {
    let wf = w as f64;
    let hf = h as f64;
    let n = if w < 14 {
        1
    } else if w < 26 {
        rng.ri(1, 3)
    } else {
        rng.ri(2, 4)
    };
    let s = rng.ri(1, 1_000_000) as u32;
    let p0 = if sm { rng.r(1.9, 2.2) } else { rng.r(2.0, 2.5) };
    let mcx = wf * rng.r(0.4, 0.6);
    let mrx = mcx.min(wf - mcx) * rng.r(0.78, 0.86);
    let mry = (hf * 0.5).min(mrx * rng.r(0.7, 1.05));
    geo_lump(
        z,
        w,
        h,
        mcx,
        hf - mry * 0.82,
        mrx,
        mry,
        mrx.min(mry) * 0.9,
        p0,
        s,
        if sm { 0.12 } else { 0.22 },
        Some(t),
        0.0,
    );
    for k in 1..n {
        let side = if rng.chance(0.5) { -1.0 } else { 1.0 };
        let rx = mrx * rng.r(0.35, 0.6);
        let ry = (rx * rng.r(0.7, 1.0)).min(hf * 0.5);
        let cx = clamp(mcx + side * (mrx * rng.r(0.55, 0.95)), rx, wf - rx);
        let on_top = k == n - 1 && n > 2 && rng.chance(0.5);
        let cy = if on_top {
            hf - mry * 1.6 - ry * 0.35
        } else {
            hf - ry * 0.8
        };
        let tv = f64::from(rng.ri(-1, 1));
        geo_lump(
            z,
            w,
            h,
            if on_top { mcx + side * mrx * 0.15 } else { cx },
            ry.max(cy),
            rx,
            ry,
            rx.min(ry) * 0.95,
            rng.r(2.0, 2.8),
            s.wrapping_add((k as u32).wrapping_mul(7)),
            0.2,
            Some(t),
            tv,
        );
    }
}

/// Granite tor: stacked slabs with rounded corners (`GEO.tor`).
#[allow(clippy::too_many_arguments)]
pub fn geo_tor(
    rng: &mut Rng,
    w: usize,
    h: usize,
    z: &mut [f64],
    t: &mut [f64],
    _sm: bool,
    tall: bool,
) {
    let wf = w as f64;
    let hf = h as f64;
    let s = rng.ri(1, 1_000_000) as u32;
    let rows = if tall {
        clamp((hf / rng.r(14.0, 22.0)).round(), 3.0, 6.0) as i32
    } else {
        clamp((hf / rng.r(9.0, 14.0)).round(), 2.0, 6.0) as i32
    };
    let mut y = hf;
    let mut half = wf
        * if tall {
            rng.r(0.4, 0.46)
        } else {
            rng.r(0.44, 0.49)
        };
    let mut cx = wf * 0.5;
    for r in 0..rows {
        if y <= 2.0 {
            break;
        }
        let th = y.min(hf / f64::from(rows) * rng.r(0.8, 1.25));
        let last = r == rows - 1;
        let nb = if last {
            1
        } else if half > 10.0 {
            rng.ri(1, if tall { 2 } else { 3 })
        } else {
            1
        };
        let mut bx = cx - half;
        for b in 0..nb {
            let bw = (half * 2.0) / f64::from(nb)
                * if nb > 1 {
                    rng.r(0.72, 1.28)
                } else {
                    rng.r(0.9, 1.05)
                };
            let bcx = bx + bw * 0.5;
            let up = if rows > 1 {
                f64::from(r) / f64::from(rows - 1)
            } else {
                1.0
            };
            let rx = bw * 0.5 + 0.8;
            let ry = (th * 0.5 + 0.8) * if last { rng.r(1.08, 1.22) } else { 1.0 };
            let pw = if last {
                rng.r(1.9, 2.25)
            } else {
                lerp(rng.r(3.4, 5.0), rng.r(2.3, 2.8), up)
            };
            let tv = f64::from(rng.ri(-1, 1));
            geo_lump(
                z,
                w,
                h,
                clamp(bcx, rx, wf - rx),
                ry.max(y - th * 0.5 - if last { ry - th * 0.5 - 0.8 } else { 0.0 } * 0.6),
                rx,
                ry,
                rx.min(ry) * 0.85 + 1.5,
                pw,
                s.wrapping_add((r as u32).wrapping_mul(13))
                    .wrapping_add(b as u32),
                0.16,
                Some(t),
                tv,
            );
            bx += bw;
        }
        y -= th * rng.r(0.82, 0.95);
        cx = clamp(cx + rng.r(-0.18, 0.18) * half, half * 0.6, wf - half * 0.6);
        half *= if tall {
            rng.r(0.8, 0.97)
        } else {
            rng.r(0.62, 0.86)
        };
        if half < 3.0 {
            break;
        }
    }
}

/// Layered dipping sedimentary rock (`GEO.ledge`).
#[allow(clippy::too_many_arguments)]
pub fn geo_ledge(
    rng: &mut Rng,
    w: usize,
    h: usize,
    z: &mut [f64],
    t: &mut [f64],
    _sm: bool,
    tall: bool,
) {
    let wf = w as f64;
    let hf = h as f64;
    let s = rng.ri(1, 1_000_000) as u32;
    let dip = if tall {
        rng.r(-0.07, 0.07)
    } else {
        rng.r(-0.2, 0.2)
    };
    let scarp_left = dip > 0.0;
    let mut beds: Vec<(f64, f64, bool)> = Vec::new();
    let mut y = hf;
    while y > -hf * 0.5 {
        let hard = rng.chance(0.5);
        let th = if hard {
            rng.r(3.0, 9.0)
        } else {
            rng.r(2.0, 5.0)
        };
        beds.push((y - th, y, hard));
        y -= th;
    }
    let cx = wf * rng.r(0.42, 0.58);
    let top_h = hf * rng.r(0.9, 1.0);
    let crw = rng.r(-0.3, 0.3);
    for x in 0..w {
        let xf = x as f64;
        for yy in 0..h {
            let yf = yy as f64;
            let yd = yf - (xf - cx) * dip;
            let lean = if tall {
                (vn1(yf * 0.03, s.wrapping_add(11)) - 0.5) * wf * 0.25
            } else {
                0.0
            };
            let u = (xf + 0.5 - cx - lean) / (wf * 0.44);
            let mut bi = 0usize;
            while bi < beds.len() - 1 && !(yd >= beds[bi].0 && yd < beds[bi].1) {
                bi += 1;
            }
            let (b0, b1, hard) = beds[bi];
            let tv = (hf - yd) / (top_h * (0.82 + 0.18 * vn1(xf * 0.09, s.wrapping_add(7))));
            let crown_lim = 1.02
                - if tall {
                    0.32 * (u - crw).abs().powf(2.1)
                } else {
                    0.1 * u * u
                };
            if tv > crown_lim {
                continue;
            }
            let tt = tv.max(0.0);
            let base_side = if tall {
                0.95 - 0.3 * tt * tt + 0.05 * if (u < 0.0) == scarp_left { 1.0 } else { -1.0 }
            } else if (u < 0.0) == scarp_left {
                1.0 - 0.5 * tt.powi(3) - 0.1 * tt
            } else {
                1.0 - 0.75 * tt.powf(1.7)
            };
            let crown_mul = if tt > 0.86 {
                let denom = if tall { 0.2 } else { 0.16 };
                (1.0 - (tt - 0.86) / denom).max(0.0).sqrt() * if tall { 0.6 } else { 0.0 }
                    + if tall { 0.4 } else { 0.0 } * (1.0 - (tt - 0.86) * 4.0).max(0.0)
            } else {
                1.0
            };
            let side_w = base_side * crown_mul;
            let hard_mul = if hard {
                1.0
            } else if tall {
                0.92
            } else {
                0.84
            };
            let hw = side_w * hard_mul
                + 0.06 * (vn1(yd * 0.5 + xf * 0.04, s.wrapping_add(bi as u32)) - 0.5)
                + if tall { 0.09 } else { 0.07 }
                    * (vn1(
                        bi as f64 * 2.3 + if u < 0.0 { 0.0 } else { 17.0 },
                        s.wrapping_add(5),
                    ) - 0.5);
            let hwc = hw.min(1.08);
            if u.abs() > hwc {
                continue;
            }
            let f = 1.0 - (u.abs() / hwc).powf(2.5);
            let rnd = (PI * clamp((yd - b0) / (b1 - b0), 0.0, 1.0)).sin();
            let mut zv = (wf * 0.16 + 2.0)
                * f.powf(0.5)
                * if hard { 1.0 } else { 0.86 }
                * (0.84 + 0.16 * rnd);
            if hard && hash2(x as i32, (bi >> 1) as i32, s) < 0.045 {
                zv *= 0.8;
            }
            let i = yy * w + x;
            z[i] = zv.max(0.2);
            t[i] = (if hard { 0.3 } else { -0.25 })
                + (vn1(bi as f64 * 1.7, s.wrapping_add(6)) - 0.5) * 0.4;
        }
    }
}

/// Columnar basalt lava (`GEO.basalt`).
pub fn geo_basalt(rng: &mut Rng, w: usize, h: usize, z: &mut [f64], t: &mut [f64]) {
    let wf = w as f64;
    let hf = h as f64;
    let _s = rng.ri(1, 1_000_000);
    let cw = rng.r(3.6, 5.6);
    let n = ((wf / cw).floor() as usize).max(2);
    let off = (wf - n as f64 * cw) * 0.5;
    let mut hv = rng.r(0.75, 1.0);
    for c in 0..n {
        let u = (c as f64 + 0.5) / n as f64 * 2.0 - 1.0;
        let env = 1.0 - 0.55 * u.abs().powf(1.6);
        hv = clamp(hv + rng.r(-0.1, 0.1), 0.55, 1.0);
        let brk = if rng.chance(0.12) {
            rng.r(0.6, 0.85)
        } else {
            1.0
        };
        let top0 = hf * (1.0 - env * hv * brk * rng.r(0.95, 1.0));
        let x0 = off + c as f64 * cw;
        let jt = rng.r(7.0, 13.0);
        let jo = rng.r(0.0, jt);
        let sl = rng.r(-0.55, 0.55);
        let x_start = x0.floor() as i32;
        let x_end = (x0 + cw).ceil() as i32;
        for xi in x_start..x_end {
            if xi < 0 || xi >= w as i32 || (xi as f64) >= x0 + cw {
                continue;
            }
            let x = xi as usize;
            let q = (x as f64 + 0.5 - x0) / cw * 2.0 - 1.0;
            let prof = 1.0 - (q.abs() - 0.25).max(0.0) / 0.75 * 0.7;
            let top = (top0 + sl * q * cw * 0.5 + 1.8 * q * q).round() as i32;
            let y_start = top.max(0) as usize;
            for y in y_start..h {
                let mut zv = cw * 0.9 * prof + 1.0;
                let ty = y as i32 - top;
                if ty < 2 {
                    zv += 1.2 - f64::from(ty) * 0.4;
                }
                if ((y as f64 + jo) % jt).abs() < 0.9 && ty > 3 {
                    zv *= 0.8;
                }
                let i = y * w + x;
                z[i] = zv.max(0.2);
                t[i] = if ty < 2 {
                    2.0
                } else if (c & 1) != 0 {
                    0.0
                } else {
                    -0.5
                };
            }
        }
    }
}

/// Stacked submarine pillow lava (`GEO.pillow`).
pub fn geo_pillow(rng: &mut Rng, w: usize, h: usize, z: &mut [f64], t: &mut [f64]) {
    let wf = w as f64;
    let hf = h as f64;
    let s = rng.ri(1, 1_000_000) as u32;
    let mut y = hf;
    let mut row = 0u32;
    let mut half = wf * 0.5;
    while y > 3.0 && half > 3.0 {
        let ry = rng.r(2.6, 4.4) * (hf / 30.0).max(1.0);
        let mut x = wf * 0.5 - half;
        while x < wf * 0.5 + half - 2.0 {
            let rx = (rng.r(1.4, 2.2) * ry).min(wf * 0.5 + half - x);
            if rx < 2.0 {
                break;
            }
            let tv = f64::from(rng.ri(-1, 1));
            geo_lump(
                z,
                w,
                h,
                x + rx,
                y - ry,
                rx + 0.6,
                ry + 0.6,
                rx.min(ry) * 1.05,
                2.1,
                s.wrapping_add(row.wrapping_mul(31))
                    .wrapping_add((x as i32) as u32),
                0.22,
                Some(t),
                tv,
            );
            x += rx * 2.0 * rng.r(0.85, 1.0);
        }
        y -= ry * 1.55;
        row += 1;
        half *= rng.r(0.66, 0.85);
    }
    let cracks = (wf * hf / 60.0) as usize;
    if w > 2 && h > 2 {
        for _ in 0..cracks {
            let x = rng.ri(1, w as i32 - 2) as usize;
            let yy = rng.ri(1, h as i32 - 2) as usize;
            let i = yy * w + x;
            if z[i] > 1.5 {
                z[i] *= 0.82;
            }
        }
    }
}

/// Hoodoo column protected by a harder caprock (`GEO.hoodoo`).
pub fn geo_hoodoo(rng: &mut Rng, w: usize, h: usize, z: &mut [f64], t: &mut [f64]) {
    let wf = w as f64;
    let hf = h as f64;
    let s = rng.ri(1, 1_000_000) as u32;
    let cap_h = hf * rng.r(0.17, 0.24);
    let cx = wf * 0.5 + rng.r(-0.08, 0.08) * wf;
    let y_start = (cap_h * 0.7).floor().max(0.0) as usize;
    for y in y_start..h {
        let yf = y as f64;
        let tv = (yf - cap_h) / (hf - cap_h);
        let hw = wf * (0.16 + 0.2 * tv.max(0.0).powf(1.8)) * (0.86 + 0.28 * vn1(yf * 0.11, s))
            + 0.8 * (vn1(yf * 0.45, s.wrapping_add(8)) - 0.5) * 2.0;
        if hw <= 0.0 {
            continue;
        }
        let sway = (vn1(yf * 0.05, s.wrapping_add(2)) - 0.5) * wf * 0.12;
        for x in 0..w {
            let u = (x as f64 + 0.5 - cx - sway).abs() / hw;
            if u >= 1.0 {
                continue;
            }
            let band = (yf * 0.55 + vn1(yf * 0.15, s.wrapping_add(4)) * 5.0).sin() * 0.6;
            let i = y * w + x;
            z[i] = (hw * 0.7 * (1.0 - u * u).sqrt() * (0.85 + 0.15 * band)).max(0.2);
            t[i] = if band > 0.5 { 0.6 } else { -0.3 };
        }
    }
    let cap_cx = cx + rng.r(-1.5, 1.5);
    let cap_rx = wf * rng.r(0.25, 0.32);
    geo_lump(
        z,
        w,
        h,
        cap_cx,
        cap_h * 0.55,
        cap_rx,
        cap_h * 0.6,
        wf * 0.22,
        2.4,
        s.wrapping_add(9),
        0.25,
        Some(t),
        0.8,
    );
}

/// Build a weathered rock sprite using one of the 6 `GEO` archetypes (`geoRock`).
#[allow(clippy::too_many_arguments)]
pub fn geo_rock(
    rng: &mut Rng,
    w_in: f64,
    h_in: f64,
    rp: &[u32],
    moss: Option<&[u32]>,
    mut kind: GeoKind,
    tall: bool,
) -> Spr {
    let w = (w_in.round() as isize).max(3) as usize;
    let h = (h_in.round() as isize).max(3) as usize;
    let mut z = vec![0.0; w * h];
    let mut t = vec![0.0; w * h];
    let small = w < 16;
    if small && kind != GeoKind::Pillow {
        kind = GeoKind::Boulder;
    }
    match kind {
        GeoKind::Boulder => geo_boulder(rng, w, h, &mut z, &mut t, small),
        GeoKind::Tor => geo_tor(rng, w, h, &mut z, &mut t, small, tall),
        GeoKind::Ledge => geo_ledge(rng, w, h, &mut z, &mut t, small, tall),
        GeoKind::Basalt => geo_basalt(rng, w, h, &mut z, &mut t),
        GeoKind::Pillow => geo_pillow(rng, w, h, &mut z, &mut t),
        GeoKind::Hoodoo => geo_hoodoo(rng, w, h, &mut z, &mut t),
    }
    let mut m = vec![0u8; w * h];
    for i in 0..w * h {
        m[i] = u8::from(z[i] > 0.0);
    }
    solid_mask(&mut m, w, h, if small { 0.8 } else { 1.3 });
    for i in 0..w * h {
        if m[i] == 0 {
            z[i] = 0.0;
        }
    }
    let seed = rng.ri(1, 1_000_000) as u32;
    geo_shade(
        w,
        h,
        &z,
        Some(&t),
        rp,
        GeoShadeOpts {
            seed,
            tex: if kind == GeoKind::Boulder && small {
                0.1
            } else {
                0.16
            },
            mottle: if kind == GeoKind::Pillow { 0.22 } else { 0.14 },
            moss,
        },
    )
}

/// Convenience dispatch entry point for generating any `GeoKind` rock directly.
#[allow(clippy::too_many_arguments)]
pub fn gen_geo(
    kind: GeoKind,
    rng: &mut Rng,
    w: usize,
    h: usize,
    rp: &[u32],
    moss: Option<&[u32]>,
    tall: bool,
) -> Spr {
    geo_rock(rng, w as f64, h as f64, rp, moss, kind, tall)
}

/// Multi-peak crag height profile (`cragTop` in `e2_props.js`).
pub fn crag_top(
    rng: &mut Rng,
    w: usize,
    h: usize,
    peaks: Option<i32>,
    rough: f64,
    sharp: bool,
) -> Vec<f64> {
    let wf = w as f64;
    let hf = h as f64;
    let s1 = rng.ri(1, 1_000_000) as u32;
    let n = peaks.unwrap_or_else(|| rng.ri(1, 3));
    let mut pk_list: Vec<(f64, f64, f64, f64)> = Vec::with_capacity(n.max(0) as usize);
    let main = rng.r(0.35, 0.65);
    for k in 0..n {
        let px = if k == 0 {
            main
        } else {
            let dir = if rng.chance(0.5) { -1.0 } else { 1.0 };
            (main + dir * rng.r(0.18, 0.4)).clamp(0.1, 0.9)
        };
        let ph = if k == 0 { 1.0 } else { rng.r(0.5, 0.85) };
        let pw = wf
            * if k == 0 {
                rng.r(0.42, 0.62)
            } else {
                rng.r(0.2, 0.34)
            };
        let exp = rng.r(
            if sharp { 0.7 } else { 0.45 },
            if sharp { 1.2 } else { 0.85 },
        );
        pk_list.push((px * wf, ph, pw, exp));
    }
    let mut out = vec![0.0; w];
    let notch = if rng.chance(0.5) {
        rng.r(0.2, 0.8) * wf
    } else {
        -99.0
    };
    let nw = rng.r(1.5, 3.5);
    for (x, slot) in out.iter_mut().enumerate().take(w) {
        let xf = x as f64 + 0.5;
        let mut v = 0.0f64;
        for &(px, ph, pw, e) in &pk_list {
            let q = 1.0 - (xf - px).abs() / pw;
            if q > 0.0 {
                v = v.max(ph * q.powf(e));
            }
        }
        let edge = (xf.min(wf - xf) / (wf * 0.12).max(2.0)).min(1.0);
        v *= 0.82 + 0.3 * ridge1(xf / (wf * 0.16).max(5.0), s1, 4) * rough;
        v -= (1.0 - ((xf - notch).abs() / nw).min(1.0)) * 0.12 * rough;
        let tv = hf * v / 1.12 * edge.powf(0.6)
            + (vn1(xf * 0.8, s1.wrapping_add(3)) - 0.5) * 1.6 * rough;
        *slot = clamp(tv, 0.0, hf);
    }
    out
}

// ---------------------------------------------------------------------------
// Prop generators (`P.*` in `e2_props.js`)
// ---------------------------------------------------------------------------

/// Biome-matched weathered rock (`P.rock`).
pub fn rock(
    rng: &mut Rng,
    w: usize,
    h: usize,
    rp: &[u32],
    moss: Option<&[u32]>,
    biome: Option<BiomeId>,
) -> Spr {
    let kind = geo_pick(rng, biome, false);
    geo_rock(rng, w as f64, h as f64, rp, moss, kind, false)
}

/// Grooved brain coral (`P.brain`).
pub fn brain(rng: &mut Rng, w: usize, rp: &[u32], rp2: &[u32]) -> Spr {
    let wf = w as f64;
    let h = (wf * rng.r(0.55, 0.7)).round().max(1.0) as usize;
    let hf = h as f64;
    let mut m = vec![0u8; w * h];
    let s1 = rng.ri(1, 1_000_000) as u32;
    for y in 0..h {
        for x in 0..w {
            let dx = (x as f64 + 0.5 - wf * 0.5) / (wf * 0.5);
            let dy = (hf - y as f64 - 0.5) / hf;
            if dx * dx + dy * dy * 0.95 > 1.0 {
                continue;
            }
            let g = vn2(x as f64 * 0.22, y as f64 * 0.3, s1) * 5.0 + dx * 1.5;
            m[y * w + x] = if (g - g.floor()) < 0.32 { 2 } else { 1 };
        }
    }
    shade_mask(
        &m,
        w,
        h,
        &[rp, rp2],
        ShadeOpts {
            tex: 0.1,
            seed: s1,
            ..ShadeOpts::default()
        },
    )
}

/// Branching staghorn coral (`P.branch`).
pub fn branch(rng: &mut Rng, h: usize, rp: &[u32], tip: &[u32]) -> Spr {
    let hf = h as f64;
    let w = (hf * rng.r(1.0, 1.5)).round().max(1.0) as usize;
    let mut m = vec![0u8; w * h];
    #[allow(clippy::too_many_arguments)]
    fn grow(
        rng: &mut Rng,
        m: &mut [u8],
        w: usize,
        h: usize,
        x: f64,
        y: f64,
        a: f64,
        len: f64,
        th: f64,
        d: i32,
    ) {
        let x1 = x + a.cos() * len;
        let y1 = y + a.sin() * len;
        mask_line(m, w, h, x, y, x1, y1, th, 1);
        if d <= 0 || len < 3.0 {
            mask_disc(m, w, h, x1, y1, th * 0.6 + 0.5, th * 0.6 + 0.5, 2);
            return;
        }
        let n = rng.ri(2, 3);
        for _ in 0..n {
            let da = rng.r(-0.7, 0.7);
            let nl = len * rng.r(0.6, 0.82);
            grow(rng, m, w, h, x1, y1, a + da, nl, (th - 0.6).max(1.0), d - 1);
        }
    }
    let trunks = rng.ri(2, 3);
    for _ in 0..trunks {
        let sx = w as f64 * 0.5 + rng.r(-2.0, 2.0);
        let sa = -PI * 0.5 + rng.r(-0.5, 0.5);
        let th = rng.r(2.0, 3.0);
        grow(rng, &mut m, w, h, sx, hf - 1.0, sa, hf * 0.34, th, 3);
    }
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[rp, tip],
        ShadeOpts {
            tex: 0.1,
            seed,
            ..ShadeOpts::default()
        },
    )
}

/// Plate/table coral (`P.table`).
pub fn table(rng: &mut Rng, w: usize, rp: &[u32], rp2: &[u32]) -> Spr {
    let wf = w as f64;
    let h = (wf * 0.45).round().max(1.0) as usize;
    let hf = h as f64;
    let mut m = vec![0u8; w * h];
    let stem = (w >> 3).max(2);
    let y_stem = (hf * 0.4).round() as usize;
    let x_lo = (w >> 1).saturating_sub(stem);
    let x_hi = ((w >> 1) + stem).min(w);
    for y in y_stem..h {
        for x in x_lo..x_hi {
            m[y * w + x] = 1;
        }
    }
    for x in 0..w {
        let nx = (x as f64 + 0.5) / wf * 2.0 - 1.0;
        let t = 2 + ((x as f64 * 0.8).sin() * 0.6).round() as i32;
        let y0 = (hf * 0.18 + nx * nx * hf * 0.22).round() as i32;
        for y in y0..(y0 + t) {
            if y >= 0 && (y as usize) < h {
                m[(y as usize) * w + x] = 1;
            }
        }
        if (x & 1) == 0 && y0 > 0 && ((y0 - 1) as usize) < h {
            m[((y0 - 1) as usize) * w + x] = 2;
        }
    }
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[rp, rp2],
        ShadeOpts {
            tex: 0.12,
            seed,
            ..ShadeOpts::default()
        },
    )
}

/// Gorgonian sea fan (`P.fan`).
pub fn fan(rng: &mut Rng, h: usize, rp: &[u32]) -> Spr {
    let hf = h as f64;
    let w = (hf * rng.r(1.0, 1.4)).round().max(1.0) as usize;
    let mut m = vec![0u8; w * h];
    let bx = w as f64 * 0.5;
    let by = hf - 1.0;
    for i in 0..9 {
        let a = -PI * 0.5 + (i as f64 / 8.0 - 0.5) * 2.1 + rng.r(-0.1, 0.1);
        let len = hf * rng.r(0.75, 1.0);
        let mut x = bx;
        let mut y = by;
        let mut k = 0.0;
        while k < len {
            x += a.cos() + rng.r(-0.3, 0.3);
            y += a.sin();
            if x < 0.0 || x >= w as f64 || y < 0.0 {
                break;
            }
            let xi = x as usize;
            let yi = y as usize;
            if xi < w && yi < h {
                m[yi * w + xi] = 1;
            }
            k += 1.0;
        }
    }
    let mut r = hf * 0.3;
    while r < hf {
        let mut a = -PI * 0.95;
        while a < -PI * 0.05 {
            let x = (bx + a.cos() * r * 0.75).round() as i32;
            let y = (by + a.sin() * r).round() as i32;
            if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && hash2(x, y, 9) < 0.7 {
                m[(y as usize) * w + (x as usize)] = 1;
            }
            a += 0.04;
        }
        r += rng.r(2.2, 3.2);
    }
    mask_line(&mut m, w, h, bx, by, bx, by - 3.0, 2.0, 1);
    shade_mask(
        &m,
        w,
        h,
        &[rp],
        ShadeOpts {
            flat: true,
            bias: 0.1,
            outline: false,
            ..ShadeOpts::default()
        },
    )
}

/// Tube sponge cluster (`P.tubes`).
pub fn tubes(rng: &mut Rng, rp: &[u32], inner: &[u32]) -> Spr {
    let n = rng.ri(3, 5) as usize;
    let w = n * 5 + 4;
    let h = rng.ri(14, 24) as usize;
    let mut m = vec![0u8; w * h];
    for i in 0..n {
        let tw = rng.ri(3, 5);
        let x0 = 2 + (i as i32) * 5 + rng.ri(-1, 1);
        let th = (h as f64 * rng.r(0.45, 1.0)).round() as usize;
        let y_top = h.saturating_sub(th);
        for y in y_top..h {
            for x in x0..(x0 + tw) {
                if x >= 0 && (x as usize) < w {
                    m[y * w + (x as usize)] = 1;
                }
            }
        }
        for x in (x0 + 1)..(x0 + tw - 1) {
            if x >= 0 && (x as usize) < w {
                m[y_top * w + (x as usize)] = 2;
            }
        }
    }
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[rp, inner],
        ShadeOpts {
            tex: 0.12,
            seed,
            ..ShadeOpts::default()
        },
    )
}

/// Five-armed starfish (`P.starfish`).
pub fn starfish(rng: &mut Rng, rp: &[u32]) -> Spr {
    let r = rng.ri(3, 5) as usize;
    let w = r * 2 + 1;
    let h = r * 2 + 1;
    let mut m = vec![0u8; w * h];
    let rot = rng.r(0.0, TAU);
    let rf = r as f64;
    for y in 0..h {
        for x in 0..w {
            let dx = x as f64 - rf;
            let dy = y as f64 - rf;
            let a = dy.atan2(dx) + rot;
            let d = dx.hypot(dy);
            let lim = rf * (0.42 + 0.58 * (a * 2.5).cos().abs().powi(3));
            if d <= lim + 0.3 {
                m[y * w + x] = 1;
            }
        }
    }
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[rp],
        ShadeOpts {
            tex: 0.2,
            seed,
            ..ShadeOpts::default()
        },
    )
}

/// Ribbed scallop shell (`P.shell`).
pub fn shell(rng: &mut Rng, rp: &[u32]) -> Spr {
    let w = rng.ri(4, 6) as usize;
    let h = w - 1;
    let mut m = vec![0u8; w * h];
    let wf = w as f64;
    let hf = h as f64;
    for y in 0..h {
        for x in 0..w {
            let dx = (x as f64 + 0.5 - wf * 0.5) / (wf * 0.5);
            let dy = (hf - y as f64 - 0.5) / hf;
            if dx * dx + dy * dy < 1.0 {
                m[y * w + x] = if (x % 2) != 0 { 1 } else { 2 };
            }
        }
    }
    let rp_light: Vec<u32> = rp.iter().map(|&c| mixc(c, 0xFFFF_FFFF, 0.3)).collect();
    shade_mask(&m, w, h, &[rp, &rp_light], ShadeOpts::default())
}

/// Spiny sea urchin (`P.urchin`).
pub fn urchin(_rng: &mut Rng) -> Spr {
    let w = 13;
    let h = 9;
    let mut m = vec![0u8; w * h];
    mask_disc(&mut m, w, h, 6.5, 6.5, 3.4, 3.0, 1);
    for i in 0..11 {
        let a = PI + (i as f64 / 10.0) * PI;
        mask_line(
            &mut m,
            w,
            h,
            6.5,
            6.5,
            6.5 + a.cos() * 6.0,
            6.5 + a.sin() * 6.0,
            1.0,
            2,
        );
    }
    let r1 = ramp(270.0, 0.4, 0.2, 4, 0.3);
    let r2 = ramp(280.0, 0.3, 0.28, 3, 0.3);
    shade_mask(
        &m,
        w,
        h,
        &[&r1, &r2],
        ShadeOpts {
            outline: false,
            ..ShadeOpts::default()
        },
    )
}

/// Fluted classical column, intact or broken (`P.column`).
pub fn column(rng: &mut Rng, h: usize, rp: &[u32], broken: bool) -> Spr {
    let sw = rng.ri(7, 10) as usize;
    let w = sw + 6;
    let mut m = vec![0u8; w * h];
    let top = if broken {
        rng.ri(2, (h as f64 * 0.4).round() as i32)
    } else {
        0
    };
    for y in 0..h {
        for x in 0..w {
            let mut inside = if y + 3 >= h {
                true
            } else if !broken && y < 4 {
                if y < 2 { true } else { x >= 1 && x + 1 < w }
            } else {
                x >= 3 && x < 3 + sw
            };
            if broken {
                let cut = top
                    + (((x as f64 * 1.7).sin().abs() * 3.0)
                        + if (x as f64) > w as f64 * 0.5 {
                            2.0
                        } else {
                            0.0
                        })
                    .round() as i32;
                if (y as i32) < cut {
                    inside = false;
                }
            }
            let mat = if inside && y > 3 && y + 3 < h && ((x - 3) % 3 == 1) {
                2
            } else {
                1
            };
            if inside {
                m[y * w + x] = mat;
            }
        }
    }
    for x in 0..w {
        for y in 0..h {
            if m[y * w + x] != 0 {
                if rng.chance(0.55) {
                    m[y * w + x] = 3;
                }
                break;
            }
        }
    }
    let rp_dark: Vec<u32> = rp.iter().map(|&c| mixc(c, 0, 0.22)).collect();
    let moss = ramp(100.0, 0.45, 0.4, 4, 0.3);
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[rp, &rp_dark, &moss],
        ShadeOpts {
            tex: 0.14,
            seed,
            cap: 4,
            ..ShadeOpts::default()
        },
    )
}

/// Stone ruin arch with voussoir joints and optional moss (`P.arch`).
pub fn arch(rng: &mut Rng, w: usize, h: usize, rp: &[u32], moss: Option<&[u32]>) -> Spr {
    let mut m = vec![0u8; w * h];
    let th = ((w as f64 * 0.16).round() as usize).max(4);
    let cx = w as f64 * 0.5;
    let r_outer = w as f64 * 0.5;
    let r_inner = r_outer - th as f64;
    let spring = r_outer + 1.0;
    for y in 0..h {
        let yf = y as f64;
        for x in 0..w {
            let inside = if yf >= spring {
                x < th || x >= w.saturating_sub(th)
            } else {
                let d = (x as f64 + 0.5 - cx).hypot(yf + 0.5 - spring);
                d <= r_outer && d >= r_inner
            };
            if !inside {
                continue;
            }
            let mut mat = 1u8;
            if yf >= spring {
                if ((yf - spring) % 4.0) == 0.0 {
                    mat = 2;
                }
            } else {
                let a = (yf + 0.5 - spring).atan2(x as f64 + 0.5 - cx);
                if ((a * 7.0 / PI) % 1.0).abs() < 0.12 {
                    mat = 2;
                }
            }
            m[y * w + x] = mat;
        }
    }
    if moss.is_some() {
        for x in 0..w {
            for y in 0..h {
                if m[y * w + x] != 0 {
                    if hash2(x as i32, y as i32, 3) < 0.7 {
                        m[y * w + x] = 3;
                    }
                    break;
                }
            }
        }
    }
    let rp_dark: Vec<u32> = rp.iter().map(|&c| mixc(c, 0, 0.3)).collect();
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[rp, &rp_dark, moss.unwrap_or(rp)],
        ShadeOpts {
            tex: 0.12,
            seed,
            cap: 4,
            ..ShadeOpts::default()
        },
    )
}

/// Terracotta amphora with handles and optional crack hole (`P.amphora`).
pub fn amphora(rng: &mut Rng, h: usize) -> Spr {
    let hf = h as f64;
    let w = (hf * 0.75).round().max(1.0) as usize;
    let wf = w as f64;
    let mut m = vec![0u8; w * h];
    let cx = wf * 0.5;
    for y in 0..h {
        let t = y as f64 / hf;
        let mut r = if t < 0.12 {
            wf * 0.2
        } else if t < 0.25 {
            wf * 0.13
        } else {
            wf * 0.46 * (PI * ((t - 0.18) / 0.95).min(1.0)).sin() + 1.0
        };
        if t > 0.92 {
            r = r.min(wf * 0.18);
        }
        for x in 0..w {
            if (x as f64 + 0.5 - cx).abs() <= r {
                m[y * w + x] = if (y as f64) > hf * 0.45 && (y as f64) < hf * 0.52 {
                    2
                } else {
                    1
                };
            }
        }
    }
    for sgn in [-1.0, 1.0] {
        mask_line(
            &mut m,
            w,
            h,
            cx + sgn * wf * 0.12,
            hf * 0.16,
            cx + sgn * wf * 0.36,
            hf * 0.2,
            1.0,
            1,
        );
        mask_line(
            &mut m,
            w,
            h,
            cx + sgn * wf * 0.36,
            hf * 0.2,
            cx + sgn * wf * 0.32,
            hf * 0.38,
            1.0,
            1,
        );
    }
    if rng.chance(0.6) {
        let hx = cx + rng.r(-2.0, 2.0);
        mask_disc(&mut m, w, h, hx, hf * 0.62, wf * 0.14, hf * 0.1, 3);
    }
    let terr = ramp(16.0, 0.62, 0.42, 5, 0.42);
    let band = ramp(30.0, 0.5, 0.3, 4, 0.3);
    let hole = [hex("#1c0d14")];
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[&terr, &band, &hole],
        ShadeOpts {
            tex: 0.08,
            seed,
            ..ShadeOpts::default()
        },
    )
}

/// Giant clam: `[closed, open]` frames; open frame holds a glowing pearl (`P.clam`).
pub fn clam(rng: &mut Rng, w: usize) -> [Spr; 2] {
    let wf = w as f64;
    let h = (wf * 0.6).round().max(1.0) as usize;
    let hf = h as f64;
    let shell_hue = *rng.pick(&[290.0, 320.0, 200.0]);
    let lip_hue = *rng.pick(&[300.0, 280.0, 330.0]);
    let shell_r = ramp(shell_hue, 0.5, 0.45, 5, 0.45);
    let lip = ramp(lip_hue, 0.75, 0.62, 4, 0.3);
    let inside_r = ramp(330.0, 0.4, 0.18, 3, 0.2);
    let pearl_r = ramp(330.0, 0.25, 0.86, 4, 0.2);

    let mut out: Vec<Spr> = Vec::with_capacity(2);
    for open in [false, true] {
        let mut m = vec![0u8; w * h];
        let mut emis = vec![0u8; w * h];
        let gap = if open { (hf * 0.38).round() as i32 } else { 0 };
        let base = h as i32 - 1;
        for x in 0..w {
            let nx = (x as f64 + 0.5) / wf * 2.0 - 1.0;
            let low_h = (hf * 0.34 * (1.0 - nx * nx).max(0.0).sqrt()).round() as i32;
            for y in (base - low_h).max(0)..=base {
                m[(y as usize) * w + x] = 1;
            }
            let up = (hf * 0.42 * (1.0 - nx * nx).max(0.0).sqrt()).round() as i32;
            let y0 = base - low_h - gap - up;
            let y_end = base - low_h - gap + 1;
            for y in y0..y_end {
                if y >= 0 && (y as usize) < h {
                    m[(y as usize) * w + x] = 1;
                }
            }
            let wave = (x as f64 * 0.9).sin() * 0.8;
            let ly = base - low_h + wave.round() as i32;
            if ly >= 0 && (ly as usize) < h {
                m[(ly as usize) * w + x] = 2;
            }
            let uy = base - low_h - gap + wave.round() as i32;
            if uy >= 0 && (uy as usize) < h {
                m[(uy as usize) * w + x] = 2;
            }
            if open && nx.abs() < 0.8 {
                for y in (base - low_h - gap + 1)..(base - low_h) {
                    if y >= 0 && (y as usize) < h {
                        m[(y as usize) * w + x] = 3;
                    }
                }
            }
        }
        if open {
            let px = wf * 0.5;
            let py = f64::from(base) - (hf * 0.34).round() - f64::from(gap) * 0.45;
            mask_disc(
                &mut m,
                w,
                h,
                px,
                py,
                f64::from(gap) * 0.45,
                f64::from(gap) * 0.45,
                4,
            );
            for i in 0..w * h {
                if m[i] == 4 {
                    emis[i] = 200;
                }
            }
        }
        let mut s = shade_mask(
            &m,
            w,
            h,
            &[&shell_r, &lip, &inside_r, &pearl_r],
            ShadeOpts {
                tex: 0.06,
                seed: 7,
                emis: if open { Some(emis) } else { None },
                ..ShadeOpts::default()
            },
        );
        if open {
            s.lights.push(LightSpec::new(
                wf * 0.5,
                f64::from(base) - (hf * 0.34).round() - f64::from(gap) * 0.45,
                20.0,
                LightColor::Grad(GradId::Rose),
                0.9,
            ));
        }
        out.push(s);
    }
    let mut it = out.into_iter();
    [it.next().unwrap(), it.next().unwrap()]
}

/// Rock with a twisted bonsai pine (`P.bonsai`).
pub fn bonsai(rng: &mut Rng, h: usize) -> Spr {
    let hf = h as f64;
    let w = (hf * 1.5).round().max(1.0) as usize;
    let wf = w as f64;
    let mut m = vec![0u8; w * h];
    let rh = (hf * 0.42).round();
    for x in 0..w {
        let nx = (x as f64 + 0.5) / wf * 2.0 - 1.0;
        let top = rh * (1.0 - nx * nx).max(0.0).powf(0.6) * (0.8 + 0.3 * vn1(x as f64 * 0.3, 7));
        let mut y = h as i32 - 1;
        while (y as f64) >= hf - top && y >= 0 {
            m[(y as usize) * w + x] = 1;
            y -= 1;
        }
    }
    let mut x = wf * 0.45;
    let mut y = hf - rh + 2.0;
    let mut a = -PI * 0.5;
    let mut pts: Vec<(f64, f64)> = Vec::new();
    let steps = (hf * 0.5).ceil() as usize;
    for i in 0..steps {
        a += (i as f64 * 0.35).sin() * 0.16 + rng.r(-0.08, 0.08);
        x += a.cos();
        y += a.sin();
        pts.push((x, y));
        mask_disc(&mut m, w, h, x, y, 1.6, 1.6, 2);
    }
    if !pts.is_empty() {
        for k in 0..4 {
            let idx = ((pts.len() as f64 * (0.4 + k as f64 * 0.17)).floor() as usize) % pts.len();
            let p = pts[idx];
            let dir = if k % 2 != 0 { 1.0 } else { -1.0 };
            let l = rng.r(hf * 0.25, hf * 0.45);
            let ex = p.0 + dir * l;
            let ey = p.1 - rng.r(0.0, hf * 0.12);
            mask_line(&mut m, w, h, p.0, p.1, ex, ey, 1.4, 2);
            mask_disc(&mut m, w, h, ex, ey - 2.0, l * 0.55, 3.2, 3);
        }
    }
    mask_disc(&mut m, w, h, x, y - 2.0, hf * 0.22, 3.5, 3);
    let r_rock = ramp(170.0, 0.18, 0.5, 5, 0.42);
    let r_wood = ramp(28.0, 0.55, 0.32, 4, 0.3);
    let r_leaf = ramp(140.0, 0.55, 0.32, 5, 0.4);
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[&r_rock, &r_wood, &r_leaf],
        ShadeOpts {
            tex: 0.16,
            seed,
            cap: 4,
            ..ShadeOpts::default()
        },
    )
}

/// Three-stone iwagumi aquascape group (`P.iwagumi`).
pub fn iwagumi(rng: &mut Rng, h: usize, rp: &[u32]) -> Spr {
    let hf = h as f64;
    let w = (hf * rng.r(0.75, 1.05)).round().max(3.0) as usize;
    let wf = w as f64;
    let mut z = vec![0.0; w * h];
    let mut t = vec![0.0; w * h];
    let s1 = rng.ri(1, 1_000_000) as u32;
    let side = if rng.chance(0.5) { 1.0 } else { -1.0 };
    let cx0 = wf * (0.5 - side * 0.12);
    let stones = [
        (cx0, hf, wf * rng.r(0.19, 0.24), rng.r(0.08, 0.22) * side),
        (
            cx0 + side * wf * rng.r(0.26, 0.32),
            hf * rng.r(0.5, 0.66),
            wf * rng.r(0.14, 0.18),
            rng.r(0.05, 0.3) * side,
        ),
        (
            cx0 - side * wf * rng.r(0.24, 0.3),
            hf * rng.r(0.22, 0.32),
            wf * rng.r(0.11, 0.15),
            -side * rng.r(0.0, 0.2),
        ),
    ];
    for (k, &(cx, sh, hw, lean)) in stones.iter().enumerate() {
        let ss = s1.wrapping_add((k as u32).wrapping_mul(17));
        let y_start = (hf - sh).floor().max(0.0) as usize;
        for y in y_start..h {
            let yf = y as f64;
            let tv = (hf - yf) / sh;
            let crown = if tv > 0.78 {
                (1.0 - ((tv - 0.78) / 0.22).powf(1.6)).max(0.0).sqrt()
            } else {
                1.0
            };
            let half = hw * (1.05 - 0.3 * tv) * crown * (0.88 + 0.24 * vn1(yf * 0.12, ss));
            if half <= 0.0 {
                continue;
            }
            let c = cx + lean * (hf - yf) * 0.5;
            let skew = (vn1(yf * 0.07, ss.wrapping_add(3)) - 0.5) * hw * 0.5;
            let x0 = (c - half - 3.0).floor() as i32;
            let x1 = (c + half + 3.0).ceil() as i32;
            for xi in x0..=x1 {
                if xi < 0 || xi >= w as i32 {
                    continue;
                }
                let x = xi as usize;
                let xf = x as f64;
                let u = (xf + 0.5 - c - skew) / half;
                if u.abs() >= 1.0 {
                    continue;
                }
                let mut zv = half * 0.8 * (1.0 - u * u).powf(0.4) + 1.0;
                let groove = (xf * 1.1 + vn1(yf * 0.08, ss.wrapping_add(5)) * 5.0)
                    .sin()
                    .max(0.0);
                let gmul = if vn1(xf * 0.5, ss.wrapping_add(6)) > 0.45 {
                    1.0
                } else {
                    0.2
                };
                zv -= 0.9 * groove * gmul;
                let i = y * w + x;
                if zv > z[i] {
                    z[i] = zv.max(0.3);
                    t[i] = if k == 0 { 0.3 } else { 0.0 };
                }
            }
        }
    }
    let mut m = vec![0u8; w * h];
    for i in 0..w * h {
        m[i] = u8::from(z[i] > 0.0);
    }
    solid_mask(&mut m, w, h, 1.2);
    for i in 0..w * h {
        if m[i] == 0 {
            z[i] = 0.0;
        }
    }
    let moss_vec = if rng.chance(0.5) {
        Some(ramp(105.0, 0.45, 0.4, 4, 0.3))
    } else {
        None
    };
    geo_shade(
        w,
        h,
        &z,
        Some(&t),
        rp,
        GeoShadeOpts {
            seed: s1,
            tex: 0.12,
            mottle: 0.14,
            moss: moss_vec.as_deref(),
        },
    )
}

/// Branching mossy driftwood (`P.driftwood`).
pub fn driftwood(rng: &mut Rng, w: usize) -> Spr {
    let wf = w as f64;
    let h = (wf * 0.6).round().max(1.0) as usize;
    let hf = h as f64;
    let mut m = vec![0u8; w * h];
    #[allow(clippy::too_many_arguments)]
    fn branch_rec(
        rng: &mut Rng,
        m: &mut [u8],
        w: usize,
        h: usize,
        x: f64,
        y: f64,
        a: f64,
        len: f64,
        th: f64,
        d: i32,
    ) {
        let x1 = x + a.cos() * len;
        let y1 = y + a.sin() * len;
        mask_line(m, w, h, x, y, x1, y1, th, 1);
        if rng.chance(0.5) {
            mask_disc(
                m,
                w,
                h,
                (x + x1) * 0.5,
                (y + y1) * 0.5 - th * 0.5,
                2.5,
                1.5,
                2,
            );
        }
        if d > 0 {
            for _ in 0..2 {
                let da = rng.r(-0.8, 0.5);
                branch_rec(
                    rng,
                    m,
                    w,
                    h,
                    x1,
                    y1,
                    a + da,
                    len * 0.65,
                    (th - 1.0).max(1.0),
                    d - 1,
                );
            }
        }
    }
    branch_rec(
        rng,
        &mut m,
        w,
        h,
        wf * 0.15,
        hf - 2.0,
        -0.5,
        wf * 0.38,
        3.0,
        3,
    );
    let r_wood = ramp(25.0, 0.4, 0.33, 5, 0.38);
    let r_moss = ramp(110.0, 0.55, 0.38, 4, 0.3);
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[&r_wood, &r_moss],
        ShadeOpts {
            tex: 0.15,
            seed,
            ..ShadeOpts::default()
        },
    )
}

/// Glowing crystal cluster rooted in dark host rock (`P.crystals`).
pub fn crystals(rng: &mut Rng, size: usize, hue: f64) -> Spr {
    let sf = size as f64;
    let w = (sf * 1.3).round().max(1.0) as usize;
    let h = size.max(1);
    let wf = w as f64;
    let hf = h as f64;
    let mut m = vec![0u8; w * h];
    let mut emis = vec![0u8; w * h];
    let s1 = rng.ri(1, 1_000_000) as u32;
    let rh = ((hf * rng.r(0.2, 0.3)).round() as usize).max(4);
    let rhf = rh as f64;
    let rw = wf * rng.r(0.62, 0.82);
    let rcx = wf * 0.5 + rng.r(-wf * 0.06, wf * 0.06);

    let shard = |m: &mut [u8], emis: &mut [u8], bx: f64, by: f64, len: f64, a: f64, cw: f64| {
        let tip_l = (cw * 1.8).max(2.0);
        let mut t = 0.0;
        while t < len {
            let x = bx + a.cos() * t;
            let y = by + a.sin() * t;
            let r = cw * ((len - t) / tip_l).min(1.0) * (0.85 + 0.15 * (t / 3.0).min(1.0));
            let rc = r.ceil() as i32;
            for dx in -rc..=rc {
                let xx = (x + f64::from(dx)).round() as i32;
                let yy = y.round() as i32;
                if xx < 0 || yy < 0 || xx >= w as i32 || yy >= h as i32 || f64::from(dx.abs()) > r {
                    continue;
                }
                let face = if f64::from(dx) < -r * 0.15 { 2 } else { 1 };
                let idx = (yy as usize) * w + (xx as usize);
                m[idx] = face;
                emis[idx] = if face == 2 { 220 } else { 150 };
            }
            t += 1.0;
        }
    };

    let n = rng.ri(3, 6);
    let base_y = hf - rhf * 0.45;
    for k in 0..n {
        let u = (f64::from(k) + 0.5) / f64::from(n) - 0.5;
        let a = -PI * 0.5 + u * 0.8 + rng.r(-0.15, 0.15);
        let len = (hf - rhf * 0.3) * rng.r(0.45, 1.0) * (1.0 - u.abs() * 0.6);
        let cw = rng.r(1.6, 3.2);
        let sy = base_y + rng.r(0.0, 2.0);
        shard(&mut m, &mut emis, rcx + u * rw * 0.45, sy, len, a, cw);
    }

    for x in 0..w {
        let nx = (x as f64 + 0.5 - rcx) / (rw * 0.5);
        if nx.abs() >= 1.15 {
            continue;
        }
        let q = (1.0 - nx * nx).max(0.0);
        let top = (rhf * q.powf(0.5) * (0.75 + 0.45 * vn1(x as f64 * 0.35, s1))
            + if nx.abs() < 1.0 { 1.0 } else { 0.0 })
        .round() as i32;
        let y_min = (h as i32 - top).max(0);
        let mut y = h as i32 - 1;
        while y >= y_min {
            let idx = (y as usize) * w + x;
            m[idx] = 3;
            emis[idx] = 0;
            y -= 1;
        }
    }

    let mut near = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            if m[y * w + x] != 3 {
                continue;
            }
            for d in 1..=3 {
                if near[y * w + x] != 0 {
                    break;
                }
                if y >= d {
                    let up = m[(y - d) * w + x];
                    if up == 1 || up == 2 {
                        near[y * w + x] = (4 - d) as u8;
                    }
                }
            }
        }
    }
    for i in 0..w * h {
        if near[i] != 0 {
            m[i] = 4;
            emis[i] = 30 + near[i] * 25;
        }
    }

    let chips = rng.ri(1, 3);
    for _ in 0..chips {
        let side = if rng.chance(0.5) { -1.0 } else { 1.0 };
        let cx = rcx + side * rw * rng.r(0.45, 0.62);
        let len = rng.r(3.0, (hf * 0.2).max(4.0));
        let a = -PI * 0.5 + side * rng.r(0.25, 0.55);
        let cw = rng.r(0.9, 1.4);
        shard(&mut m, &mut emis, cx, hf - 1.0, len, a, cw);
    }

    let r1 = ramp(hue, 0.7, 0.55, 5, 0.5);
    let r2 = ramp(hue + 20.0, 0.6, 0.78, 4, 0.3);
    let r3 = ramp(245.0, 0.16, 0.2, 5, 0.3);
    let r4 = ramp(hue, 0.4, 0.3, 4, 0.35);
    let mut s = shade_mask(
        &m,
        w,
        h,
        &[&r1, &r2, &r3, &r4],
        ShadeOpts {
            emis: Some(emis),
            tex: 0.08,
            seed: s1,
            ..ShadeOpts::default()
        },
    );
    let c = rgb_arr(hsl(hue, 0.9, 0.62));
    let mut light = LightSpec::new(
        wf * 0.5,
        hf * 0.45,
        sf * 2.2 + 10.0,
        LightColor::Rgb(c),
        0.9,
    );
    light.pulse = true;
    s.lights.push(light);
    s
}

/// Hydrothermal black-smoker chimney with glowing throat and side vents (`P.chimney`).
pub fn chimney(rng: &mut Rng, h: usize) -> Spr {
    let hf = h as f64;
    let w = (hf * 0.75).round().max(3.0) as usize;
    let wf = w as f64;
    let mut m = vec![0u8; w * h];
    let mut emis = vec![0u8; w * h];
    let s1 = rng.ri(1, 1_000_000) as u32;
    let lean = (rng.next() - 0.5) * 0.25;
    let main_x = wf * rng.r(0.42, 0.58);

    let stack =
        |m: &mut [u8], bx: f64, by: f64, top: f64, wb: f64, wt: f64, lean_: f64, ss: u32| {
            let len = (by - top).max(1.0);
            let y_start = (top - 3.0).floor().max(0.0) as usize;
            let y_end = (by.floor() as usize).min(h - 1);
            for y in y_start..=y_end {
                let yf = y as f64;
                let t = (yf - top) / len;
                let cx = bx + lean_ * (by - yf) + (vn1(yf * 0.12, ss) - 0.5) * 2.5;
                let half = (wt + (wb - wt) * t.max(0.0))
                    * (0.82 + 0.35 * vn1(yf * 0.3, ss.wrapping_add(1)))
                    + if vn1(yf * 0.25, ss.wrapping_add(2)) > 0.7 {
                        1.5
                    } else {
                        0.0
                    };
                let x0 = (cx - half - 1.0).floor() as i32;
                let x1 = (cx + half + 1.0).ceil() as i32;
                for xi in x0..=x1 {
                    if xi < 0 || xi >= w as i32 {
                        continue;
                    }
                    let x = xi as usize;
                    let xf = x as f64;
                    let d = (xf + 0.5 - cx).abs();
                    if d > half {
                        continue;
                    }
                    let lip = top
                        + 3.0 * vn1(xf * 0.9, ss.wrapping_add(4))
                        + if hash2(xi, 1, ss) < 0.2 { 1.5 } else { 0.0 }
                        - if d < half * 0.35 { 0.0 } else { 1.2 };
                    if yf < lip {
                        continue;
                    }
                    let i = y * w + x;
                    let mat = if (yf < lip + 2.2 && d < half - 0.8)
                        || (hash2(xi >> 1, (y as i32) >> 1, ss) < 0.06 && d < half - 1.0)
                    {
                        2
                    } else {
                        1
                    };
                    if m[i] == 0 || mat == 2 {
                        m[i] = mat;
                    }
                }
            }
        };

    let main_top = rng.r(0.0, 4.0);
    stack(
        &mut m,
        main_x,
        hf - 1.0,
        main_top,
        wf * 0.36,
        wf * 0.1,
        lean,
        s1,
    );

    let mut side_lights: Vec<(f64, f64)> = Vec::new();
    let n_side = rng.ri(0, 2);
    for k in 0..n_side {
        let side = if k == 0 {
            if rng.chance(0.5) { -1.0 } else { 1.0 }
        } else {
            -1.0
        };
        let by = (hf * rng.r(0.4, 0.75)).round();
        let bx = main_x + side * wf * rng.r(0.12, 0.2);
        let top = by - hf * rng.r(0.18, 0.34);
        let sl = side * rng.r(0.1, 0.35);
        stack(
            &mut m,
            bx,
            by,
            top,
            wf * 0.12,
            wf * 0.06,
            sl,
            s1.wrapping_add(50).wrapping_add((k as u32).wrapping_mul(9)),
        );
        side_lights.push((bx + side * 0.25 * (by - top), top + 1.0));
    }

    solid_mask(&mut m, w, h, 1.1);
    for i in 0..w * h {
        if m[i] == 2 {
            emis[i] = 255;
        }
    }
    let r_rock = ramp(250.0, 0.12, 0.2, 5, 0.25);
    let r_hot = ramp(22.0, 1.0, 0.55, 3, 0.25);
    let mut s = shade_mask(
        &m,
        w,
        h,
        &[&r_rock, &r_hot],
        ShadeOpts {
            emis: Some(emis),
            tex: 0.2,
            seed: s1,
            ..ShadeOpts::default()
        },
    );
    let mut main_l = LightSpec::new(main_x, 2.0, 30.0, LightColor::Rgb([255, 120, 50]), 1.0);
    main_l.flick = true;
    s.lights.push(main_l);
    for (lx, ly) in side_lights {
        let mut sl = LightSpec::new(lx, ly, 16.0, LightColor::Rgb([255, 120, 50]), 0.6);
        sl.flick = true;
        s.lights.push(sl);
    }
    s.top = Some((main_x.round() as i32, 0));
    s
}

/// Bioluminescent spotted mushroom (`P.mushroom`).
pub fn mushroom(rng: &mut Rng, hue: f64) -> Spr {
    let h = rng.ri(7, 13) as usize;
    let hf = h as f64;
    let w = (hf * 0.9).round().max(3.0) as usize;
    let wf = w as f64;
    let mut m = vec![0u8; w * h];
    let mut emis = vec![0u8; w * h];
    let ch = (hf * 0.42).round() as usize;
    let chf = ch as f64;
    mask_disc(&mut m, w, h, wf * 0.5, chf, wf * 0.5, chf, 1);
    for y in ch..h {
        for x in 0..w {
            if y > ch && (y - ch) < 1 && (x as f64 + 0.5 - wf * 0.5).abs() < wf * 0.5 {
                m[y * w + x] = 0;
            }
        }
    }
    let sx0 = (wf * 0.5 - 1.0).floor().max(0.0) as usize;
    let sx1 = ((wf * 0.5).floor() as usize).min(w - 1);
    for y in ch..h {
        for x in sx0..=sx1 {
            m[y * w + x] = 2;
        }
    }
    for y in 0..(ch + 1).min(h) {
        for x in 0..w {
            if m[y * w + x] == 1 {
                emis[y * w + x] = 140;
                if hash2(x as i32, y as i32, 4) < 0.18 {
                    m[y * w + x] = 3;
                    emis[y * w + x] = 255;
                }
            }
        }
    }
    let r1 = ramp(hue, 0.7, 0.55, 5, 0.45);
    let r2 = ramp(60.0, 0.2, 0.75, 3, 0.2);
    let r3 = ramp(hue + 30.0, 0.4, 0.85, 3, 0.1);
    let mut s = shade_mask(
        &m,
        w,
        h,
        &[&r1, &r2, &r3],
        ShadeOpts {
            emis: Some(emis),
            ..ShadeOpts::default()
        },
    );
    let mut l = LightSpec::new(
        wf * 0.5,
        chf * 0.6,
        22.0,
        LightColor::Rgb(rgb_arr(hsl(hue, 0.85, 0.6))),
        0.75,
    );
    l.pulse = true;
    s.lights.push(l);
    s
}

/// Leafy seabed bush with optional flowers (`P.bush`).
pub fn bush(rng: &mut Rng, w: usize, leaf: &[u32], flower: Option<&[u32]>) -> Spr {
    let wf = w as f64;
    let h = (wf * 0.6).round().max(1.0) as usize;
    let hf = h as f64;
    let mut m = vec![0u8; w * h];
    let s1 = rng.ri(1, 1_000_000) as u32;
    for y in 0..h {
        for x in 0..w {
            let dx = (x as f64 + 0.5 - wf * 0.5) / (wf * 0.5);
            let dy = (hf - y as f64 - 0.5) / hf;
            if dx * dx + dy * dy * 1.1 < 0.85 + 0.3 * vn2(x as f64 * 0.4, y as f64 * 0.4, s1) {
                m[y * w + x] = 1;
                if flower.is_some() && hash2(x as i32, y as i32, s1) < 0.09 {
                    m[y * w + x] = 2;
                }
            }
        }
    }
    shade_mask(
        &m,
        w,
        h,
        &[leaf, flower.unwrap_or(leaf)],
        ShadeOpts {
            tex: 0.25,
            seed: s1,
            ..ShadeOpts::default()
        },
    )
}

/// Treasure chest: `[closed, open]` frames; open frame shows glowing gold (`P.chest`).
pub fn chest(_rng: &mut Rng, w: usize) -> [Spr; 2] {
    let wf = w as f64;
    let h = (wf * 0.95).round().max(2.0) as usize;
    let hf = h as f64;
    let wood = ramp(28.0, 0.55, 0.36, 5, 0.42);
    let iron = ramp(220.0, 0.12, 0.45, 4, 0.4);
    let gold = ramp(45.0, 0.9, 0.58, 5, 0.42);

    let mut out: Vec<Spr> = Vec::with_capacity(2);
    for open in [false, true] {
        let mut m = vec![0u8; w * h];
        let mut emis = vec![0u8; w * h];
        let box_top = (hf * 0.45).round() as usize;
        for y in box_top..h {
            for x in 0..w {
                let mut mat = 1u8;
                if x < 2 || x + 2 >= w || y == box_top || (y - box_top).is_multiple_of(5) {
                    mat = 2;
                }
                if (x as f64 + 0.5 - wf * 0.5).abs() < 1.5 && y < box_top + 4 {
                    mat = 3;
                }
                m[y * w + x] = mat;
            }
        }
        if !open {
            let y_start = (hf * 0.18).round() as usize;
            let denom = (box_top as f64 - hf * 0.18).max(1.0);
            for y in y_start..box_top {
                let dy = (box_top as f64 - y as f64) / denom;
                for x in 0..w {
                    let dx = (x as f64 + 0.5 - wf * 0.5).abs() / (wf * 0.5);
                    if dx * dx + dy * dy * 0.6 <= 1.05 {
                        m[y * w + x] = if x < 2 || x + 2 >= w { 2 } else { 1 };
                    }
                }
            }
        } else {
            let x0 = (wf * 0.05).round() as usize;
            let x1 = ((wf * 0.95).round() as usize).min(w);
            for y in 0..box_top {
                for x in x0..x1 {
                    if y < 3 && (x as f64) > wf * 0.12 {
                        m[y * w + x] = if y == 0 { 2 } else { 1 };
                    }
                }
            }
            let gy0 = (hf * 0.28).round() as usize;
            let gy1 = (box_top + 2).min(h);
            for y in gy0..gy1 {
                for x in 2..w.saturating_sub(2) {
                    let dx = (x as f64 + 0.5 - wf * 0.5).abs() / (wf * 0.5);
                    if ((box_top + 2) as f64 - y as f64) < (1.0 - dx * dx) * hf * 0.2 + 2.0 {
                        m[y * w + x] = 4;
                        emis[y * w + x] = 160;
                    }
                }
            }
        }
        let mut s = shade_mask(
            &m,
            w,
            h,
            &[&wood, &iron, &gold, &gold],
            ShadeOpts {
                emis: if open { Some(emis) } else { None },
                tex: 0.1,
                seed: 11,
                ..ShadeOpts::default()
            },
        );
        if open {
            s.lights.push(LightSpec::new(
                wf * 0.5,
                box_top as f64 - 2.0,
                40.0,
                LightColor::Rgb(LIGHT_GOLD),
                1.0,
            ));
        }
        out.push(s);
    }
    let mut it = out.into_iter();
    [it.next().unwrap(), it.next().unwrap()]
}

/// Wooden barrel with iron hoops (`P.barrel`).
pub fn barrel(rng: &mut Rng, h: usize) -> Spr {
    let hf = h as f64;
    let w = (hf * 0.75).round().max(3.0) as usize;
    let wf = w as f64;
    let mut m = vec![0u8; w * h];
    for y in 0..h {
        let t = y as f64 / hf;
        let r = wf * 0.5 * (0.82 + 0.18 * (PI * t).sin());
        for x in 0..w {
            let d = (x as f64 + 0.5 - wf * 0.5).abs();
            if d <= r {
                let mut mat = 1u8;
                if (t - 0.2).abs() < 0.06 || (t - 0.8).abs() < 0.06 {
                    mat = 2;
                } else if (x * 4) / w != ((x + 1) * 4) / w {
                    mat = 3;
                }
                m[y * w + x] = mat;
            }
        }
    }
    let r_wood = ramp(32.0, 0.5, 0.4, 5, 0.4);
    let r_iron = ramp(220.0, 0.1, 0.42, 4, 0.35);
    let r_seam = ramp(28.0, 0.5, 0.25, 3, 0.2);
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[&r_wood, &r_iron, &r_seam],
        ShadeOpts {
            tex: 0.12,
            seed,
            ..ShadeOpts::default()
        },
    )
}

/// Rusted iron ship anchor (`P.anchor`).
pub fn anchor(_rng: &mut Rng, h: usize) -> Spr {
    let hf = h as f64;
    let w = (hf * 0.8).round().max(4.0) as usize;
    let wf = w as f64;
    let mut m = vec![0u8; w * h];
    let cx = wf * 0.5;
    mask_line(&mut m, w, h, cx, 4.0, cx, hf - 3.0, 2.2, 1);
    mask_disc(&mut m, w, h, cx, 2.5, 2.5, 2.5, 1);
    mask_disc(&mut m, w, h, cx, 2.5, 1.0, 1.0, 0);
    mask_line(
        &mut m,
        w,
        h,
        cx - wf * 0.28,
        hf * 0.25,
        cx + wf * 0.28,
        hf * 0.25,
        1.6,
        1,
    );
    let mut a = 0.0;
    while a <= PI {
        mask_disc(
            &mut m,
            w,
            h,
            cx + a.cos() * wf * 0.42,
            hf - 5.0 + a.sin() * 3.0,
            1.2,
            1.2,
            1,
        );
        a += 0.05;
    }
    mask_line(
        &mut m,
        w,
        h,
        cx - wf * 0.42,
        hf - 5.0,
        cx - wf * 0.46,
        hf - 9.0,
        2.0,
        1,
    );
    mask_line(
        &mut m,
        w,
        h,
        cx + wf * 0.42,
        hf - 5.0,
        cx + wf * 0.46,
        hf - 9.0,
        2.0,
        1,
    );
    for (i, cell) in m.iter_mut().enumerate() {
        if *cell != 0 && hash2(i as i32, 0, 5) < 0.25 {
            *cell = 2;
        }
    }
    let r_iron = ramp(215.0, 0.12, 0.4, 5, 0.4);
    let r_rust = ramp(20.0, 0.6, 0.35, 4, 0.3);
    shade_mask(
        &m,
        w,
        h,
        &[&r_iron, &r_rust],
        ShadeOpts {
            tex: 0.1,
            seed: 2,
            ..ShadeOpts::default()
        },
    )
}

/// Sunken ship's bow section with 13 materials, broken mast, portholes, chain, and weed (`P.hull`).
pub fn hull(rng: &mut Rng, w: usize) -> Spr {
    let wf = w as f64;
    let h = (wf * 0.72).round().max(12.0) as usize;
    let hf = h as f64;
    let n = w * h;
    let mut m = vec![0u8; n];
    let mut vb = vec![0.0f64; n];
    let mut emis = vec![0u8; n];
    let s1 = rng.ri(1, 1_000_000) as u32;

    let y_d = |x: f64| -> f64 {
        hf * 0.4 + (x / wf) * hf * 0.13 - hf * 0.13 * (1.0 - x / (wf * 0.3)).max(0.0).powi(2)
    };
    let y_b = hf - 2.0;
    let yd0 = y_d(0.0);
    let bow_x = |y: f64| -> f64 {
        let t = clamp((y - yd0) / (y_b - yd0), 0.0, 1.0);
        wf * 0.03 + wf * 0.17 * t * t
    };

    const NS: usize = 7;
    let mut strake_end = [0.0f64; NS];
    for (k, slot) in strake_end.iter_mut().enumerate() {
        *slot = wf * (0.58 + 0.3 * (k as f64 / (NS - 1) as f64) + rng.r(-0.05, 0.06));
    }

    let set = |m: &mut [u8], vb: &mut [f64], x: f64, y: f64, v: u8, b: f64| {
        let xi = x.round() as i32;
        let yi = y.round() as i32;
        if xi < 0 || yi < 0 || xi >= w as i32 || yi >= h as i32 {
            return;
        }
        let idx = (yi as usize) * w + (xi as usize);
        m[idx] = v;
        vb[idx] = b;
    };

    // 1) Interior shadow behind the torn stern.
    for x in 0..w {
        let xf = x as f64;
        let top = y_d(xf) + 3.0;
        let mut y = top.ceil();
        while y <= y_b {
            if xf >= bow_x(y) && xf < wf * 0.94 - (y_b - y) * 0.05 {
                set(&mut m, &mut vb, xf, y, 6, -0.1 * ((y_b - y) / hf));
            }
            y += 1.0;
        }
    }

    // 2) Ribs and a deck beam inside the opening.
    let mut rx = wf * 0.6;
    while rx < wf * 0.93 {
        let broken = rng.next() < 0.35;
        let ydr = y_d(rx);
        let top = ydr - 1.0
            + if broken {
                rng.r(4.0, (y_b - ydr) * 0.6)
            } else {
                0.0
            };
        let mut y = top;
        while y <= y_b {
            let o = ((y - ydr) / (y_b - ydr)).powi(2) * 2.5;
            set(&mut m, &mut vb, rx + o, y, 5, 0.12);
            set(&mut m, &mut vb, rx + o + 1.0, y, 5, -0.12);
            y += 1.0;
        }
        rx += rng.r(5.5, 7.0);
    }
    let mut x_beam = wf * 0.6;
    while x_beam < wf * 0.84 {
        if vn1(x_beam * 0.3, s1.wrapping_add(9)) > 0.3 {
            let yd = y_d(x_beam);
            set(&mut m, &mut vb, x_beam, yd + 4.0, 5, 0.15);
            set(&mut m, &mut vb, x_beam, yd + 5.0, 5, -0.1);
        }
        x_beam += 1.0;
    }

    // 3) Planking, strake by strake, with butt joints and torn stern ends.
    let mut butts = [0.0f64; NS];
    for slot in &mut butts {
        *slot = rng.r(0.0, 18.0);
    }
    let mut shade = [0.0f64; NS * 12];
    for slot in &mut shade {
        *slot = rng.r(-0.07, 0.07);
    }
    for x in 0..w {
        let xf = x as f64;
        let d = y_d(xf);
        let mut y = d.ceil();
        while y <= y_b {
            if xf < bow_x(y) {
                y += 1.0;
                continue;
            }
            let rel = (y - d) / (y_b - d);
            let sk = ((rel * NS as f64).floor() as isize).clamp(0, NS as isize - 1) as usize;
            let fr = rel * NS as f64 - sk as f64;
            let end = strake_end[sk] + (vn1(y * 0.9 + sk as f64 * 7.0, s1) - 0.5) * 5.0;
            if xf > end {
                y += 1.0;
                continue;
            }
            let seg = ((xf + butts[sk]) / 18.0).floor() as i32;
            let bx = (xf + butts[sk]) % 18.0;
            let sh_idx = ((sk * 12) as i32 + seg).rem_euclid(shade.len() as i32) as usize;
            let mut mat = 1u8;
            let mut b = 0.16 - rel * 0.32 + shade[sh_idx];
            if fr < 1.0 / ((y_b - d) / NS as f64) || (bx < 1.0 && hash2(seg, sk as i32, s1) < 0.8) {
                mat = 2;
            }
            if y - d < 2.2 {
                mat = 3;
                b = 0.25;
            } else if sk == 0 && y - d > 3.0 && y - d < 6.5 {
                mat = if vn2(xf * 0.25, y * 0.5, s1.wrapping_add(3)) < 0.66 {
                    4
                } else {
                    1
                };
            }
            if xf > end - 1.5 && mat != 3 {
                b -= 0.18;
            }
            set(&mut m, &mut vb, xf, y, mat, b);
            y += 1.0;
        }
    }

    // Keel along the bottom, stem post up the bow.
    let mut xk = bow_x(y_b);
    while xk < wf * 0.92 {
        set(&mut m, &mut vb, xk, y_b, 3, -0.1);
        set(&mut m, &mut vb, xk, y_b - 1.0, 3, 0.05);
        xk += 1.0;
    }
    let mut ys = yd0 - 3.0;
    while ys <= y_b {
        let bx = bow_x(ys);
        set(&mut m, &mut vb, bx - 1.0, ys, 3, 0.2);
        set(&mut m, &mut vb, bx, ys, 3, 0.0);
        ys += 1.0;
    }

    // 4) Railing: stanchions and broken top rail.
    let mut rail_xs = Vec::new();
    let mut xr = wf * 0.08;
    while xr < wf * 0.58 {
        rail_xs.push(xr);
        xr += 7.0;
    }
    for x in rail_xs {
        let d = y_d(x);
        let hh = if rng.next() < 0.2 { 2.0 } else { 5.0 };
        let mut y = d - hh;
        while y < d {
            set(&mut m, &mut vb, x, y, 3, 0.1);
            y += 1.0;
        }
    }
    let mut xtop = wf * 0.08;
    while xtop < wf * 0.58 {
        if vn1(xtop * 0.18, s1.wrapping_add(4)) > 0.32 {
            set(&mut m, &mut vb, xtop, y_d(xtop) - 5.0, 3, 0.25);
        }
        xtop += 1.0;
    }

    // 5) Broken mast with dangling yard and rope.
    let mx = wf * 0.4;
    let md = y_d(mx);
    let tx = mx + wf * 0.06;
    let ty = hf * 0.04;
    mask_line(&mut m, w, h, mx, md, tx, ty, 3.2, 12);
    for k in 0..3 {
        let off_y = if k == 1 {
            2.0
        } else if k == 0 {
            1.0
        } else {
            0.0
        };
        set(
            &mut m,
            &mut vb,
            tx + f64::from(k) - 1.0,
            ty - 1.0 - off_y,
            12,
            0.0,
        );
    }
    let ya = (wf * 0.3, hf * 0.18);
    let yb2 = (wf * 0.56, hf * 0.3);
    mask_line(&mut m, w, h, ya.0, ya.1, yb2.0, yb2.1, 2.0, 12);
    for i in 0..=14 {
        let t = f64::from(i) / 14.0;
        set(
            &mut m,
            &mut vb,
            lerp(yb2.0, wf * 0.62, t),
            lerp(yb2.1, y_d(wf * 0.62) - 1.0, t) + (t * PI).sin() * 2.0,
            13,
            0.0,
        );
    }
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if m[i] == 12 {
                let dx = x as f64 - (mx + (tx - mx) * (md - y as f64) / (md - ty));
                vb[i] = -dx * 0.12;
            }
        }
    }

    // 6) Portholes: brass ring, dark glass; one is broken open.
    let pr = (wf * 0.026).max(2.4);
    let mut ports: Vec<(f64, f64)> = Vec::new();
    let on_plank = |m: &[u8], cx: f64, cy: f64, r: f64| -> bool {
        let y0 = (cy - r).floor() as i32;
        let y1 = (cy + r).ceil() as i32;
        let x0 = (cx - r).floor() as i32;
        let x1 = (cx + r).ceil() as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = f64::from(x) - cx;
                let dy = f64::from(y) - cy;
                if dx * dx + dy * dy > r * r {
                    continue;
                }
                if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                    return false;
                }
                let v = m[(y as usize) * w + (x as usize)];
                if v != 1 && v != 2 && v != 4 {
                    return false;
                }
            }
        }
        true
    };
    let mut slot = 0usize;
    for k in 0..4usize {
        let mut px = -1.0;
        let mut py = 0.0;
        while slot < 6 && px < 0.0 {
            let x = wf * (0.14 + slot as f64 * 0.095);
            let y = y_d(x) + 9.0 + pr * 0.4;
            if on_plank(&m, x, y, pr + 2.3) {
                px = x;
                py = y;
            }
            slot += 1;
        }
        if px < 0.0 {
            break;
        }
        ports.push((px, py));
        mask_disc(&mut m, w, h, px, py, pr + 1.3, pr + 1.3, 7);
        mask_disc(&mut m, w, h, px, py, pr, pr, if k == 2 { 6 } else { 8 });
        let y0 = (py - pr - 2.0).floor() as i32;
        let y1 = (py + pr + 2.0).floor() as i32;
        let x0 = (px - pr - 2.0).floor() as i32;
        let x1 = (px + pr + 2.0).floor() as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                    continue;
                }
                let i = (y as usize) * w + (x as usize);
                if m[i] == 7 {
                    vb[i] = (py - f64::from(y)) * 0.12 + (px - f64::from(x)) * 0.05;
                }
                if m[i] == 8 {
                    vb[i] = (f64::from(y) - py) * 0.1;
                    emis[i] = 200;
                    if f64::from(x) < px && f64::from(y) < py && (x + y) % 3 == 0 {
                        vb[i] += 0.5;
                    }
                }
            }
        }
    }

    // Anchor chain from the hawse hole down the bow.
    let hx = bow_x(yd0 + 6.0) + 3.0;
    let hy = y_d(hx) + 5.0;
    mask_disc(&mut m, w, h, hx, hy, 1.6, 1.6, 7);
    let mut yc = hy + 2.0;
    while yc < y_b - 2.0 {
        let xc = hx - 2.0 + (yc * 0.3).sin() * 0.8 - (yc - hy) * 0.05;
        if (yc as i32) % 2 == 0 {
            set(&mut m, &mut vb, xc, yc, 11, 0.1);
        } else {
            set(&mut m, &mut vb, xc - 0.6, yc, 11, -0.1);
            set(&mut m, &mut vb, xc + 0.6, yc, 11, -0.1);
        }
        yc += 1.0;
    }

    // 7) Barnacles low on the hull, moss along tops, weed strands hanging down.
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mt = m[i];
            if mt != 1 && mt != 2 && mt != 4 {
                continue;
            }
            let yd = y_d(x as f64);
            let low = (y as f64 - yd) / (y_b - yd);
            if low > 0.5
                && vn2(x as f64 * 0.3, y as f64 * 0.3, s1.wrapping_add(7)) > 0.8 - low * 0.1
                && hash2(x as i32, y as i32, s1) < 0.42
            {
                m[i] = 9;
                vb[i] = hash2(x as i32, y as i32, s1.wrapping_add(1)) * 0.5 - 0.1;
            }
        }
    }
    let mut top = vec![-1i32; w];
    for x in 0..w {
        for y in 0..h {
            if m[y * w + x] != 0 {
                top[x] = y as i32;
                break;
            }
        }
    }
    for x in 0..w {
        let t = top[x];
        if t < 0 {
            continue;
        }
        let tu = t as usize;
        let top_mat = m[tu * w + x];
        if top_mat == 12 || top_mat == 13 {
            continue;
        }
        let th = 1 + (vn1(x as f64 * 0.4, s1.wrapping_add(11)) * 2.2) as usize;
        for y in tu..(tu + th).min(h) {
            let mt = m[y * w + x];
            if mt != 0 && mt != 7 {
                m[y * w + x] = 10;
                vb[y * w + x] = if y == tu { 0.25 } else { 0.0 };
            }
        }
    }
    let weed_count = (wf / 9.0).round() as usize;
    for _ in 0..weed_count {
        let x0 = rng.r(wf * 0.06, wf * 0.85);
        let y0 = if rng.next() < 0.6 {
            y_d(x0) - 4.0
        } else {
            y_d(x0) + 1.0
        };
        let len = rng.r(4.0, 11.0);
        let ph = rng.r(0.0, 6.0);
        let mut j = 0.0;
        while j < len {
            set(
                &mut m,
                &mut vb,
                x0 + (j * 0.6 + ph).sin() * 1.1,
                y0 + j,
                10,
                0.1 - j / len * 0.3,
            );
            j += 1.0;
        }
    }

    // 13 material ramps.
    let rp: [Vec<u32>; 13] = [
        ramp(27.0, 0.44, 0.35, 6, 0.42), // 1 plank
        ramp(22.0, 0.45, 0.17, 3, 0.1),  // 2 seam
        ramp(20.0, 0.42, 0.24, 5, 0.3),  // 3 rail, keel, stem
        ramp(178.0, 0.3, 0.44, 5, 0.32), // 4 faded teal paint
        ramp(26.0, 0.4, 0.27, 5, 0.32),  // 5 ribs
        ramp(225.0, 0.35, 0.1, 3, 0.08), // 6 dark interior
        ramp(42.0, 0.72, 0.5, 5, 0.42),  // 7 brass
        ramp(190.0, 0.55, 0.22, 4, 0.2), // 8 porthole glass
        ramp(38.0, 0.12, 0.66, 4, 0.3),  // 9 barnacles
        ramp(98.0, 0.48, 0.34, 5, 0.32), // 10 moss and weed
        ramp(205.0, 0.1, 0.3, 3, 0.2),   // 11 iron chain
        ramp(30.0, 0.4, 0.31, 5, 0.38),  // 12 mast and yard
        ramp(35.0, 0.25, 0.45, 3, 0.2),  // 13 rope
    ];

    let mut s = Spr::new(w, h);
    let cap = 5i32;
    let wi = w as i32;
    let hi = h as i32;
    let dist = |x: i32, y: i32, dx: i32, dy: i32| -> i32 {
        let mut d = 0;
        let mut xx = x;
        let mut yy = y;
        while d < cap {
            xx += dx;
            yy += dy;
            if xx < 0 || yy < 0 || xx >= wi || yy >= hi || m[(yy as usize) * w + (xx as usize)] == 0
            {
                break;
            }
            d += 1;
        }
        d + 1
    };
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mt = m[i];
            if mt == 0 {
                continue;
            }
            let xi = x as i32;
            let yi = y as i32;
            let du = dist(xi, yi, 0, -1);
            let dd = dist(xi, yi, 0, 1);
            let dl = dist(xi, yi, -1, 0);
            let dr = dist(xi, yi, 1, 0);
            let mut v = 0.5
                + 0.18 * f64::from(dd - du) / f64::from(dd + du)
                + 0.1 * f64::from(dr - dl) / f64::from(dl + dr)
                + vb[i]
                + (hash2(xi, yi, s1.wrapping_add(2)) - 0.5) * 0.12;
            if dd == 1 {
                v -= 0.16;
            }
            if du == 1 {
                v += 0.1;
            }
            if mt == 1 {
                v += (vn2(x as f64 * 0.5, y as f64 * 2.2, s1.wrapping_add(5)) - 0.5) * 0.18;
            }
            let r = &rp[(mt - 1) as usize];
            let rn = r.len();
            let idx = (v * rn as f64 + (bayer(x, y) - 0.5) * 0.8).floor() as isize;
            s.px[i] = r[idx.clamp(0, rn as isize - 1) as usize];
        }
    }
    s.lit = Some(emis);
    let port_count = ports.len();
    for (k, (px, py)) in ports.into_iter().enumerate() {
        if k != 2 || port_count < 3 {
            let mut l = LightSpec::new(px, py, 22.0, LightColor::Rgb(LIGHT_WARM), 0.7);
            l.night = true;
            l.flick = true;
            s.lights.push(l);
        }
    }
    s
}

/// Brass diving helmet landmark with round viewports (`P.helmet`).
pub fn helmet(_rng: &mut Rng, h: usize) -> Spr {
    let hf = h as f64;
    let w = (hf * 1.05).round().max(4.0) as usize;
    let wf = w as f64;
    let mut m = vec![0u8; w * h];
    let mut emis = vec![0u8; w * h];
    mask_disc(&mut m, w, h, wf * 0.5, hf * 0.48, wf * 0.44, hf * 0.45, 1);
    let y0 = (hf * 0.86).round() as usize;
    let x0 = (wf * 0.12).round() as usize;
    let x1 = ((wf * 0.88).round() as usize).min(w);
    for y in y0..h {
        for x in x0..x1 {
            m[y * w + x] = 2;
        }
    }
    let ports = [
        (0.5, 0.46, 0.17),
        (0.2, 0.5, 0.1),
        (0.8, 0.5, 0.1),
        (0.5, 0.16, 0.08),
    ];
    for (px, py, pr) in ports {
        mask_disc(
            &mut m,
            w,
            h,
            wf * px,
            hf * py,
            wf * pr + 1.5,
            wf * pr + 1.5,
            2,
        );
        mask_disc(&mut m, w, h, wf * px, hf * py, wf * pr, wf * pr, 3);
    }
    for i in 0..w * h {
        if m[i] == 3 {
            emis[i] = 90;
        }
    }
    let mut a = 0.0_f64;
    while a < TAU {
        let x = (wf * 0.5 + a.cos() * wf * 0.3).round() as i32;
        let y = (hf * 0.5 + a.sin() * hf * 0.3).round() as i32;
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            let idx = (y as usize) * w + (x as usize);
            if m[idx] == 1 {
                m[idx] = 4;
            }
        }
        a += 0.6;
    }
    let r1 = ramp(34.0, 0.62, 0.5, 6, 0.5);
    let r2 = ramp(42.0, 0.75, 0.58, 5, 0.45);
    let r3 = ramp(215.0, 0.55, 0.22, 4, 0.3);
    let r4 = ramp(45.0, 0.8, 0.75, 3, 0.2);
    let mut s = shade_mask(
        &m,
        w,
        h,
        &[&r1, &r2, &r3, &r4],
        ShadeOpts {
            emis: Some(emis),
            tex: 0.07,
            seed: 5,
            cap: 8,
            ..ShadeOpts::default()
        },
    );
    let mut l = LightSpec::new(
        wf * 0.5,
        hf * 0.46,
        34.0,
        LightColor::Rgb([120, 190, 255]),
        0.7,
    );
    l.night = true;
    s.lights.push(l);
    s
}

/// Hanging cave stalactite anchored at top (`ay = 0`, `P.stalactite`).
pub fn stalactite(rng: &mut Rng, h: usize, rp: &[u32]) -> Spr {
    let hf = h as f64;
    let w = ((hf * rng.r(0.3, 0.5)).round() as usize).max(3);
    let wf = w as f64;
    let mut m = vec![0u8; w * h];
    for y in 0..h {
        let r = wf * 0.5 * (1.0 - y as f64 / hf).powf(0.8);
        for x in 0..w {
            if (x as f64 + 0.5 - wf * 0.5).abs() <= r {
                m[y * w + x] = 1;
            }
        }
    }
    let seed = rng.ri(1, 1_000_000) as u32;
    let mut s = shade_mask(
        &m,
        w,
        h,
        &[rp],
        ShadeOpts {
            tex: 0.2,
            seed,
            ..ShadeOpts::default()
        },
    );
    s.ay = 0;
    s
}

/// Large natural rock arch for the middle distance (`P.bigArch`).
pub fn big_arch(rng: &mut Rng, w: usize, rp: &[u32]) -> Spr {
    let wf = w as f64;
    let h = (wf * rng.r(0.6, 0.85)).round().max(8.0) as usize;
    let hf = h as f64;
    let mut m = vec![0u8; w * h];
    let s1 = rng.ri(1, 1_000_000) as u32;
    let cx = wf * rng.r(0.42, 0.58);
    let hole = (wf * rng.r(0.15, 0.21))
        .min(cx - wf * 0.24)
        .min(wf * 0.76 - cx)
        .max(1.0);
    let hy = hf * 0.74;
    let hr = hf * 0.33;
    let peaks = rng.ri(2, 3);
    let prof = crag_top(rng, w, h, Some(peaks), 0.8, false);
    let mut tops = vec![0.0f64; w];
    let mut mx = 1.0f64;
    for x in 0..w {
        let xf = x as f64;
        let nx = (xf + 0.5) / wf * 2.0 - 1.0;
        let dome =
            (1.0 - nx.abs().powf(2.2)).max(0.0).powf(0.7) * (0.75 + 0.25 * fbm1(xf * 0.06, s1, 3));
        let mut top = hf * dome * 0.5
            + prof[x] * 0.62
            + 5.0 * ridge1(xf / 11.0, s1.wrapping_add(3), 4)
            + 2.5 * (hash2((xf / 7.0).floor() as i32, 0, s1) - 0.5);
        top = top.max(hf * 0.22 * ((1.0 - nx.abs()) * 6.0).min(1.0));
        tops[x] = top;
        mx = mx.max(top);
    }
    let sc = ((hf - 1.0) / mx).min(1.25);
    let bridge = (hf * 0.2).max(7.0);
    for x in 0..w {
        let xf = x as f64;
        let mut top = tops[x] * sc;
        let ddx = (xf + 0.5 - cx) / (hole + 3.0);
        if ddx.abs() < 1.0 {
            let need = hf - hy + hr * (1.0 - ddx * ddx).sqrt() + bridge;
            if top < need {
                top = need + 3.0 * ridge1(xf / 9.0, s1.wrapping_add(11), 4);
            }
        }
        top = top.min(hf);
        let y_min = (hf - top).ceil().max(0.0) as i32;
        let mut y = h as i32 - 1;
        while y >= y_min {
            let yf = y as f64;
            let dx = (xf + 0.5 - cx) / hole;
            let dy = (yf + 0.5 - hy) / hr;
            if !(dx * dx + dy * dy < 1.0 && yf > hf * 0.3) {
                m[(y as usize) * w + x] = 1;
            }
            y -= 1;
        }
    }
    solid_mask(&mut m, w, h, 2.2);
    shade_mask(
        &m,
        w,
        h,
        &[rp],
        ShadeOpts {
            tex: 0.25,
            seed: s1,
            cap: 8,
            ..ShadeOpts::default()
        },
    )
}

/// Cluster of rounded seabed pebbles (`P.pebbles`).
pub fn pebbles(rng: &mut Rng, rp: &[u32]) -> Spr {
    let w = rng.ri(12, 22) as usize;
    let h = rng.ri(5, 8) as usize;
    let wf = w as f64;
    let hf = h as f64;
    let mut m = vec![0u8; w * h];
    let n = rng.ri(4, 8);
    let light: Vec<u32> = rp
        .iter()
        .map(|&c| mixc(c, pk(255, 255, 255), 0.18))
        .collect();
    let dark: Vec<u32> = rp.iter().map(|&c| mixc(c, 0, 0.25)).collect();
    for _ in 0..n {
        let rx = rng.r(1.6, 3.6);
        let ry = rx * rng.r(0.6, 0.85);
        let cx = rng.r(rx, (wf - rx).max(rx));
        let mat = (1 + rng.ri(0, 2)) as u8;
        mask_disc(&mut m, w, h, cx, hf - ry, rx, ry, mat);
    }
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[rp, &light, &dark],
        ShadeOpts {
            tex: 0.12,
            seed,
            ..ShadeOpts::default()
        },
    )
}

/// Leathery finger soft coral (`P.softCoral`).
pub fn soft_coral(rng: &mut Rng, h: usize, rp: &[u32], tip: &[u32]) -> Spr {
    let hf = h as f64;
    let w = (hf * rng.r(0.9, 1.3)).round().max(4.0) as usize;
    let wf = w as f64;
    let mut m = vec![0u8; w * h];
    let cx = wf * 0.5;
    mask_line(
        &mut m,
        w,
        h,
        cx,
        hf - 1.0,
        cx,
        hf * 0.62,
        (wf * 0.18).max(3.0),
        1,
    );
    let n = rng.ri(4, 7);
    for k in 0..n {
        let a = -PI * 0.5 + (f64::from(k) / f64::from(n - 1) - 0.5) * 2.1 + rng.r(-0.15, 0.15);
        let len = hf * rng.r(0.35, 0.55);
        let x1 = cx + a.cos() * len;
        let y1 = hf * 0.62 + a.sin() * len;
        let th = (wf * 0.13).max(2.4);
        mask_line(&mut m, w, h, cx, hf * 0.64, x1, y1, th, 1);
        mask_disc(&mut m, w, h, x1, y1, th * 0.55, th * 0.55, 2);
    }
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[rp, tip],
        ShadeOpts {
            tex: 0.14,
            seed,
            ..ShadeOpts::default()
        },
    )
}

/// Rusted iron ship cannon half-sunk in sand (`P.cannon`).
pub fn cannon(rng: &mut Rng, w: usize) -> Spr {
    let wf = w as f64;
    let h = ((wf * 0.32).round() as usize).max(7);
    let hf = h as f64;
    let mut m = vec![0u8; w * h];
    let s1 = rng.ri(1, 1_000_000) as u32;
    let denom = (w - 1).max(1) as f64;
    for x in 0..w {
        let t = x as f64 / denom;
        let r = hf * (0.46 - t * 0.14)
            + if t > 0.93 || (t > 0.1 && t < 0.14) {
                1.0
            } else {
                0.0
            };
        for y in 0..h {
            if (y as f64 + 0.5 - hf * 0.52).abs() <= r {
                m[y * w + x] = if vn2(x as f64 * 0.3, y as f64 * 0.4, s1) > 0.68 {
                    2
                } else {
                    1
                };
            }
        }
    }
    mask_disc(&mut m, w, h, 1.5, hf * 0.52, 1.8, 1.8, 1);
    for y in 0..h {
        if (y as f64 + 0.5 - hf * 0.52).abs() < hf * 0.18 {
            m[y * w + w - 1] = 3;
        }
    }
    let r_iron = ramp(215.0, 0.12, 0.3, 5, 0.38);
    let r_rust = ramp(22.0, 0.6, 0.38, 4, 0.3);
    let r_bore = ramp(230.0, 0.3, 0.08, 2, 0.05);
    shade_mask(
        &m,
        w,
        h,
        &[&r_iron, &r_rust, &r_bore],
        ShadeOpts {
            tex: 0.12,
            seed: s1,
            ..ShadeOpts::default()
        },
    )
}

/// Broken wooden cargo crate with cross brace (`P.crate`).
pub fn crate_prop(rng: &mut Rng, w: usize) -> Spr {
    let wf = w as f64;
    let h = (wf * rng.r(0.75, 0.95)).round().max(4.0) as usize;
    let hf = h as f64;
    let mut m = vec![0u8; w * h];
    let s1 = rng.ri(1, 1_000_000) as u32;
    let cut = rng.r(0.15, 0.4);
    for y in 0..h {
        for x in 0..w {
            if (x as f64) > wf * (1.0 - cut)
                && (y as f64) < hf * cut * 1.2 - (x as f64 - wf * (1.0 - cut)) * 0.3
            {
                continue;
            }
            let mut mat = if y % 4 == 3 { 2 } else { 1 };
            if x < 2 || x + 2 >= w || y < 2 || y + 2 >= h {
                mat = 3;
            }
            if ((x as f64 + 0.5) / wf - (y as f64 + 0.5) / hf).abs() < 1.4 / wf * 1.2 {
                mat = 3;
            }
            m[y * w + x] = mat;
        }
    }
    for x in 0..w {
        for y in 0..h {
            if m[y * w + x] != 0 {
                if hash2(x as i32, 0, s1) < 0.6 {
                    m[y * w + x] = 4;
                }
                break;
            }
        }
    }
    let r1 = ramp(32.0, 0.42, 0.42, 5, 0.38);
    let r2 = ramp(26.0, 0.45, 0.22, 3, 0.15);
    let r3 = ramp(24.0, 0.4, 0.3, 4, 0.3);
    let r4 = ramp(95.0, 0.45, 0.38, 4, 0.3);
    shade_mask(
        &m,
        w,
        h,
        &[&r1, &r2, &r3, &r4],
        ShadeOpts {
            tex: 0.14,
            seed: s1,
            ..ShadeOpts::default()
        },
    )
}

/// Dripstone stalagmite cluster rising from the floor (`P.stalagmites`).
pub fn stalagmites(rng: &mut Rng, h: usize, rp: &[u32]) -> Spr {
    let hf = h as f64;
    let w = (hf * rng.r(0.8, 1.3)).round().max(6.0) as usize;
    let wf = w as f64;
    let mut z = vec![0.0; w * h];
    let mut t = vec![0.0; w * h];
    let n = rng.ri(2, 4);
    let s1 = rng.ri(1, 1_000_000) as u32;
    for k in 0..n {
        let hh = hf * if k == 0 { 1.0 } else { rng.r(0.35, 0.75) };
        let bw = (hh * rng.r(0.16, 0.24)).max(2.5);
        let cx_lo = (bw + 2.0).min(wf * 0.5);
        let cx_hi = (wf - bw - 2.0).max(cx_lo);
        let cx = rng.r(cx_lo, cx_hi);
        let ss = s1.wrapping_add((k as u32).wrapping_mul(13));
        let tip_r = bw * rng.r(0.35, 0.5);
        let y_start = (hf - hh - tip_r).floor().max(0.0) as usize;
        for y in y_start..h {
            let yf = y as f64;
            let tv = (yf - (hf - hh)) / hh;
            let mut r = if tv < 0.0 {
                let q = 1.0 + tv * hh / tip_r;
                if q <= 0.0 {
                    continue;
                }
                tip_r * (1.0 - (1.0 - q) * (1.0 - q)).max(0.0).sqrt()
            } else {
                tip_r + (bw - tip_r) * tv.powf(0.9)
            };
            r *= 1.0 + 0.1 * (yf * 0.55 + vn1(yf * 0.1, ss) * 6.0).sin() * (tv * 3.0).min(1.0);
            r += bw * 1.3 * ((tv - 0.78).max(0.0) / 0.22).powf(2.2);
            if r <= 0.0 {
                continue;
            }
            let c = cx + (vn1(yf * 0.04, ss.wrapping_add(2)) - 0.5) * bw * 0.6;
            let x0 = (c - r - 1.0).floor() as i32;
            let x1 = (c + r + 1.0).ceil() as i32;
            for xi in x0..=x1 {
                if xi < 0 || xi >= w as i32 {
                    continue;
                }
                let x = xi as usize;
                let u = (x as f64 + 0.5 - c) / r;
                if u.abs() >= 1.0 {
                    continue;
                }
                let zv = r * 0.9 * (1.0 - u * u).sqrt() + 0.5;
                let i = y * w + x;
                if zv > z[i] {
                    z[i] = zv;
                    t[i] = if tv < 0.15 { 0.6 } else { 0.0 };
                }
            }
        }
    }
    let mut m = vec![0u8; w * h];
    for i in 0..w * h {
        m[i] = u8::from(z[i] > 0.0);
    }
    solid_mask(&mut m, w, h, 0.8);
    for i in 0..w * h {
        if m[i] == 0 {
            z[i] = 0.0;
        }
    }
    geo_shade(
        w,
        h,
        &z,
        Some(&t),
        rp,
        GeoShadeOpts {
            seed: s1,
            tex: 0.12,
            mottle: 0.1,
            moss: None,
        },
    )
}

/// Cracked fallen stone steps with moss (`P.slab`).
pub fn slab(rng: &mut Rng, w: usize, rp: &[u32]) -> Spr {
    let wf = w as f64;
    let h = (wf * rng.r(0.35, 0.5)).round().max(3.0) as usize;
    let hf = h as f64;
    let mut m = vec![0u8; w * h];
    let s1 = rng.ri(1, 1_000_000) as u32;
    let n = rng.ri(2, 3) as usize;
    for k in 0..n {
        let x0 = (k as f64 * wf * 0.18).round() as usize;
        let y0 = (hf * k as f64 / n as f64 * 0.9).round() as usize;
        let x_end = w.saturating_sub((k as f64 * wf * 0.12).round() as usize);
        for y in y0..h {
            for x in x0..x_end {
                let mut mat = 1u8;
                if y == y0 && hash2(x as i32, k as i32, s1) < 0.55 {
                    mat = 2;
                }
                if (x * 3 + y * 7 + k * 11) % 29 == 0 {
                    mat = 3;
                }
                m[y * w + x] = mat;
            }
        }
    }
    let moss = ramp(100.0, 0.45, 0.4, 4, 0.3);
    let crack: Vec<u32> = rp.iter().map(|&c| mixc(c, 0, 0.45)).collect();
    shade_mask(
        &m,
        w,
        h,
        &[rp, &moss, &crack],
        ShadeOpts {
            tex: 0.16,
            seed: s1,
            ..ShadeOpts::default()
        },
    )
}

/// Fuzzy marimo moss ball (`P.mossBall`).
pub fn moss_ball(rng: &mut Rng, r: usize) -> Spr {
    let w = r * 2 + 2;
    let h = w;
    let wf = w as f64;
    let hf = h as f64;
    let rf = r as f64;
    let mut m = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let d = (x as f64 + 0.5 - wf * 0.5).hypot(y as f64 + 0.5 - hf * 0.5);
            if d < rf - 0.3 || (d < rf + 0.8 && hash2(x as i32, y as i32, r as u32) < 0.5) {
                m[y * w + x] = 1;
            }
        }
    }
    let rp = ramp(if (r & 1) != 0 { 105.0 } else { 125.0 }, 0.5, 0.4, 5, 0.42);
    let seed = rng.ri(1, 1_000_000) as u32;
    shade_mask(
        &m,
        w,
        h,
        &[&rp],
        ShadeOpts {
            tex: 0.3,
            seed,
            ..ShadeOpts::default()
        },
    )
}

/// Tall weathered rock spire for the middle distance (`P.spire`).
pub fn spire(rng: &mut Rng, h: usize, rp: &[u32], biome: Option<BiomeId>) -> Spr {
    let w = h as f64 * rng.r(0.42, 0.62);
    let kind = geo_pick(rng, biome, true);
    geo_rock(rng, w, h as f64, rp, None, kind, true)
}

// ---------------------------------------------------------------------------
// Unified prop dispatch API
// ---------------------------------------------------------------------------

/// All 35 seabed prop types ported from `e2_props.js`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PropKind {
    Rock = 0,
    Brain = 1,
    Branch = 2,
    Table = 3,
    Fan = 4,
    Tubes = 5,
    Starfish = 6,
    Shell = 7,
    Urchin = 8,
    Column = 9,
    Arch = 10,
    Amphora = 11,
    Clam = 12,
    Bonsai = 13,
    Iwagumi = 14,
    Driftwood = 15,
    Crystals = 16,
    Chimney = 17,
    Mushroom = 18,
    Bush = 19,
    Chest = 20,
    Barrel = 21,
    Anchor = 22,
    Hull = 23,
    Helmet = 24,
    Stalactite = 25,
    BigArch = 26,
    Pebbles = 27,
    SoftCoral = 28,
    Cannon = 29,
    Crate = 30,
    Stalagmites = 31,
    Slab = 32,
    MossBall = 33,
    Spire = 34,
}

impl PropKind {
    pub const COUNT: usize = 35;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Rock,
        Self::Brain,
        Self::Branch,
        Self::Table,
        Self::Fan,
        Self::Tubes,
        Self::Starfish,
        Self::Shell,
        Self::Urchin,
        Self::Column,
        Self::Arch,
        Self::Amphora,
        Self::Clam,
        Self::Bonsai,
        Self::Iwagumi,
        Self::Driftwood,
        Self::Crystals,
        Self::Chimney,
        Self::Mushroom,
        Self::Bush,
        Self::Chest,
        Self::Barrel,
        Self::Anchor,
        Self::Hull,
        Self::Helmet,
        Self::Stalactite,
        Self::BigArch,
        Self::Pebbles,
        Self::SoftCoral,
        Self::Cannon,
        Self::Crate,
        Self::Stalagmites,
        Self::Slab,
        Self::MossBall,
        Self::Spire,
    ];
}

/// Parameters for dispatching any [`PropKind`] via [`gen_prop`] / [`gen_prop_frames`].
#[derive(Clone, Copy, Debug)]
pub struct PropParams<'a> {
    pub w: usize,
    pub h: usize,
    pub rp: &'a [u32],
    pub rp2: Option<&'a [u32]>,
    pub moss: Option<&'a [u32]>,
    pub biome: Option<BiomeId>,
    pub hue: f64,
    pub broken: bool,
    pub radius: usize,
}

impl<'a> PropParams<'a> {
    pub fn new(w: usize, h: usize, rp: &'a [u32]) -> Self {
        Self {
            w,
            h,
            rp,
            rp2: None,
            moss: None,
            biome: None,
            hue: 190.0,
            broken: false,
            radius: 4,
        }
    }
}

/// Generate all animation frames for any [`PropKind`] (2 frames for `Clam`/`Chest`, 1 otherwise).
pub fn gen_prop_frames(kind: PropKind, rng: &mut Rng, p: PropParams<'_>) -> Vec<Spr> {
    let rp2 = p.rp2.unwrap_or(p.rp);
    match kind {
        PropKind::Clam => clam(rng, p.w).into_iter().collect(),
        PropKind::Chest => chest(rng, p.w).into_iter().collect(),
        _ => vec![match kind {
            PropKind::Rock => rock(rng, p.w, p.h, p.rp, p.moss, p.biome),
            PropKind::Brain => brain(rng, p.w, p.rp, rp2),
            PropKind::Branch => branch(rng, p.h, p.rp, rp2),
            PropKind::Table => table(rng, p.w, p.rp, rp2),
            PropKind::Fan => fan(rng, p.h, p.rp),
            PropKind::Tubes => tubes(rng, p.rp, rp2),
            PropKind::Starfish => starfish(rng, p.rp),
            PropKind::Shell => shell(rng, p.rp),
            PropKind::Urchin => urchin(rng),
            PropKind::Column => column(rng, p.h, p.rp, p.broken),
            PropKind::Arch => arch(rng, p.w, p.h, p.rp, p.moss),
            PropKind::Amphora => amphora(rng, p.h),
            PropKind::Bonsai => bonsai(rng, p.h),
            PropKind::Iwagumi => iwagumi(rng, p.h, p.rp),
            PropKind::Driftwood => driftwood(rng, p.w),
            PropKind::Crystals => crystals(rng, p.h, p.hue),
            PropKind::Chimney => chimney(rng, p.h),
            PropKind::Mushroom => mushroom(rng, p.hue),
            PropKind::Bush => bush(rng, p.w, p.rp, p.rp2),
            PropKind::Barrel => barrel(rng, p.h),
            PropKind::Anchor => anchor(rng, p.h),
            PropKind::Hull => hull(rng, p.w),
            PropKind::Helmet => helmet(rng, p.h),
            PropKind::Stalactite => stalactite(rng, p.h, p.rp),
            PropKind::BigArch => big_arch(rng, p.w, p.rp),
            PropKind::Pebbles => pebbles(rng, p.rp),
            PropKind::SoftCoral => soft_coral(rng, p.h, p.rp, rp2),
            PropKind::Cannon => cannon(rng, p.w),
            PropKind::Crate => crate_prop(rng, p.w),
            PropKind::Stalagmites => stalagmites(rng, p.h, p.rp),
            PropKind::Slab => slab(rng, p.w, p.rp),
            PropKind::MossBall => moss_ball(rng, p.radius),
            PropKind::Spire => spire(rng, p.h, p.rp, p.biome),
            PropKind::Clam | PropKind::Chest => unreachable!(),
        }],
    }
}

/// Generate the primary (default/closed) sprite for any [`PropKind`].
pub fn gen_prop(kind: PropKind, rng: &mut Rng, p: PropParams<'_>) -> Spr {
    gen_prop_frames(kind, rng, p).into_iter().next().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_non_empty(s: &Spr, label: &str) {
        assert!(
            s.w > 0 && s.h > 0,
            "{label}: zero dimensions ({}x{})",
            s.w,
            s.h
        );
        assert_eq!(s.px.len(), s.w * s.h, "{label}: px len mismatch");
        let opaque = s.px.iter().filter(|&&c| c != 0).count();
        assert!(opaque > 0, "{label}: zero opaque pixels");
    }

    #[test]
    fn all_geo_kinds_generate_deterministically() {
        let rp = ramp(210.0, 0.14, 0.42, 5, 0.42);
        let moss = ramp(105.0, 0.45, 0.4, 4, 0.3);
        let all_geo = [
            GeoKind::Boulder,
            GeoKind::Tor,
            GeoKind::Ledge,
            GeoKind::Basalt,
            GeoKind::Pillow,
            GeoKind::Hoodoo,
        ];
        for (idx, kind) in all_geo.into_iter().enumerate() {
            let seed = 1001 + idx as u32 * 37;
            let mut r1 = Rng::new(seed);
            let mut r2 = Rng::new(seed);
            let s1 = gen_geo(kind, &mut r1, 32, 26, &rp, Some(&moss), false);
            let s2 = gen_geo(kind, &mut r2, 32, 26, &rp, Some(&moss), false);
            assert_non_empty(&s1, &format!("geo::{kind:?}"));
            assert_eq!(s1.px, s2.px, "geo::{kind:?} not deterministic");
        }
    }

    #[test]
    fn all_35_props_generate_deterministically() {
        let rp = ramp(200.0, 0.25, 0.48, 5, 0.42);
        let rp2 = ramp(340.0, 0.55, 0.62, 5, 0.4);
        let moss = ramp(105.0, 0.45, 0.4, 4, 0.3);

        for (idx, kind) in PropKind::ALL.into_iter().enumerate() {
            let seed = 5000 + idx as u32 * 73;
            let (w, h) = match kind {
                PropKind::Hull => (108, 78),
                PropKind::BigArch => (80, 60),
                PropKind::Arch => (48, 48),
                PropKind::Spire => (36, 72),
                _ => (28, 32),
            };
            let mut params = PropParams::new(w, h, &rp);
            params.rp2 = Some(&rp2);
            params.moss = Some(&moss);
            params.biome = Some(BiomeId::from_index(idx));
            params.hue = 195.0;
            params.broken = idx % 2 == 0;
            params.radius = 5;

            let mut r1 = Rng::new(seed);
            let mut r2 = Rng::new(seed);
            let f1 = gen_prop_frames(kind, &mut r1, params);
            let f2 = gen_prop_frames(kind, &mut r2, params);

            let expected_frames = match kind {
                PropKind::Clam | PropKind::Chest => 2,
                _ => 1,
            };
            assert_eq!(f1.len(), expected_frames, "{kind:?}: wrong frame count");
            assert_eq!(f2.len(), expected_frames, "{kind:?}: wrong frame count");

            for (fi, (a, b)) in f1.iter().zip(f2.iter()).enumerate() {
                assert_non_empty(a, &format!("{kind:?}[{fi}]"));
                assert_eq!(a.px, b.px, "{kind:?}[{fi}] not deterministic");
            }

            // Contract checks for special props
            match kind {
                PropKind::Clam | PropKind::Chest => {
                    assert!(f1[1].lit.is_some(), "{kind:?} open frame missing lit");
                    assert!(
                        !f1[1].lights.is_empty(),
                        "{kind:?} open frame missing lights"
                    );
                }
                PropKind::Chimney => {
                    assert!(f1[0].top.is_some(), "chimney missing top mouth");
                    assert!(f1[0].lit.is_some(), "chimney missing lit");
                    assert!(!f1[0].lights.is_empty(), "chimney missing lights");
                }
                PropKind::Crystals | PropKind::Mushroom | PropKind::Helmet => {
                    assert!(f1[0].lit.is_some(), "{kind:?} missing lit");
                    assert!(!f1[0].lights.is_empty(), "{kind:?} missing lights");
                }
                PropKind::Hull => {
                    assert!(f1[0].lit.is_some(), "hull missing lit");
                    assert!(!f1[0].lights.is_empty(), "hull missing porthole lights");
                }
                PropKind::Stalactite => {
                    assert_eq!(f1[0].ay, 0, "stalactite must anchor at top (ay == 0)");
                }
                _ => {}
            }
        }
    }
}
