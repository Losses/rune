//! Hawkin's machine. The hand itself lives in the window that shows it, because it moves at the
//! rate of the display and hears the music there. This driver only tells the window which act of
//! the catalog is on: a frame is a [`Cue`].

use anyhow::{Result, ensure};
use hand_puppet::acts::Act;
use hand_puppet::ffi::{CALM, SLEEP};

use super::{AnimationKind, AnimationSpec, Driver, Frame};

/// What the window reads from the blocks of a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cue {
    /// Goes up with every cue, so that the same act can come twice.
    count: u32,
    /// The number of the act, or one of [`CALM`] and [`SLEEP`].
    number: i32,
}

/// The acts for the requests that have no animation.
const WALKS: Act = Act::Walk;
const POINTS_UP: Act = Act::Idea;
const POINTS: Act = Act::PointAside;

#[derive(Debug)]
pub struct HawkinDriver {
    cue: Cue,
    walking: bool,
    sleeping: bool,
}

impl Default for HawkinDriver {
    fn default() -> Self {
        Self {
            cue: Cue {
                count: 0,
                number: CALM,
            },
            walking: false,
            sleeping: false,
        }
    }
}

impl HawkinDriver {
    fn give(&mut self, number: i32) {
        // Numbers stay small enough that a float holds them.
        self.cue.count = (self.cue.count + 1) % (1 << 20);
        self.cue.number = number;
        self.sleeping = number == SLEEP;
        self.walking = false;
    }
}

fn number(act: Act) -> i32 {
    act.number() as i32
}

impl Driver for HawkinDriver {
    fn validate(&self, spec: &AnimationSpec) -> Result<()> {
        ensure!(
            spec.kind == AnimationKind::Pose,
            "the hand has no expressions"
        );
        let number = spec.pose.unwrap_or(CALM);
        let known = matches!(number, CALM | SLEEP)
            || u32::try_from(number).is_ok_and(|n| Act::from_number(n).is_some());
        ensure!(known, "the hand has no act {number}");
        Ok(())
    }

    fn start(&mut self, spec: &AnimationSpec) {
        self.give(spec.pose.unwrap_or(CALM));
    }

    fn tick(&mut self) -> Frame {
        let blocks = vec![self.cue.count as f32, self.cue.number as f32];
        Frame {
            jumps: vec![0.0; blocks.len()],
            blocks,
            ..Frame::default()
        }
    }

    fn walk(&mut self) {
        if !self.walking {
            self.give(number(WALKS));
            self.walking = true;
        }
    }

    fn gesture(&mut self, up: bool) {
        self.give(number(if up { POINTS_UP } else { POINTS }));
    }

    fn finish(&mut self) {
        // The act has ended by itself, and a nap goes on until the window wakes the hand.
        if self.walking {
            self.give(CALM);
        }
    }

    fn interrupt(&mut self) {
        self.give(CALM);
    }

    fn sleeping(&self) -> bool {
        self.sleeping
    }
}

#[cfg(test)]
mod tests {
    use hand_puppet::acts::book;
    use hand_puppet::music::SIGNAL;
    use hand_puppet::puppet::Puppet;
    use hand_puppet::style::Style;

    use super::*;
    use crate::character::{Catalog, CharacterRuntime, CharacterState, TICK};
    use crate::scene::MusicValues;

    fn blocks(rt: &CharacterRuntime) -> (f32, f32) {
        let b = &rt.frame().blocks;
        (b[0], b[1])
    }

    #[test]
    fn the_catalog_has_every_act_and_pose_with_its_length() {
        let catalog = Catalog::hawkin().unwrap();
        let acts = Act::GESTURES
            .iter()
            .copied()
            .chain((0..book::POSES as u8).map(Act::Book));
        let mut count = 0;
        for act in acts {
            let spec = catalog
                .animations()
                .iter()
                .find(|spec| spec.pose == Some(number(act)))
                .unwrap_or_else(|| panic!("{act:?} is not in the catalog"));
            let length = Puppet::new(Style::Toon).play(act);
            let ticks = (length / f64::from(TICK)).ceil() as i32;
            assert_eq!(spec.ticks, ticks, "{}", spec.name);
            count += 1;
        }
        // The two others are Idle and Sleep.
        assert_eq!(catalog.animations().len(), count + 2);
    }

    #[test]
    fn every_request_gives_one_cue() {
        let mut rt = CharacterRuntime::hawkin(|_| {}).unwrap();
        rt.tick(TICK);
        assert_eq!(blocks(&rt), (0.0, CALM as f32));
        rt.play("Rock").unwrap();
        rt.play("Rock").unwrap();
        let mut cues = Vec::new();
        for _ in 0..200 {
            rt.tick(TICK);
            if cues.last() != Some(&blocks(&rt)) {
                cues.push(blocks(&rt));
            }
        }
        let rock = number(Act::Rock) as f32;
        assert_eq!(cues, [(0.0, CALM as f32), (1.0, rock), (2.0, rock)]);
    }

    #[test]
    fn a_nap_and_a_walk_are_cues_too() {
        let mut rt = CharacterRuntime::hawkin(|_| {}).unwrap();
        rt.play("Sleep").unwrap();
        for _ in 0..80 {
            rt.tick(TICK);
        }
        assert_eq!(rt.state(), CharacterState::Sleeping);
        rt.move_to(400.0, 0.0);
        for _ in 0..10 {
            rt.tick(TICK);
        }
        assert_eq!(blocks(&rt), (2.0, number(WALKS) as f32));
        for _ in 0..60 {
            rt.tick(TICK);
        }
        assert_eq!(blocks(&rt), (3.0, CALM as f32));
        assert!((rt.position().0 - 400.0).abs() < 1e-3);
    }

    #[test]
    fn the_hand_reads_the_signal_in_the_order_it_has() {
        let fields = MusicValues::default().fields();
        for (at, name) in SIGNAL {
            assert_eq!(fields[at].0, name);
        }
    }
}
