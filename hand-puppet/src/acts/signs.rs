//! Signs of one hand: greetings, answers and moods.

use crate::arms::{ASIDE_FOR_OTHER, AWAY};
use crate::hand::{INDEX, LITTLE, MIDDLE, RING, THUMB, Wave, channel::*, sway, wave};
use crate::math::vec3;
use crate::props::Spark;
use crate::puppet::Puppet;
use crate::script::{closing, each_finger, off, opening};
use crate::style::Style;
use crate::touch::core;

/// The index finger stands up and calls you over, twice and a bit.
pub fn beckon(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-82.0, -44.0, 24.0, -6.0, 4.0, 210.0, 6.0, 0.0];
    p.arm(m, 0.0, hold, 8.5);
    p.shape(m, 0.03, &p.shapes.beckon_up, closing(11.0));
    for (t, k) in [(0.58, 1.0), (1.02, 1.0), (1.46, 0.8)] {
        let mut bent = p.shapes.beckon_up[INDEX];
        for (b, to) in bent.iter_mut().zip(p.shapes.beckon_in[INDEX]) {
            *b += (to - *b) * k;
        }
        p.digit(m, t, INDEX, bent, (15.0, 0.8));
        p.digit(m, t + 0.24, INDEX, p.shapes.beckon_up[INDEX], (13.0, 0.72));
        for (f, there, back) in [(MIDDLE, 11.0, 10.0), (RING, 10.0, 9.0), (LITTLE, 9.0, 8.5)] {
            p.digit(m, t, f, p.shapes.beckon_in[f], there);
            p.digit(m, t + 0.24, f, p.shapes.beckon_up[f], back);
        }
        p.arm(
            m,
            t - 0.02,
            off(hold, [0.0, 1.0, 4.0, 1.0, 6.0, 0.0, -10.0]),
            13.0,
        );
        p.arm(m, t + 0.22, hold, (12.0, 0.75));
    }
    p.back(m, 2.02, 8.0);
    p.back(o, 2.08, 8.0);
    2.85
}

/// Draws back and points at you; then once more.
pub fn point_at_you(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.point_at_you;
    let ready = [
        p.shapes.thumb_in[THUMB],
        [66.0, 62.0, 40.0, -3.0, 0.0, 0.0],
        p.shapes.point_at_you[MIDDLE],
        p.shapes.point_at_you[RING],
        p.shapes.point_at_you[LITTLE],
    ];
    p.arm(
        m,
        0.0,
        off(hold, [-12.0, -10.0, -34.0, 8.0, 10.0, 14.0, 14.0]),
        8.5,
    );
    p.shape(m, 0.03, &ready, closing(12.0));
    p.digit(m, 0.42, INDEX, p.shapes.point_at_you[INDEX], (22.0, 0.7));
    p.digit(m, 0.47, THUMB, p.shapes.point_at_you[THUMB], (18.0, 0.66));
    p.at(0.47, move |p| p.props.fingertip.show(m));
    p.arm(
        m,
        0.42,
        off(hold, [2.0, 2.0, 22.0, 0.0, -3.0, 0.0, -7.0]),
        (17.0, 0.66),
    );
    p.arm(m, 0.80, hold, 9.0);
    p.arm(
        m,
        1.10,
        off(hold, [-2.0, -2.0, -14.0, 2.0, 5.0, 2.0, 9.0]),
        14.0,
    );
    p.digit(m, 1.10, INDEX, [68.0, 24.0, 14.0, -4.0, 0.0, 0.0], 14.0);
    p.arm(
        m,
        1.27,
        off(hold, [2.0, 1.0, 20.0, 0.0, -3.0, 0.0, -7.0]),
        (20.0, 0.62),
    );
    p.digit(m, 1.27, INDEX, p.shapes.point_at_you[INDEX], (24.0, 0.7));
    p.arm(m, 1.50, hold, 9.0);
    p.shape(m, 1.92, &p.shapes.relaxed, opening(7.5).lag(0.04));
    p.back(m, 2.00, 7.5);
    p.back(o, 2.08, 8.0);
    2.9
}

/// A fist, and the thumb springs up last.
pub fn thumb_up(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-103.0, -22.0, 16.0, -76.0, 0.0, 184.0, 8.0, 0.0];
    p.arm(
        m,
        0.0,
        off(hold, [-4.0, -16.0, -6.0, 6.0, 0.0, 0.0, -10.0]),
        8.5,
    );
    p.shape(m, 0.05, &p.shapes.curl, closing(13.0).fingers());
    p.digit(m, 0.10, THUMB, p.shapes.tucked[THUMB], 11.0);
    p.digit(m, 0.50, THUMB, p.shapes.thumb_up[THUMB], (21.0, 0.52));
    p.arm(
        m,
        0.50,
        off(hold, [2.0, 4.0, 8.0, -1.0, 0.0, 0.0, 2.0]),
        (14.0, 0.56),
    );
    p.quiver(m, 0.56, &[THUMB], 0.6);
    p.arm(m, 0.92, hold, 8.0);
    p.back(m, 1.62, 7.5);
    p.back(o, 1.70, 8.0);
    2.45
}

/// Two fingers make a ring and hand it over.
pub fn ok(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.ok;
    p.arm(
        m,
        0.0,
        off(hold, [0.0, -6.0, -10.0, 3.0, -6.0, 6.0, -8.0]),
        8.5,
    );
    p.shape(m, 0.04, &p.shapes.pinch_ready, closing(10.0));
    p.shape(
        m,
        0.40,
        &p.shapes.ok,
        opening(14.0).lag(0.028).damping(0.76),
    );
    p.digit(m, 0.40, INDEX, p.shapes.ok[INDEX], (14.0, 1.0));
    p.digit(m, 0.40, THUMB, p.shapes.ok[THUMB], (14.0, 1.0));
    p.arm(
        m,
        0.44,
        off(hold, [2.0, 4.0, 12.0, -1.0, 5.0, 0.0, 5.0]),
        (13.0, 0.62),
    );
    p.arm(m, 0.80, hold, 8.0);
    p.arm(
        m,
        1.10,
        off(hold, [0.0, -3.0, 6.0, 0.0, 6.0, 0.0, -5.0]),
        14.0,
    );
    p.arm(
        m,
        1.28,
        off(hold, [0.0, 2.0, 2.0, 0.0, -2.0, 0.0, 3.0]),
        (13.0, 0.7),
    );
    p.back(m, 1.86, 7.5);
    p.back(o, 1.94, 8.0);
    2.7
}

/// Waves: the forearm swings about the elbow, the palm follows and the fingers come last.
pub fn bye(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-64.0, -50.0, 14.0, 0.0, 0.0, 186.0, 2.0, 0.0];
    p.arm(
        m,
        0.0,
        off(hold, [0.0, -6.0, -4.0, 0.0, 0.0, 0.0, -4.0]),
        8.5,
    );
    p.shape(m, 0.04, &p.shapes.open, opening(10.0));
    p.arm(m, 0.30, hold, 10.0);
    let arm = vec![
        sway(ACROSS, 17.0),
        sway(UP, -4.0).times(2.0).bump(),
        sway(LEAN, -13.0),
        sway(WRIST_ASIDE, p.style.pick(10.0, 6.0)).late(0.13),
    ];
    let fingers = each_finger(|f| {
        [
            sway(spread(f), 5.0).late(0.18),
            sway(bow(f), 14.0).late(0.23),
        ]
    });
    let thumb = vec![sway(bow(THUMB), 8.0).late(0.2)];
    p.swing(m, 0.44, wave(1.7, 2.5, [arm, fingers, thumb].concat()));
    p.shape(m, 2.10, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.back(m, 2.14, 7.5);
    p.back(o, 2.20, 8.0);
    3.0
}

/// No, no, no: only the index finger moves, from its root, and rests at both ends.
pub fn wag(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.wag;
    p.arm(
        m,
        0.0,
        off(hold, [0.0, -9.0, -8.0, 0.0, -3.0, 0.0, -6.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.wag, closing(13.0));
    p.arm(m, 0.34, hold, (10.0, 0.72));
    // A finger of rubber goes by itself and bends like a whip, where another needs the wrist.
    let parts = match p.style {
        Style::Dress => [
            sway(LEAN, -4.0),
            sway(WRIST_ASIDE, 12.0).late(0.04),
            sway(spread(INDEX), 10.0).late(0.10),
            sway(TIP, 2.5).times(2.0),
        ],
        Style::Toon => [
            sway(LEAN, -4.5),
            sway(spread(INDEX), 17.0).late(0.05),
            sway(bow(INDEX), 28.0).late(0.13),
            sway(TIP, 2.5).times(2.0),
        ],
    };
    p.swing(m, 0.46, wave(1.75, 3.0, parts).hold(1.1));
    p.shape(m, 2.36, &p.shapes.relaxed, opening(7.5).lag(0.04));
    p.back(m, 2.42, 7.5);
    p.back(o, 2.48, 8.0);
    3.25
}

/// Two fingers spring open, and later bow twice together.
pub fn peace(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-86.0, -46.0, 22.0, 9.0, 4.0, 186.0, 2.0, 0.0];
    p.arm(
        m,
        0.0,
        off(hold, [4.0, -16.0, -8.0, -12.0, 0.0, 8.0, -8.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.curl, closing(13.0).fingers());
    p.digit(m, 0.08, THUMB, p.shapes.two[THUMB], 12.0);
    p.shape(
        m,
        0.44,
        &p.shapes.two,
        closing(26.0).only(&[INDEX, MIDDLE]).lag(0.0).damping(0.54),
    );
    p.arm(
        m,
        0.42,
        off(hold, [0.0, 7.0, 9.0, 3.0, 0.0, 0.0, 3.0]),
        (14.0, 0.56),
    );
    p.quiver(m, 0.54, &[INDEX, MIDDLE], 1.0);
    p.arm(m, 0.80, hold, 9.0);
    let mut parts = vec![sway(UP, 4.0).late(0.04).bump()];
    for f in [INDEX, MIDDLE] {
        parts.extend([
            sway(knuckle(f), 16.0).bump(),
            sway(middle(f), 46.0).late(0.04).bump(),
            sway(last(f), 26.0).late(0.07).bump(),
        ]);
    }
    p.swing(m, 1.16, wave(2.6, 2.0, parts));
    p.shape(m, 2.24, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.32, 7.5);
    p.back(o, 2.40, 8.0);
    3.1
}

/// When the horns of [`rock`] are out, and when it throws them.
pub const HORNS_OUT: f64 = 0.44;
pub const HORNS_THROWN: [f64; 3] = [1.03, 1.39, 1.75];

/// The index and the little finger spring up and the hand throws the horns at you three times.
pub fn rock(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-84.0, -44.0, 20.0, -4.0, 4.0, 184.0, 2.0, 0.0];
    p.arm(
        m,
        0.0,
        off(hold, [0.0, -16.0, -14.0, 4.0, 0.0, 0.0, -10.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.curl, closing(13.0).fingers());
    p.digit(m, 0.08, THUMB, p.shapes.rock[THUMB], 12.0);
    let horns = closing(24.0)
        .only(&[INDEX, RING, LITTLE])
        .lag(0.0)
        .damping(0.56);
    p.shape(m, HORNS_OUT, &p.shapes.rock, horns);
    p.arm(
        m,
        0.42,
        off(hold, [0.0, 5.0, 8.0, 0.0, 0.0, 0.0, 4.0]),
        (14.0, 0.58),
    );
    for (t, k) in HORNS_THROWN.into_iter().zip([1.0, 1.0, 0.7]) {
        p.arm(
            m,
            t - 0.15,
            off(hold, [0.0, 5.0 * k, -6.0, 0.0, -10.0 * k, 0.0, 6.0 * k]),
            12.0,
        );
        p.arm(
            m,
            t,
            off(
                hold,
                [0.0, -6.0 * k, 14.0 * k, 0.0, 16.0 * k, 0.0, -8.0 * k],
            ),
            (18.0, 0.7),
        );
    }
    p.arm(m, 1.98, hold, 8.5);
    p.shape(m, 2.36, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.44, 7.5);
    p.back(o, 2.50, 8.0);
    3.25
}

/// Call me: thumb and little finger out, and the forearm rings twice.
pub fn phone(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.phone;
    p.arm(o, 0.05, off(AWAY, [-4.0, -10.0, -6.0, 2.0]), 7.0);
    p.arm(
        m,
        0.0,
        off(hold, [-2.0, -14.0, -10.0, 18.0, 0.0, 0.0, -6.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.curl, closing(13.0).fingers());
    p.digit(m, 0.08, THUMB, p.shapes.curl[THUMB], 12.0);
    for f in [THUMB, RING, LITTLE] {
        p.digit(m, 0.42, f, p.shapes.phone[f], (22.0, 0.55));
    }
    p.arm(
        m,
        0.40,
        off(hold, [0.0, 4.0, 6.0, -4.0, 0.0, 0.0, 2.0]),
        (13.0, 0.6),
    );
    p.arm(m, 0.74, hold, 9.0);
    for t in [0.86, 1.50] {
        let ring = [
            sway(TURN, 17.0),
            sway(UP, 3.0).times(2.0),
            sway(bow(LITTLE), 7.0).late(0.12),
            sway(bow(RING), 7.0).late(0.12),
            sway(bow(THUMB), -7.0).late(0.12),
        ];
        p.swing(m, t, wave(5.4, 2.5, ring));
    }
    p.shape(m, 2.20, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.28, 7.5);
    p.back(o, 2.34, 8.0);
    3.1
}

/// Good luck: the middle finger goes round the index finger and lies on it.
pub fn luck(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-88.0, -48.0, 20.0, -4.0, 2.0, 164.0, 2.0, 0.0];
    // One finger goes in front of the other first, so that they do not go through each other.
    let passing = |f: usize, k: f32| {
        let mut d = off(p.shapes.crossed[f], [k, 0.6 * k, 0.4 * k]);
        d[3] = p.shapes.two[f][3];
        d
    };
    p.arm(m, 0.0, off(hold, [-4.0, -10.0, -6.0, 6.0, 0.0, 12.0]), 8.5);
    p.shape(m, 0.03, &p.shapes.two, closing(12.0));
    p.digit(m, 0.42, INDEX, passing(INDEX, -4.0), (20.0, 0.95));
    p.digit(m, 0.42, MIDDLE, passing(MIDDLE, 12.0), (20.0, 0.95));
    p.digit(m, 0.58, INDEX, p.shapes.crossed[INDEX], (13.0, 0.95));
    p.digit(m, 0.58, MIDDLE, p.shapes.crossed[MIDDLE], (12.0, 0.9));
    p.arm(
        m,
        0.50,
        off(hold, [0.0, 3.0, 4.0, -2.0, 0.0, 0.0, 2.0]),
        9.0,
    );
    for t in [1.06, 1.42] {
        p.arm(
            m,
            t,
            off(hold, [0.0, -5.0, -2.0, 0.0, 3.0, 0.0, -4.0]),
            13.0,
        );
        p.arm(
            m,
            t + 0.14,
            off(hold, [0.0, 5.0, 4.0, 0.0, -2.0, 0.0, 3.0]),
            (14.0, 0.65),
        );
    }
    p.arm(m, 1.80, hold, 8.5);
    p.digit(m, 2.08, INDEX, passing(INDEX, -4.0), (18.0, 0.95));
    p.digit(m, 2.08, MIDDLE, passing(MIDDLE, 12.0), (18.0, 0.95));
    p.digit(m, 2.26, INDEX, p.shapes.two[INDEX], 13.0);
    p.digit(m, 2.26, MIDDLE, p.shapes.two[MIDDLE], 13.0);
    p.shape(m, 2.44, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.52, 7.5);
    p.back(o, 2.58, 8.0);
    3.3
}

/// Just a little bit: two fingers close slowly, leave a gap and tremble at it.
pub fn bit(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-92.0, -44.0, 26.0, -10.0, 2.0, 250.0, 4.0, 0.0];
    p.arm(
        m,
        0.0,
        off(hold, [-4.0, -8.0, -8.0, 4.0, 0.0, 0.0, -6.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.bit_ready, closing(11.0));
    p.shape(
        m,
        0.52,
        &p.shapes.bit,
        closing(5.2).only(&[THUMB, INDEX]).lag(0.0).damping(1.0),
    );
    p.arm(
        m,
        0.52,
        off(hold, [2.0, 3.0, 10.0, -2.0, 3.0, 0.0, 3.0]),
        (5.5, 1.0),
    );
    for t in [1.28, 1.56] {
        p.digit(m, t, INDEX, off(p.shapes.bit[INDEX], [3.0, 2.0, 1.0]), 22.0);
        p.digit(m, t + 0.12, INDEX, p.shapes.bit[INDEX], (20.0, 0.7));
        p.arm(m, t, off(hold, [2.0, 3.0, 13.0, -2.0, 4.0, 0.0, 2.0]), 14.0);
        p.arm(
            m,
            t + 0.12,
            off(hold, [2.0, 3.0, 10.0, -2.0, 3.0, 0.0, 3.0]),
            12.0,
        );
    }
    p.shape(m, 2.10, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.18, 7.5);
    p.back(o, 2.24, 8.0);
    2.95
}

/// Stop: the palm comes up, pushes forward and stays.
pub fn halt(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-72.0, -48.0, 30.0, -2.0, 2.0, 183.0, 6.0, 0.0];
    p.arm(
        m,
        0.0,
        off(hold, [-4.0, -10.0, -44.0, 4.0, -12.0, 10.0, -12.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.relaxed, closing(11.0));
    p.shape(
        m,
        0.36,
        &p.shapes.halt,
        opening(22.0).lag(0.008).damping(0.7),
    );
    p.arm(
        m,
        0.36,
        off(hold, [0.0, 3.0, 14.0, 0.0, 6.0, 0.0, 6.0]),
        (17.0, 0.62),
    );
    p.arm(m, 0.66, hold, 9.0);
    p.arm(
        m,
        1.10,
        off(hold, [0.0, 0.0, -10.0, 0.0, -3.0, 0.0, -3.0]),
        12.0,
    );
    p.arm(
        m,
        1.24,
        off(hold, [0.0, 2.0, 14.0, 0.0, 5.0, 0.0, 5.0]),
        (18.0, 0.62),
    );
    p.arm(m, 1.48, hold, 9.0);
    p.shape(m, 1.98, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.06, 7.5);
    p.back(o, 2.12, 8.0);
    2.85
}

/// After you: the hand sweeps out from the body and the palm turns up.
pub fn please(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.please;
    p.arm(
        m,
        0.0,
        [-92.0, -46.0, 22.0, -26.0, 8.0, 246.0, -4.0, 0.0],
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.relaxed, closing(11.0));
    p.arm(
        m,
        0.40,
        off(hold, [2.0, 4.0, 4.0, -4.0, 4.0, 6.0, -14.0]),
        (7.5, 0.8),
    );
    p.shape(
        m,
        0.52,
        &p.shapes.please,
        closing(9.0).lag(0.05).damping(0.75),
    );
    p.arm(m, 0.74, hold, (8.0, 0.7));
    p.arm(
        m,
        1.26,
        off(hold, [2.0, -5.0, 6.0, 2.0, 6.0, 0.0, 4.0]),
        8.0,
    );
    p.arm(m, 1.52, hold, 7.5);
    p.shape(m, 1.96, &p.shapes.relaxed, closing(7.0).lag(0.04));
    p.back(m, 2.02, 7.0);
    p.back(o, 2.08, 8.0);
    2.85
}

/// When the fist of [`punch`] is right in front of you.
pub const PUNCH_HITS: f64 = 0.64;

/// Draws back and punches straight at the eye.
pub fn punch(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.punch;
    p.arm(
        m,
        0.0,
        [-104.0, -52.0, -70.0, -4.0, 30.0, 206.0, 0.0, 0.0],
        9.0,
    );
    p.shape(m, 0.02, &p.shapes.curl, closing(14.0).fingers().lag(0.02));
    p.digit(m, 0.12, THUMB, p.shapes.fist[THUMB], 14.0);
    p.arm(
        m,
        0.34,
        [-108.0, -56.0, -104.0, -2.0, 24.0, 210.0, 6.0, 0.0],
        9.0,
    );
    p.arm(m, 0.58, off(hold, [0.0, 0.0, 16.0, 0.0, 2.0]), (24.0, 0.66));
    p.arm(m, 0.86, hold, 12.0);
    p.tremble(m, 0.62, 0.92, 1.0);
    p.arm(
        m,
        1.26,
        [-96.0, -46.0, -10.0, -6.0, 34.0, 206.0, 0.0, 0.0],
        (10.0, 0.85),
    );
    p.shape(m, 1.52, &p.shapes.relaxed, opening(8.0).lag(0.035));
    p.back(m, 1.60, 7.5);
    p.back(o, 1.66, 8.0);
    2.4
}

/// When the knuckles of [`knock`] are at the door.
pub const KNOCKS: [f64; 3] = [0.52, 0.80, 1.08];

/// Knocks three times, from the wrist.
pub fn knock(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-86.0, -34.0, 30.0, -10.0, 30.0, 232.0, 8.0, 0.0];
    p.arm(m, 0.0, hold, 8.5);
    p.shape(m, 0.02, &p.shapes.curl, closing(14.0).fingers().lag(0.02));
    p.digit(m, 0.12, THUMB, p.shapes.fist[THUMB], 14.0);
    for t in KNOCKS {
        p.arm(
            m,
            t - 0.10,
            off(hold, [0.0, 1.0, -8.0, 0.0, -6.0, 0.0, 12.0]),
            15.0,
        );
        p.arm(
            m,
            t,
            off(hold, [0.0, -2.0, 16.0, 0.0, 14.0, 0.0, -20.0]),
            (26.0, 0.62),
        );
    }
    p.arm(m, 1.32, hold, 9.0);
    p.shape(m, 1.70, &p.shapes.relaxed, opening(8.0).lag(0.035));
    p.back(m, 1.78, 7.5);
    p.back(o, 1.84, 8.0);
    2.55
}

/// Hitches a lift: the thumb swings out to the side twice.
pub fn hitch(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-40.0, -30.0, 18.0, 30.0, 2.0, 184.0, 4.0, 0.0];
    p.arm(
        m,
        0.0,
        off(hold, [4.0, -8.0, -6.0, -30.0, 0.0, 0.0, -6.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.curl, closing(13.0).fingers());
    p.digit(m, 0.10, THUMB, p.shapes.tucked[THUMB], 11.0);
    p.digit(m, 0.42, THUMB, p.shapes.thumb_up[THUMB], (21.0, 0.55));
    p.arm(
        m,
        0.42,
        off(hold, [0.0, 2.0, 4.0, -6.0, 0.0, 0.0, 2.0]),
        (11.0, 0.7),
    );
    for (t, k) in [(0.92, 1.0), (1.42, 0.8)] {
        p.arm(
            m,
            t,
            off(
                hold,
                [-14.0 * k, 4.0, 0.0, 14.0 * k, 0.0, 0.0, 0.0, -6.0 * k],
            ),
            (14.0, 0.66),
        );
        p.arm(
            m,
            t + 0.24,
            off(hold, [8.0 * k, 0.0, 2.0, -9.0 * k, 0.0, 0.0, 0.0, 3.0 * k]),
            8.0,
        );
    }
    p.arm(m, 1.96, hold, 8.5);
    p.shape(m, 2.22, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.30, 7.5);
    p.back(o, 2.36, 8.0);
    3.1
}

/// Over there: draws back and points to the side, and once more.
pub fn point_aside(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.aside;
    let ready = [
        p.shapes.thumb_in[THUMB],
        [30.0, 56.0, 30.0, -3.0, 0.0, 0.0],
        p.shapes.curl[MIDDLE],
        p.shapes.curl[RING],
        p.shapes.curl[LITTLE],
    ];
    let aside = p
        .style
        .pick([-26.0, -50.0, -10.0, 5.0], [-20.0, -36.0, -10.0, 4.0]);
    p.arm(o, 0.06, off(ASIDE_FOR_OTHER, aside), 7.0);
    p.arm(
        m,
        0.0,
        off(hold, [-10.0, -6.0, -8.0, 26.0, 0.0, 10.0, 10.0]),
        8.5,
    );
    p.shape(m, 0.03, &ready, closing(12.0));
    p.digit(m, 0.30, THUMB, p.shapes.point[THUMB], 13.0);
    p.digit(m, 0.44, INDEX, p.shapes.point[INDEX], (20.0, 0.72));
    p.arm(
        m,
        0.44,
        off(hold, [12.0, 1.0, 4.0, -2.0, 0.0, 0.0, -3.0]),
        (17.0, 0.66),
    );
    p.arm(m, 0.78, hold, 9.0);
    p.arm(
        m,
        1.06,
        off(hold, [-14.0, 1.0, 0.0, 5.0, 0.0, 0.0, 5.0]),
        13.0,
    );
    p.arm(
        m,
        1.22,
        off(hold, [10.0, 0.0, 4.0, -2.0, 0.0, 0.0, -3.0]),
        (19.0, 0.62),
    );
    p.arm(m, 1.46, hold, 9.0);
    p.shape(m, 1.90, &p.shapes.relaxed, opening(7.5).lag(0.04));
    p.back(m, 1.98, 7.5);
    p.back(o, 2.04, 8.0);
    2.85
}

/// Go away: the hand hangs and its back flaps at you.
pub fn shoo(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.shoo;
    let flung = [
        p.shapes.hang[THUMB],
        [2.0, 6.0, 3.0, -8.0, 0.0, 0.0],
        [4.0, 8.0, 4.0, 0.0, 0.0, 0.0],
        [6.0, 10.0, 5.0, 8.0, 0.0, 0.0],
        [6.0, 10.0, 5.0, 10.0, 0.0, 0.0],
    ];
    p.arm(o, 0.05, off(AWAY, [-6.0, -8.0, -6.0, 2.0]), 7.0);
    p.arm(m, 0.0, hold, 8.5);
    p.shape(m, 0.03, &p.shapes.hang, closing(11.0));
    for (t, k) in [(0.56, 1.0), (0.98, 1.0), (1.40, 0.85)] {
        p.arm(
            m,
            t - 0.14,
            off(hold, [2.0, 2.0, -2.0, 0.0, 0.0, 0.0, -8.0]),
            12.0,
        );
        p.arm(
            m,
            t,
            off(hold, [-4.0, 2.0, 4.0, -4.0, 0.0, 0.0, 44.0 * k]),
            (22.0, 0.75),
        );
        p.shape(m, t + 0.02, &flung, opening(18.0).fingers().lag(0.012));
        p.arm(m, t + 0.18, hold, (10.0, 0.9));
        p.shape(
            m,
            t + 0.18,
            &p.shapes.hang,
            closing(10.0).fingers().lag(0.012),
        );
    }
    p.back(m, 1.92, 7.5);
    p.back(o, 1.98, 8.0);
    2.75
}

/// When the fist of [`pump`] comes down.
pub const PUMPS: [f64; 2] = [0.57, 1.03];

/// Yes! The fist goes up and is pulled down, twice.
pub fn pump(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-90.0, -36.0, 18.0, -8.0, 4.0, 206.0, 4.0, 0.0];
    p.arm(
        m,
        0.0,
        off(hold, [-4.0, 22.0, 4.0, 4.0, -4.0, 0.0, 8.0]),
        8.5,
    );
    p.shape(m, 0.02, &p.shapes.curl, closing(14.0).fingers().lag(0.025));
    p.digit(m, 0.16, THUMB, p.shapes.fist[THUMB], 14.0);
    for (t, down, up) in [(PUMPS[0], -18.0, 16.0), (PUMPS[1], -16.0, 0.0)] {
        p.arm(
            m,
            t - 0.05,
            off(hold, [0.0, down, 10.0, -2.0, 8.0, 0.0, -8.0]),
            (19.0, 0.62),
        );
        p.tremble(m, t, t + 0.15, 0.8);
        p.arm(
            m,
            t + 0.21,
            off(hold, [-2.0, up, 4.0, 3.0, -3.0, 0.0, 5.0]),
            11.0,
        );
    }
    p.arm(m, 1.50, hold, 9.0);
    p.shape(m, 1.90, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 1.98, 7.5);
    p.back(o, 2.04, 8.0);
    2.8
}

/// Got it: the fist sinks, the index finger springs up and the thumb after it.
pub fn idea(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.idea;
    p.arm(
        m,
        0.0,
        off(hold, [0.0, -24.0, -14.0, 6.0, -6.0, 12.0, -12.0]),
        8.5,
    );
    p.shape(m, 0.02, &p.shapes.curl, closing(13.0).only(&[INDEX]));
    p.shape(
        m,
        0.02,
        &p.shapes.idea,
        closing(13.0).only(&[MIDDLE, RING, LITTLE]),
    );
    p.digit(m, 0.10, THUMB, p.shapes.thumb_in[THUMB], 12.0);
    p.digit(m, 0.46, INDEX, p.shapes.idea[INDEX], (29.0, 0.58));
    p.digit(m, 0.55, THUMB, p.shapes.idea[THUMB], (20.0, 0.62));
    p.arm(
        m,
        0.46,
        off(hold, [0.0, 14.0, 8.0, -2.0, 3.0, 0.0, 7.0]),
        (17.0, 0.54),
    );
    p.quiver(m, 0.60, &[INDEX, THUMB], 1.0);
    p.arm(m, 0.80, hold, (9.0, 0.8));
    p.arm(
        m,
        1.22,
        off(hold, [0.0, -6.0, -2.0, 1.0, -3.0, 0.0, -5.0]),
        14.0,
    );
    p.arm(
        m,
        1.34,
        off(hold, [0.0, 10.0, 5.0, -1.0, 2.0, 0.0, 6.0]),
        (17.0, 0.58),
    );
    p.quiver(m, 1.42, &[INDEX], 0.6);
    p.arm(m, 1.56, hold, 9.0);
    p.shape(m, 2.06, &p.shapes.relaxed, opening(7.5).lag(0.04));
    p.back(m, 2.14, 7.5);
    p.back(o, 2.20, 8.0);
    2.95
}

/// Thumb and index finger spring apart into an L.
pub fn ell(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-70.0, -46.0, 20.0, 3.0, 4.0, 186.0, 2.0, 0.0];
    p.arm(
        m,
        0.0,
        off(hold, [0.0, -14.0, -14.0, -10.0, -4.0, 6.0, -8.0]),
        8.5,
    );
    p.shape(m, 0.02, &p.shapes.curl, closing(13.0).fingers());
    p.digit(m, 0.08, THUMB, p.shapes.tucked[THUMB], 11.0);
    p.digit(m, 0.46, INDEX, p.shapes.gun[INDEX], (26.0, 0.56));
    p.digit(m, 0.46, THUMB, p.shapes.gun[THUMB], (24.0, 0.56));
    p.arm(
        m,
        0.44,
        off(hold, [0.0, 6.0, 10.0, 2.0, 2.0, 0.0, 3.0]),
        (15.0, 0.56),
    );
    p.quiver(m, 0.56, &[INDEX, THUMB], 0.8);
    p.arm(m, 0.80, hold, 9.0);
    p.arm(
        m,
        1.22,
        off(hold, [0.0, -3.0, -9.0, 0.0, -5.0, 0.0, -3.0]),
        13.0,
    );
    p.arm(
        m,
        1.36,
        off(hold, [0.0, 4.0, 16.0, 0.0, 5.0, 0.0, 4.0]),
        (17.0, 0.6),
    );
    p.arm(m, 1.62, hold, 9.0);
    p.shape(m, 2.06, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.14, 7.5);
    p.back(o, 2.20, 8.0);
    2.95
}

/// Thumb and index finger cross their tips, which makes a small heart, and hearts pop out of it.
pub fn small_heart(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.small_heart;
    let side = p.hands[m].mirror();
    let pop = move |p: &mut Puppet, above: f32, radius: f32, life: f32, drift: f32, turn: f32| {
        let bones = &p.hands[m].bones;
        let ((a, u), (b, v)) = (core(bones, THUMB), core(bones, INDEX));
        let tip = (a + u * 0.012).lerp(b + v * 0.012, 0.5).sided(side);
        let at = tip + vec3(0.0, above, 0.004);
        p.props
            .hearts
            .pop(at, radius, life, drift * side, turn * side);
    };
    p.arm(
        m,
        0.0,
        off(hold, [4.0, -40.0, -12.0, 9.0, 4.0, 10.0, -14.0]),
        8.5,
    );
    p.shape(
        m,
        0.02,
        &p.shapes.fist,
        closing(13.0).only(&[MIDDLE, RING, LITTLE]).lag(0.015),
    );
    p.digit(m, 0.06, THUMB, p.shapes.small_heart_ready[THUMB], 12.0);
    p.digit(m, 0.06, INDEX, p.shapes.small_heart_ready[INDEX], 12.0);
    p.arm(
        m,
        0.34,
        off(hold, [0.0, -5.0, -2.0, 4.0, 0.0, 2.0, -6.0]),
        (11.0, 0.9),
    );
    p.digit(m, 0.54, INDEX, p.shapes.small_heart[INDEX], (23.0, 0.72));
    p.digit(m, 0.54, THUMB, p.shapes.small_heart[THUMB], (21.0, 0.70));
    p.arm(
        m,
        0.54,
        off(hold, [0.0, 8.0, 8.0, -2.0, 1.0, -2.0, 4.0]),
        (17.0, 0.64),
    );
    p.arm(m, 0.84, hold, 9.0);
    let (high, large) = p.style.pick((0.034, 0.0190), (0.040, 0.0225));
    p.at(0.63, move |p| pop(p, high, large, 2.1, 0.0, 0.05));
    let low = p.style.pick(0.022, 0.026);
    let parts = [
        sway(LEAN, 6.0),
        sway(ACROSS, 7.0).late(0.02),
        sway(TURN, 6.0).late(0.1),
        sway(UP, 3.0).times(2.0),
    ];
    p.swing(m, 0.92, wave(1.05, 1.5, parts));
    for (t, drift, radius, turn) in [
        (1.12, -0.026, 0.0100, 0.30),
        (1.46, 0.028, 0.0125, -0.28),
        (1.82, -0.020, 0.0085, 0.22),
    ] {
        p.at(t, move |p| pop(p, low, radius, 1.25, drift, turn));
    }
    p.shape(m, 2.46, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.54, 7.5);
    p.back(o, 2.60, 8.0);
    3.35
}

/// The middle finger is there at once, stops dead and is pushed at you once more.
pub fn middle_finger(p: &mut Puppet) -> f64 {
    const RAYS: [f32; 3] = [38.0, 90.0, 142.0];
    let (m, o) = p.solo();
    let hold = [-64.0, -48.0, 8.0, 0.0, 4.0, 2.0, 2.0, 0.0];
    let side = p.hands[m].mirror();
    p.arm(o, 0.02, off(AWAY, [-6.0, -20.0, 0.0, 4.0]), 8.0);
    p.arm(
        m,
        0.0,
        off(hold, [0.0, -46.0, -14.0, 7.0, -8.0, -8.0, -14.0]),
        (13.0, 1.0),
    );
    p.shape(
        m,
        0.0,
        &p.shapes.fist,
        closing(24.0).lag(0.004).damping(1.0),
    );
    p.at(0.34, move |p| {
        p.hands[m].steady = true;
        p.hands[m].gripping = true;
    });
    p.arm(
        m,
        0.38,
        off(hold, [0.0, 5.0, 8.0, -1.0, 3.0, 0.0, 3.0]),
        (30.0, 0.86),
    );
    for f in [THUMB, INDEX, RING, LITTLE] {
        p.digit(m, 0.42, f, p.shapes.middle_up[f], (26.0, 1.0));
    }
    p.digit(m, 0.42, MIDDLE, p.shapes.middle_up[MIDDLE], (46.0, 0.74));
    p.at(0.475, move |p| {
        let spark = match p.style {
            Style::Dress => {
                let at = vec3(-0.066 * side, 0.135, 0.01);
                Spark::new(at, &RAYS, 0.014, 0.018).width(0.95)
            }
            Style::Toon => {
                let at = vec3(-0.064 * side, 0.098, 0.01);
                Spark::new(at, &RAYS, 0.020, 0.020).width(1.2)
            }
        };
        p.props.sparks.hit(spark);
    });
    p.arm(m, 0.50, hold, (26.0, 1.0));
    p.arm(
        m,
        1.02,
        off(hold, [0.0, -5.0, -10.0, 0.0, -3.0, 0.0, -5.0]),
        (20.0, 1.0),
    );
    p.arm(
        m,
        1.12,
        off(hold, [0.0, 3.0, 26.0, 0.0, 5.0, 0.0, 5.0]),
        (32.0, 0.86),
    );
    p.arm(
        m,
        1.24,
        off(hold, [0.0, 0.0, 20.0, 0.0, 4.0, 0.0, 3.0]),
        (24.0, 1.0),
    );
    p.at(1.86, move |p| {
        p.hands[m].steady = false;
        p.hands[m].gripping = false;
    });
    p.arm(
        m,
        1.86,
        off(hold, [0.0, -40.0, -6.0, 4.0, -4.0, 0.0, -8.0]),
        (15.0, 1.0),
    );
    p.shape(m, 1.92, &p.shapes.relaxed, opening(11.0).lag(0.02));
    p.back(m, 2.04, 7.5);
    p.back(o, 2.02, 8.0);
    2.75
}

/// The fist lies on its side, the thumb springs down and pushes down twice more.
pub fn thumb_down(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.thumb_down;
    p.arm(o, 0.05, AWAY, 7.0);
    p.arm(
        m,
        0.0,
        off(hold, [0.0, 16.0, 0.0, 5.0, 0.0, -14.0, 6.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.curl, closing(13.0).fingers());
    p.digit(m, 0.10, THUMB, p.shapes.thumb_in[THUMB], 11.0);
    p.digit(m, 0.54, THUMB, p.shapes.thumb_up[THUMB], (22.0, 0.52));
    p.arm(
        m,
        0.54,
        off(hold, [0.0, -9.0, 6.0, -3.0, 0.0, 2.0, -2.0]),
        (14.0, 0.56),
    );
    p.quiver(m, 0.66, &[THUMB], 0.7);
    p.arm(m, 0.92, hold, 8.5);
    for (t, down) in [(1.22, -11.0), (1.54, -9.0)] {
        p.arm(
            m,
            t,
            off(hold, [0.0, 7.0, 0.0, 0.0, 0.0, 0.0, 0.0, 3.0]),
            14.0,
        );
        p.arm(
            m,
            t + 0.12,
            off(hold, [0.0, down, 0.0, 0.0, 0.0, 0.0, 0.0, -4.0]),
            (19.0, 0.6),
        );
    }
    p.arm(m, 1.92, hold, 9.0);
    p.shape(m, 2.24, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.32, 7.0);
    p.back(o, 2.38, 8.0);
    3.15
}

/// Come here: palm up, the fingers curl in one after the other from the little finger on.
pub fn come(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.come;
    p.arm(
        m,
        0.0,
        off(hold, [-6.0, -10.0, 6.0, -10.0, 8.0, 0.0, 6.0]),
        8.0,
    );
    p.shape(m, 0.05, &p.shapes.come, opening(9.0).lag(0.03));
    p.arm(m, 0.34, hold, (9.0, 0.8));
    for t in [0.66, 1.16, 1.66] {
        p.shape(
            m,
            t,
            &p.shapes.come_in,
            closing(15.0).lag(0.045).fingers().damping(0.8),
        );
        p.digit(m, t + 0.08, THUMB, p.shapes.come_in[THUMB], 12.0);
        p.arm(
            m,
            t + 0.03,
            off(hold, [2.0, 5.0, 6.0, 2.0, 6.0, 0.0, -16.0]),
            12.0,
        );
        p.shape(
            m,
            t + 0.27,
            &p.shapes.come,
            opening(14.0).lag(0.02).damping(0.72),
        );
        p.arm(m, t + 0.27, hold, (11.0, 0.75));
    }
    p.shape(m, 2.26, &p.shapes.relaxed, closing(7.5).lag(0.035));
    p.back(m, 2.34, 7.5);
    p.back(o, 2.40, 8.0);
    3.15
}

/// Right here: the hand comes from above and the index finger pokes down twice.
pub fn point_down(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.point_down;
    p.arm(o, 0.05, AWAY, 7.0);
    p.arm(
        m,
        0.0,
        off(hold, [-4.0, 22.0, -6.0, 10.0, 0.0, 0.0, 10.0]),
        8.0,
    );
    p.shape(
        m,
        0.04,
        &p.shapes.curl,
        closing(12.0).only(&[MIDDLE, RING, LITTLE]),
    );
    p.digit(m, 0.06, INDEX, [30.0, 52.0, 28.0, -3.0, 0.0, 0.0], 12.0);
    p.digit(m, 0.12, THUMB, p.shapes.point[THUMB], 12.0);
    p.digit(m, 0.46, INDEX, p.shapes.point[INDEX], (22.0, 0.7));
    p.arm(
        m,
        0.46,
        off(hold, [0.0, -9.0, 4.0, 0.0, 0.0, 0.0, -4.0]),
        (17.0, 0.62),
    );
    p.arm(m, 0.78, hold, 9.0);
    for (t, down) in [(1.06, -11.0), (1.44, -9.0)] {
        p.arm(m, t, off(hold, [0.0, 13.0, 0.0, 3.0, 0.0, 0.0, 8.0]), 13.0);
        p.arm(
            m,
            t + 0.15,
            off(hold, [0.0, down, 0.0, -2.0, 0.0, 0.0, -7.0]),
            (21.0, 0.6),
        );
    }
    p.arm(m, 1.86, hold, 9.0);
    p.shape(m, 2.20, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.26, 7.0);
    p.back(o, 2.32, 8.0);
    3.1
}

/// So so: the flat hand rolls from side to side, the fingertips a little later.
pub fn so_so(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.so_so;
    p.arm(o, 0.05, off(AWAY, [-10.0, -8.0, -6.0, 2.0]), 7.0);
    p.arm(
        m,
        0.0,
        off(hold, [-8.0, -10.0, 0.0, 8.0, 0.0, 0.0, 6.0]),
        8.5,
    );
    p.shape(m, 0.04, &p.shapes.level, opening(10.0));
    p.arm(m, 0.30, hold, 9.0);
    let hand = vec![
        sway(TURN, 24.0),
        sway(WRIST, 5.0).late(0.12),
        sway(UP, 3.0).times(2.0),
    ];
    let fingers = each_finger(|f| [sway(knuckle(f), (f as f32 - 2.5) * 5.0).late(0.10)]);
    p.swing(m, 0.52, wave(1.55, 2.5, [hand, fingers].concat()).hold(0.8));
    p.shape(m, 2.32, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.38, 7.5);
    p.back(o, 2.44, 8.0);
    3.2
}

/// When the edge of the hand of [`chop`] is down.
pub const CHOPS: [f64; 3] = [0.76, 1.44, 1.72];

/// Lifts the edge of the hand and chops, and chops twice more quickly.
pub fn chop(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.chop;
    let up = off(hold, [-2.0, 34.0, 0.0, 44.0, 0.0, -8.0]);
    p.arm(o, 0.05, AWAY, 7.0);
    p.arm(m, 0.0, off(hold, [-6.0, 12.0, 0.0, 20.0]), 8.5);
    p.shape(m, 0.03, &p.shapes.edge, opening(11.0));
    p.arm(m, 0.30, up, (9.0, 0.9));
    p.arm(m, 0.70, off(hold, [2.0, -10.0, 4.0, -8.0]), (30.0, 0.66));
    p.tremble(m, 0.78, 0.98, 1.0);
    p.arm(m, 0.94, hold, 10.0);
    for t in [1.26, 1.54] {
        p.arm(
            m,
            t,
            off(up, [0.0, -14.0, 0.0, -18.0, 0.0, 4.0]),
            (16.0, 0.85),
        );
        p.arm(m, t + 0.13, off(hold, [2.0, -8.0, 4.0, -6.0]), (29.0, 0.66));
        p.tremble(m, t + 0.18, t + 0.27, 0.7);
    }
    p.arm(m, 1.90, hold, 9.0);
    p.shape(m, 2.18, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.26, 7.5);
    p.back(o, 2.32, 8.0);
    3.05
}

/// Salutes, always with the right hand: up the short way, dead still, and cut down.
pub fn salute(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo_right();
    let hold = p.arms.salute;
    p.arm(o, 0.05, off(AWAY, [-4.0, -34.0, -6.0, 4.0]), 7.0);
    p.arm(
        m,
        0.0,
        off(hold, [-46.0, -66.0, 6.0, 26.0, 0.0, 4.0, -10.0]),
        9.0,
    );
    p.shape(m, 0.02, &p.shapes.salute, opening(14.0).lag(0.012));
    p.arm(
        m,
        0.30,
        off(hold, [4.0, 3.0, 0.0, -5.0, 0.0, 0.0, 5.0]),
        (21.0, 0.8),
    );
    p.arm(m, 0.50, hold, (20.0, 0.7));
    p.steady(m, 0.46);
    p.arm(
        m,
        1.34,
        off(hold, [5.0, 5.0, 2.0, -5.0, 0.0, 0.0, 5.0]),
        11.0,
    );
    p.arm(
        m,
        1.50,
        off(hold, [-58.0, -96.0, 12.0, 34.0, 0.0, -6.0, -12.0]),
        (19.0, 0.86),
    );
    p.at(1.62, move |p| p.hands[m].steady = false);
    p.shape(m, 1.80, &p.shapes.relaxed, opening(8.0).lag(0.035));
    p.back(m, 1.86, 7.5);
    p.back(o, 1.92, 8.0);
    2.65
}

/// See you: two fingers touch the brow and are thrown out.
pub fn ciao(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo_right();
    let hold = p.arms.salute;
    let falls = p.style.pick(-46.0, -28.0);
    p.arm(o, 0.05, off(AWAY, [-4.0, -34.0, -6.0, 4.0]), 7.0);
    p.arm(
        m,
        0.0,
        off(hold, [-40.0, -56.0, 4.0, 24.0, 0.0, 0.0, -8.0]),
        9.0,
    );
    p.shape(m, 0.03, &p.shapes.curl, closing(12.0).only(&[RING, LITTLE]));
    p.digit(m, 0.05, INDEX, p.shapes.two_together[INDEX], 13.0);
    p.digit(m, 0.05, MIDDLE, p.shapes.two_together[MIDDLE], 13.0);
    p.digit(m, 0.05, THUMB, p.shapes.salute[THUMB], 12.0);
    p.arm(m, 0.30, hold, (15.0, 0.76));
    p.arm(
        m,
        0.78,
        off(hold, [8.0, -2.0, -4.0, -10.0, 0.0, 6.0, 12.0]),
        11.0,
    );
    p.arm(
        m,
        0.95,
        off(hold, [-22.0, falls, 34.0, 56.0, -4.0, -72.0, -16.0]),
        (23.0, 0.58),
    );
    p.arm(
        m,
        1.28,
        off(hold, [-20.0, falls - 4.0, 28.0, 48.0, -2.0, -68.0, -2.0]),
        8.5,
    );
    p.shape(m, 1.80, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 1.86, 7.5);
    p.back(o, 1.92, 8.0);
    2.7
}

/// The palm comes up with its fingers together, and they part in the middle.
pub fn vulcan(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-72.0, -48.0, 22.0, 0.0, 4.0, 184.0, 4.0, 0.0];
    p.arm(
        m,
        0.0,
        off(hold, [-4.0, -16.0, -14.0, 4.0, -6.0, 10.0, -8.0]),
        8.0,
    );
    p.shape(m, 0.03, &p.shapes.halt, opening(11.0));
    p.arm(m, 0.34, hold, (9.0, 0.8));
    p.shape(
        m,
        0.80,
        &p.shapes.vulcan,
        opening(21.0).lag(0.0).damping(0.55),
    );
    p.arm(
        m,
        0.78,
        off(hold, [0.0, 3.0, 6.0, 0.0, 2.0, 0.0, 3.0]),
        (13.0, 0.6),
    );
    p.arm(m, 1.04, hold, 8.0);
    p.arm(
        m,
        1.50,
        off(hold, [0.0, 2.0, 16.0, 0.0, 5.0, 0.0, 4.0]),
        (8.0, 0.9),
    );
    p.arm(m, 1.86, hold, 8.0);
    p.shape(m, 2.24, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.32, 7.5);
    p.back(o, 2.38, 8.0);
    3.15
}

/// When the fist of [`mic_drop`] opens.
pub const DROPS: f64 = 0.92;

/// Holds the fist out, waits, and drops everything.
pub fn mic_drop(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.drop;
    p.arm(o, 0.05, AWAY, 7.0);
    p.arm(
        m,
        0.0,
        off(hold, [-4.0, 14.0, 0.0, 8.0, 0.0, 0.0, 14.0]),
        7.5,
    );
    p.shape(m, 0.03, &p.shapes.curl, closing(12.0).fingers());
    p.digit(m, 0.12, THUMB, p.shapes.fist[THUMB], 12.0);
    p.arm(
        m,
        0.44,
        off(hold, [0.0, 4.0, 0.0, 0.0, 0.0, 0.0, 10.0]),
        9.0,
    );
    p.shape(
        m,
        DROPS,
        &p.shapes.drop,
        opening(25.0).lag(0.006).damping(0.56),
    );
    p.arm(
        m,
        DROPS,
        off(hold, [0.0, 7.0, 0.0, 0.0, 0.0, 0.0, -6.0]),
        (17.0, 0.6),
    );
    p.arm(m, 1.20, hold, 8.0);
    p.quiver(m, 1.02, &[INDEX, MIDDLE, RING], 0.5);
    p.shape(m, 1.86, &p.shapes.relaxed, closing(7.5).lag(0.035));
    p.back(m, 1.92, 7.0);
    p.back(o, 1.98, 8.0);
    2.8
}

/// Beckons like a lucky cat, from the wrist.
pub fn lucky_cat(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = [-80.0, -46.0, 16.0, 0.0, 0.0, 184.0, 14.0, 0.0];
    p.arm(
        m,
        0.0,
        off(hold, [0.0, -18.0, -10.0, 2.0, 0.0, 0.0, -20.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.paw, closing(12.0).lag(0.015));
    p.arm(m, 0.34, hold, (10.0, 0.7));
    let arm = vec![
        sway(WRIST, -46.0).bump(),
        sway(UP, 5.0).bump(),
        sway(TIP, 5.0).bump(),
    ];
    let fingers = each_finger(|f| {
        [
            sway(knuckle(f), 14.0).late(0.07).bump(),
            sway(middle(f), 10.0).late(0.10).bump(),
        ]
    });
    p.swing(m, 0.62, wave(1.55, 3.0, [arm, fingers].concat()));
    p.shape(m, 2.70, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.78, 7.5);
    p.back(o, 2.84, 8.0);
    3.6
}

/// Pats a head twice and ruffles it.
pub fn pat(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.press;
    let press = |p: &mut Puppet, t: f64, k: f32, speed: f32| {
        for f in 1..5 {
            p.digit(
                m,
                t,
                f,
                off(p.shapes.press[f], [k, 0.6 * k, 0.3 * k]),
                (speed, 0.8),
            );
        }
    };
    p.arm(o, 0.05, off(AWAY, [-16.0, -14.0, 0.0, 4.0]), 7.0);
    p.arm(
        m,
        0.0,
        off(hold, [-8.0, 24.0, -10.0, 8.0, -8.0, 0.0, 12.0]),
        8.5,
    );
    p.shape(m, 0.04, &p.shapes.press, opening(10.0));
    for (t, k) in [(0.66, 1.0), (1.06, 0.8)] {
        p.arm(
            m,
            t - 0.20,
            off(hold, [0.0, 20.0 * k, 0.0, 3.0, -5.0 * k, 0.0, 15.0 * k]),
            (13.0, 0.9),
        );
        press(p, t - 0.18, 8.0, 14.0);
        p.arm(
            m,
            t,
            off(hold, [0.0, -3.0, 0.0, 0.0, 0.0, 0.0, -5.0]),
            (25.0, 0.92),
        );
        press(p, t + 0.02, -3.0, 22.0);
    }
    p.arm(m, 1.22, hold, 9.0);
    press(p, 1.24, 5.0, 10.0);
    let arm = vec![
        sway(ACROSS, 13.0),
        sway(UP, 3.0).times(2.0),
        sway(TURN, 9.0).late(0.06),
        sway(LEAN, -6.0).late(0.04),
        sway(WRIST_ASIDE, 7.0).late(0.10),
    ];
    let fingers = each_finger(|f| {
        [
            sway(spread(f), 3.0).late(0.12),
            sway(knuckle(f), 5.0).late(0.1 + f as f32 * 0.05),
        ]
    });
    p.swing(m, 1.34, wave(1.9, 2.5, [arm, fingers].concat()));
    p.shape(m, 2.80, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.86, 7.5);
    p.back(o, 2.92, 8.0);
    3.65
}

/// How often the legs of [`walk`] step in a second and how many cycles it walks.
const STRIDES: f32 = 2.0;
const CYCLES: f32 = 2.5;

/// Two fingers walk in from the side, stop and hop.
pub fn walk(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.walk;
    // How wide a step is, and how far the legs swing for it.
    let (step, swing) = p.style.pick((51.0, 15.5), (49.0, 18.0));
    let way = step * 2.0 * CYCLES;
    let (start, length) = (0.60, f64::from(CYCLES / STRIDES));
    p.arm(o, 0.03, AWAY, 8.0);
    p.arm(m, 0.0, off(hold, [-way]), 8.5);
    p.shape(m, 0.03, &p.shapes.walk, closing(12.0));
    // The body goes at an even speed and the foot on the ground goes back just as fast.
    for i in 0..=75 {
        let t = i as f64 / 60.0;
        p.at(start + t, move |p| {
            p.hands[m].slide(hold[0] - way + step * 2.0 * STRIDES * t as f32);
        });
    }
    p.swing(m, start, stride(CYCLES, swing));
    hop(p, m, start + length + 0.14);
    p.shape(
        m,
        start + length + 1.06,
        &p.shapes.relaxed,
        opening(8.0).lag(0.03),
    );
    p.back(m, start + length + 1.10, 7.0);
    p.back(o, start + length + 1.16, 8.0);
    start + length + 1.94
}

/// The legs of `cycles` pairs of steps that swing `swing` degrees each way.
fn stride(cycles: f32, swing: f32) -> Wave {
    let parts = [
        sway(knuckle(INDEX), -swing).late(0.12),
        sway(knuckle(MIDDLE), swing).late(0.12),
        sway(middle(INDEX), 50.0).late(-0.13).above(),
        sway(middle(MIDDLE), 50.0).late(0.37).above(),
        sway(UP, 6.0).late(0.30).times(2.0),
        sway(LEAN, 3.0).late(0.1).times(2.0),
    ];
    wave(STRIDES, cycles, parts).hold(-0.9)
}

/// Bends both legs at `t` and jumps.
fn hop(p: &mut Puppet, m: usize, t: f64) {
    let hold = p.arms.walk;
    for f in [INDEX, MIDDLE] {
        p.digit(m, t, f, off(p.shapes.walk[f], [12.0, 26.0, 14.0]), 16.0);
        p.digit(m, t + 0.16, f, p.shapes.walk[f], (26.0, 0.7));
    }
    p.arm(m, t, off(hold, [0.0, -9.0]), 14.0);
    p.arm(m, t + 0.15, off(hold, [0.0, 30.0, 0.0, -4.0]), (14.0, 0.8));
    p.arm(m, t + 0.36, off(hold, [0.0, -5.0]), (17.0, 0.6));
    p.arm(m, t + 0.56, hold, 10.0);
}
