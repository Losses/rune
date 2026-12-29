//! Acts of one hand that are about the fingers: snapping, flicking, picking up, counting.

use crate::arms::{self, REST};
use crate::hand::{INDEX, LITTLE, MIDDLE, RING, THUMB};
use crate::puppet::Puppet;
use crate::script::{closing, off, opening};
use crate::shapes::*;

/// When the middle finger of [`snap`] hits the palm.
pub const SNAP_HITS: f64 = 0.92;
/// When the middle finger of [`snap_and_shoot`] hits the palm.
pub const SHOT_HITS: f64 = 0.86;
/// When the finger of [`flick`] lets go.
pub const FLICK_HITS: f64 = 0.98;

/// Snaps the fingers. The middle finger takes 7 thousandths of a second to the palm, so that it is
/// there within a frame.
pub fn snap(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-80.0, -38.0, 28.0, -8.0, 0.0, 252.0, 6.0, 0.0];
    let hit = SNAP_HITS;
    p.arm(m, 0.0, hold, 9.0);
    p.shape(m, 0.02, &p.shapes.snap_ready, closing(12.0).lag(0.032));
    p.shape(
        m,
        0.42,
        &p.shapes.snap_hold,
        closing(22.0)
            .lag(0.0)
            .only(&[THUMB, INDEX, MIDDLE])
            .damping(1.0),
    );
    p.arm(
        m,
        0.50,
        off(hold, [0.0, 5.0, -4.0, 2.0, 0.0, -4.0, 16.0]),
        10.0,
    );
    slip(p, m, hit, p.shapes.snap_slip[MIDDLE]);
    p.digit(m, hit, INDEX, p.shapes.snap_slip[INDEX], (44.0, 0.7));
    p.arm(
        m,
        hit,
        off(hold, [2.0, -7.0, 8.0, 1.0, 4.0, 4.0, -15.0]),
        (34.0, 0.62),
    );
    p.digit(
        m,
        hit + 0.035,
        MIDDLE,
        [80.0, 88.0, 48.0, 0.0, 0.0, 0.0],
        (60.0, 0.6),
    );
    p.digit(m, hit + 0.10, MIDDLE, p.shapes.snap_done[MIDDLE], 24.0);
    p.arm(
        m,
        hit + 0.16,
        off(hold, [2.0, -3.0, 4.0, 0.0, 0.0, 2.0, -6.0]),
        11.0,
    );
    p.shape(
        m,
        hit + 0.16,
        &p.shapes.snap_done,
        closing(13.0).only(&[THUMB, INDEX, RING, LITTLE]).lag(0.01),
    );
    p.shape(m, hit + 0.56, &p.shapes.relaxed, opening(7.5).lag(0.04));
    p.back(m, hit + 0.92, 8.0);
    p.back(o, hit + 0.98, 8.0);
    hit + 1.8
}

/// The thumb slides off and the middle finger is on the palm at once.
pub(super) fn slip(p: &mut Puppet, m: usize, hit: f64, middle: Digit) {
    p.digit(
        m,
        hit - 0.012,
        THUMB,
        p.shapes.snap_slip[THUMB],
        (95.0, 1.0),
    );
    p.at(hit, move |p| {
        p.hands[m].set_digit(MIDDLE, middle, (300.0, 1.0).into());
        p.hands[m].jump_digit(MIDDLE);
    });
}

/// Snaps the fingers and in the same swing shoots: the hand draws up, slips, throws itself down
/// and forward and stops as a pistol.
pub fn snap_and_shoot(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-86.0, -46.0, 40.0, -6.0, -2.0, 250.0, 6.0, 0.0];
    let hit = SHOT_HITS;
    p.arm(m, 0.0, hold, 9.0);
    p.shape(m, 0.02, &p.shapes.snap_ready, closing(12.0).lag(0.03));
    p.shape(
        m,
        0.40,
        &p.shapes.snap_hold,
        closing(22.0).lag(0.0).only(&[THUMB, MIDDLE]).damping(1.0),
    );
    p.digit(m, 0.26, INDEX, [12.0, 20.0, 10.0, -6.0, 0.0, 0.0], 9.0);
    p.arm(
        m,
        0.46,
        off(hold, [-2.0, 6.0, 14.0, 3.0, 4.0, -5.0, 17.0, -6.0]),
        (8.5, 0.9),
    );
    slip(p, m, hit, p.shapes.gun[MIDDLE]);
    p.digit(m, hit, RING, p.shapes.gun[RING], (80.0, 0.9));
    p.digit(m, hit, LITTLE, p.shapes.gun[LITTLE], (70.0, 0.9));
    p.digit(m, hit, INDEX, p.shapes.gun[INDEX], (44.0, 0.62));
    p.digit(m, hit + 0.02, THUMB, p.shapes.gun[THUMB], (48.0, 0.6));
    p.arm(
        m,
        hit,
        off(p.arms.gun, [0.0, -4.0, -4.0, -1.0, -3.0, 0.0, 0.0, 2.0]),
        (26.0, 0.62),
    );
    p.arm(m, hit + 0.17, p.arms.gun, (9.0, 0.9));
    p.shape(m, hit + 0.74, &p.shapes.relaxed, opening(8.0).lag(0.035));
    p.back(m, hit + 0.80, 8.0);
    p.back(o, hit + 0.88, 8.0);
    hit + 1.66
}

/// The index finger pushes against the thumb and springs away.
pub fn flick(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-96.0, -44.0, 26.0, -14.0, 0.0, 258.0, 6.0, 0.0];
    let hit = FLICK_HITS;
    p.arm(m, 0.0, hold, 9.0);
    p.shape(m, 0.02, &p.shapes.flick_ready, closing(12.0));
    p.shape(
        m,
        0.36,
        &p.shapes.flick_hold,
        closing(17.0).lag(0.01).damping(1.0),
    );
    p.arm(
        m,
        0.50,
        off(hold, [-6.0, 1.0, -4.0, 5.0, 0.0, 0.0, 12.0, -4.0]),
        8.5,
    );
    for (f, speed) in [
        (INDEX, 130.0),
        (THUMB, 55.0),
        (MIDDLE, 30.0),
        (RING, 26.0),
        (LITTLE, 24.0),
    ] {
        p.digit(m, hit, f, p.shapes.flick_done[f], (speed, 0.6));
    }
    p.arm(
        m,
        hit,
        off(hold, [6.0, 0.0, 6.0, -5.0, 0.0, 2.0, -7.0, 4.0]),
        (32.0, 0.6),
    );
    p.arm(m, hit + 0.18, off(hold, [2.0, 0.0, 2.0, -1.0]), 10.0);
    p.shape(m, hit + 0.60, &p.shapes.relaxed, opening(7.0).lag(0.04));
    p.back(m, hit + 0.90, 8.0);
    p.back(o, hit + 0.96, 8.0);
    hit + 1.75
}

/// Picks up something tiny: down, two fingers close, the wrist goes first and lifts the hand.
pub fn pinch(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-104.0, -58.0, 24.0, -14.0, 6.0, 245.0, -8.0, 0.0];
    p.arm(m, 0.0, hold, 8.0);
    p.shape(m, 0.05, &p.shapes.pinch_ready, closing(10.0));
    p.shape(
        m,
        0.52,
        &p.shapes.pinch,
        closing(15.0).lag(0.012).damping(1.0),
    );
    p.arm(
        m,
        0.74,
        off(hold, [8.0, 26.0, 4.0, 4.0, -4.0, 0.0, 24.0, 2.0]),
        (6.2, 0.78),
    );
    let lifted = [
        p.shapes.pinch[THUMB],
        p.shapes.pinch[INDEX],
        [24.0, 28.0, 15.0, 0.0, 0.0, 0.0],
        [20.0, 26.0, 14.0, 6.0, 0.0, 0.0],
        [15.0, 24.0, 13.0, 15.0, 0.0, 0.0],
    ];
    p.shape(
        m,
        0.80,
        &lifted,
        closing(7.0).only(&[MIDDLE, RING, LITTLE]).lag(0.05),
    );
    p.shape(
        m,
        1.62,
        &p.shapes.pinch_off,
        opening(24.0).lag(0.012).damping(0.62),
    );
    p.arm(
        m,
        1.62,
        off(hold, [8.0, 28.0, 4.0, 2.0, -4.0, -4.0, 12.0]),
        (12.0, 0.7),
    );
    p.back(m, 2.18, 7.0);
    p.back(o, 2.24, 7.0);
    3.0
}

/// Takes something out of the air: the hand hangs over it, three fingers close, the hand turns
/// round to rub it between the fingers and carries it off.
pub fn take(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let down = [-106.0, 3.0, 14.0, -55.0, 4.0, 264.0, -41.0, 0.0];
    let up = [-86.0, -42.0, 28.0, -19.0, 2.0, 232.0, 8.0, 0.0];
    let grip = [THUMB, INDEX, MIDDLE];
    p.arm(
        o,
        0.06,
        off(arms::ASIDE_FOR_OTHER, [-5.0, -10.0, 0.0, 7.0]),
        9.0,
    );
    p.arm(
        m,
        0.0,
        [-123.0, 12.0, 0.0, -45.0, 0.0, 264.0, -20.0, 0.0],
        8.5,
    );
    p.shape(m, 0.05, &p.shapes.take_ready, opening(10.0).lag(0.02));
    p.arm(m, 0.44, down, (10.5, 0.92));
    p.shape(
        m,
        0.62,
        &p.shapes.take,
        closing(15.0).lag(0.012).damping(1.0),
    );
    p.arm(
        m,
        0.84,
        off(down, [1.0, -4.0, 0.0, -1.0, 0.0, 0.0, -4.0]),
        (14.0, 0.8),
    );
    p.arm(
        m,
        0.98,
        off(down, [4.0, 12.0, 4.0, 2.0, 0.0, -2.0, 26.0]),
        (9.0, 0.9),
    );
    p.arm(m, 1.10, up, (6.8, 0.8));
    for t in [1.74, 2.12] {
        p.shape(
            m,
            t,
            &p.shapes.take_rub,
            closing(15.0).lag(0.0).only(&grip).damping(1.0),
        );
        p.arm(m, t, off(up, [0.0, 1.0, 2.0, 1.0, 0.0, -5.0, 3.0]), 7.0);
        p.shape(
            m,
            t + 0.18,
            &p.shapes.take,
            closing(15.0).lag(0.0).only(&grip).damping(1.0),
        );
        p.arm(m, t + 0.18, up, 7.0);
    }
    p.arm(
        m,
        2.50,
        off(REST[m], [6.0, 2.0, 6.0, 0.0, 0.0, 2.0, -6.0]),
        (7.5, 0.9),
    );
    p.shape(m, 2.74, &p.shapes.relaxed, opening(9.0).lag(0.03));
    p.back(m, 2.92, 7.5);
    p.back(o, 2.70, 7.0);
    3.7
}

/// Opens wide, reaches out, closes and pulls back.
pub fn grab(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-122.0, -48.0, 22.0, -40.0, 0.0, 268.0, -6.0, 0.0];
    let wide = [
        [50.0, 40.0, 76.0, 6.0, 14.0, 0.0],
        [12.0, 32.0, 18.0, -12.0, 0.0, 0.0],
        [16.0, 34.0, 19.0, -3.0, 0.0, 0.0],
        [20.0, 36.0, 20.0, 6.0, 0.0, 0.0],
        [20.0, 36.0, 20.0, 15.0, 0.0, 0.0],
    ];
    p.arm(
        m,
        0.0,
        off(hold, [2.0, -12.0, -6.0, 16.0, 0.0, -4.0, 16.0]),
        8.5,
    );
    p.shape(m, 0.04, &p.shapes.grab, opening(10.0));
    p.arm(
        m,
        0.44,
        off(hold, [-2.0, 3.0, 22.0, 7.0, 22.0, 0.0, -7.0]),
        (15.0, 0.72),
    );
    p.shape(m, 0.43, &wide, opening(15.0).lag(0.01));
    p.shape(
        m,
        0.68,
        &p.shapes.curl,
        closing(26.0).lag(0.018).damping(0.9).fingers(),
    );
    p.digit(m, 0.76, THUMB, p.shapes.fist[THUMB], (20.0, 0.9));
    p.arm(
        m,
        0.80,
        off(hold, [4.0, -2.0, 8.0, 22.0, 0.0, -24.0, 14.0]),
        (12.0, 0.66),
    );
    p.shape(m, 1.46, &p.shapes.relaxed, opening(7.5).lag(0.045));
    p.back(m, 1.72, 8.0);
    p.back(o, 1.80, 8.0);
    2.55
}

/// One to five. The wrist nods with every number.
pub fn count(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-72.0, -52.0, 14.0, -5.0, 0.0, 194.0, 2.0, 0.0];
    p.arm(m, 0.0, hold, 8.5);
    p.shape(m, 0.02, &p.shapes.curl, closing(13.0).fingers());
    p.digit(m, 0.10, THUMB, p.shapes.point[THUMB], 12.0);
    let mut side = -1.5;
    for (t, number) in COUNTS.into_iter().zip([
        &p.shapes.point,
        &p.shapes.two,
        &p.shapes.three,
        &p.shapes.four,
        &p.shapes.open,
    ]) {
        p.shape(m, t, number, opening(19.0).lag(0.008).damping(0.72));
        p.arm(
            m,
            t,
            off(hold, [0.0, 5.0, 3.0, side, 2.0, 0.0, -3.0]),
            (20.0, 0.6),
        );
        p.arm(m, t + 0.15, hold, 11.0);
        side = -side;
    }
    p.back(m, 3.02, 7.5);
    p.back(o, 3.08, 8.0);
    3.85
}

/// When [`count`] gets to each number.
pub const COUNTS: [f64; 5] = [0.44, 0.90, 1.36, 1.82, 2.28];

/// The fingers of both hands go down one after the other like a wave.
pub fn ripple(p: &mut Puppet) -> f64 {
    p.both_busy();
    let up = [
        [42.0, 28.0, 66.0, 4.0, 8.0, 0.0],
        [6.0, 14.0, 8.0, -8.0, 0.0, 0.0],
        [10.0, 18.0, 10.0, -2.0, 0.0, 0.0],
        [13.0, 21.0, 11.0, 4.0, 0.0, 0.0],
        [15.0, 23.0, 12.0, 11.0, 0.0, 0.0],
    ];
    let down = [
        up[THUMB],
        [50.0, 62.0, 34.0, -4.0, 0.0, 0.0],
        [56.0, 68.0, 37.0, 0.0, 0.0, 0.0],
        [60.0, 72.0, 39.0, 2.0, 0.0, 0.0],
        [60.0, 72.0, 39.0, 5.0, 0.0, 0.0],
    ];
    p.both(|p, h, d| {
        p.arm(h, d, [-116.0, -46.0, 8.0, -9.0, 4.0, 222.0, 4.0, 0.0], 8.5);
        p.shape(h, d, &up, closing(12.0).lag(0.02));
        for t in [0.0, 0.66, 1.32] {
            for (f, late) in [(LITTLE, 0.0), (RING, 0.09), (MIDDLE, 0.18), (INDEX, 0.27)] {
                let t = d + 0.26 + t + late;
                p.digit(h, t, f, down[f], 19.0);
                p.digit(h, t + 0.27, f, up[f], (16.0, 0.74));
            }
            p.arm(
                h,
                d + 0.30 + t,
                [-116.0, -48.0, 8.0, -9.0, 6.0, 219.0, -3.0, 2.0],
                7.0,
            );
            p.arm(
                h,
                d + 0.62 + t,
                [-116.0, -45.0, 8.0, -9.0, 3.0, 224.0, 7.0, -2.0],
                7.0,
            );
        }
        p.back(h, d + 2.50, 8.0);
    });
    3.2
}

/// Both hands close from the little finger on and stretch open again.
pub fn grip(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = [-84.0, -44.0, 10.0, -8.0, 6.0, 212.0, 2.0, 0.0];
    p.both(|p, h, d| {
        p.arm(h, d, hold, 9.0);
        p.shape(h, d + 0.03, &p.shapes.relaxed, closing(11.0));
        p.shape(
            h,
            d + 0.34,
            &p.shapes.curl,
            closing(15.0).lag(0.045).fingers().damping(0.95),
        );
        p.digit(h, d + 0.50, THUMB, p.shapes.fist[THUMB], (14.0, 0.95));
        p.arm(
            h,
            d + 0.40,
            off(hold, [2.0, -5.0, 4.0, 2.0, 4.0, 0.0, 8.0]),
            9.0,
        );
        p.arm(
            h,
            d + 1.10,
            off(hold, [-3.0, 4.0, -4.0, 7.0, -4.0, -14.0, -6.0]),
            (11.0, 0.7),
        );
        p.shape(
            h,
            d + 1.10,
            &p.shapes.open,
            opening(17.0).lag(0.03).damping(0.66),
        );
        p.shape(h, d + 1.66, &p.shapes.relaxed, opening(7.5).lag(0.035));
        p.back(h, d + 1.92, 8.0);
    });
    2.6
}

/// Both forearms turn over and back; the fingers let go a little later.
pub fn turn_over(p: &mut Puppet) -> f64 {
    p.both_busy();
    let loose = [
        [46.0, 18.0, 62.0, 2.0, 4.0, 0.0],
        [6.0, 12.0, 7.0, -9.0, 0.0, 0.0],
        [11.0, 17.0, 9.0, -2.0, 0.0, 0.0],
        [15.0, 22.0, 12.0, 4.0, 0.0, 0.0],
        [15.0, 25.0, 13.0, 13.0, 0.0, 0.0],
    ];
    p.both(|p, h, d| {
        p.arm(
            h,
            d,
            [-126.0, -50.0, -6.0, -12.0, 0.0, 292.0, 6.0, 4.0],
            8.5,
        );
        p.arm(
            h,
            d + 0.22,
            [-112.0, -48.0, 4.0, -8.0, 0.0, 382.0, 8.0, 4.0],
            (8.0, 0.78),
        );
        p.shape(h, d + 0.02, &p.shapes.relaxed, closing(11.0).lag(0.02));
        p.shape(h, d + 0.46, &loose, opening(9.0).lag(0.055));
        p.shape(h, d + 1.36, &p.shapes.relaxed, closing(9.0).lag(0.045));
        p.arm(
            h,
            d + 1.46,
            [-126.0, -50.0, -6.0, -12.0, 0.0, 300.0, 2.0, 2.0],
            9.0,
        );
        p.back(h, d + 1.68, 8.0);
    });
    2.5
}

/// Crouches, then all claws spring out and shake with rage.
pub fn claw(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = [-94.0, -44.0, 20.0, -6.0, 16.0, 198.0, -8.0, 0.0];
    p.both(|p, h, d| {
        let d = d * 0.4;
        p.arm(
            h,
            d,
            off(hold, [-6.0, -20.0, -22.0, 0.0, -10.0, 10.0, 14.0]),
            8.5,
        );
        p.shape(h, d + 0.02, &p.shapes.claw_ready, closing(12.0));
        p.arm(
            h,
            d + 0.50,
            off(hold, [2.0, 6.0, 10.0, 0.0, 3.0, 0.0, -4.0]),
            (20.0, 0.55),
        );
        p.shape(
            h,
            d + 0.49,
            &p.shapes.claw,
            opening(24.0).lag(0.006).damping(0.56),
        );
        p.arm(h, d + 0.86, hold, 9.0);
        p.tremble(h, d + 0.72, d + 1.62, 1.0);
        p.shape(h, d + 1.72, &p.shapes.relaxed, opening(7.0).lag(0.04));
        p.back(h, d + 1.86, 7.0);
    });
    2.75
}

/// Turns both forearms out, palms up, and the fingers fall open.
pub fn shrug(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = [-53.0, -58.0, 0.0, 21.0, -13.0, 194.0, 16.0, 0.0];
    p.both(|p, h, d| {
        p.arm(
            h,
            d,
            off(REST[h], [24.0, -12.0, 0.0, 4.0, 0.0, -14.0, -10.0]),
            8.5,
        );
        p.arm(
            h,
            d + 0.26,
            off(hold, [0.0, 7.0, 0.0, 3.0, 0.0, 0.0, 6.0]),
            (10.5, 0.62),
        );
        p.shape(
            h,
            d + 0.24,
            &p.shapes.fan,
            closing(9.5).lag(0.05).damping(0.72),
        );
        p.arm(h, d + 0.74, hold, 7.5);
        p.arm(
            h,
            d + 1.12,
            off(hold, [0.0, 4.0, 0.0, 1.0, 0.0, 0.0, 3.0]),
            (11.0, 0.7),
        );
        p.arm(h, d + 1.32, hold, 8.0);
        p.shape(h, d + 1.70, &p.shapes.relaxed, closing(7.0).lag(0.04));
        p.back(h, d + 1.78, 7.0);
    });
    2.65
}
