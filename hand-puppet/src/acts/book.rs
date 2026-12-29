//! The book of poses: signs and gestures that a hand holds still for a moment.

use super::palms_give;
use crate::arms::{AWAY, Arm, Arms};
use crate::hand::LEFT;
use crate::puppet::Puppet;
use crate::script::{closing, off};
use crate::shapes::{Shape, Shapes};
use crate::style::Style;

/// How many poses there are.
pub const POSES: usize = 110;

/// How long [`hold`] holds a pose, in seconds.
pub const HOLDS: f64 = 3.4;

/// How far a pose of one hand reaches to the side of the picture, in millimetres.
const OUTERMOST: f32 = 178.0;

/// How the arms hold a pose.
#[derive(Clone, Copy)]
enum Hold {
    /// Each hand for itself: how far it leans, tips forward and is turned, and how far the wrist
    /// bends back and aside.
    One([f32; 5]),
    /// Two hands touch with their fingertips.
    Tips(fn(&Arms) -> &Arm),
    /// Two hands touch with their whole palms, which give way so far, in metres.
    Palms(fn(&Arms) -> &Arm, fn(Style) -> f32),
}

#[derive(Clone, Copy)]
struct Pose {
    shape: fn(&Shapes) -> &Shape,
    hold: Hold,
    pencil: bool,
}

const fn pose(shape: fn(&Shapes) -> &Shape, hold: Hold) -> Pose {
    Pose {
        shape,
        hold,
        pencil: false,
    }
}

const fn one(shape: fn(&Shapes) -> &Shape, lean: f32, tip: f32, turn: f32) -> Pose {
    pose(shape, Hold::One([lean, tip, turn, 0.0, 0.0]))
}

impl Pose {
    const fn wrist(mut self, back: f32, aside: f32) -> Self {
        if let Hold::One(turns) = &mut self.hold {
            turns[3] = back;
            turns[4] = aside;
        }
        self
    }

    const fn pencil(mut self) -> Self {
        self.pencil = true;
        self
    }

    /// The arm that puts the pose into the middle of its half of the picture.
    fn arm(&self, p: &mut Puppet) -> Arm {
        // Both are millimetres: how high the middle of the picture is, and how far from it the hand
        // is at least.
        let (middle, nearest) = p.style.pick((16.0, 96.0), (12.0, 88.0));
        let shape = (self.shape)(p.shapes);
        match self.hold {
            Hold::One([lean, tip, turn, back, aside]) => {
                let mut arm = [0.0, 0.0, 0.0, lean, tip, turn, back, aside];
                let [left, right, low, high] = p.extent(shape, &arm);
                let wide = right - left;
                let room = if wide > 170.0 { 8.0 } else { 15.0 };
                arm[0] = -(wide * 0.5 + room).max(nearest) - (left + right) * 0.5;
                arm[1] = middle - (low + high) * 0.5;
                arm
            }
            Hold::Tips(arm) | Hold::Palms(arm, _) => {
                let mut arm = *arm(p.arms);
                let [_, _, low, high] = p.extent(shape, &arm);
                arm[1] += middle - (low + high) * 0.5;
                arm
            }
        }
    }

    /// The index finger points straight at the eye.
    fn points_at_eye(&self, shapes: &Shapes) -> bool {
        matches!(self.hold, Hold::One([_, tip, ..]) if tip > 40.0)
            && *(self.shape)(shapes) == shapes.point
    }
}

const ALL: [Pose; POSES] = [
    one(|s| &s.offer, -122.0, 0.0, 166.0),
    one(|s| &s.love_you, -10.0, 0.0, 0.0),
    one(|s| &s.half_fist, 8.0, 0.0, 4.0),
    one(|s| &s.bit_ready, 6.0, 0.0, 142.0),
    one(|s| &s.loose_point, -60.0, 0.0, 186.0),
    pose(|s| &s.dome, Hold::Palms(|a| &a.cover, |_| 0.0025)),
    one(|s| &s.point, -90.0, 0.0, 190.0),
    one(|s| &s.tray, 14.0, 0.0, 152.0),
    one(|s| &s.hanging, -14.0, 74.0, 180.0),
    one(|s| &s.fist, -90.0, 0.0, 190.0),
    one(|s| &s.loose_palm, -100.0, 0.0, 185.0),
    one(|s| &s.curled_side, 20.0, 0.0, 100.0),
    one(|s| &s.open, 85.0, 0.0, 0.0),
    one(|s| &s.offer, -108.0, -12.0, 146.0),
    one(|s| &s.limp, 180.0, 0.0, 10.0),
    one(|s| &s.gun_wide, -128.0, 0.0, 188.0),
    one(|s| &s.thumb_up, 90.0, 0.0, 30.0),
    one(|s| &s.flat, -90.0, 0.0, 108.0),
    one(|s| &s.phone, 10.0, 0.0, 180.0),
    one(|s| &s.gun, 12.0, 0.0, 174.0),
    one(|s| &s.fan, -12.0, 0.0, 180.0),
    one(|s| &s.fan, -170.0, 20.0, 180.0),
    one(|s| &s.thumb_up, -30.0, 0.0, 200.0),
    one(|s| &s.fan_wide, -66.0, 0.0, 176.0),
    one(|s| &s.thumb_up, 62.0, 0.0, 350.0),
    one(|s| &s.four_closed, -100.0, 0.0, 172.0),
    one(|s| &s.hooked_index, 14.0, 0.0, 218.0),
    one(|s| &s.fingers_together, 0.0, 0.0, 160.0),
    one(|s| &s.reach, -26.0, 0.0, 286.0).wrist(-54.0, 0.0),
    one(|s| &s.half_fist, -112.0, 0.0, 14.0),
    one(|s| &s.point, 5.0, 0.0, 95.0),
    one(|s| &s.drooping, 72.0, 0.0, 90.0),
    one(|s| &s.gun, 0.0, 0.0, 182.0),
    one(|s| &s.offer, -112.0, 0.0, 166.0),
    one(|s| &s.two_spread, 0.0, 0.0, 180.0),
    one(|s| &s.fan, 0.0, 0.0, 180.0),
    one(|s| &s.phone, 180.0, 0.0, 0.0),
    one(|s| &s.point, -10.0, 64.0, 196.0),
    pose(|s| &s.pray, Hold::Palms(|a| &a.pray, palms_give)),
    one(|s| &s.vulcan, -14.0, 0.0, 180.0),
    one(|s| &s.tray, -30.0, 0.0, 164.0),
    one(|s| &s.fist, -125.0, 0.0, 190.0),
    pose(|s| &s.rhombus, Hold::Tips(|a| &a.rhombus)),
    one(|s| &s.gun_wide, 34.0, 0.0, 0.0),
    one(|s| &s.offer, 92.0, 0.0, 0.0),
    one(|s| &s.take, -58.0, 0.0, 280.0).pencil(),
    one(|s| &s.point, 82.0, 0.0, 92.0),
    one(|s| &s.glass, 6.0, 0.0, 268.0),
    one(|s| &s.offer, -166.0, 0.0, 4.0),
    one(|s| &s.half_claw, -14.0, -10.0, 180.0),
    one(|s| &s.take, -78.0, 0.0, 262.0).pencil(),
    one(|s| &s.fan_wide, -56.0, 0.0, 180.0),
    one(|s| &s.thumb_up, -95.0, 0.0, 236.0),
    one(|s| &s.fist, -60.0, 0.0, 200.0),
    one(|s| &s.tray, 34.0, 0.0, 158.0),
    one(|s| &s.offer, -128.0, 0.0, 166.0),
    one(|s| &s.fingers_together, 0.0, 0.0, 180.0),
    one(|s| &s.gun, 90.0, 0.0, 180.0),
    one(|s| &s.tray, -56.0, -8.0, 158.0),
    one(|s| &s.hanging, 10.0, 64.0, 180.0),
    one(|s| &s.bit_ready, 24.0, 0.0, 98.0),
    one(|s| &s.drooping, 92.0, 0.0, 90.0),
    one(|s| &s.fingers_together, 16.0, 0.0, 0.0),
    one(|s| &s.point, 56.0, 0.0, 90.0),
    one(|s| &s.soft_point, 97.0, 0.0, 10.0),
    one(|s| &s.phone, 52.0, 0.0, 0.0),
    one(|s| &s.gun, 10.0, 0.0, 4.0),
    one(|s| &s.crossed, 0.0, 0.0, 180.0),
    pose(|s| &s.heart, Hold::Tips(|a| &a.heart)),
    one(|s| &s.two_together, 36.0, 0.0, 0.0),
    one(|s| &s.gun, 0.0, 0.0, 350.0),
    one(|s| &s.thumb_up, 0.0, 72.0, 180.0),
    one(|s| &s.loose_fist, 180.0, 0.0, 0.0),
    one(|s| &s.fan, -88.0, 0.0, 180.0),
    one(|s| &s.flat, 96.0, 0.0, 50.0),
    one(|s| &s.point, 0.0, 0.0, 180.0),
    one(|s| &s.cupped, -28.0, 0.0, 150.0),
    one(|s| &s.cupped_side, 22.0, 0.0, 322.0),
    one(|s| &s.fan_wide, 92.0, 0.0, 0.0),
    one(|s| &s.fist, -84.0, 0.0, 190.0),
    one(|s| &s.fan_wide, -48.0, 0.0, 180.0),
    one(|s| &s.point, 14.0, 0.0, 88.0).wrist(-66.0, 0.0),
    one(|s| &s.scout, 0.0, 0.0, 180.0),
    one(|s| &s.offer, -162.0, 0.0, 134.0),
    one(|s| &s.fist, 90.0, 0.0, 40.0),
    one(|s| &s.fist, 0.0, 0.0, 180.0),
    one(|s| &s.cupped_up, -97.0, 0.0, 100.0),
    one(|s| &s.point, 44.0, 0.0, 95.0),
    one(|s| &s.fingers_together, 0.0, 0.0, 0.0),
    one(|s| &s.scissors, -92.0, 0.0, 205.0),
    one(|s| &s.rock, 0.0, 0.0, 0.0),
    one(|s| &s.love_you, 0.0, 0.0, 0.0),
    one(|s| &s.two, 0.0, 0.0, 0.0),
    one(|s| &s.three, 0.0, 0.0, 0.0),
    one(|s| &s.four, 0.0, 0.0, 0.0),
    one(|s| &s.fan, 0.0, 0.0, 0.0),
    one(|s| &s.ok, 0.0, 0.0, 350.0),
    one(|s| &s.ok, 0.0, 0.0, 262.0),
    one(|s| &s.point, 0.0, 0.0, 0.0),
    one(|s| &s.phone, 0.0, 0.0, 0.0),
    one(|s| &s.small_heart, -12.0, -15.0, 195.0).wrist(18.0, 0.0),
    one(|s| &s.little_up, 0.0, 0.0, 0.0),
    one(|s| &s.scissors, 96.0, 0.0, 0.0),
    one(|s| &s.gun, 160.0, 0.0, 0.0),
    one(|s| &s.fan, 176.0, 0.0, 0.0),
    one(|s| &s.claw, 176.0, 0.0, 0.0),
    one(|s| &s.offer, -24.0, 0.0, 180.0),
    pose(|s| &s.heart_high, Hold::Tips(|a| &a.heart_high)),
    pose(|s| &s.heart_bent, Hold::Tips(|a| &a.heart_bent)),
    one(|s| &s.loose_fist, 158.0, 0.0, 350.0),
];

/// Whether pose `i` takes both hands.
pub fn takes_both(i: usize) -> bool {
    !matches!(ALL[i % POSES].hold, Hold::One(_))
}

/// Hand `h` jumps into pose `i` at `t`, for a pose that one hand can hold.
pub fn strike(p: &mut Puppet, h: usize, t: f64, i: usize) {
    let pose = ALL[i % POSES];
    let shape = (pose.shape)(p.shapes);
    let mut arm = pose.arm(p);
    // The hand is alone, so a wide pose may come closer to the middle of the picture.
    let [outer, ..] = p.extent(shape, &arm);
    arm[0] += (-OUTERMOST - outer).max(0.0);
    p.at(t, move |p| p.hands[h].unwind(&arm));
    p.arm(h, t, arm, (17.0, 0.68));
    p.shape(h, t, shape, closing(24.0).lag(0.006).damping(0.7));
}

/// Goes straight from the pose before into pose `i`, holds it and goes back to rest.
pub fn hold(p: &mut Puppet, i: usize) -> f64 {
    let pose = ALL[i % POSES];
    let shape = (pose.shape)(p.shapes);
    let arm = pose.arm(p);
    p.both_busy();
    if pose.points_at_eye(p.shapes) {
        p.at(0.12, |p| (0..2).for_each(|h| p.props.fingertip.show(h)));
    }
    p.together(|p, h| {
        if pose.pencil && h == LEFT {
            p.hands[h].unwind(&AWAY);
            p.arm(h, 0.0, off(AWAY, [-6.0, -16.0, 0.0, 4.0]), 8.0);
            p.shape(h, 0.0, &p.shapes.relaxed, closing(8.0));
            p.unwind_to_rest(h, HOLDS);
            p.back(h, HOLDS, 8.0);
            return;
        }
        p.hands[h].unwind(&arm);
        let mut end = HOLDS;
        let touch = match pose.hold {
            Hold::One(_) => None,
            Hold::Tips(_) => Some((false, 0.0)),
            Hold::Palms(_, give) => Some((true, give(p.style))),
        };
        if let Some((whole, sink)) = touch {
            p.arm(
                h,
                0.0,
                off(arm, [-30.0, 0.0, 0.0, 5.0, 0.0, -8.0]),
                (11.0, 0.95),
            );
            p.shape(h, 0.0, shape, closing(13.0).lag(0.008).damping(0.95));
            p.steady(h, 0.16);
            p.arm(h, 0.32, arm, (12.0, 1.0));
            p.meet(h, 0.46, whole, sink);
            p.part(h, HOLDS - 0.06);
            p.arm(
                h,
                HOLDS - 0.06,
                off(arm, [-24.0, 0.0, 0.0, 5.0, 0.0, -8.0]),
                9.0,
            );
            p.unsink(h, HOLDS + 0.1);
            end += 0.16;
        } else {
            p.arm(h, 0.0, arm, (12.0, 0.76));
            p.shape(h, 0.01, shape, closing(15.0).lag(0.010).damping(0.76));
            if pose.pencil {
                p.at(0.16, move |p| p.props.pencil.take(h));
            }
        }
        p.unwind_to_rest(h, end);
        p.back(h, end + 0.02, 7.5);
    });
    HOLDS + 1.0
}
