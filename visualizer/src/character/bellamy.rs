//! Bellamy's character driver: it runs the scene's pose machine on the runtime's own clock.
//!
//! The pose code stays in `builtin_states/bellamy.rs`; this file only starts poses and expressions
//! by name and reads the frames out. The music never selects a pose here: a request names one, and
//! the long quiet of an empty queue still puts the sheep to sleep the way the original does.

use anyhow::{Result, bail, ensure};

use crate::scene::builtin_states::bellamy::{
    CLOCK, CREST_PERMS, Dance, PoseArgs, PoseState, SheepFrameInput, ears, pack_sheep_blocks,
    skin_id_named, step_pose, step_spin,
};

use super::catalog::{AnimationKind, AnimationSpec};
use super::{Driver, Frame};

/// The overlays the pose machine knows, by the name the catalog uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expression {
    Blink,
    Tongue,
    Grin,
    HatFlip,
    LegKickPairs,
    LegKickCycle,
    Spin,
}

impl Expression {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "blink" => Some(Self::Blink),
            "tongue" => Some(Self::Tongue),
            "grin" => Some(Self::Grin),
            "hat_flip" => Some(Self::HatFlip),
            "leg_kick_pairs" => Some(Self::LegKickPairs),
            "leg_kick_cycle" => Some(Self::LegKickCycle),
            "spin" => Some(Self::Spin),
            _ => None,
        }
    }
}

/// What a started animation holds, so an interrupt knows what to clear.
#[derive(Debug, Clone, Copy)]
enum Started {
    Pose,
    Expression(Expression),
}

/// Bellamy's pose machine driven by requests instead of music.
#[derive(Default)]
pub struct BellamyDriver {
    ps: PoseState,
    time: i32,
    skin: i32,
    last_args: PoseArgs,
    last_spin: i32,
    last_crest_lit: [bool; 3],
    frame: Frame,
    started: Option<Started>,
    crest_order: [u8; 3],
    crest_elapsed: u8,
    crest_active: bool,
    crest_runs: u32,
}

impl BellamyDriver {
    /// Stand the sheep up and let the quiet count start over.
    fn stand(&mut self) {
        self.ps.pose = 0;
        self.ps.timer = 0;
        self.ps.lock = 0;
        self.crest_active = false;
    }

    /// A request keeps the sheep awake: the sleep of a long quiet must not start under it.
    fn wake(&mut self) {
        if self.ps.pose == 5 {
            self.stand();
        } else if self.ps.timer < 0 {
            self.ps.timer = 0;
        }
    }

    fn expression(&self, spec: &AnimationSpec) -> Expression {
        Expression::from_name(spec.expression.as_deref().unwrap_or_default())
            .expect("the catalog was validated when the runtime was built")
    }
}

impl Driver for BellamyDriver {
    fn validate(&self, spec: &AnimationSpec) -> Result<()> {
        match spec.kind {
            AnimationKind::Pose => {
                let pose = spec.pose.unwrap_or(-1);
                ensure!((0..=12).contains(&pose), "unknown pose {pose}");
            }
            AnimationKind::Expression => {
                let name = spec.expression.as_deref().unwrap_or_default();
                let Some(expression) = Expression::from_name(name) else {
                    bail!("unknown expression {name}");
                };
                // The machine shuts the eyes for three ticks of its blink window.
                if expression == Expression::Blink {
                    ensure!(spec.ticks == 3, "the blink window lasts 3 ticks");
                }
            }
        }
        Ok(())
    }

    fn start(&mut self, spec: &AnimationSpec) {
        self.wake();
        match spec.kind {
            AnimationKind::Pose => {
                let pose = spec.pose.unwrap_or_default();
                if self.ps.pose != 0 {
                    self.ps.prev = self.ps.pose;
                }
                self.ps.pose = pose;
                self.ps.timer = spec.ticks;
                self.ps.lock = 0;
                if pose == 7 {
                    let seed = (self.time as u32)
                        .wrapping_mul(0x9e37_79b1)
                        .wrapping_add(self.crest_runs.wrapping_mul(0x85eb_ca6b))
                        ^ 0x0c7e_5703;
                    let mixed = (seed ^ (seed >> 16)).wrapping_mul(0x7feb_352d);
                    let perm = ((mixed ^ (mixed >> 15)) as usize) % CREST_PERMS.len();
                    self.crest_order = CREST_PERMS[perm];
                    self.crest_elapsed = 0;
                    self.crest_active = true;
                    self.crest_runs = self.crest_runs.wrapping_add(1);
                } else {
                    self.crest_active = false;
                }
                self.started = Some(Started::Pose);
            }
            AnimationKind::Expression => {
                let expression = self.expression(spec);
                match expression {
                    // The machine blinks on a window of its clock; land the next tick in it.
                    Expression::Blink => self.time = (self.time & !4095) + 45,
                    Expression::Tongue => {
                        self.ps.t200b = 0;
                        self.ps.t200 = spec.ticks;
                    }
                    Expression::Grin => {
                        self.ps.t200 = 0;
                        self.ps.t200b = spec.ticks;
                    }
                    Expression::HatFlip => self.ps.t60 = spec.ticks,
                    Expression::LegKickPairs => self.ps.c4 = spec.ticks,
                    Expression::LegKickCycle => self.ps.c8 = spec.ticks,
                    Expression::Spin => self.ps.spin = 5 * spec.ticks,
                }
                self.started = Some(Started::Expression(expression));
            }
        }
    }

    fn tick(&mut self) -> Frame {
        self.time = (self.time + 1) % CLOCK;
        let pose_before = self.ps.pose;
        let args = step_pose(&mut self.ps, self.time, Dance::default());
        let crest_lit = if args.flags & 4 != 0 && args.flags & 8 != 0 {
            [true, true, true]
        } else if self.crest_active && pose_before == 7 && self.crest_elapsed < 21 {
            let slot = (self.crest_elapsed / 7) as usize;
            let in_slot = self.crest_elapsed % 7;
            let active = if in_slot < 5 {
                Some(self.crest_order[slot])
            } else {
                None
            };
            self.crest_elapsed += 1;
            if self.crest_elapsed >= 21 {
                self.crest_active = false;
            }
            [active == Some(0), active == Some(1), active == Some(2)]
        } else {
            self.crest_active = false;
            if pose_before == 7 {
                [false, false, false]
            } else {
                [args.flags & 8 != 0, args.flags & 4 != 0, false]
            }
        };
        let spin = self.ps.spin;
        self.ps.spin = step_spin(spin);
        self.last_args = args;
        self.last_spin = spin;
        self.last_crest_lit = crest_lit;
        self.frame = frame_of(args, spin, self.time, self.skin, crest_lit);
        self.frame.clone()
    }

    fn walk(&mut self) {
        // The step poses toward the art's own left; the renderer's mirror turns it into the
        // direction of travel. Start the cycle over whenever the last one ended.
        if self.ps.pose != 4 {
            self.start(&AnimationSpec {
                name: "Walk".to_string(),
                kind: AnimationKind::Pose,
                pose: Some(4),
                expression: None,
                ticks: 7,
            });
        }
    }

    fn gesture(&mut self, up: bool) {
        // The reach poses toward the art's own left, the same as the step; the renderer's mirror
        // turns it toward the point.
        self.ps.point = (-14, if up { -12 } else { 8 });
        self.start(&AnimationSpec {
            name: "Point".to_string(),
            kind: AnimationKind::Pose,
            pose: Some(12),
            expression: None,
            ticks: 21,
        });
    }

    fn finish(&mut self) {
        // A pose ends standing; an expression has already spent its counter.
        if matches!(self.started, Some(Started::Pose)) {
            self.stand();
        }
        self.started = None;
    }

    fn interrupt(&mut self) {
        match self.started.take() {
            Some(Started::Pose) => self.stand(),
            Some(Started::Expression(expression)) => match expression {
                Expression::Blink => self.time += 3,
                Expression::Tongue => self.ps.t200 = 0,
                Expression::Grin => self.ps.t200b = 0,
                Expression::HatFlip => self.ps.t60 = 0,
                Expression::LegKickPairs => self.ps.c4 = 0,
                Expression::LegKickCycle => self.ps.c8 = 0,
                Expression::Spin => self.ps.spin = 0,
            },
            None => {}
        }
    }

    fn sleeping(&self) -> bool {
        self.ps.pose == 5
    }

    fn set_skin(&mut self, skin: &str) -> Option<Frame> {
        self.skin = skin_id_named(skin);
        self.frame = frame_of(
            self.last_args,
            self.last_spin,
            self.time,
            self.skin,
            self.last_crest_lit,
        );
        Some(self.frame.clone())
    }
}

fn frame_of(args: PoseArgs, spin: i32, tick: i32, skin: i32, crest_lit: [bool; 3]) -> Frame {
    let (blocks, jumps) = pack_sheep_blocks(&SheepFrameInput {
        pose: args,
        spin,
        tick,
        skin,
        crest_lit,
    });
    Frame {
        x: args.x as f32,
        y: args.y as f32,
        hx: args.hx as f32,
        hy: args.hy as f32,
        flags: args.flags,
        ears: ears(args.flags),
        spin,
        blocks,
        jumps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::character::Catalog;

    fn driver() -> BellamyDriver {
        BellamyDriver::default()
    }

    fn spec(name: &str) -> AnimationSpec {
        Catalog::bellamy().unwrap().get(name).unwrap().clone()
    }

    #[test]
    fn the_driver_runs_every_name_bellamy_brings() {
        let driver = driver();
        for animation in Catalog::bellamy().unwrap().animations() {
            driver
                .validate(animation)
                .unwrap_or_else(|e| panic!("{}: {e}", animation.name));
        }
    }

    #[test]
    fn the_driver_refuses_names_it_does_not_know() {
        let driver = driver();
        let mut pose = spec("Bounce");
        pose.pose = Some(99);
        assert!(driver.validate(&pose).is_err());
        let mut expression = spec("Grin");
        expression.expression = Some("shrug".to_string());
        assert!(driver.validate(&expression).is_err());
    }

    #[test]
    fn a_bounce_moves_the_body_the_way_the_original_does() {
        let mut driver = driver();
        driver.start(&spec("Bounce"));
        let ys: Vec<f32> = (0..6).map(|_| driver.tick().y).collect();
        assert_eq!(ys, [2.0, 6.0, 2.0, -6.0, -8.0, -4.0]);
        driver.finish();
        assert_eq!(driver.tick().y, 0.0);
    }

    #[test]
    fn a_sleep_lies_down_and_shuts_the_eyes() {
        let mut driver = driver();
        driver.start(&spec("Sleep"));
        let mut last = Frame::default();
        for _ in 0..80 {
            last = driver.tick();
        }
        assert!(last.y >= 19.0, "{}", last.y);
        assert_eq!(last.flags & 3, 3);
        assert!(driver.sleeping());
        driver.finish();
        assert!(!driver.sleeping());
        assert_eq!(driver.tick().y, 0.0);
    }

    #[test]
    fn a_walk_keeps_stepping_past_one_cycle() {
        let mut driver = driver();
        for _ in 0..20 {
            driver.walk();
            assert!(driver.tick().x < 0.0);
        }
        driver.finish();
        assert_eq!(driver.tick().x, 0.0);
    }

    #[test]
    fn a_gesture_reaches_out_holds_and_comes_back() {
        let mut driver = driver();
        driver.gesture(true);
        let mut frame = Frame::default();
        for _ in 0..8 {
            frame = driver.tick();
        }
        assert_eq!(frame.hx, -14.0);
        assert_eq!(frame.hy, -12.0);
        for _ in 0..13 {
            frame = driver.tick();
        }
        assert_eq!(frame.hx, -2.0);
        driver.finish();
        assert_eq!(driver.tick().hx, 0.0);
    }

    #[test]
    fn a_blink_shuts_the_eyes_for_three_ticks() {
        let mut driver = driver();
        driver.start(&spec("Blink"));
        for _ in 0..3 {
            assert_eq!(driver.tick().flags & 3, 3);
        }
        assert_eq!(driver.tick().flags & 3, 0);
    }

    #[test]
    fn a_spin_turns_the_wool_and_spends_itself() {
        let mut driver = driver();
        driver.start(&spec("Spin"));
        let first = driver.tick();
        assert!(first.spin > 0);
        let mut last = first;
        for _ in 0..102 {
            last = driver.tick();
        }
        assert!(last.spin > 0);
        assert_eq!(driver.tick().spin, 0);
    }

    #[test]
    fn an_interrupt_cuts_an_expression_short() {
        let mut driver = driver();
        driver.start(&spec("TongueOut"));
        assert_eq!(driver.tick().flags & 16, 16);
        driver.interrupt();
        assert_eq!(driver.tick().flags & 16, 0);
    }

    #[test]
    fn tongue_and_grin_never_show_together() {
        let mut driver = driver();
        driver.start(&spec("TongueOut"));
        assert_eq!(driver.tick().flags & (16 | 256), 16);
        driver.start(&spec("Grin"));
        assert_eq!(driver.tick().flags & (16 | 256), 256);
        driver.start(&spec("TongueOut"));
        assert_eq!(driver.tick().flags & (16 | 256), 16);
    }

    #[test]
    fn a_long_quiet_puts_the_sheep_to_sleep_without_a_request() {
        let mut driver = driver();
        for _ in 0..1003 {
            driver.tick();
        }
        assert!(driver.sleeping());
        // A request wakes it.
        driver.start(&spec("Bounce"));
        assert!(!driver.sleeping());
    }

    #[test]
    fn wink_flashes_all_three_crest_spikes_in_random_non_repeating_order() {
        let mut driver = driver();
        driver.set_skin("Pink with sunglasses");
        let mut orders = std::collections::BTreeSet::new();
        for _ in 0..12 {
            driver.start(&spec("Wink"));
            let mut order = Vec::new();
            let mut last_spike = None;
            for _ in 0..21 {
                let frame = driver.tick();
                // Marks 6, 7, 8 are the right, left, and middle crest spikes; lane 3 of each
                // mark's second vec4 holds its packed RGB colour (0xffff00 when lit).
                let lit =
                    |mark: usize| frame.blocks[(32 + 2 * mark + 1) * 4 + 3] == 0xffff00 as f32;
                let spike = match (lit(6), lit(7), lit(8)) {
                    (true, false, false) => Some(0u8),
                    (false, true, false) => Some(1u8),
                    (false, false, true) => Some(2u8),
                    (false, false, false) => None,
                    other => panic!("expected at most one crest spike lit, got {other:?}"),
                };
                if let Some(s) = spike
                    && last_spike != Some(s)
                {
                    order.push(s);
                }
                last_spike = spike;
            }
            assert_eq!(order.len(), 3, "expected 3 crest flashes: {order:?}");
            let unique: std::collections::BTreeSet<_> = order.iter().copied().collect();
            assert_eq!(unique.len(), 3, "all 3 spikes must light once: {order:?}");
            orders.insert(order);
            driver.finish();
        }
        assert!(
            orders.len() > 1,
            "expected varied random crest orders across runs, got {orders:?}"
        );
    }

    #[test]
    fn set_skin_repacks_the_wool_and_marks_immediately() {
        let mut driver = driver();
        let classic = driver.tick();
        assert_eq!(classic.blocks[4 + 1], 0xfffaeb as f32);
        let punk = driver.set_skin("Punk").unwrap();
        assert_eq!(punk.blocks[4 + 1], 0xff80ff as f32);
        // Punk wears spurred magenta boots.
        assert_eq!(punk.blocks[3 * 4 + 2], 0xff0080 as f32);
        assert_eq!(punk.blocks[3 * 4 + 3], 1.0);
    }

    #[test]
    fn the_character_clock_matches_the_scenes() {
        use crate::character::TICK as CHARACTER_TICK;
        use crate::scene::builtin_states::bellamy::TICK;
        assert_eq!(CHARACTER_TICK, TICK);
    }
}
