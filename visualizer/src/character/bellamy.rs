//! Bellamy's character driver: it runs the scene's pose machine on the runtime's own clock.
//!
//! The pose code stays in `builtin_states/bellamy.rs`; this file only starts poses and expressions
//! by name and reads the frames out. The music never selects a pose here: a request names one, and
//! the long quiet of an empty queue still puts the sheep to sleep the way the original does.

use anyhow::{Result, bail, ensure};

use crate::scene::builtin_states::bellamy::{
    CLOCK, Dance, PoseArgs, PoseState, ears, step_pose, step_spin,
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
    frame: Frame,
    started: Option<Started>,
}

impl BellamyDriver {
    /// Stand the sheep up and let the quiet count start over.
    fn stand(&mut self) {
        self.ps.pose = 0;
        self.ps.timer = 0;
        self.ps.lock = 0;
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
        let args = step_pose(&mut self.ps, self.time, Dance::default());
        let spin = self.ps.spin;
        self.ps.spin = step_spin(spin);
        self.frame = frame_of(args, spin);
        self.frame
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
}

fn frame_of(args: PoseArgs, spin: i32) -> Frame {
    Frame {
        x: args.x as f32,
        y: args.y as f32,
        hx: args.hx as f32,
        hy: args.hy as f32,
        flags: args.flags,
        ears: ears(args.flags),
        spin,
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
    fn the_character_clock_matches_the_scenes() {
        use crate::character::TICK as CHARACTER_TICK;
        use crate::scene::builtin_states::bellamy::TICK;
        assert_eq!(CHARACTER_TICK, TICK);
    }
}
