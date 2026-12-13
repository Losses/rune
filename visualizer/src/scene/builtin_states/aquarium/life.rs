//! Biome decor/flora spawning, landmarks, parallax layer spawners, schooling
//! fish AI, all 14 special creatures, and particle life-cycle simulation.
//!
//! Ported 1:1 from `e5_life.js` with deterministic instance-owned RNG and
//! caches (zero global mutable state).

use std::f64::consts::TAU;
use std::sync::Arc;

use super::buildings;
use super::core::{BiomeId, JellyKind, PlantKind, Rng, SpecialKind, clamp, lerp, ramp};
use super::creatures::{
    FishSpriteSet, SpeciesSpec, make_crab, make_cuttle, make_fish, make_jelly, make_manta,
    make_mola, make_nautilus, make_octopus, make_seahorse, make_snail, make_squid, make_turtle,
    make_whale,
};
use super::props;
use super::world::{
    Aquarium, EV_ACCENT, EV_HAT, EV_KICK, EV_SNARE, FishMember, PartKind, Particle, ReactKind,
    School, SpecialCreature, SpecialSprites, WorldObj, hash_str,
};

fn pick_w_idx(r: &mut Rng, weights: &[f64]) -> usize {
    let total: f64 = weights.iter().sum();
    let mut v = r.next() * total;
    for (i, &w) in weights.iter().enumerate() {
        v -= w;
        if v <= 0.0 {
            return i;
        }
    }
    0
}

fn pastel(r: &mut Rng) -> Vec<u32> {
    let hues = [330.0, 345.0, 20.0, 280.0, 190.0, 45.0];
    ramp(*r.pick(&hues), r.r(0.55, 0.8), r.r(0.55, 0.66), 5, 0.42)
}

fn back_pastel(r: &mut Rng) -> Vec<u32> {
    let hues = [330.0, 345.0, 20.0, 280.0, 190.0, 45.0];
    ramp(*r.pick(&hues), 0.5, 0.6, 5, 0.4)
}

fn fg_coral(r: &mut Rng) -> Vec<u32> {
    let hues = [340.0, 20.0, 290.0];
    ramp(*r.pick(&hues), 0.45, 0.5, 5, 0.4)
}

impl Aquarium {
    fn place_obj(
        &mut self,
        x: f64,
        bi: usize,
        mut o: WorldObj,
        gap_key: Option<(&'static str, f64)>,
    ) {
        if let Some((key, gap)) = gap_key {
            if let Some(&lx) = self.kind_x.get(key)
                && (x - lx).abs() < gap
            {
                return;
            }
            self.kind_x.insert(key, x);
        }
        o.x = x;
        o.bi = bi;
        if let Some(spr) = &o.spr {
            o.w = spr.w;
            o.h = spr.h;
        }
        self.add_obj(o);
    }

    // ------------------------------------------------------------------ main-layer spawns (`SPAWN`)
    pub fn spawn_main(&mut self, r: &mut Rng, x: f64, bi: usize) {
        let biome_id = BiomeId::from_index(bi);
        let rp = self.biomes[bi].rock.clone();
        match biome_id {
            BiomeId::Meadow => {
                let idx = pick_w_idx(
                    r,
                    &[30.0, 14.0, 12.0, 8.0, 5.0, 14.0, 10.0, 4.0, 3.0, 8.0, 7.0],
                );
                match idx {
                    0 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Grass),
                            pl_n: r.ri(3, 7) as usize,
                            pl_h: r.ri(11, 25),
                            pl_hue: *r.pick(&[95.0, 105.0, 80.0]),
                            trig: EV_HAT as i8,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    1 => {
                        let w = r.ri(6, 13) as usize;
                        let h = r.ri(4, 8) as usize;
                        let spr = props::rock(r, w, h, &rp, None, Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    2 => {
                        let w = r.ri(18, 34) as usize;
                        let h = r.ri(10, 18) as usize;
                        let moss = ramp(100.0, 0.45, 0.42, 4, 0.3);
                        let spr = props::rock(r, w, h, &rp, Some(&moss), Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    3 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Eels),
                            pl_n: r.ri(3, 6) as usize,
                            pl_hue: *r.pick(&[45.0, 30.0, 200.0]),
                            trig: EV_SNARE as i8,
                            react: ReactKind::Pop,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            w: 24,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    4 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Stone),
                            trig: EV_SNARE as i8,
                            react: ReactKind::Stone,
                            w: 8,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    5 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Stem),
                            pl_n: r.ri(3, 6) as usize,
                            pl_h: r.ri(22, 45),
                            pl_hue: *r.pick(&[110.0, 95.0, 12.0, 340.0]),
                            trig: EV_SNARE as i8,
                            row: 0,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    6 => {
                        let spr = if r.chance(0.5) {
                            let sr = ramp(*r.pick(&[20.0, 340.0, 40.0]), 0.5, 0.65, 4, 0.35);
                            props::shell(r, &sr)
                        } else {
                            let sr = ramp(*r.pick(&[10.0, 30.0, 350.0]), 0.75, 0.55, 4, 0.35);
                            props::starfish(r, &sr)
                        };
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    7 => {
                        let w = r.ri(31, 52) as usize;
                        let spr = props::driftwood(r, w);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    8 => self.spawn_special(SpecialKind::Snail, x),
                    9 => {
                        let spr = props::pebbles(r, &rp);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    _ => {
                        let h = r.ri(12, 22) as usize;
                        let cr = ramp(*r.pick(&[25.0, 40.0, 340.0]), 0.45, 0.55, 5, 0.4);
                        let tip = ramp(50.0, 0.5, 0.8, 3, 0.2);
                        let spr = props::soft_coral(r, h, &cr, &tip);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                sway: 0.4,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                }
            }
            BiomeId::Reef => {
                let idx = pick_w_idx(
                    r,
                    &[
                        14.0, 12.0, 7.0, 9.0, 8.0, 9.0, 12.0, 8.0, 10.0, 3.0, 8.0, 10.0,
                    ],
                );
                match idx {
                    0 => {
                        let w = r.ri(13, 26) as usize;
                        let p1 = pastel(r);
                        let p2 = pastel(r);
                        let spr = props::brain(r, w, &p1, &p2);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    1 => {
                        let h = r.ri(18, 39) as usize;
                        let p1 = pastel(r);
                        let tip = ramp(55.0, 0.8, 0.78, 3, 0.2);
                        let spr = props::branch(r, h, &p1, &tip);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    2 => {
                        let w = r.ri(26, 47) as usize;
                        let p1 = pastel(r);
                        let p2 = pastel(r);
                        let spr = props::table(r, w, &p1, &p2);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    3 => {
                        let h = r.ri(21, 36) as usize;
                        let p1 = pastel(r);
                        let spr = props::fan(r, h, &p1);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                row: 0,
                                sway: 0.8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    4 => {
                        let p1 = pastel(r);
                        let inner = ramp(300.0, 0.5, 0.3, 3, 0.2);
                        let spr = props::tubes(r, &p1, &inner);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    5 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Anem),
                            pl_n: r.ri(10, 16) as usize,
                            pl_hue: *r.pick(&[330.0, 300.0, 30.0, 160.0]),
                            trig: EV_SNARE as i8,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            w: 16,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    6 => {
                        let spr = if r.chance(0.4) {
                            props::urchin(r)
                        } else if r.chance(0.5) {
                            let p1 = pastel(r);
                            props::starfish(r, &p1)
                        } else {
                            let p1 = pastel(r);
                            props::shell(r, &p1)
                        };
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    7 => {
                        let w = r.ri(23, 44) as usize;
                        let h = r.ri(13, 23) as usize;
                        let p1 = pastel(r);
                        let spr = props::rock(r, w, h, &rp, Some(&p1), Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    8 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Grass),
                            pl_n: r.ri(3, 6) as usize,
                            pl_h: r.ri(11, 21),
                            pl_hue: 120.0,
                            trig: EV_HAT as i8,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    9 => self.spawn_special(SpecialKind::Seahorse, x),
                    10 => {
                        let p1 = pastel(r);
                        let spr = props::pebbles(r, &p1);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    _ => {
                        let h = r.ri(14, 28) as usize;
                        let p1 = pastel(r);
                        let tip = ramp(50.0, 0.5, 0.82, 3, 0.2);
                        let spr = props::soft_coral(r, h, &p1, &tip);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                sway: 0.5,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                }
            }
            BiomeId::Kelp => {
                let idx = pick_w_idx(r, &[34.0, 18.0, 16.0, 10.0, 8.0, 4.0, 8.0, 6.0]);
                match idx {
                    0 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Kelp),
                            pl_h: r.ri(60, 150),
                            pl_hue: *r.pick(&[48.0, 60.0, 75.0]),
                            trig: EV_KICK as i8,
                            big: true,
                            row: 0,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            w: 14,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    1 => {
                        let w = r.ri(21, 44) as usize;
                        let h = r.ri(13, 29) as usize;
                        let moss = ramp(80.0, 0.35, 0.36, 4, 0.3);
                        let spr = props::rock(r, w, h, &rp, Some(&moss), Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    2 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Grass),
                            pl_n: r.ri(3, 6) as usize,
                            pl_h: r.ri(14, 28),
                            pl_hue: 70.0,
                            trig: EV_HAT as i8,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    3 => {
                        let spr = props::urchin(r);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    4 => {
                        let sr = ramp(*r.pick(&[15.0, 285.0, 30.0]), 0.7, 0.5, 4, 0.35);
                        let spr = props::starfish(r, &sr);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    5 => self.spawn_special(SpecialKind::Crab, x),
                    6 => {
                        let spr = props::pebbles(r, &rp);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    _ => {
                        let rad = r.ri(3, 6) as usize;
                        let spr = props::moss_ball(r, rad);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                }
            }
            BiomeId::Cave => {
                let flower = ramp(*r.pick(&[320.0, 335.0, 300.0]), 0.7, 0.68, 4, 0.3);
                let idx = pick_w_idx(r, &[18.0, 16.0, 12.0, 12.0, 16.0, 10.0, 8.0, 9.0]);
                match idx {
                    0 => {
                        let w = r.ri(13, 26) as usize;
                        let leaf = ramp(105.0, 0.55, 0.38, 4, 0.35);
                        let spr = props::bush(r, w, &leaf, Some(&flower));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                sway: 0.4,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    1 => {
                        let hue = *r.pick(&[170.0, 190.0, 45.0, 300.0]);
                        let spr = props::mushroom(r, hue);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                react: ReactKind::Pulse,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    2 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Leaf),
                            pl_h: r.ri(14, 30),
                            pl_hue: *r.pick(&[105.0, 115.0]),
                            trig: EV_SNARE as i8,
                            react: ReactKind::Tilt,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            w: 16,
                            row: 0,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    3 => {
                        let w = r.ri(18, 39) as usize;
                        let h = r.ri(10, 21) as usize;
                        let moss = ramp(110.0, 0.55, 0.4, 4, 0.3);
                        let spr = props::rock(r, w, h, &rp, Some(&moss), Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    4 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Grass),
                            pl_n: r.ri(3, 6) as usize,
                            pl_h: r.ri(8, 17),
                            pl_hue: 110.0,
                            trig: EV_HAT as i8,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            pl_glow: true,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    5 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Berry),
                            pl_h: r.ri(8, 16),
                            trig: EV_SNARE as i8,
                            react: ReactKind::Pulse,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            w: 10,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    6 => {
                        let spr = props::pebbles(r, &rp);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    _ => {
                        let h = r.ri(14, 34) as usize;
                        let spr = props::stalagmites(r, h, &rp);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                }
            }
            BiomeId::Vents => {
                let idx = pick_w_idx(r, &[16.0, 20.0, 18.0, 10.0, 6.0, 6.0, 8.0, 8.0]);
                match idx {
                    0 => {
                        let h = r.ri(29, 60) as usize;
                        let spr = props::chimney(r, h);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                react: ReactKind::Vent,
                                vent: true,
                                ..Default::default()
                            },
                            Some(("chim", 50.0)),
                        );
                    }
                    1 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Tube),
                            pl_n: r.ri(4, 9) as usize,
                            pl_h: r.ri(8, 18),
                            trig: EV_SNARE as i8,
                            react: ReactKind::Retract,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            w: 16,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    2 => {
                        let w = r.ri(16, 36) as usize;
                        let h = r.ri(10, 23) as usize;
                        let spr = props::rock(r, w, h, &rp, None, Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    3 => {
                        let w = r.ri(6, 12) as usize;
                        let h = r.ri(4, 8) as usize;
                        let spr = props::rock(r, w, h, &rp, None, Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    4 => self.spawn_special(SpecialKind::Crab, x),
                    5 => {
                        let sr = ramp(220.0, 0.25, 0.3, 4, 0.3);
                        let spr = props::shell(r, &sr);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    6 => {
                        let spr = props::pebbles(r, &rp);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    _ => {
                        let h = r.ri(12, 28) as usize;
                        let spr = props::stalagmites(r, h, &rp);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                }
            }
            BiomeId::Ruins => {
                let marble = ramp(*r.pick(&[290.0, 300.0, 40.0]), 0.12, 0.8, 5, 0.38);
                let idx = pick_w_idx(
                    r,
                    &[12.0, 6.0, 10.0, 6.0, 10.0, 8.0, 10.0, 8.0, 3.0, 8.0, 6.0],
                );
                match idx {
                    0 => {
                        let h = r.ri(39, 83) as usize;
                        let broken = r.chance(0.5);
                        let spr = props::column(r, h, &marble, broken);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    1 => {
                        let w = r.ri(39, 60) as usize;
                        let h = r.ri(39, 60) as usize;
                        let moss = ramp(150.0, 0.3, 0.45, 4, 0.3);
                        let spr = props::arch(r, w, h, &marble, Some(&moss));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    2 => {
                        let h = r.ri(16, 26) as usize;
                        let spr = props::amphora(r, h);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    3 => {
                        let w = r.ri(18, 28) as usize;
                        let [c0, c1] = props::clam(r, w);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(c0),
                                alt: Some(c1),
                                trig: EV_KICK as i8,
                                big: true,
                                react: ReactKind::Open,
                                ..Default::default()
                            },
                            Some(("clam", 140.0)),
                        );
                    }
                    4 => {
                        let w = r.ri(13, 29) as usize;
                        let h = r.ri(8, 16) as usize;
                        let spr = props::rock(r, w, h, &marble, None, Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    5 => {
                        let h = r.ri(16, 29) as usize;
                        let fr = ramp(*r.pick(&[300.0, 330.0, 260.0]), 0.6, 0.66, 5, 0.4);
                        let spr = props::fan(r, h, &fr);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                sway: 0.8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    6 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Grass),
                            pl_n: r.ri(3, 6) as usize,
                            pl_h: r.ri(11, 22),
                            pl_hue: 150.0,
                            trig: EV_HAT as i8,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    7 => {
                        let sr = ramp(*r.pick(&[330.0, 15.0, 280.0]), 0.7, 0.62, 4, 0.35);
                        let spr = props::starfish(r, &sr);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    8 => self.spawn_special(SpecialKind::Octopus, x),
                    9 => {
                        let w = r.ri(22, 40) as usize;
                        let spr = props::slab(r, w, &marble);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    _ => {
                        let spr = props::pebbles(r, &marble);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                }
            }
            BiomeId::Zen => {
                let stone = ramp(*r.pick(&[160.0, 200.0, 40.0]), 0.1, 0.55, 5, 0.42);
                let idx = pick_w_idx(
                    r,
                    &[12.0, 7.0, 18.0, 18.0, 5.0, 4.0, 8.0, 3.0, 8.0, 6.0, 7.0],
                );
                match idx {
                    0 => {
                        let h = r.ri(18, 44) as usize;
                        let spr = props::iwagumi(r, h, &stone);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    1 => {
                        let h = r.ri(23, 36) as usize;
                        let spr = buildings::lantern(r, h);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                row: 0,
                                ..Default::default()
                            },
                            Some(("lantern", 120.0)),
                        );
                    }
                    2 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Stem),
                            pl_n: r.ri(4, 8) as usize,
                            pl_h: r.ri(25, 56),
                            pl_hue: *r.pick(&[110.0, 120.0, 8.0, 350.0, 95.0]),
                            trig: EV_SNARE as i8,
                            row: 0,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    3 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Grass),
                            pl_n: r.ri(5, 9) as usize,
                            pl_h: r.ri(6, 11),
                            pl_hue: 115.0,
                            trig: EV_HAT as i8,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    4 => {
                        let w = r.ri(29, 47) as usize;
                        let spr = props::driftwood(r, w);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    5 => {
                        let w = r.ri(44, 65) as usize;
                        let h = r.ri(21, 29) as usize;
                        let moss = ramp(110.0, 0.45, 0.4, 4, 0.3);
                        let spr = props::arch(r, w, h, &stone, Some(&moss));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    6 => {
                        let w = r.ri(8, 16) as usize;
                        let h = r.ri(5, 9) as usize;
                        let spr = props::rock(r, w, h, &stone, None, Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    7 => self.spawn_special(SpecialKind::Seahorse, x),
                    8 => {
                        let rad = r.ri(3, 7) as usize;
                        let spr = props::moss_ball(r, rad);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    9 => {
                        let w = r.ri(18, 32) as usize;
                        let spr = props::slab(r, w, &stone);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    _ => {
                        let spr = props::pebbles(r, &stone);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                }
            }
            BiomeId::Wreck => {
                let idx = pick_w_idx(
                    r,
                    &[
                        7.0, 10.0, 5.0, 4.0, 12.0, 10.0, 12.0, 8.0, 4.0, 3.0, 6.0, 7.0, 8.0,
                    ],
                );
                match idx {
                    0 => {
                        let w = r.ri(16, 22) as usize;
                        let [c0, c1] = props::chest(r, w);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(c0),
                                alt: Some(c1),
                                trig: EV_KICK as i8,
                                big: true,
                                react: ReactKind::Open,
                                ..Default::default()
                            },
                            Some(("chest", 160.0)),
                        );
                    }
                    1 => {
                        let h = r.ri(16, 23) as usize;
                        let spr = props::barrel(r, h);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    2 => {
                        let h = r.ri(26, 42) as usize;
                        let spr = props::anchor(r, h);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            Some(("anchor", 400.0)),
                        );
                    }
                    3 => {
                        let h = r.ri(16, 22) as usize;
                        let spr = props::helmet(r, h);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                ..Default::default()
                            },
                            Some(("helmet", 500.0)),
                        );
                    }
                    4 => {
                        let w = r.ri(18, 36) as usize;
                        let h = r.ri(10, 20) as usize;
                        let moss = ramp(85.0, 0.4, 0.36, 4, 0.3);
                        let spr = props::rock(r, w, h, &rp, Some(&moss), Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    5 => {
                        let coin = self.caches.coin_spr.clone();
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(coin),
                                trig: EV_HAT as i8,
                                coin: true,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    6 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Grass),
                            pl_n: r.ri(3, 6) as usize,
                            pl_h: r.ri(14, 25),
                            pl_hue: 75.0,
                            trig: EV_HAT as i8,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    7 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Kelp),
                            pl_h: r.ri(50, 110),
                            pl_hue: 55.0,
                            trig: EV_KICK as i8,
                            big: true,
                            row: 0,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            w: 14,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    8 => self.spawn_special(SpecialKind::Crab, x),
                    9 => self.spawn_special(SpecialKind::Octopus, x),
                    10 => {
                        let w = r.ri(22, 34) as usize;
                        let spr = props::cannon(r, w);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                row: 0,
                                ..Default::default()
                            },
                            Some(("cannon", 160.0)),
                        );
                    }
                    11 => {
                        let w = r.ri(12, 20) as usize;
                        let spr = props::crate_prop(r, w);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    _ => {
                        let spr = props::pebbles(r, &rp);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                }
            }
            BiomeId::Abyss => {
                let idx = pick_w_idx(r, &[18.0, 6.0, 16.0, 12.0, 8.0, 8.0, 8.0, 8.0]);
                match idx {
                    0 => {
                        let sz = r.ri(13, 29) as usize;
                        let hue = *r.pick(&[185.0, 200.0, 270.0, 290.0]);
                        let spr = props::crystals(r, sz, hue);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                react: ReactKind::Pulse,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    1 => {
                        let sz = r.ri(34, 47) as usize;
                        let hue = *r.pick(&[190.0, 280.0]);
                        let spr = props::crystals(r, sz, hue);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                react: ReactKind::Pulse,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    2 => {
                        let w = r.ri(13, 29) as usize;
                        let h = r.ri(18, 39) as usize;
                        let spr = props::rock(r, w, h, &rp, None, Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    3 => {
                        let hue = *r.pick(&[185.0, 200.0, 275.0]);
                        let spr = props::mushroom(r, hue);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                react: ReactKind::Pulse,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    4 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Tube),
                            pl_n: r.ri(3, 6) as usize,
                            pl_h: r.ri(6, 12),
                            trig: EV_SNARE as i8,
                            react: ReactKind::Retract,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            w: 12,
                            pl_cold: true,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    5 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Grass),
                            pl_n: r.ri(2, 4) as usize,
                            pl_h: r.ri(8, 17),
                            pl_hue: 190.0,
                            trig: EV_HAT as i8,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            pl_glow: true,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    6 => {
                        let h = r.ri(14, 32) as usize;
                        let spr = props::stalagmites(r, h, &rp);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    _ => {
                        let spr = props::pebbles(r, &rp);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                }
            }
            BiomeId::Toon => {
                let bright_hues = [285.0, 330.0, 20.0, 40.0, 190.0, 150.0];
                let idx = pick_w_idx(
                    r,
                    &[18.0, 6.0, 10.0, 14.0, 8.0, 6.0, 8.0, 6.0, 4.0, 3.0, 2.0],
                );
                match idx {
                    0 => {
                        let k = r.next();
                        let h = r.ri(30, 52) as usize;
                        let spr = if k < 0.22 {
                            buildings::toon_barrel(r, h)
                        } else if k < 0.42 {
                            buildings::toon_can(r, h)
                        } else if k < 0.62 {
                            buildings::toon_shell(r, h + 4)
                        } else if k < 0.8 {
                            {
                                let a1 = r.ri(18, 28) as usize;
                                buildings::toon_dome(r, a1)
                            }
                        } else {
                            buildings::toon_bottle(r, h + 6)
                        };
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            Some(("house", 70.0)),
                        );
                    }
                    1 => {
                        let h = r.ri(18, 26) as usize;
                        let spr = buildings::toon_lamp(r, h);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                row: 0,
                                ..Default::default()
                            },
                            Some(("lamp", 80.0)),
                        );
                    }
                    2 => {
                        let h = r.ri(16, 30) as usize;
                        let hue = *r.pick(&bright_hues);
                        let spr = buildings::toon_coral(r, h, hue);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                row: 0,
                                sway: 0.5,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    3 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Grass),
                            pl_n: r.ri(3, 6) as usize,
                            pl_h: r.ri(12, 26),
                            pl_hue: *r.pick(&[130.0, 140.0, 115.0]),
                            trig: EV_HAT as i8,
                            pl_seed: r.ri(1, 1_000_000) as u32,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    4 => {
                        let w = r.ri(14, 30) as usize;
                        let h = r.ri(8, 16) as usize;
                        let spr = props::rock(r, w, h, &rp, None, Some(biome_id));
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_SNARE as i8,
                                row: 0,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    5 => {
                        let spr = props::urchin(r);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    6 => {
                        let spr = if r.chance(0.5) {
                            let sr = ramp(*r.pick(&[350.0, 20.0, 45.0]), 0.8, 0.6, 4, 0.35);
                            props::starfish(r, &sr)
                        } else {
                            let sr = ramp(*r.pick(&[330.0, 20.0, 285.0]), 0.55, 0.7, 4, 0.35);
                            props::shell(r, &sr)
                        };
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    7 => {
                        let hue = *r.pick(&bright_hues);
                        let pr = ramp(hue, 0.5, 0.62, 4, 0.35);
                        let spr = props::pebbles(r, &pr);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_HAT as i8,
                                ..Default::default()
                            },
                            None,
                        );
                    }
                    8 => {
                        let o = WorldObj {
                            pl: Some(PlantKind::Stone),
                            trig: EV_SNARE as i8,
                            react: ReactKind::Stone,
                            w: 8,
                            ..Default::default()
                        };
                        self.place_obj(x, bi, o, None);
                    }
                    9 => self.spawn_special(SpecialKind::Crab, x),
                    _ => {
                        let h = r.ri(26, 38) as usize;
                        let spr = props::anchor(r, h);
                        self.place_obj(
                            x,
                            bi,
                            WorldObj {
                                spr: Some(spr),
                                trig: EV_KICK as i8,
                                big: true,
                                row: 0,
                                ..Default::default()
                            },
                            Some(("anchor", 500.0)),
                        );
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------ landmarks (`LANDMARK`)
    pub fn spawn_landmark(&mut self, r: &mut Rng, x: f64, bi: usize) {
        let biome_id = BiomeId::from_index(bi);
        let rp = self.biomes[bi].rock.clone();
        let o = match biome_id {
            BiomeId::Meadow => WorldObj {
                spr: Some({
                    let a1 = r.ri(70, 96) as usize;
                    props::big_arch(r, a1, &rp)
                }),
                trig: EV_ACCENT as i8,
                big: true,
                row: 0,
                lm: true,
                ..Default::default()
            },
            BiomeId::Reef => {
                let ar = ramp(340.0, 0.4, 0.6, 5, 0.42);
                WorldObj {
                    spr: Some({
                        let a1 = r.ri(60, 84) as usize;
                        props::big_arch(r, a1, &ar)
                    }),
                    trig: EV_ACCENT as i8,
                    big: true,
                    row: 0,
                    lm: true,
                    ..Default::default()
                }
            }
            BiomeId::Kelp => WorldObj {
                spr: Some({
                    let a1 = r.ri(80, 110) as usize;
                    props::big_arch(r, a1, &rp)
                }),
                trig: EV_ACCENT as i8,
                big: true,
                row: 0,
                lm: true,
                ..Default::default()
            },
            BiomeId::Cave => {
                let ar = ramp(270.0, 0.18, 0.36, 5, 0.38);
                WorldObj {
                    spr: Some({
                        let a1 = r.ri(70, 96) as usize;
                        props::big_arch(r, a1, &ar)
                    }),
                    trig: EV_ACCENT as i8,
                    big: true,
                    row: 0,
                    lm: true,
                    ..Default::default()
                }
            }
            BiomeId::Vents => WorldObj {
                spr: Some({
                    let a1 = r.ri(60, 80) as usize;
                    props::chimney(r, a1)
                }),
                trig: EV_ACCENT as i8,
                big: true,
                row: 0,
                react: ReactKind::Vent,
                vent: true,
                lm: true,
                ..Default::default()
            },
            BiomeId::Ruins => WorldObj {
                spr: Some({
                    let a1 = r.ri(56, 76) as usize;
                    buildings::castle(r, a1)
                }),
                trig: EV_ACCENT as i8,
                big: true,
                row: 0,
                lm: true,
                ..Default::default()
            },
            BiomeId::Zen => {
                let k = r.next();
                let spr = if k < 0.4 {
                    {
                        let a1 = r.ri(54, 76) as usize;
                        buildings::pagoda(r, a1)
                    }
                } else if k < 0.6 {
                    {
                        let a1 = r.ri(30, 40) as usize;
                        buildings::shrine(r, a1)
                    }
                } else if k < 0.78 {
                    {
                        let a1 = r.ri(36, 48) as usize;
                        buildings::torii(r, a1)
                    }
                } else {
                    {
                        let a1 = r.ri(40, 56) as usize;
                        props::bonsai(r, a1)
                    }
                };
                WorldObj {
                    spr: Some(spr),
                    trig: EV_ACCENT as i8,
                    big: true,
                    row: 0,
                    lm: true,
                    ..Default::default()
                }
            }
            BiomeId::Wreck => WorldObj {
                spr: Some({
                    let a1 = r.ri(100, 130) as usize;
                    props::hull(r, a1)
                }),
                trig: EV_ACCENT as i8,
                big: true,
                row: 0,
                lm: true,
                sink: 6,
                ..Default::default()
            },
            BiomeId::Abyss => {
                let sz = r.ri(44, 56) as usize;
                let hue = *r.pick(&[195.0, 285.0]);
                WorldObj {
                    spr: Some(props::crystals(r, sz, hue)),
                    trig: EV_ACCENT as i8,
                    big: true,
                    row: 0,
                    react: ReactKind::Pulse,
                    lm: true,
                    ..Default::default()
                }
            }
            BiomeId::Toon => WorldObj {
                spr: Some({
                    let a1 = r.ri(76, 96) as usize;
                    buildings::toon_lighthouse(r, a1)
                }),
                trig: EV_ACCENT as i8,
                big: true,
                row: 0,
                lm: true,
                ..Default::default()
            },
        };
        self.place_obj(x, bi, o, None);
    }

    // ------------------------------------------------------------------ ceiling & parallax layers
    pub fn spawn_ceil(&mut self, r: &mut Rng, x: f64) {
        let bi = BiomeId::Cave.index();
        if r.next() < 0.45 {
            self.add_obj(WorldObj {
                x,
                bi,
                is_ceil: true,
                pl: Some(PlantKind::Vine),
                pl_h: r.ri(14, 60),
                pl_seed: r.ri(1, 1_000_000) as u32,
                trig: EV_HAT as i8,
                w: 6,
                react: ReactKind::Pulse,
                ..Default::default()
            });
        } else if r.next() < 0.5 {
            let rp = self.biomes[bi].rock.clone();
            let spr = {
                let a1 = r.ri(8, 26) as usize;
                props::stalactite(r, a1, &rp)
            };
            let w = spr.w;
            let h = spr.h;
            self.add_obj(WorldObj {
                x,
                bi,
                w,
                h,
                is_ceil: true,
                spr: Some(spr),
                trig: -1,
                ..Default::default()
            });
        } else {
            self.add_obj(WorldObj {
                x,
                bi,
                is_ceil: true,
                pl: Some(PlantKind::Moss),
                w: 10,
                pl_seed: r.ri(1, 1_000_000) as u32,
                trig: -1,
                ..Default::default()
            });
        }
    }

    pub fn spawn_back(&mut self, r: &mut Rng, lx: f64, bi: usize) {
        let biome_id = BiomeId::from_index(bi);
        let rp = self.biomes[bi].rock.clone();
        let v = r.next();
        let threshold = if biome_id == BiomeId::Toon {
            0.85
        } else {
            0.62
        };
        let mut o = if v < threshold {
            match biome_id {
                BiomeId::Meadow => match pick_w_idx(r, &[3.0, 2.0, 2.0]) {
                    0 => WorldObj {
                        pl: Some(PlantKind::Grass),
                        pl_n: r.ri(4, 8) as usize,
                        pl_h: r.ri(16, 34),
                        pl_hue: 95.0,
                        pl_seed: r.ri(1, 1_000_000) as u32,
                        w: 20,
                        ..Default::default()
                    },
                    1 => WorldObj {
                        pl: Some(PlantKind::Stem),
                        pl_n: r.ri(3, 6) as usize,
                        pl_h: r.ri(30, 60),
                        pl_hue: *r.pick(&[100.0, 12.0, 340.0]),
                        pl_seed: r.ri(1, 1_000_000) as u32,
                        w: 16,
                        ..Default::default()
                    },
                    _ => {
                        let p1 = back_pastel(r);
                        let p2 = back_pastel(r);
                        WorldObj {
                            spr: Some({
                                let a1 = r.ri(16, 26) as usize;
                                props::soft_coral(r, a1, &p1, &p2)
                            }),
                            ..Default::default()
                        }
                    }
                },
                BiomeId::Reef => match pick_w_idx(r, &[3.0, 2.0, 2.0, 2.0]) {
                    0 => {
                        let p1 = back_pastel(r);
                        let tip = ramp(55.0, 0.7, 0.75, 3, 0.2);
                        WorldObj {
                            spr: Some({
                                let a1 = r.ri(20, 44) as usize;
                                props::branch(r, a1, &p1, &tip)
                            }),
                            ..Default::default()
                        }
                    }
                    1 => {
                        let p1 = back_pastel(r);
                        let p2 = back_pastel(r);
                        WorldObj {
                            spr: Some({
                                let a1 = r.ri(26, 50) as usize;
                                props::table(r, a1, &p1, &p2)
                            }),
                            ..Default::default()
                        }
                    }
                    2 => {
                        let p1 = back_pastel(r);
                        WorldObj {
                            spr: Some({
                                let a1 = r.ri(22, 40) as usize;
                                props::fan(r, a1, &p1)
                            }),
                            ..Default::default()
                        }
                    }
                    _ => {
                        let p1 = back_pastel(r);
                        let p2 = back_pastel(r);
                        WorldObj {
                            spr: Some({
                                let a1 = r.ri(18, 30) as usize;
                                props::soft_coral(r, a1, &p1, &p2)
                            }),
                            ..Default::default()
                        }
                    }
                },
                BiomeId::Kelp => match pick_w_idx(r, &[5.0, 2.0]) {
                    0 => WorldObj {
                        pl: Some(PlantKind::Kelp),
                        pl_h: r.ri(80, 180),
                        pl_hue: 55.0,
                        pl_seed: r.ri(1, 1_000_000) as u32,
                        w: 14,
                        ..Default::default()
                    },
                    _ => WorldObj {
                        pl: Some(PlantKind::Grass),
                        pl_n: r.ri(4, 8) as usize,
                        pl_h: r.ri(18, 34),
                        pl_hue: 70.0,
                        pl_seed: r.ri(1, 1_000_000) as u32,
                        w: 20,
                        ..Default::default()
                    },
                },
                BiomeId::Cave => match pick_w_idx(r, &[3.0, 3.0, 2.0]) {
                    0 => WorldObj {
                        spr: Some({
                            let a1 = *r.pick(&[170.0, 190.0, 300.0]);
                            props::mushroom(r, a1)
                        }),
                        ..Default::default()
                    },
                    1 => WorldObj {
                        spr: Some({
                            let a1 = r.ri(20, 46) as usize;
                            props::stalagmites(r, a1, &rp)
                        }),
                        ..Default::default()
                    },
                    _ => {
                        let leaf = ramp(105.0, 0.5, 0.36, 4, 0.35);
                        let fl = ramp(320.0, 0.6, 0.65, 4, 0.3);
                        WorldObj {
                            spr: Some({
                                let a1 = r.ri(14, 26) as usize;
                                props::bush(r, a1, &leaf, Some(&fl))
                            }),
                            ..Default::default()
                        }
                    }
                },
                BiomeId::Vents => match pick_w_idx(r, &[4.0, 3.0]) {
                    0 => WorldObj {
                        spr: Some({
                            let a1 = r.ri(30, 66) as usize;
                            props::chimney(r, a1)
                        }),
                        ..Default::default()
                    },
                    _ => WorldObj {
                        spr: Some({
                            let a1 = r.ri(18, 40) as usize;
                            props::stalagmites(r, a1, &rp)
                        }),
                        ..Default::default()
                    },
                },
                BiomeId::Ruins => {
                    let marble = ramp(290.0, 0.12, 0.7, 5, 0.4);
                    match pick_w_idx(r, &[4.0, 2.0, 2.0]) {
                        0 => {
                            let h = r.ri(40, 86) as usize;
                            let br = r.chance(0.6);
                            WorldObj {
                                spr: Some(props::column(r, h, &marble, br)),
                                ..Default::default()
                            }
                        }
                        1 => {
                            let w = r.ri(36, 56) as usize;
                            let h = r.ri(36, 56) as usize;
                            let moss = ramp(150.0, 0.3, 0.45, 4, 0.3);
                            WorldObj {
                                spr: Some(props::arch(r, w, h, &marble, Some(&moss))),
                                ..Default::default()
                            }
                        }
                        _ => WorldObj {
                            spr: Some({
                                let a1 = r.ri(26, 44) as usize;
                                props::slab(r, a1, &marble)
                            }),
                            ..Default::default()
                        },
                    }
                }
                BiomeId::Zen => match pick_w_idx(r, &[3.0, 3.0, 1.0, 0.6, 0.5]) {
                    0 => {
                        let st = ramp(160.0, 0.1, 0.55, 5, 0.42);
                        WorldObj {
                            spr: Some({
                                let a1 = r.ri(24, 54) as usize;
                                props::iwagumi(r, a1, &st)
                            }),
                            ..Default::default()
                        }
                    }
                    1 => WorldObj {
                        pl: Some(PlantKind::Stem),
                        pl_n: r.ri(4, 8) as usize,
                        pl_h: r.ri(30, 70),
                        pl_hue: *r.pick(&[110.0, 120.0, 95.0]),
                        pl_seed: r.ri(1, 1_000_000) as u32,
                        w: 16,
                        ..Default::default()
                    },
                    2 => WorldObj {
                        spr: Some({
                            let a1 = r.ri(24, 34) as usize;
                            buildings::lantern(r, a1)
                        }),
                        ..Default::default()
                    },
                    3 => WorldObj {
                        spr: Some({
                            let a1 = r.ri(30, 44) as usize;
                            buildings::torii(r, a1)
                        }),
                        ..Default::default()
                    },
                    _ => WorldObj {
                        spr: Some({
                            let a1 = r.ri(24, 32) as usize;
                            buildings::shrine(r, a1)
                        }),
                        ..Default::default()
                    },
                },
                BiomeId::Wreck => match pick_w_idx(r, &[3.0, 2.0, 2.0, 1.0]) {
                    0 => WorldObj {
                        pl: Some(PlantKind::Kelp),
                        pl_h: r.ri(70, 150),
                        pl_hue: 55.0,
                        pl_seed: r.ri(1, 1_000_000) as u32,
                        w: 14,
                        ..Default::default()
                    },
                    1 => WorldObj {
                        spr: Some({
                            let a1 = r.ri(26, 44) as usize;
                            props::anchor(r, a1)
                        }),
                        ..Default::default()
                    },
                    2 => WorldObj {
                        spr: Some({
                            let a1 = r.ri(16, 24) as usize;
                            props::barrel(r, a1)
                        }),
                        ..Default::default()
                    },
                    _ => WorldObj {
                        spr: Some({
                            let a1 = r.ri(24, 36) as usize;
                            props::cannon(r, a1)
                        }),
                        ..Default::default()
                    },
                },
                BiomeId::Abyss => match pick_w_idx(r, &[4.0, 3.0]) {
                    0 => WorldObj {
                        spr: Some({
                            let a1 = r.ri(14, 34) as usize;
                            let a2 = *r.pick(&[195.0, 280.0]);
                            props::crystals(r, a1, a2)
                        }),
                        ..Default::default()
                    },
                    _ => WorldObj {
                        spr: Some({
                            let a1 = r.ri(20, 46) as usize;
                            props::stalagmites(r, a1, &rp)
                        }),
                        ..Default::default()
                    },
                },
                BiomeId::Toon => match pick_w_idx(r, &[3.0, 3.0, 2.0]) {
                    0 => WorldObj {
                        spr: Some({
                            let a1 = r.ri(34, 60) as usize;
                            buildings::toon_tower(r, a1)
                        }),
                        ..Default::default()
                    },
                    1 => {
                        let k = r.next();
                        let h = r.ri(22, 34) as usize;
                        let spr = if k < 0.3 {
                            buildings::toon_barrel(r, h)
                        } else if k < 0.55 {
                            buildings::toon_can(r, h)
                        } else if k < 0.8 {
                            buildings::toon_shell(r, h)
                        } else {
                            {
                                let a1 = r.ri(14, 20) as usize;
                                buildings::toon_dome(r, a1)
                            }
                        };
                        WorldObj {
                            spr: Some(spr),
                            ..Default::default()
                        }
                    }
                    _ => WorldObj {
                        spr: Some({
                            let a1 = r.ri(16, 28) as usize;
                            let a2 = *r.pick(&[285.0, 330.0, 25.0]);
                            buildings::toon_coral(r, a1, a2)
                        }),
                        ..Default::default()
                    },
                },
            }
        } else if v < 0.85 {
            let w = r.ri(18, 48) as usize;
            let h = r.ri(12, 34) as usize;
            WorldObj {
                spr: Some(props::rock(r, w, h, &rp, None, Some(biome_id))),
                ..Default::default()
            }
        } else {
            return;
        };
        o.x = lx + r.next() * 40.0;
        o.bi = bi;
        if let Some(spr) = &o.spr {
            o.w = spr.w;
            o.h = spr.h;
        }
        self.back.push(o);
    }

    pub fn spawn_mid(&mut self, r: &mut Rng, lx: f64, bi: usize) {
        let biome_id = BiomeId::from_index(bi);
        let rp = self.biomes[bi].rock.clone();
        let v = r.next();
        let toon_m = biome_id == BiomeId::Toon;
        let mut o = if !toon_m && v < 0.18 {
            WorldObj {
                spr: Some({
                    let a1 = r.ri(70, 120) as usize;
                    props::big_arch(r, a1, &rp)
                }),
                ..Default::default()
            }
        } else if !toon_m && v < 0.38 {
            WorldObj {
                spr: Some({
                    let a1 = r.ri(60, 130) as usize;
                    props::spire(r, a1, &rp, Some(biome_id))
                }),
                ..Default::default()
            }
        } else if toon_m && v < 0.3 {
            let w = r.ri(50, 100) as usize;
            let h = r.ri(24, 46) as usize;
            WorldObj {
                spr: Some(props::rock(r, w, h, &rp, None, Some(biome_id))),
                ..Default::default()
            }
        } else if v < 0.72 {
            match biome_id {
                BiomeId::Meadow => WorldObj {
                    pl: Some(PlantKind::Kelp),
                    pl_h: r.ri(100, 200),
                    pl_hue: 70.0,
                    pl_seed: r.ri(1, 1_000_000) as u32,
                    w: 14,
                    ..Default::default()
                },
                BiomeId::Reef => match pick_w_idx(r, &[2.0, 2.0]) {
                    0 => {
                        let r1 = ramp(340.0, 0.35, 0.6, 5, 0.4);
                        let r2 = ramp(20.0, 0.4, 0.6, 5, 0.4);
                        WorldObj {
                            spr: Some({
                                let a1 = r.ri(40, 70) as usize;
                                props::table(r, a1, &r1, &r2)
                            }),
                            ..Default::default()
                        }
                    }
                    _ => {
                        let r1 = ramp(300.0, 0.35, 0.6, 5, 0.4);
                        let tip = ramp(55.0, 0.6, 0.75, 3, 0.2);
                        WorldObj {
                            spr: Some({
                                let a1 = r.ri(40, 70) as usize;
                                props::branch(r, a1, &r1, &tip)
                            }),
                            ..Default::default()
                        }
                    }
                },
                BiomeId::Kelp => WorldObj {
                    pl: Some(PlantKind::Kelp),
                    pl_h: r.ri(120, 220),
                    pl_hue: 55.0,
                    pl_seed: r.ri(1, 1_000_000) as u32,
                    w: 14,
                    ..Default::default()
                },
                BiomeId::Cave => WorldObj {
                    spr: Some({
                        let a1 = r.ri(50, 90) as usize;
                        props::stalagmites(r, a1, &rp)
                    }),
                    ..Default::default()
                },
                BiomeId::Vents => WorldObj {
                    spr: Some({
                        let a1 = r.ri(60, 100) as usize;
                        props::chimney(r, a1)
                    }),
                    ..Default::default()
                },
                BiomeId::Ruins => match pick_w_idx(r, &[4.0, 1.0]) {
                    0 => {
                        let marble = ramp(290.0, 0.1, 0.7, 5, 0.4);
                        let h = r.ri(60, 110) as usize;
                        let br = r.chance(0.5);
                        WorldObj {
                            spr: Some(props::column(r, h, &marble, br)),
                            ..Default::default()
                        }
                    }
                    _ => WorldObj {
                        spr: Some({
                            let a1 = r.ri(60, 90) as usize;
                            buildings::castle(r, a1)
                        }),
                        ..Default::default()
                    },
                },
                BiomeId::Zen => match pick_w_idx(r, &[3.0, 1.0, 0.6]) {
                    0 => {
                        let st = ramp(160.0, 0.1, 0.55, 5, 0.42);
                        WorldObj {
                            spr: Some({
                                let a1 = r.ri(50, 90) as usize;
                                props::iwagumi(r, a1, &st)
                            }),
                            ..Default::default()
                        }
                    }
                    1 => WorldObj {
                        spr: Some({
                            let a1 = r.ri(60, 80) as usize;
                            buildings::pagoda(r, a1)
                        }),
                        ..Default::default()
                    },
                    _ => WorldObj {
                        spr: Some({
                            let a1 = r.ri(44, 60) as usize;
                            buildings::torii(r, a1)
                        }),
                        ..Default::default()
                    },
                },
                BiomeId::Wreck => match pick_w_idx(r, &[2.0, 1.0]) {
                    0 => WorldObj {
                        pl: Some(PlantKind::Kelp),
                        pl_h: r.ri(110, 200),
                        pl_hue: 55.0,
                        pl_seed: r.ri(1, 1_000_000) as u32,
                        w: 14,
                        ..Default::default()
                    },
                    _ => WorldObj {
                        spr: Some({
                            let a1 = r.ri(70, 100) as usize;
                            props::hull(r, a1)
                        }),
                        ..Default::default()
                    },
                },
                BiomeId::Abyss => WorldObj {
                    spr: Some({
                        let a1 = r.ri(40, 60) as usize;
                        let a2 = *r.pick(&[195.0, 285.0]);
                        props::crystals(r, a1, a2)
                    }),
                    ..Default::default()
                },
                BiomeId::Toon => match pick_w_idx(r, &[4.0, 1.0]) {
                    0 => WorldObj {
                        spr: Some({
                            let a1 = r.ri(50, 90) as usize;
                            buildings::toon_tower(r, a1)
                        }),
                        ..Default::default()
                    },
                    _ => WorldObj {
                        spr: Some({
                            let a1 = r.ri(60, 80) as usize;
                            buildings::toon_lighthouse(r, a1)
                        }),
                        ..Default::default()
                    },
                },
            }
        } else if v < 0.9 {
            let w = r.ri(40, 90) as usize;
            let h = r.ri(30, 70) as usize;
            WorldObj {
                spr: Some(props::rock(r, w, h, &rp, None, Some(biome_id))),
                ..Default::default()
            }
        } else {
            return;
        };
        o.x = lx + r.next() * 60.0;
        o.bi = bi;
        if let Some(spr) = &o.spr {
            o.w = spr.w;
            o.h = spr.h;
        }
        self.mid.push(o);
    }

    pub fn spawn_fg(&mut self, r: &mut Rng, lx: f64, bi: usize) {
        let biome_id = BiomeId::from_index(bi);
        let rp = self.biomes[bi].rock.clone();
        let mut o = match biome_id {
            BiomeId::Meadow => match pick_w_idx(r, &[3.0, 1.0]) {
                0 => WorldObj {
                    pl: Some(PlantKind::Grass),
                    pl_n: r.ri(4, 8) as usize,
                    pl_h: r.ri(30, 56),
                    pl_hue: 90.0,
                    pl_seed: r.ri(1, 1_000_000) as u32,
                    w: 24,
                    ..Default::default()
                },
                _ => WorldObj {
                    pl: Some(PlantKind::Kelp),
                    pl_h: r.ri(70, 130),
                    pl_hue: 70.0,
                    pl_seed: r.ri(1, 1_000_000) as u32,
                    w: 14,
                    ..Default::default()
                },
            },
            BiomeId::Reef => match pick_w_idx(r, &[2.0, 2.0, 1.0]) {
                0 => {
                    let c = fg_coral(r);
                    WorldObj {
                        spr: Some({
                            let a1 = r.ri(40, 64) as usize;
                            props::fan(r, a1, &c)
                        }),
                        ..Default::default()
                    }
                }
                1 => {
                    let c1 = fg_coral(r);
                    let c2 = fg_coral(r);
                    WorldObj {
                        spr: Some({
                            let a1 = r.ri(40, 60) as usize;
                            props::branch(r, a1, &c1, &c2)
                        }),
                        ..Default::default()
                    }
                }
                _ => {
                    let c1 = fg_coral(r);
                    let c2 = fg_coral(r);
                    WorldObj {
                        spr: Some({
                            let a1 = r.ri(30, 46) as usize;
                            props::soft_coral(r, a1, &c1, &c2)
                        }),
                        ..Default::default()
                    }
                }
            },
            BiomeId::Kelp => WorldObj {
                pl: Some(PlantKind::Kelp),
                pl_h: r.ri(90, 170),
                pl_hue: 55.0,
                pl_seed: r.ri(1, 1_000_000) as u32,
                w: 14,
                ..Default::default()
            },
            BiomeId::Cave => match pick_w_idx(r, &[2.0, 2.0]) {
                0 => WorldObj {
                    spr: Some({
                        let a1 = r.ri(40, 70) as usize;
                        props::stalagmites(r, a1, &rp)
                    }),
                    ..Default::default()
                },
                _ => WorldObj {
                    pl: Some(PlantKind::Leaf),
                    pl_h: r.ri(40, 70),
                    pl_hue: 110.0,
                    pl_seed: r.ri(1, 1_000_000) as u32,
                    w: 24,
                    ..Default::default()
                },
            },
            BiomeId::Vents => match pick_w_idx(r, &[2.0, 1.0]) {
                0 => WorldObj {
                    spr: Some({
                        let a1 = r.ri(50, 80) as usize;
                        props::chimney(r, a1)
                    }),
                    ..Default::default()
                },
                _ => WorldObj {
                    spr: Some({
                        let a1 = r.ri(36, 60) as usize;
                        props::stalagmites(r, a1, &rp)
                    }),
                    ..Default::default()
                },
            },
            BiomeId::Ruins => match pick_w_idx(r, &[2.0, 2.0]) {
                0 => {
                    let marble = ramp(290.0, 0.12, 0.6, 5, 0.4);
                    WorldObj {
                        spr: Some({
                            let a1 = r.ri(60, 95) as usize;
                            props::column(r, a1, &marble, true)
                        }),
                        ..Default::default()
                    }
                }
                _ => {
                    let fr = ramp(*r.pick(&[300.0, 330.0]), 0.45, 0.5, 5, 0.4);
                    WorldObj {
                        spr: Some({
                            let a1 = r.ri(40, 60) as usize;
                            props::fan(r, a1, &fr)
                        }),
                        ..Default::default()
                    }
                }
            },
            BiomeId::Zen => WorldObj {
                pl: Some(PlantKind::Stem),
                pl_n: r.ri(4, 8) as usize,
                pl_h: r.ri(50, 90),
                pl_hue: 110.0,
                pl_seed: r.ri(1, 1_000_000) as u32,
                w: 20,
                ..Default::default()
            },
            BiomeId::Wreck => match pick_w_idx(r, &[2.0, 1.0]) {
                0 => WorldObj {
                    pl: Some(PlantKind::Kelp),
                    pl_h: r.ri(80, 150),
                    pl_hue: 55.0,
                    pl_seed: r.ri(1, 1_000_000) as u32,
                    w: 14,
                    ..Default::default()
                },
                _ => WorldObj {
                    spr: Some({
                        let a1 = r.ri(44, 64) as usize;
                        props::anchor(r, a1)
                    }),
                    ..Default::default()
                },
            },
            BiomeId::Abyss => match pick_w_idx(r, &[2.0, 1.0]) {
                0 => WorldObj {
                    spr: Some({
                        let a1 = r.ri(34, 54) as usize;
                        let a2 = *r.pick(&[195.0, 285.0]);
                        props::crystals(r, a1, a2)
                    }),
                    ..Default::default()
                },
                _ => WorldObj {
                    spr: Some({
                        let a1 = r.ri(40, 70) as usize;
                        props::stalagmites(r, a1, &rp)
                    }),
                    ..Default::default()
                },
            },
            BiomeId::Toon => match pick_w_idx(r, &[3.0, 2.0]) {
                0 => WorldObj {
                    spr: Some({
                        let a1 = r.ri(36, 56) as usize;
                        let a2 = *r.pick(&[285.0, 330.0, 25.0, 40.0]);
                        buildings::toon_coral(r, a1, a2)
                    }),
                    ..Default::default()
                },
                _ => WorldObj {
                    pl: Some(PlantKind::Grass),
                    pl_n: r.ri(4, 8) as usize,
                    pl_h: r.ri(30, 56),
                    pl_hue: 130.0,
                    pl_seed: r.ri(1, 1_000_000) as u32,
                    w: 24,
                    ..Default::default()
                },
            },
        };
        o.x = lx;
        o.bi = bi;
        if let Some(spr) = &o.spr {
            o.w = spr.w;
            o.h = spr.h;
        }
        self.fg.push(o);
    }

    // ------------------------------------------------------------------ special creatures
    pub fn spawn_special(&mut self, k: SpecialKind, x: f64) {
        if self.specials.iter().filter(|s| s.k == k).count() > 3 {
            return;
        }
        let xi = x as i32;
        let mut r = Rng::new((xi as u32).wrapping_mul(7).wrapping_add(self.seed));
        let ph = r.next() * 10.0;
        let mut s = SpecialCreature {
            k,
            x,
            lx: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            ph,
            born: self.time,
            ground: false,
            hover: 0.0,
            rate: 0.0,
            squeeze: 0.0,
            hue: 0.0,
            seg_n: 0,
            sprites: SpecialSprites::None,
        };
        match k {
            SpecialKind::Crab => {
                let key = (SpecialKind::Crab, (xi & 3) as u32);
                let set = Arc::clone(self.caches.creatures.entry(key).or_insert_with(|| {
                    let hue = *r.pick(&[8.0, 18.0, 30.0]);
                    Arc::new(make_crab(&mut r, hue))
                }));
                s.sprites = SpecialSprites::Creature(set);
                s.vx = if r.chance(0.5) { 5.0 } else { -5.0 };
                s.ground = true;
            }
            SpecialKind::Snail => {
                let set = Arc::clone(
                    self.caches
                        .creatures
                        .entry((SpecialKind::Snail, 0))
                        .or_insert_with(|| Arc::new(make_snail(&mut r))),
                );
                s.sprites = SpecialSprites::Creature(set);
                s.vx = 1.2;
                s.ground = true;
            }
            SpecialKind::Octopus => {
                let key = (SpecialKind::Octopus, (xi & 1) as u32);
                let set = Arc::clone(self.caches.creatures.entry(key).or_insert_with(|| {
                    let hue = *r.pick(&[350.0, 15.0, 280.0]);
                    Arc::new(make_octopus(&mut r, hue))
                }));
                s.sprites = SpecialSprites::Creature(set);
                s.ground = true;
            }
            SpecialKind::Seahorse => {
                let key = (SpecialKind::Seahorse, (xi & 3) as u32);
                let set = Arc::clone(self.caches.creatures.entry(key).or_insert_with(|| {
                    let hue = *r.pick(&[40.0, 20.0, 330.0, 60.0]);
                    Arc::new(make_seahorse(&mut r, hue))
                }));
                s.sprites = SpecialSprites::Creature(set);
                s.hover = r.r(14.0, 30.0);
            }
            _ => return,
        }
        self.specials.push(s);
    }

    pub fn add_swimmer(&mut self, k: SpecialKind, force_jelly: Option<JellyKind>) {
        let wf = self.w as f64;
        let hf = self.h as f64;
        let right = self.sim_rng.next() < 0.75;
        let ph = self.sim_rng.next() * 10.0;
        let mut s = SpecialCreature {
            k,
            x: 0.0,
            lx: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            ph,
            born: self.time,
            ground: false,
            hover: 0.0,
            rate: 0.0,
            squeeze: 0.0,
            hue: 0.0,
            seg_n: 0,
            sprites: SpecialSprites::None,
        };

        match k {
            SpecialKind::Jelly => {
                let kind = force_jelly.unwrap_or_else(|| {
                    let w = [2.2, 1.6, 1.4, 1.2, 1.6, 1.4, 1.6, 1.5, 1.4, 1.1];
                    JellyKind::ALL[pick_w_idx(&mut self.sim_rng, &w)]
                });
                let hues = [300.0, 190.0, 330.0, 260.0, 210.0];
                let hue = hues[(self.sim_rng.next() * 5.0) as usize % 5];
                let v = (self.sim_rng.next() * 3.0) as u32;
                let key = (kind, hue as u32, v);
                let set = Arc::clone(self.caches.jellies.entry(key).or_insert_with(|| {
                    let seed = (hue as u32)
                        .wrapping_mul(7)
                        .wrapping_add(v.wrapping_mul(131))
                        .wrapping_add(kind as u32 + 4);
                    let mut jr = Rng::new(seed);
                    Arc::new(make_jelly(&mut jr, hue, Some(kind)))
                }));
                let sw = set.w as f64;
                s.sprites = SpecialSprites::Jelly(set);
                s.x = self.cam_x + wf + sw * 0.5 + 4.0 + self.sim_rng.next() * 90.0;
                s.y = hf * (0.35 + self.sim_rng.next() * 0.4);
                s.vx = -2.0 + self.sim_rng.next() * 4.0;
                s.vy = -2.0;
            }
            SpecialKind::Turtle => {
                let set = Arc::clone(
                    self.caches
                        .creatures
                        .entry((SpecialKind::Turtle, 0))
                        .or_insert_with(|| {
                            let mut tr = Rng::new(5);
                            Arc::new(make_turtle(&mut tr))
                        }),
                );
                let sw = set.w as f64;
                s.sprites = SpecialSprites::Creature(set);
                s.vx = if right { -8.0 } else { 26.0 };
                s.x = if right {
                    self.cam_x + wf + sw * 0.5 + 6.0
                } else {
                    self.cam_x - sw * 0.5 - 6.0
                };
                s.y = hf * (0.3 + self.sim_rng.next() * 0.3);
            }
            SpecialKind::Manta => {
                let set = Arc::clone(
                    self.caches
                        .creatures
                        .entry((SpecialKind::Manta, 0))
                        .or_insert_with(|| {
                            let mut mr = Rng::new(9);
                            Arc::new(make_manta(&mut mr))
                        }),
                );
                let sw = set.w as f64;
                s.sprites = SpecialSprites::Creature(set);
                s.vx = -22.0;
                s.x = self.cam_x + wf + sw * 0.5 + 6.0;
                s.y = hf * (0.28 + self.sim_rng.next() * 0.25);
            }
            SpecialKind::Sub => {
                let var = (self.sim_rng.next() * 4.0) as u32 % 4;
                let set = Arc::clone(self.caches.subs.entry(var).or_insert_with(|| {
                    let mut sr = Rng::new(var.wrapping_mul(71).wrapping_add(3));
                    Arc::new(buildings::gen_sub_frames(&mut sr))
                }));
                let sw = set.w as f64;
                s.sprites = SpecialSprites::Sub(set);
                let from_right = self.sim_rng.next() < 0.6;
                s.vx = if from_right {
                    -7.0 - self.sim_rng.next() * 3.0
                } else {
                    9.0 + self.sim_rng.next() * 3.0
                };
                s.x = if from_right {
                    self.cam_x + wf + sw * 0.5 + 6.0
                } else {
                    self.cam_x - sw * 0.5 - 6.0
                };
                s.y = hf * (0.32 + self.sim_rng.next() * 0.25);
            }
            SpecialKind::Serpent => {
                s.vx = -9.0 - self.sim_rng.next() * 4.0;
                s.lx = self.cam_x * 0.55 + wf + 120.0;
                s.y = hf * (0.3 + self.sim_rng.next() * 0.2);
                s.hue = if self.sim_rng.next() < 0.5 {
                    165.0
                } else if self.sim_rng.next() < 0.5 {
                    200.0
                } else {
                    140.0
                };
                s.seg_n = 34 + (self.sim_rng.next() * 14.0) as usize;
            }
            SpecialKind::Squid => {
                let hue = if self.sim_rng.next() < 0.5 {
                    350.0
                } else if self.sim_rng.next() < 0.5 {
                    12.0
                } else {
                    330.0
                };
                let n = 3 + (self.sim_rng.next() * 4.0) as usize;
                let vx = if right {
                    -(11.0 + self.sim_rng.next() * 4.0)
                } else {
                    12.0 + self.sim_rng.next() * 4.0
                };
                let key = (SpecialKind::Squid, hue as u32);
                let set = Arc::clone(self.caches.creatures.entry(key).or_insert_with(|| {
                    let mut sr = Rng::new(hue as u32);
                    Arc::new(make_squid(&mut sr, hue))
                }));
                let sw = set.w as f64;
                let y0 = hf * (0.25 + self.sim_rng.next() * 0.35);
                for q in 0..n {
                    let ox = q as f64 * 9.0 + self.sim_rng.next() * 6.0;
                    let mx = if vx < 0.0 {
                        self.cam_x + wf + sw * 0.5 + 6.0 + ox
                    } else {
                        self.cam_x - sw * 0.5 - 6.0 - ox
                    };
                    let m = SpecialCreature {
                        k: SpecialKind::Squid,
                        x: mx,
                        lx: 0.0,
                        y: y0
                            + (q as f64 - n as f64 * 0.5) * 7.0
                            + (self.sim_rng.next() - 0.5) * 4.0,
                        vx,
                        vy: 0.0,
                        ph: self.sim_rng.next() * 10.0,
                        born: self.time,
                        ground: false,
                        hover: 0.0,
                        rate: 5.5 + self.sim_rng.next(),
                        squeeze: 0.0,
                        hue,
                        seg_n: 0,
                        sprites: SpecialSprites::Creature(Arc::clone(&set)),
                    };
                    self.specials.push(m);
                }
                return;
            }
            SpecialKind::Cuttle => {
                let hue = if self.sim_rng.next() < 0.5 {
                    30.0
                } else if self.sim_rng.next() < 0.5 {
                    345.0
                } else {
                    60.0
                };
                let key = (SpecialKind::Cuttle, hue as u32);
                let set = Arc::clone(self.caches.creatures.entry(key).or_insert_with(|| {
                    let mut cr = Rng::new(hue as u32 + 3);
                    Arc::new(make_cuttle(&mut cr, hue))
                }));
                let sw = set.w as f64;
                s.sprites = SpecialSprites::Creature(set);
                s.rate = 5.0;
                s.vx = if right {
                    -(3.0 + self.sim_rng.next() * 2.0)
                } else {
                    3.0 + self.sim_rng.next() * 2.0
                };
                s.x = if s.vx < 0.0 {
                    self.cam_x + wf + sw * 0.5 + 6.0
                } else {
                    self.cam_x - sw * 0.5 - 6.0
                };
                s.y = hf * (0.45 + self.sim_rng.next() * 0.3);
            }
            SpecialKind::Nautilus => {
                let set = Arc::clone(
                    self.caches
                        .creatures
                        .entry((SpecialKind::Nautilus, 0))
                        .or_insert_with(|| {
                            let mut nr = Rng::new(17);
                            Arc::new(make_nautilus(&mut nr))
                        }),
                );
                let sw = set.w as f64;
                s.sprites = SpecialSprites::Creature(set);
                s.rate = 3.0;
                s.vx = if right {
                    -(3.0 + self.sim_rng.next() * 2.0)
                } else {
                    3.0 + self.sim_rng.next() * 2.0
                };
                s.x = if s.vx < 0.0 {
                    self.cam_x + wf + sw * 0.5 + 6.0
                } else {
                    self.cam_x - sw * 0.5 - 6.0
                };
                s.y = hf * (0.3 + self.sim_rng.next() * 0.4);
            }
            SpecialKind::Mola => {
                let set = Arc::clone(
                    self.caches
                        .creatures
                        .entry((SpecialKind::Mola, 0))
                        .or_insert_with(|| {
                            let mut mr = Rng::new(23);
                            Arc::new(make_mola(&mut mr))
                        }),
                );
                let sw = set.w as f64;
                s.sprites = SpecialSprites::Creature(set);
                s.rate = 3.0;
                s.vx = if right { -5.0 } else { 5.0 };
                s.x = if s.vx < 0.0 {
                    self.cam_x + wf + sw * 0.5 + 6.0
                } else {
                    self.cam_x - sw * 0.5 - 6.0
                };
                s.y = hf * (0.3 + self.sim_rng.next() * 0.2);
            }
            SpecialKind::Whale => {
                let set = Arc::clone(
                    self.caches
                        .creatures
                        .entry((SpecialKind::Whale, 0))
                        .or_insert_with(|| {
                            let mut wr = Rng::new(11);
                            Arc::new(make_whale(&mut wr))
                        }),
                );
                s.sprites = SpecialSprites::Creature(set);
                s.vx = -6.0;
                s.lx = self.cam_x * 0.4 + wf + 100.0;
                s.y = hf * (0.3 + self.sim_rng.next() * 0.15);
            }
            _ => return,
        }
        self.specials.push(s);
    }

    pub fn accent_life(&mut self) {
        if self.time > self.manta_cool && self.sim_rng.next() < 0.45 {
            self.add_swimmer(SpecialKind::Manta, None);
            self.manta_cool = self.time + 25.0;
        } else if self.time > self.whale_cool && self.sim_rng.next() < 0.5 {
            self.add_swimmer(SpecialKind::Whale, None);
            self.whale_cool = self.time + 70.0;
        } else if self.time > self.sub_cool && self.sim_rng.next() < 0.35 {
            self.add_swimmer(SpecialKind::Sub, None);
            self.sub_cool = self.time + 80.0;
        } else if self.time > self.serp_cool && self.sim_rng.next() < 0.35 {
            self.add_swimmer(SpecialKind::Serpent, None);
            self.serp_cool = self.time + 110.0;
        }

        let n = (18.0 * self.quality + 8.0).round() as usize;
        let wf = self.w as f64;
        let hf = self.h as f64;
        let ys = f64::from(self.y_surf);
        for _ in 0..n {
            let x = self.sim_rng.next() * wf;
            let y = ys + 10.0 + self.sim_rng.next() * (hf - ys - 30.0).max(1.0);
            let vx = (self.sim_rng.next() - 0.5) * 3.0;
            let vy = (self.sim_rng.next() - 0.5) * 2.0;
            let max = 2.6 + self.sim_rng.next();
            let hue = if self.sim_rng.next() < 0.7 { 0 } else { 1 };
            self.parts.push(Particle {
                k: PartKind::Plank,
                x,
                y,
                vx,
                vy,
                life: -x / 260.0,
                max,
                r: 1,
                ph: 0.0,
                c: 0,
                hot: false,
                hue,
            });
        }
    }

    // ------------------------------------------------------------------ schools of fish
    pub fn fish_set(&mut self, sp: &SpeciesSpec, z: f64, v: u32) -> Arc<FishSpriteSet> {
        let zq = (z * 100.0).round() as i32;
        let key = (hash_str(&sp.id), zq, v);
        let is_gen = sp.id.starts_with('g');
        let seed = (sp.id.len() as u32)
            .wrapping_mul(977)
            .wrapping_add(v.wrapping_mul(31))
            .wrapping_add(zq as u32);
        self.caches.get_or_insert_fish(key, is_gen, || {
            let mut fr = Rng::new(seed);
            make_fish(sp, &mut fr, z)
        })
    }

    /// Spawn `count` initial schools with sequential deterministic RNG draws
    /// and parallel `make_fish` sprite generation across `self.pool`.
    pub fn spawn_initial_schools(&mut self, count: usize) {
        if count <= 1 || self.pool.threads() <= 1 {
            for _ in 0..count {
                self.spawn_school(true);
            }
            return;
        }

        struct PendingSchool {
            sp: SpeciesSpec,
            key: (u64, i32, u32),
            is_gen: bool,
            zq: f64,
            seed: u32,
            n: usize,
            dir: f64,
            spd: f64,
            cx: f64,
            cy: f64,
            yr: f64,
            ph: f64,
            member_seeds: Vec<(f64, f64, f64)>,
        }

        let wf = self.w as f64;
        let hf = self.h as f64;
        let ys = f64::from(self.y_surf);
        let night = self.tod.w.night;

        let mut planned: Vec<PendingSchool> = Vec::with_capacity(count);
        let mut seen_ids: Vec<String> = self.schools.iter().map(|s| s.sp.id.clone()).collect();

        for _ in 0..count {
            let x = self.cam_x + wf * (0.1 + self.sim_rng.next() * 0.9);
            let (a, b, t) = self.biome_at(x.min(self.frontier() - 1.0));
            let bi = if self.sim_rng.next() < t { b } else { a };

            let mut weights = std::mem::take(&mut self.weights_scratch);
            weights.clear();
            for sp in &self.caches.named_species {
                let mut wgt = if sp.biomes.contains(&bi) {
                    if sp.biomes.first() == Some(&bi) {
                        3.0
                    } else {
                        1.6
                    }
                } else {
                    0.12
                };
                if sp.night > 0.0 {
                    wgt *= 0.4 + night * 2.0;
                }
                if sp.rare {
                    wgt *= 0.25;
                }
                if seen_ids.iter().any(|id| id == &sp.id) {
                    wgt *= 0.3;
                }
                weights.push(wgt);
            }
            let chosen_idx = pick_w_idx(&mut self.sim_rng, &weights);
            self.weights_scratch = weights;
            let mut sp = self.caches.named_species[chosen_idx].clone();

            if bi != BiomeId::Zen.index() && self.sim_rng.next() < 0.58 {
                let reg = (x / 900.0).floor() as i32;
                let k1 = (self.sim_rng.next() * 12.0) as i32;
                sp = self.caches.gen_species_for(self.seed, reg, k1, bi);
                if seen_ids.iter().any(|id| id == &sp.id) {
                    let k2 = 12 + (self.sim_rng.next() * 12.0) as i32;
                    sp = self.caches.gen_species_for(self.seed, reg, k2, bi);
                }
            }

            let z = lerp(sp.z[0], sp.z[1], self.sim_rng.next());
            let zq = (z * 4.0).round() / 4.0;
            let n = (lerp(
                f64::from(sp.school[0]),
                f64::from(sp.school[1]),
                self.sim_rng.next(),
            ) * (0.7 + self.e_s * 0.6)
                * (0.6 + self.quality * 0.4))
                .round()
                .max(1.0) as usize;
            let dir = if self.sim_rng.next() < 0.5 { 1.0 } else { -1.0 };
            let spd = lerp(sp.speed[0], sp.speed[1], self.sim_rng.next()) * (0.8 + 0.4 * zq);
            let var = (self.sim_rng.next() * 2.0) as u32 % 2;
            let yr = lerp(sp.yr[0], sp.yr[1], self.sim_rng.next());
            let cy = ys + yr * (hf * 0.86 - ys);
            let ph = self.sim_rng.next() * 100.0;

            let mut member_seeds = Vec::with_capacity(n);
            for _ in 0..n {
                let mph = self.sim_rng.next() * 4.0;
                let mk = 1.4 + self.sim_rng.next() * 1.2;
                let mjit = self.sim_rng.next() * TAU;
                member_seeds.push((mph, mk, mjit));
            }

            let zqi = (zq * 100.0).round() as i32;
            let key = (hash_str(&sp.id), zqi, var);
            let is_gen = sp.id.starts_with('g');
            let seed = (sp.id.len() as u32)
                .wrapping_mul(977)
                .wrapping_add(var.wrapping_mul(31))
                .wrapping_add(zqi as u32);

            seen_ids.push(sp.id.clone());
            planned.push(PendingSchool {
                sp,
                key,
                is_gen,
                zq,
                seed,
                n,
                dir,
                spd,
                cx: x,
                cy,
                yr,
                ph,
                member_seeds,
            });
        }

        // Deduplicate uncached fish sprite build jobs and run them in parallel.
        struct FishJob {
            key: (u64, i32, u32),
            is_gen: bool,
            sp: SpeciesSpec,
            zq: f64,
            seed: u32,
            out: Option<FishSpriteSet>,
        }
        let mut jobs: Vec<FishJob> = Vec::with_capacity(planned.len());
        for p in &planned {
            if !self.caches.fish_sets.contains_key(&p.key) && !jobs.iter().any(|j| j.key == p.key) {
                jobs.push(FishJob {
                    key: p.key,
                    is_gen: p.is_gen,
                    sp: p.sp.clone(),
                    zq: p.zq,
                    seed: p.seed,
                    out: None,
                });
            }
        }
        if !jobs.is_empty() {
            self.pool.par_items(&mut jobs, |_, job| {
                let mut fr = Rng::new(job.seed);
                job.out = Some(make_fish(&job.sp, &mut fr, job.zq));
            });
            for job in jobs {
                if let Some(set) = job.out {
                    let _ = self.caches.get_or_insert_fish(job.key, job.is_gen, || set);
                }
            }
        }

        for p in planned {
            let set = self.caches.get_or_insert_fish(p.key, p.is_gen, || {
                let mut fr = Rng::new(p.seed);
                make_fish(&p.sp, &mut fr, p.zq)
            });
            let spread = (set.len as f64 * 0.9).max(4.0);
            let rx = spread * (1.2 + (p.n as f64).sqrt());
            let ry = spread * (0.5 + (p.n as f64).sqrt() * 0.42);
            let mut members = Vec::with_capacity(p.n);
            for (i, &(mph, mk, mjit)) in p.member_seeds.iter().enumerate() {
                let ang = i as f64 * 2.39996;
                let rr = ((i as f64 + 0.5) / p.n as f64).sqrt();
                let ox = ang.cos() * rr * rx;
                let oy = ang.sin() * rr * ry;
                members.push(FishMember {
                    ox,
                    oy,
                    x: p.cx + ox,
                    y: p.cy + oy,
                    vx: p.dir * p.spd,
                    vy: 0.0,
                    ph: mph,
                    k: mk,
                    jit: mjit,
                    puff_t: -9.0,
                });
            }
            self.schools.push(School {
                sp: p.sp,
                set,
                z: p.zq,
                dir: p.dir,
                spd: p.spd,
                n: p.n,
                cx: p.cx,
                cy: p.cy,
                yr: p.yr,
                ph: p.ph,
                burst: 0.0,
                dart: 0.0,
                glint: -9.0,
                seen: false,
                members,
            });
        }
    }

    pub fn spawn_school(&mut self, initial: bool) {
        let wf = self.w as f64;
        let hf = self.h as f64;
        let x = if initial {
            self.cam_x + wf * (0.1 + self.sim_rng.next() * 0.9)
        } else {
            self.cam_x + wf + 40.0 + self.sim_rng.next() * 60.0
        };
        let (a, b, t) = self.biome_at(x.min(self.frontier() - 1.0));
        let bi = if self.sim_rng.next() < t { b } else { a };
        let night = self.tod.w.night;

        let mut weights = std::mem::take(&mut self.weights_scratch);
        weights.clear();
        for sp in &self.caches.named_species {
            let mut wgt = if sp.biomes.contains(&bi) {
                if sp.biomes.first() == Some(&bi) {
                    3.0
                } else {
                    1.6
                }
            } else {
                0.12
            };
            if sp.night > 0.0 {
                wgt *= 0.4 + night * 2.0;
            }
            if sp.rare {
                wgt *= 0.25;
            }
            if self.schools.iter().any(|s| s.sp.id == sp.id) {
                wgt *= 0.3;
            }
            weights.push(wgt);
        }
        let chosen_idx = pick_w_idx(&mut self.sim_rng, &weights);
        self.weights_scratch = weights;
        let mut sp = self.caches.named_species[chosen_idx].clone();

        if bi != BiomeId::Zen.index() && self.sim_rng.next() < 0.58 {
            let reg = (x / 900.0).floor() as i32;
            let k1 = (self.sim_rng.next() * 12.0) as i32;
            sp = self.caches.gen_species_for(self.seed, reg, k1, bi);
            if self.schools.iter().any(|s| s.sp.id == sp.id) {
                let k2 = 12 + (self.sim_rng.next() * 12.0) as i32;
                sp = self.caches.gen_species_for(self.seed, reg, k2, bi);
            }
        }

        let z = lerp(sp.z[0], sp.z[1], self.sim_rng.next());
        let zq = (z * 4.0).round() / 4.0;
        let n = (lerp(
            f64::from(sp.school[0]),
            f64::from(sp.school[1]),
            self.sim_rng.next(),
        ) * (0.7 + self.e_s * 0.6)
            * (0.6 + self.quality * 0.4))
            .round()
            .max(1.0) as usize;
        let dir = if initial {
            if self.sim_rng.next() < 0.5 { 1.0 } else { -1.0 }
        } else if self.sim_rng.next() < 0.6 {
            -1.0
        } else {
            1.0
        };
        let spd = lerp(sp.speed[0], sp.speed[1], self.sim_rng.next()) * (0.8 + 0.4 * zq);
        let var = (self.sim_rng.next() * 2.0) as u32 % 2;
        let set = self.fish_set(&sp, zq, var);
        let yr = lerp(sp.yr[0], sp.yr[1], self.sim_rng.next());
        let ys = f64::from(self.y_surf);
        let mut cx = x;
        let cy = ys + yr * (hf * 0.86 - ys);
        let ph = self.sim_rng.next() * 100.0;

        let spread = (set.len as f64 * 0.9).max(4.0);
        let rx = spread * (1.2 + (n as f64).sqrt());
        let ry = spread * (0.5 + (n as f64).sqrt() * 0.42);
        if !initial {
            let need = self.cam_x + wf + set.len as f64 + 8.0 - (cx - rx);
            if need > 0.0 {
                cx += need;
            }
        }

        let mut members = Vec::with_capacity(n);
        for i in 0..n {
            let ang = i as f64 * 2.39996;
            let rr = ((i as f64 + 0.5) / n as f64).sqrt();
            let ox = ang.cos() * rr * rx;
            let oy = ang.sin() * rr * ry;
            members.push(FishMember {
                ox,
                oy,
                x: cx + ox,
                y: cy + oy,
                vx: dir * spd,
                vy: 0.0,
                ph: self.sim_rng.next() * 4.0,
                k: 1.4 + self.sim_rng.next() * 1.2,
                jit: self.sim_rng.next() * TAU,
                puff_t: -9.0,
            });
        }

        self.schools.push(School {
            sp,
            set,
            z: zq,
            dir,
            spd,
            n,
            cx,
            cy,
            yr,
            ph,
            burst: 0.0,
            dart: 0.0,
            glint: -9.0,
            seen: initial,
            members,
        });
    }

    // ------------------------------------------------------------------ life update (`updateLife`)
    pub fn update_life(&mut self, dt: f64, dx: f64) {
        let wf = self.w as f64;
        let hf = self.h as f64;
        let t = self.time;
        let cam = self.cam_x;
        let ys = f64::from(self.y_surf);

        // ---- schools
        let want = ((6.0 + self.e_s * 5.0) * (0.6 + 0.4 * self.quality)).round() as usize;
        if self.schools.len() < want && self.sim_rng.next() < dt * 0.9 {
            self.spawn_school(false);
        }

        let front = self.frontier();
        let mut i = self.schools.len();
        while i > 0 {
            i -= 1;
            let cx_clamped = clamp(self.schools[i].cx, cam - 40.0, front - 2.0);
            let gy = f64::from(self.ground_y(cx_clamped));
            let ceil = f64::from(self.ceil_y(cx_clamped));

            let flip_rand = self.sim_rng.next();
            let burst_flip = self.sim_rng.next();
            let kick = self.kick;
            let acc = self.acc;

            let sc = &mut self.schools[i];
            sc.ph += dt;
            if flip_rand < dt * 0.015 && sc.n > 1 {
                sc.dir = -sc.dir;
            }
            if sc.burst > 0.0 {
                sc.burst -= dt * 0.7;
                if burst_flip < 0.3 && sc.burst > 0.9 {
                    sc.dir = -sc.dir;
                }
            }
            let breathe = 1.0 + kick * 0.25 + sc.burst.max(0.0) * 1.6;
            sc.dart = (sc.dart - dt * 3.0).max(0.0);
            sc.cx += sc.dir * sc.spd * dt * (1.0 + sc.burst.max(0.0) * 1.5 + sc.dart * 1.6);

            let mut ty = ys
                + sc.yr * (hf * 0.86 - ys)
                + (sc.ph * 0.37).sin() * 14.0
                + (sc.ph * 0.11 + 2.0).sin() * 10.0;
            ty = ty.min(gy - 10.0 - sc.set.ht as f64);
            ty = ty.max((ys + 6.0).max(ceil + 10.0));
            sc.cy += (ty - sc.cy) * (dt * 0.8).min(1.0);

            let sx = sc.cx - cam;
            if sx > -30.0 && sx < wf + 30.0 {
                sc.seen = true;
            }
            if (sc.seen && (sx < -120.0 || sx > wf + 160.0)) || sx < -300.0 || sx > wf + 400.0 {
                self.schools.remove(i);
                continue;
            }

            let is_puff = sc.sp.puff;
            for m in &mut sc.members {
                let tx = sc.cx + m.ox * breathe + (t * 0.7 + m.jit).sin() * 3.0;
                let tyy = sc.cy + m.oy * breathe + (t * 0.9 + m.jit).cos() * 2.0;
                let ax = (tx - m.x) * m.k - m.vx * 0.9 + sc.dir * sc.spd * 0.9;
                let ay = (tyy - m.y) * m.k - m.vy * 1.2;
                m.vx += ax * dt;
                m.vy += ay * dt;
                m.x += m.vx * dt;
                m.y += m.vy * dt;
                m.ph += dt * (3.0 + m.vx.abs() * 0.25);
                if is_puff && acc > 0.95 {
                    m.puff_t = t;
                }
            }
        }

        // ---- specials
        let jellies = self
            .specials
            .iter()
            .filter(|s| s.k == SpecialKind::Jelly)
            .count();
        let jx = cam + wf * 0.6;
        let jw = self.weight_of(jx, BiomeId::Abyss.index())
            + self.weight_of(jx, BiomeId::Cave.index()) * 0.6
            + self.weight_of(jx, BiomeId::Toon.index()) * 0.7
            + self.tod.w.night * 0.5;
        if jellies < (jw * 9.0).round() as usize && self.sim_rng.next() < dt * 0.5 {
            self.add_swimmer(SpecialKind::Jelly, None);
        }
        if jellies < 14 && jw > 0.45 && self.sim_rng.next() < dt * 0.012 {
            let bloom_kinds = [
                JellyKind::Moon,
                JellyKind::Comb,
                JellyKind::Blue,
                JellyKind::Lantern,
                JellyKind::Saucer,
                JellyKind::Cap,
            ];
            let kd = bloom_kinds[(self.sim_rng.next() * 6.0) as usize % 6];
            let count = 6 + (self.sim_rng.next() * 5.0) as usize;
            for _ in 0..count {
                self.add_swimmer(SpecialKind::Jelly, Some(kd));
            }
        }
        if self.sim_rng.next() < dt * 0.006 {
            self.add_swimmer(SpecialKind::Turtle, None);
        }

        {
            let fx = cam + wf * 0.8;
            let nite = self.tod.w.night;
            let wb_squid = self.weight_of(fx, 2)
                + self.weight_of(fx, 7)
                + self.weight_of(fx, 8)
                + self.weight_of(fx, 0)
                + self.weight_of(fx, 1);
            let wb_cuttle = self.weight_of(fx, 1)
                + self.weight_of(fx, 6)
                + self.weight_of(fx, 5)
                + self.weight_of(fx, 0)
                + self.weight_of(fx, 9);
            let wb_naut = self.weight_of(fx, 8) + self.weight_of(fx, 3) + self.weight_of(fx, 5);
            let wb_mola = self.weight_of(fx, 0)
                + self.weight_of(fx, 1)
                + self.weight_of(fx, 2)
                + self.weight_of(fx, 7);

            let cnt_squid = self
                .specials
                .iter()
                .filter(|q| q.k == SpecialKind::Squid)
                .count();
            let cnt_cuttle = self
                .specials
                .iter()
                .filter(|q| q.k == SpecialKind::Cuttle)
                .count();
            let cnt_naut = self
                .specials
                .iter()
                .filter(|q| q.k == SpecialKind::Nautilus)
                .count();
            let cnt_mola = self
                .specials
                .iter()
                .filter(|q| q.k == SpecialKind::Mola)
                .count();

            if cnt_squid == 0 && self.sim_rng.next() < dt * 0.012 * (wb_squid * 0.7 + nite * 0.6) {
                self.add_swimmer(SpecialKind::Squid, None);
            }
            if cnt_cuttle < 2 && self.sim_rng.next() < dt * 0.01 * wb_cuttle {
                self.add_swimmer(SpecialKind::Cuttle, None);
            }
            if cnt_naut < 3 && self.sim_rng.next() < dt * 0.012 * wb_naut {
                self.add_swimmer(SpecialKind::Nautilus, None);
            }
            if cnt_mola == 0
                && self.time > self.mola_cool
                && self.sim_rng.next() < dt * 0.004 * wb_mola
            {
                self.add_swimmer(SpecialKind::Mola, None);
                self.mola_cool = self.time + 90.0;
            }
        }

        if self.sim_rng.next() < dt * 0.0035 && self.time > self.sub_cool {
            self.add_swimmer(SpecialKind::Sub, None);
            self.sub_cool = self.time + 80.0;
        }
        if self.sim_rng.next() < dt * 0.0025
            && self.time > self.serp_cool
            && !self.specials.iter().any(|q| q.k == SpecialKind::Whale)
        {
            self.add_swimmer(SpecialKind::Serpent, None);
            self.serp_cool = self.time + 110.0;
        }

        let mut sub_bubbles = Vec::new();
        let mut idx = self.specials.len();
        while idx > 0 {
            idx -= 1;
            let jelly_flip = self.sim_rng.next();
            let sub_roll = self.sim_rng.next();
            let s = &mut self.specials[idx];
            s.ph += dt;
            match s.k {
                SpecialKind::Whale => {
                    s.lx += s.vx * dt;
                    if s.lx - cam * 0.4 < -140.0 {
                        self.specials.remove(idx);
                    }
                }
                SpecialKind::Serpent => {
                    s.lx += s.vx * dt;
                    if s.lx - cam * 0.55 < -(s.seg_n as f64) * 2.4 - 60.0 {
                        self.specials.remove(idx);
                    }
                }
                SpecialKind::Sub => {
                    s.x += s.vx * dt;
                    let sx = s.x - cam;
                    let back = if s.vx > 0.0 { -1.0 } else { 1.0 };
                    if sub_roll < dt * 9.0 {
                        let (sw, sh) = match &s.sprites {
                            SpecialSprites::Sub(sf) => (sf.w as f64, sf.h as f64),
                            _ => (40.0, 20.0),
                        };
                        sub_bubbles.push((sx + back * sw * 0.5, s.y - sh * 0.4, back));
                    }
                    if sx < -160.0 || sx > wf + 200.0 {
                        self.specials.remove(idx);
                    }
                }
                SpecialKind::Jelly => {
                    s.squeeze = (s.squeeze - dt * 3.0).max(0.0);
                    s.y -= dt * 9.0 * s.squeeze;
                    s.ph += dt * 2.5 * s.squeeze;
                    let pulse = ((s.ph * 2.2).sin() + 1.0) * 0.5;
                    s.vy = -3.0 - pulse * 6.0 + 4.0;
                    s.x += s.vx * dt;
                    s.y += (s.vy - 1.0) * dt;
                    if s.y < ys + 10.0 {
                        s.y = ys + 10.0;
                    }
                    if jelly_flip < dt * 0.05 {
                        s.vy = -s.vy;
                    }
                    if s.x - cam < -120.0 || s.x - cam > wf + 300.0 {
                        self.specials.remove(idx);
                    }
                }
                _ => {
                    if s.ground {
                        let mult = if s.k == SpecialKind::Crab {
                            if (s.ph * 0.8).sin() > 0.2 { 1.0 } else { 0.0 }
                        } else {
                            1.0
                        };
                        s.x += s.vx * dt * mult;
                    } else if s.k == SpecialKind::Squid {
                        let p = ((s.ph * s.rate / 6.0) % 1.0) * TAU;
                        let c = (1.0 + p.cos()) * 0.5;
                        s.x += s.vx * dt * (0.35 + 1.5 * (1.0 - c));
                    } else if s.k != SpecialKind::Seahorse {
                        s.x += s.vx * dt;
                    }
                    if s.x - cam < -120.0 || s.x - cam > wf + 300.0 {
                        self.specials.remove(idx);
                    }
                }
            }
        }
        for (bx, by, back) in sub_bubbles {
            let py = by + (self.sim_rng.next() - 0.5) * 4.0;
            let vy = -8.0 - self.sim_rng.next() * 8.0;
            let r = if self.sim_rng.next() < 0.3 { 2 } else { 1 };
            let ph = self.sim_rng.next() * 6.0;
            self.parts.push(Particle {
                k: PartKind::Bub,
                x: bx,
                y: py,
                vx: back * 4.0,
                vy,
                life: 0.0,
                max: 6.0,
                r,
                ph,
                c: 0,
                hot: false,
                hue: 0,
            });
        }

        // ---- ambient particles
        let cave = self.weight_of(cam + wf * 0.5, BiomeId::Cave.index());
        let night = self.tod.w.night;
        if self.sim_rng.next() < dt * (0.6 + self.e_s) {
            let x = self.sim_rng.next() * wf;
            let vy = -10.0 - self.sim_rng.next() * 10.0;
            let r = if self.sim_rng.next() < 0.25 { 2 } else { 1 };
            let ph = self.sim_rng.next() * 6.0;
            self.parts.push(Particle {
                k: PartKind::Bub,
                x,
                y: hf - 4.0,
                vx: 0.0,
                vy,
                life: 0.0,
                max: 14.0,
                r,
                ph,
                c: 0,
                hot: false,
                hue: 0,
            });
        }
        if cave > 0.2 && self.sim_rng.next() < dt * 6.0 * cave * self.quality {
            let x = self.sim_rng.next() * wf;
            let y = ys + self.sim_rng.next() * (hf * 0.75);
            let vx = -2.0 + self.sim_rng.next() * 4.0;
            let vy = -1.0 - self.sim_rng.next() * 2.0;
            let max = 4.0 + self.sim_rng.next() * 4.0;
            let hue = if self.sim_rng.next() < 0.6 { 0 } else { 1 };
            self.parts.push(Particle {
                k: PartKind::Spore,
                x,
                y,
                vx,
                vy,
                life: 0.0,
                max,
                r: 1,
                ph: 0.0,
                c: 0,
                hot: false,
                hue,
            });
        }
        if night > 0.3 && self.sim_rng.next() < dt * 1.2 * night * self.quality {
            let x = self.sim_rng.next() * wf;
            let y = ys + 8.0 + self.sim_rng.next() * (hf * 0.75);
            let vx = (self.sim_rng.next() - 0.5) * 2.0;
            let vy = (self.sim_rng.next() - 0.5) * 2.0;
            let max = 2.0 + self.sim_rng.next() * 3.0;
            self.parts.push(Particle {
                k: PartKind::Plank,
                x,
                y,
                vx,
                vy,
                life: 0.0,
                max,
                r: 1,
                ph: 0.0,
                c: 0,
                hot: false,
                hue: 0,
            });
        }

        // Bubble stones & hydrothermal vents
        let mut obj_parts = Vec::new();
        for o in &mut self.objs {
            if o.g < 0.9 {
                continue;
            }
            let sx = o.x - cam;
            if sx < -10.0 || sx > wf + 10.0 {
                continue;
            }
            if o.pl == Some(PlantKind::Stone) {
                let rate = 7.0 + o.burst * 40.0;
                o.burst = (o.burst - dt * 1.5).max(0.0);
                if self.sim_rng.next() < dt * rate {
                    let px = sx + (self.sim_rng.next() - 0.5) * 3.0;
                    let py = o.gy.map_or(hf * 0.86, f64::from) - 3.0;
                    let vy = -16.0 - self.sim_rng.next() * 14.0;
                    let r = if self.sim_rng.next() < 0.35 { 2 } else { 1 };
                    let ph = self.sim_rng.next() * 6.0;
                    obj_parts.push(Particle {
                        k: PartKind::Bub,
                        x: px,
                        y: py,
                        vx: 0.0,
                        vy,
                        life: 0.0,
                        max: 12.0,
                        r,
                        ph,
                        c: 0,
                        hot: false,
                        hue: 0,
                    });
                }
            }
            if o.vent && self.sim_rng.next() < dt * 5.0 {
                let px = sx + (self.sim_rng.next() - 0.5) * 3.0;
                let py = o.top_y.unwrap_or(hf * 0.7);
                let vx = (self.sim_rng.next() - 0.5) * 3.0;
                let vy = -9.0 - self.sim_rng.next() * 6.0;
                let max = 3.0 + self.sim_rng.next() * 2.0;
                obj_parts.push(Particle {
                    k: PartKind::Smoke,
                    x: px,
                    y: py,
                    vx,
                    vy,
                    life: 0.0,
                    max,
                    r: 1,
                    ph: 0.0,
                    c: 0,
                    hot: false,
                    hue: 0,
                });
            }
        }
        self.parts.extend(obj_parts);

        // Integrate particles (swap-remove expired)
        let w_max = self.w.saturating_sub(1);
        let mut pi = self.parts.len();
        while pi > 0 {
            pi -= 1;
            let p = &mut self.parts[pi];
            p.life += dt;
            if p.life > p.max {
                self.parts.swap_remove(pi);
                continue;
            }
            if p.life < 0.0 {
                continue;
            }
            p.x += p.vx * dt - dx;
            match p.k {
                PartKind::Bub => {
                    p.x += (p.life * 5.0 + p.ph).sin() * 0.18;
                    p.vy -= dt * 4.0;
                    let cx = (p.x as i32).clamp(0, w_max as i32) as usize;
                    let cy = i32::from(self.ceil[cx]);
                    if p.y < ys + 1.0 || (cy > 0 && p.y < f64::from(cy + 2)) {
                        self.parts.swap_remove(pi);
                        continue;
                    }
                }
                PartKind::Puff => {
                    p.vx *= 1.0 - dt * 2.5;
                    p.vy += dt * 6.0;
                }
                _ => {}
            }
            p.y += p.vy * dt;
        }
        if self.parts.len() > 900 {
            let drop_n = self.parts.len() - 900;
            self.parts.drain(0..drop_n);
        }
    }
}
