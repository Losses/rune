//! Acts of one hand with something in it: cooking, painting, drinking tea, conjuring.

use std::f32::consts::TAU;

use crate::arms::{ASIDE_FOR_OTHER, AWAY, Arm};
use crate::finger::Padding;
use crate::hand::{INDEX, LEFT, LITTLE, MIDDLE, Pull, RIGHT, RING, THUMB, channel::*, sway, wave};
use crate::math::vec3;
use crate::props::Spark;
use crate::puppet::Puppet;
use crate::script::{closing, ease, off, opening};
use crate::shapes::{Digit, Shape, Shapes};
use crate::touch::{between, pad};

/// Rubs salt on a fried egg between three fingers. The hand stays where it is and the fingers do
/// all of it: the farther they rub, the more falls.
pub fn salt(p: &mut Puppet) -> f64 {
    const GRAINS: f32 = 4.2;
    let (m, o) = p.solo();
    let mirror = p.hands[m].mirror();
    let (high, below) = p.style.pick((0.036, 0.007), (0.034, 0.013));
    let over = move |p: &Puppet, x: f32| p.aim(m, &p.shapes.rub, p.arms.salt, vec3(x, high, 0.012));
    let hold = over(p, 0.024);
    p.look(0.02, 0.0, 17.0, 6.0);
    p.arm(o, 0.02, off(AWAY, [-20.0, -54.0, -24.0, 6.0]), 8.0);
    p.at(0.06, |p| p.props.egg.serve());
    p.arm(
        m,
        0.0,
        off(hold, [-34.0, 16.0, 0.0, 10.0, 0.0, 0.0, 8.0]),
        8.5,
    );
    p.shape(m, 0.04, &p.shapes.take_ready, opening(11.0).lag(0.02));
    p.shape(m, 0.36, &p.shapes.rub, closing(16.0).lag(0.01).damping(1.0));
    p.arm(m, 0.40, hold, (9.0, 0.9));
    p.steady(m, 0.66);

    let (start, hz) = (0.80, 2.5_f32);
    let length = 6.5 / f64::from(hz);
    let rubbed = |t: f32| -ease((t / 0.22).clamp(0.0, 1.0)) * (TAU * hz * t).sin();
    let steps = (length * 90.0).round();
    let (mut before, mut due) = (0.0, 0.0);
    for i in 0..=steps as usize {
        let t = length * i as f64 / steps;
        let s = rubbed(t as f32);
        due += (s - before).abs() * GRAINS;
        before = s;
        let falling = due.floor();
        due -= falling;
        p.at(start + t, move |p| {
            for f in [THUMB, INDEX, MIDDLE] {
                p.hands[m].set_digit(f, rub(p.shapes, f, s), (60.0, 1.0).into());
            }
            let at = between(&p.hands[m].bones).sided(mirror) - vec3(0.0, below, 0.0);
            for _ in 0..falling as usize {
                p.props.egg.sprinkle(at, 1, 0.07);
            }
        });
    }
    // A pinch here and a pinch there.
    let (there, farther) = (over(p, 0.002), over(p, -0.026));
    p.arm(m, start + 0.55, there, (3.4, 1.0));
    p.arm(m, start + 1.35, farther, (3.4, 1.0));

    let end = start + length + 0.10;
    p.shape(
        m,
        end,
        &p.shapes.drop,
        opening(20.0).lag(0.012).damping(0.65),
    );
    p.at(end + 0.03, move |p| {
        let finger = pad(&p.hands[m].bones, INDEX).inside;
        let at = finger.sided(mirror) - vec3(0.0, 0.004, 0.0);
        p.props.egg.sprinkle(at, 5, 0.14);
    });
    let dusted = off(over(p, -0.022), [0.0, 8.0, 0.0, 3.0, 0.0, 0.0, 10.0]);
    let leaving = off(over(p, -0.014), [-8.0, 5.0, 0.0, 4.0, 0.0, 0.0, 6.0]);
    p.arm(m, end, dusted, (14.0, 0.7));
    p.arm(m, end + 0.34, leaving, 8.0);
    p.at(end + 1.02, |p| p.props.egg.shown = false);
    p.look(end + 0.98, 0.0, 0.0, 5.0);
    p.shape(m, end + 0.90, &p.shapes.relaxed, closing(7.5).lag(0.03));
    p.back(m, end + 0.94, 7.0);
    p.back(o, end + 1.0, 8.0);
    end + 1.8
}

/// Digit `f` while three fingers rub: `s` goes from -1 to 1 and back.
fn rub(shapes: &Shapes, f: usize, s: f32) -> Digit {
    std::array::from_fn(|i| {
        let (back, rest, forth) = (
            shapes.rub_back[f][i],
            shapes.rub[f][i],
            shapes.rub_forth[f][i],
        );
        rest + (back - forth) / 2.0 * s + ((back + forth) / 2.0 - rest) * s * s
    })
}

/// The room is dark. The hand feels for the cord of a lamp, pulls it, and there is light.
pub fn pull_cord(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let mirror = p.hands[m].mirror();
    p.props.lamp.prepare(-mirror);
    let knob = p.props.lamp.knob();
    let at = |p: &Puppet, y: f32| {
        p.aim(
            m,
            &p.shapes.take,
            p.arms.pull_cord,
            knob + vec3(0.0, y * 0.001, 0.0),
        )
    };
    p.at(0.02, |p| {
        p.props.lamp.shown = true;
        p.shine(-1.0, 5.0);
    });
    let aside = p
        .style
        .pick([-12.0, -40.0, -20.0, 12.0], [-8.0, -26.0, -20.0, 12.0]);
    p.arm(o, 0.07, off(ASIDE_FOR_OTHER, aside), 7.0);
    p.hands[m].unwind(&p.arms.pull_cord);
    let below = off(at(p, -64.0), [-10.0, 0.0, -8.0, 8.0, 0.0, 0.0, -6.0]);
    p.arm(m, 0.0, below, 8.0);
    p.shape(m, 0.04, &p.shapes.take_ready, opening(10.0).lag(0.02));
    let near = at(p, -5.0);
    p.arm(m, 0.56, near, (9.5, 0.9));
    p.steady(m, 0.86);
    let there = at(p, 0.0);
    p.arm(m, 0.92, there, (12.0, 1.0));
    p.shape(
        m,
        0.98,
        &p.shapes.take,
        closing(20.0).lag(0.006).damping(1.0),
    );
    p.at(1.16, move |p| p.props.lamp.held = Some(m));
    // It pulls the cord tight first, and then all the way down.
    p.arm(m, 1.22, near, (10.0, 1.0));
    let down = off(at(p, -31.0), [0.0, 0.0, 0.0, -2.0, 0.0, 0.0, -5.0]);
    p.arm(m, 1.42, down, (24.0, 0.82));
    p.at(1.53, |p| {
        p.props.lamp.click();
        p.shine(0.72, 55.0);
    });
    p.at(1.66, |p| p.shine(0.50, 5.0));
    let up = at(p, -8.0);
    p.arm(m, 1.78, up, (11.0, 0.9));
    p.shape(
        m,
        2.02,
        &p.shapes.take_ready,
        opening(18.0).lag(0.012).damping(0.8),
    );
    p.at(2.05, |p| p.props.lamp.held = None);
    let away = off(at(p, -30.0), [-14.0, 0.0, 4.0, 8.0, 0.0, 0.0, 8.0]);
    p.arm(m, 2.10, away, 9.0);
    p.shape(m, 2.30, &p.shapes.relaxed, opening(7.0).lag(0.04));
    p.at(3.30, |p| {
        p.props.lamp.shown = false;
        p.shine(0.0, 4.0);
    });
    p.unwind_to_rest(m, 3.03);
    p.back(m, 3.04, 6.5);
    p.back(o, 3.10, 8.0);
    3.95
}

/// Flips the switch on the wall down and the room is dark; from below it flips it up again. The
/// finger pushes the lever.
pub fn flip_switch(p: &mut Puppet) -> f64 {
    switch(p, true)
}

/// Flips a switch that is not there.
pub fn mime_switch(p: &mut Puppet) -> f64 {
    switch(p, false)
}

fn switch(p: &mut Puppet, real: bool) -> f64 {
    let (m, o) = p.solo();
    let (above, below) = (p.arms.switch_down, p.arms.switch_up);
    p.props.switch.prepare(m, p.hands[m].mirror());
    if real {
        let aside = p
            .style
            .pick([-32.0, -64.0, -14.0, 8.0], [-24.0, -62.0, -14.0, 6.0]);
        p.arm(o, 0.0, off(AWAY, aside), 9.5);
    } else {
        let aside = p
            .style
            .pick([-22.0, -48.0, -14.0, 6.0], [-18.0, -26.0, -10.0, 5.0]);
        p.arm(o, 0.03, off(ASIDE_FOR_OTHER, aside), 7.5);
    }
    let worn = if real {
        p.hands[m].padding
    } else {
        Padding::default()
    };
    let finger = p.style.pick(5.6, 13.0) + worn.around;
    p.hands[m].unwind(&above);
    let plate = p.props.switch.plate();
    // How far the finger is from the wall and how high on the lever, in millimetres, and how far
    // the wrist bends back. Without a switch to help, the hand has to exaggerate.
    let to = |p: &Puppet, shape: &Shape, arm: Arm, far: f32, high: f32, wrist: f32| {
        let (high, wrist) = if real {
            (high, wrist)
        } else {
            (high * 1.55, wrist * 1.35)
        };
        let thick = if arm == below { -finger } else { finger };
        let up = high * plate.scale + thick * 0.001;
        let away = far * plate.scale + worn.end * 0.0011;
        let at = plate.at + vec3(plate.out.x * away, up, plate.out.z * away);
        p.aim_finger(
            m,
            shape,
            off(arm, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, wrist]),
            at,
        )
    };
    if real {
        p.at(0.27, |p| {
            p.props.switch.shown = true;
            p.props.switch.wired = true;
        });
    }
    let arm = off(to(p, &p.shapes.tap, above, 34.0, 42.0, 10.0), [0.0, -10.0]);
    p.arm(m, 0.0, arm, 8.5);
    p.shape(m, 0.03, &p.shapes.tap, closing(11.0));
    let arm = to(p, &p.shapes.tap, above, 24.0, 32.0, 10.0);
    p.arm(m, 0.40, arm, (9.5, 0.95));
    p.at(0.66, move |p| {
        p.hands[m].steady = true;
        p.props.switch.push = -1.0;
    });
    let arm = to(p, &p.shapes.tap, above, 22.0, 16.4, 6.0);
    p.arm(m, 0.72, arm, (12.0, 1.0));
    let arm = to(p, &p.shapes.tap, above, 22.0, 15.2, 8.0);
    p.arm(m, 0.98, arm, (10.0, 1.0));
    let arm = to(
        p,
        &p.shapes.tap_in,
        above,
        24.0,
        if real { -2.0 } else { -16.0 },
        -10.0,
    );
    p.arm(m, 1.14, arm, (25.0, if real { 0.9 } else { 0.72 }));
    p.digit(m, 1.14, INDEX, p.shapes.tap_in[INDEX], (25.0, 0.9));
    let arm = to(p, &p.shapes.tap_in, above, 50.0, -14.0, -16.0);
    p.arm(m, 1.30, arm, (11.0, 0.95));
    p.at(1.52, |p| p.props.switch.push = 0.0);

    let arm = to(
        p,
        &p.shapes.tap,
        below,
        p.style.pick(43.0, 54.0),
        -36.0,
        -14.0,
    );
    p.arm(m, 1.62, arm, (8.0, 0.95));
    p.digit(m, 1.62, INDEX, p.shapes.tap[INDEX], 9.0);
    let arm = to(p, &p.shapes.tap, below, 24.0, -30.0, -12.0);
    p.arm(m, 2.04, arm, (10.0, 1.0));
    p.at(2.24, |p| p.props.switch.push = 1.0);
    let arm = to(p, &p.shapes.tap, below, 22.0, -16.4, -10.0);
    p.arm(m, 2.30, arm, (12.0, 1.0));
    let arm = to(p, &p.shapes.tap, below, 22.0, -15.2, -12.0);
    p.arm(m, 2.54, arm, (10.0, 1.0));
    let arm = to(
        p,
        &p.shapes.tap_up,
        below,
        26.0,
        if real { 1.5 } else { 16.0 },
        12.0,
    );
    p.arm(m, 2.70, arm, (27.0, if real { 0.85 } else { 0.7 }));
    p.digit(m, 2.70, INDEX, p.shapes.tap_up[INDEX], (27.0, 0.8));
    let arm = to(p, &p.shapes.tap_up, below, 56.0, 20.0, 18.0);
    p.arm(m, 2.86, arm, (11.0, 0.85));
    p.at(3.12, move |p| {
        p.props.switch.push = 0.0;
        p.hands[m].steady = false;
    });
    p.at(3.46, |p| p.props.switch.shown = false);
    p.shape(m, 3.36, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.unwind_to_rest(m, 3.40);
    p.back(m, 3.42, 7.0);
    p.back(o, 3.48, 8.0);
    4.25
}

/// When the finger of [`press_button`] is down.
pub const PRESSES: [f64; 2] = [0.98, 1.98];

/// Presses a big button on the table, which lights up, and presses it again.
pub fn press_button(p: &mut Puppet) -> f64 {
    button(p, true)
}

/// Presses a button that is not there.
pub fn mime_button(p: &mut Puppet) -> f64 {
    button(p, false)
}

fn button(p: &mut Puppet, real: bool) -> f64 {
    let (m, o) = p.solo();
    let worn = if real { p.hands[m].padding.end } else { 0.0 };
    let finger = p.style.pick(6.6, 11.0) + worn;
    p.props.button.prepare(m, p.hands[m].mirror());
    if real {
        p.look(0.02, 0.0, 17.0, 6.0);
        let aside = p
            .style
            .pick([-28.0, -48.0, -30.0, 8.0], [-26.0, -48.0, -30.0, 6.0]);
        p.arm(o, 0.0, off(AWAY, aside), 9.0);
        p.at(0.02, |p| p.props.button.show());
    } else {
        p.arm(
            o,
            0.03,
            off(ASIDE_FOR_OTHER, [-16.0, -12.0, -8.0, 5.0]),
            7.0,
        );
    }
    let (top, side) = (p.props.button.top(), p.props.button.side());
    // How far the finger is above the button and beside it, in millimetres.
    let to = |p: &Puppet, high: f32, beside: f32, wrist: f32, shape: &Shape| {
        let at = top + vec3(beside * side, high + finger, 0.0) * 0.001;
        p.aim_finger(
            m,
            shape,
            off(p.arms.dab, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, wrist]),
            at,
        )
    };
    let arm = to(p, 46.0, -8.0, 6.0, &p.shapes.dab);
    p.arm(m, 0.0, arm, 8.5);
    p.shape(m, 0.03, &p.shapes.dab, closing(11.0));
    let arm = to(p, 26.0, 0.0, 4.0, &p.shapes.dab);
    p.arm(m, 0.40, arm, (9.5, 0.95));
    p.at(0.60, move |p| {
        p.hands[m].steady = true;
        p.props.button.pressed = true;
    });
    let low = if real { p.props.button.travel() } else { -14.0 };
    for (t, k) in PRESSES.into_iter().zip([1.0, 0.9]) {
        let (high, wrist) = if real { (30.0, 14.0) } else { (48.0, 20.0) };
        let arm = to(p, high * k, 0.0, wrist, &p.shapes.dab_up);
        p.arm(m, t - 0.24, arm, (13.0, 0.95));
        p.digit(m, t - 0.24, INDEX, p.shapes.dab_up[INDEX], 13.0);
        let arm = to(p, low, 0.0, -4.0, &p.shapes.dab_in);
        p.arm(m, t, arm, (26.0, 1.0));
        if !real {
            // The finger stops dead and the wrist sinks on, as if there were something.
            let arm = to(p, low, 0.0, -10.0, &p.shapes.dab_in);
            p.arm(m, t + 0.13, arm, (12.0, 1.0));
        }
        p.digit(m, t, INDEX, p.shapes.dab_in[INDEX], (26.0, 1.0));
        let arm = to(p, 24.0 * k, 0.0, 6.0, &p.shapes.dab);
        p.arm(m, t + 0.30, arm, (15.0, 0.9));
        p.digit(m, t + 0.30, INDEX, p.shapes.dab[INDEX], 15.0);
    }
    p.at(2.62, move |p| {
        p.props.button.pressed = false;
        p.hands[m].steady = false;
    });
    p.at(3.0, |p| p.props.button.shown = false);
    p.look(2.96, 0.0, 0.0, 5.0);
    p.shape(m, 2.90, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 2.94, 7.0);
    p.back(o, 3.0, 8.0);
    3.8
}

/// Writes a line of joined letters with a pencil and underlines it, always with the right hand.
pub fn write(p: &mut Puppet) -> f64 {
    const LINE: f32 = 86.0;
    p.both_busy();
    let (m, o) = (RIGHT, LEFT);
    let hold = p.arms.write;
    let at = |x: f32, y: f32| off(hold, [-x, y]);
    let start = 0.86;
    p.arm(o, 0.04, off(AWAY, [-12.0, -10.0, -10.0, 4.0]), 7.0);
    p.shape(o, 0.06, &p.shapes.relaxed, closing(7.0));
    p.arm(
        m,
        0.0,
        off(hold, [0.0, 24.0, 10.0, 6.0, 0.0, 0.0, 6.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.take_ready, opening(11.0).lag(0.02));
    p.shape(
        m,
        0.34,
        &p.shapes.take,
        closing(15.0).lag(0.01).damping(1.0),
    );
    p.at(0.40, |p| p.props.pencil.take(RIGHT));
    p.arm(m, 0.56, at(0.0, 0.0), (11.0, 0.95));
    p.at(start + 0.05, |p| p.props.pencil.writes = true);
    p.tween(start, 2.0, move |p, u| p.hands[m].slide(hold[0] - LINE * u));
    let letters = [
        sway(UP, 19.0).late(0.02),
        sway(ACROSS, 10.0).late(-0.23),
        sway(knuckle(INDEX), 3.0).late(0.02),
        sway(knuckle(MIDDLE), 3.0).late(0.02),
    ];
    p.swing(m, start, wave(2.0, 4.0, letters));
    let end = start + 2.06;
    p.at(end, |p| p.props.pencil.writes = false);
    p.arm(m, end, at(LINE + 4.0, 16.0), (14.0, 0.95));
    p.arm(m, end + 0.16, at(40.0, 12.0), (11.0, 0.95));
    p.arm(m, end + 0.30, at(0.0, -20.0), (11.0, 0.95));
    p.at(end + 0.62, |p| p.props.pencil.writes = true);
    p.arm(m, end + 0.62, at(LINE + 6.0, -17.0), (11.0, 1.0));
    p.at(end + 0.98, |p| p.props.pencil.writes = false);
    p.arm(
        m,
        end + 0.98,
        off(hold, [-LINE - 14.0, 10.0, 14.0, 10.0, 0.0, 0.0, 10.0]),
        (14.0, 0.7),
    );
    p.at(end + 1.62, |p| p.props.pencil.wipe());
    p.at(end + 1.72, |p| p.props.pencil.shown = false);
    p.shape(m, end + 1.74, &p.shapes.relaxed, opening(8.0).lag(0.03));
    p.back(m, end + 1.80, 7.5);
    p.back(o, end + 1.86, 8.0);
    end + 2.6
}

/// Spins a pencil round the thumb once, and then twice in one go.
pub fn spin_pencil(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = off(p.arms.spin, [-17.0]);
    p.arm(
        o,
        0.06,
        off(ASIDE_FOR_OTHER, [-20.0, -20.0, -8.0, 5.0]),
        7.0,
    );
    p.arm(
        m,
        0.0,
        off(hold, [0.0, -8.0, -4.0, 6.0, 0.0, 0.0, -6.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.take_ready, opening(11.0).lag(0.02));
    p.shape(
        m,
        0.32,
        &p.shapes.take,
        closing(15.0).lag(0.01).damping(1.0),
    );
    p.at(0.38, move |p| p.props.pencil.take(m));
    p.arm(m, 0.40, hold, (9.0, 0.8));
    for (t, each, turns) in [(0.92, 0.36, 1.0), (1.78, 0.30, 2.0)] {
        let length = each * f64::from(turns);
        p.arm(
            m,
            t - 0.12,
            off(hold, [0.0, -4.0, -4.0, 4.0, 0.0, 0.0, -12.0]),
            13.0,
        );
        p.shape(
            m,
            t - 0.03,
            &p.shapes.spin,
            closing(24.0).lag(0.0).damping(0.9),
        );
        p.arm(
            m,
            t,
            off(hold, [0.0, 7.0, 4.0, -4.0, 0.0, 6.0, 12.0]),
            (20.0, 0.7),
        );
        p.tween(t, length, move |p, u| {
            let from_ends = (u * turns).min((1.0 - u) * turns) / 0.16;
            p.props.pencil.turn = u * turns;
            p.props.pencil.on_thumb = ease(from_ends.min(1.0));
        });
        p.at(t + length + 0.004, |p| {
            p.props.pencil.turn = 0.0;
            p.props.pencil.on_thumb = 0.0;
        });
        p.shape(
            m,
            t + length - 0.07,
            &p.shapes.take,
            closing(26.0).lag(0.0).damping(0.9),
        );
        p.arm(
            m,
            t + length,
            off(hold, [0.0, -4.0, 0.0, 2.0, 0.0, 0.0, -6.0]),
            (18.0, 0.62),
        );
        p.arm(m, t + length + 0.2, hold, 10.0);
    }
    let taps = [
        sway(WRIST, 9.0),
        sway(knuckle(INDEX), 5.0).late(0.08),
        sway(knuckle(MIDDLE), 5.0).late(0.08),
    ];
    p.swing(m, 2.76, wave(4.6, 2.0, taps));
    p.at(3.36, |p| p.props.pencil.shown = false);
    p.shape(m, 3.36, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.back(m, 3.42, 7.5);
    p.back(o, 3.48, 8.0);
    4.25
}

/// When the wand of [`wave_wand`] taps. The last tap throws the stars.
pub const WAND_TAPS: [f64; 3] = [1.04, 1.46, 2.10];

/// A wand grows out of the fist, taps twice, and at the third tap stars jump out of it.
pub fn wave_wand(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.wand;
    p.arm(
        o,
        0.06,
        off(ASIDE_FOR_OTHER, [-22.0, -14.0, -6.0, 5.0]),
        7.0,
    );
    p.arm(
        m,
        0.0,
        off(hold, [0.0, -20.0, -8.0, 14.0, 0.0, 0.0, 8.0, 8.0]),
        8.5,
    );
    p.shape(m, 0.02, &p.shapes.curl, closing(13.0).fingers());
    p.digit(m, 0.12, THUMB, p.shapes.fist[THUMB], 13.0);
    p.at(0.42, move |p| p.props.wand.take(m));
    p.arm(
        m,
        0.42,
        off(hold, [0.0, 8.0, 6.0, 6.0, 0.0, 0.0, -4.0, 4.0]),
        (17.0, 0.58),
    );
    p.arm(m, 0.70, hold, 9.0);
    for (t, k) in WAND_TAPS.into_iter().zip([0.8, 0.8, 1.4]) {
        p.arm(
            m,
            t - 0.22,
            off(
                hold,
                [-6.0, 10.0 * k, -8.0, 34.0 * k, 0.0, 0.0, -6.0, 12.0 * k],
            ),
            (12.0, 0.9),
        );
        p.arm(
            m,
            t,
            off(
                hold,
                [6.0, -3.0 * k, 12.0, -28.0 * k, 0.0, 0.0, 6.0, -16.0 * k],
            ),
            (28.0, 0.58),
        );
        p.arm(
            m,
            t + 0.14,
            off(hold, [2.0, 2.0, 2.0, -4.0, 0.0, 0.0, 0.0, -2.0]),
            (12.0, 0.75),
        );
    }
    p.at(2.215, |p| p.props.wand.throw_stars(6));
    p.tremble(m, 2.215, 2.36, 0.8);
    p.arm(m, 2.44, hold, 7.5);
    p.at(3.02, |p| p.props.wand.shown = false);
    p.shape(m, 3.10, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 3.18, 7.5);
    p.back(o, 3.24, 8.0);
    4.0
}

/// A card appears between two fingers, shows its back and its front, and is thrown away.
pub fn show_card(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.card;
    let side = if m == RIGHT { 1.0 } else { -1.0 };
    p.arm(
        o,
        0.06,
        off(ASIDE_FOR_OTHER, [-24.0, -12.0, -6.0, 6.0]),
        7.0,
    );
    p.arm(
        m,
        0.0,
        off(hold, [6.0, -22.0, -10.0, 10.0, 0.0, 74.0, 10.0]),
        9.0,
    );
    p.shape(m, 0.02, &p.shapes.curl, closing(12.0).fingers().lag(0.012));
    p.digit(m, 0.08, THUMB, p.shapes.hold_card[THUMB], 12.0);
    p.arm(
        m,
        0.44,
        off(hold, [-2.0, 6.0, 6.0, -3.0, 0.0, -8.0, -4.0]),
        (17.0, 0.62),
    );
    p.shape(
        m,
        0.45,
        &p.shapes.hold_card,
        closing(26.0).fingers().lag(0.004).damping(0.6),
    );
    p.at(0.50, move |p| p.props.card.take(m));
    p.arm(m, 0.76, hold, 9.0);
    p.arm(
        m,
        1.24,
        off(hold, [2.0, 4.0, 0.0, 4.0, 0.0, -176.0]),
        (9.5, 0.92),
    );
    p.arm(m, 1.86, hold, (10.0, 0.9));
    p.arm(
        m,
        2.34,
        off(hold, [6.0, -10.0, -10.0, -26.0, 0.0, 10.0, 14.0, -14.0]),
        (11.0, 0.95),
    );
    p.arm(
        m,
        2.66,
        off(hold, [-10.0, 10.0, 12.0, 34.0, 0.0, -10.0, -12.0, 16.0]),
        (30.0, 0.55),
    );
    p.at(2.715, move |p| {
        p.props.card.toss(vec3(1.35 * side, 0.34, 0.1), 17.0 * side)
    });
    p.shape(
        m,
        2.74,
        &p.shapes.open,
        opening(20.0).lag(0.008).damping(0.6),
    );
    p.arm(
        m,
        2.96,
        off(hold, [-6.0, 2.0, 4.0, 14.0, 0.0, 0.0, -4.0, 6.0]),
        7.0,
    );
    p.shape(m, 3.16, &p.shapes.relaxed, opening(7.5).lag(0.035));
    p.back(m, 3.24, 7.5);
    p.back(o, 3.30, 8.0);
    4.05
}

/// Brings you a flower that opens in front of you. A petal falls; the hand looks at it for a
/// moment and quietly takes the flower away.
pub fn give_flower(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let up = p.style.pick(22.0, 16.0);
    let hold = off(p.arms.hold_flower, [-16.0, up]);
    p.arm(
        o,
        0.06,
        off(ASIDE_FOR_OTHER, [-30.0, -44.0, -10.0, 6.0]),
        7.0,
    );
    p.arm(
        m,
        0.0,
        off(hold, [8.0, -130.0 - up, -14.0, 14.0, 0.0, 10.0, 10.0]),
        (9.5, 1.0),
    );
    p.shape(m, 0.04, &p.shapes.hold_stem, closing(13.0).lag(0.01));
    p.at(0.42, move |p| p.props.flower.take(m, 1.0));
    p.arm(
        m,
        0.48,
        off(hold, [0.0, 10.0, 4.0, -3.0, 0.0, 0.0, -4.0]),
        (9.5, 0.72),
    );
    p.at(0.86, |p| p.props.flower.open = true);
    p.arm(m, 0.92, hold, 8.0);
    p.arm(
        m,
        1.30,
        off(hold, [16.0, 4.0, 46.0, -7.0, 6.0, 6.0, 8.0]),
        (9.0, 0.8),
    );
    p.arm(m, 1.72, off(hold, [12.0, 0.0, 40.0, -3.0, 4.0, 2.0]), 7.0);
    p.at(2.30, |p| p.props.flower.drop_petal(0usize));
    p.arm(
        m,
        2.52,
        off(hold, [12.0, 2.0, 34.0, 6.0, 0.0, -10.0, -6.0]),
        (10.0, 0.85),
    );
    p.arm(
        m,
        3.10,
        off(hold, [10.0, -6.0, 26.0, 3.0, 0.0, -4.0, 4.0]),
        6.0,
    );
    p.arm(
        m,
        3.66,
        off(hold, [8.0, -160.0 - up, -14.0, 14.0, 0.0, 10.0, 10.0]),
        (7.5, 1.0),
    );
    p.at(4.06, |p| p.props.flower.shown = false);
    p.shape(m, 4.10, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.back(m, 4.16, 7.5);
    p.back(o, 4.10, 8.0);
    5.0
}

/// Brings up a cup of tea with the little finger out, drinks twice and puts it back.
pub fn drink_tea(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let side = p.hands[m].mirror();
    let low = p.style.pick(165.0, 150.0);
    let (x, y) = p.style.pick((-46.0, 22.0), (-68.0, 14.0));
    let to = |p: &Puppet, at: [f32; 3], by: [f32; 4]| {
        let [lean, tip, turn, wrist] = by;
        let arm = off(p.arms.hold_cup, [0.0, 0.0, 0.0, lean, tip, turn, wrist]);
        let at = vec3(at[0], at[1], at[2]).sided(side) * 0.001;
        p.aim(m, &p.shapes.hold_cup, arm, at)
    };
    // The fingers that stick out. The last one of a toon glove is the ring and the little finger.
    let (first, own) = (p.style.pick(LITTLE, RING), &p.shapes.hold_cup);
    let stick = |p: &mut Puppet, t: f64, by: [f32; 4], pull: Pull| {
        for f in first..=LITTLE {
            p.digit(m, t, f, off(own[f], by), pull);
        }
    };
    let hold = to(p, [x, y, 18.0], [0.0, 0.0, 0.0, 0.0]);
    let aside = [p.style.pick(-46.0, -44.0), -20.0, -14.0, 8.0];
    p.arm(o, 0.06, off(ASIDE_FOR_OTHER, aside), 7.0);
    let arm = to(p, [x + 10.0, y - low, 4.0], [12.0, 0.0, 8.0, 8.0]);
    p.arm(m, 0.0, arm, (9.5, 1.0));
    p.shape(m, 0.04, &p.shapes.hold_cup, closing(13.0).lag(0.01));
    stick(p, 0.08, [38.0, 52.0, 30.0, -8.0], 13.0.into());
    p.at(0.42, move |p| p.props.tea.take(m));
    let arm = to(p, [x, y + 9.0, 20.0], [-4.0, 0.0, 0.0, -4.0]);
    p.arm(m, 0.50, arm, (9.0, 0.76));
    p.arm(m, 0.98, hold, 8.0);
    stick(p, 1.02, [-7.0, -3.0, -2.0, 3.0], (21.0, 0.5).into());
    stick(p, 1.40, [0.0; 4], 9.0.into());
    // The cup tips towards you, and the little finger goes even higher.
    let arm = to(p, [x + 1.0, y - 7.0, 10.0], [3.0, -5.0, 0.0, 4.0]);
    p.arm(m, 1.62, arm, 10.0);
    let arm = to(p, [x - 3.0, y + 24.0, 70.0], [-9.0, 25.0, 0.0, -6.0]);
    p.arm(m, 1.82, arm, (8.5, 0.86));
    stick(p, 1.86, [-10.0, -4.0, -3.0, 5.0], (12.0, 0.8).into());
    p.at(2.16, |p| p.props.tea.full = 0.66);
    let arm = to(p, [x - 3.0, y + 25.0, 72.0], [-11.0, 31.0, 0.0, -8.0]);
    p.arm(m, 2.34, arm, (11.0, 0.8));
    p.at(2.52, |p| p.props.tea.full = 0.50);
    let arm = to(p, [x - 3.0, y + 24.0, 70.0], [-9.0, 26.0, 0.0, -6.0]);
    p.arm(m, 2.60, arm, 10.0);
    let arm = to(p, [x, y + 4.0, 20.0], [2.0, -4.0, 0.0, 4.0]);
    p.arm(m, 3.0, arm, (8.0, 0.8));
    stick(p, 3.02, [0.0; 4], 9.0.into());
    p.arm(m, 3.40, hold, 7.5);
    let arm = to(p, [x + 8.0, y - low - 20.0, 4.0], [12.0, 0.0, 8.0, 8.0]);
    p.arm(m, 3.86, arm, (7.5, 1.0));
    p.at(4.30, |p| p.props.tea.shown = false);
    p.shape(m, 4.34, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.back(m, 4.40, 7.5);
    p.back(o, 4.34, 8.0);
    5.2
}

/// Paints a circle in the air with one stroke of a brush that runs dry on the way.
pub fn paint(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let side = p.hands[m].mirror();
    let ([cx, cy], radius) = p.style.pick(([-22.0, 4.0], 50.0), ([-24.0, 2.0], 47.0));
    let (start, length) = (1.06, 1.42);
    // The fingers that stick out. The last one of a toon glove is the ring and the little finger.
    let (first, own) = (p.style.pick(LITTLE, RING), &p.shapes.hold_brush);
    let stick = |p: &mut Puppet, t: f64, by: [f32; 4], pull: Pull| {
        for f in first..=LITTLE {
            p.digit(m, t, f, off(own[f], by), pull);
        }
    };
    let at = move |p: &Puppet, x: f32, y: f32, z: f32, by: [f32; 4]| {
        let [lean, tip, turn, wrist] = by;
        let arm = off(p.arms.hold_brush, [0.0, 0.0, 0.0, lean, tip, turn, wrist]);
        let point = p.props.brush.tip_in(&p.bones(&p.shapes.hold_brush, &arm));
        p.moved(m, arm, point, vec3(-x * side, y, z) * 0.001)
    };
    let round = move |p: &mut Puppet, u: f32, speed: f32, damping: f32| {
        let a = (62.0 + 338.0 * u).to_radians();
        let r = radius * (1.0 - 0.05 * u);
        let by = [
            9.0 * (a + 0.5).sin(),
            5.0 * a.cos(),
            7.0 * (a - 0.6).cos(),
            6.0 * a.sin(),
        ];
        let x = cx + a.cos() * r;
        let y = cy + a.sin() * r * 0.97;
        let arm = at(p, x, y, 34.0, by);
        p.hands[m].set_arm(arm, (speed, damping).into());
    };
    let aside = [p.style.pick(-50.0, -52.0), -8.0, -8.0, 4.0];
    p.arm(o, 0.05, off(ASIDE_FOR_OTHER, aside), 7.0);
    let first = at(
        p,
        cx + radius * 0.62 + 22.0,
        cy + radius + 16.0,
        22.0,
        [6.0, 0.0, 4.0, 6.0],
    );
    p.arm(
        m,
        0.0,
        off(first, [-6.0, -40.0, -10.0, 10.0, 0.0, 6.0, 8.0]),
        8.5,
    );
    p.shape(m, 0.03, &p.shapes.take_ready, opening(11.0).lag(0.02));
    p.shape(
        m,
        0.34,
        &p.shapes.hold_brush,
        closing(16.0).lag(0.008).damping(0.95),
    );
    stick(p, 0.36, [46.0, 50.0, 28.0, -8.0], 14.0.into());
    p.at(0.42, move |p| p.props.brush.take(m));
    stick(p, 0.56, [0.0; 4], (20.0, 0.5).into());
    p.arm(m, 0.46, first, (9.5, 0.86));
    // It draws back a little first and then goes round in one breath.
    p.at(start - 0.20, move |p| round(p, -0.03, 17.0, 0.95));
    p.at(start, move |p| {
        p.props.brush.paints = true;
        p.hands[m].steady = true;
    });
    p.tween(start, length, move |p, u| {
        let gone = if u < 0.16 { u * u / 0.32 } else { u - 0.08 };
        round(p, gone * 1.0869, 27.0, 1.0);
    });
    p.at(start + length, |p| p.props.brush.paints = false);
    let end = start + length;
    let arm = at(
        p,
        cx + radius + 22.0,
        cy + 40.0,
        26.0,
        [18.0, 0.0, 6.0, 12.0],
    );
    p.arm(m, end, arm, (13.0, 0.8));
    let arm = at(
        p,
        cx + radius + 16.0,
        cy + 22.0,
        20.0,
        [16.0, 0.0, 0.0, 4.0],
    );
    p.arm(m, end + 0.42, arm, (7.5, 0.9));
    stick(p, end + 0.30, [-8.0, -3.0, -2.0, 4.0], (13.0, 0.6).into());
    let arm = at(
        p,
        cx + radius + 18.0,
        cy + 27.0,
        20.0,
        [19.0, 0.0, 4.0, 6.0],
    );
    p.arm(m, end + 0.98, arm, 6.5);
    p.at(end + 1.34, |p| p.props.brush.wipe());
    p.at(end + 1.56, |p| p.props.brush.shown = false);
    p.shape(m, end + 1.58, &p.shapes.relaxed, opening(8.0).lag(0.03));
    p.back(m, end + 1.64, 7.5);
    p.back(o, end + 1.70, 8.0);
    end + 2.45
}

/// When the cigar of [`hold_cigar`] is tapped.
pub const ASH_FALLS: [f64; 2] = [2.66, 2.96];

/// Holds a cigar with smoke curling up from it, taps off the ash and takes its time.
pub fn hold_cigar(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.hold_cigar;
    let low = p.style.pick(165.0, 150.0);
    let index = |by: [f32; 3]| off(p.shapes.hold_cigar[INDEX], by);
    let aside = [p.style.pick(-30.0, -34.0), -8.0, -8.0, 4.0];
    p.arm(o, 0.06, off(ASIDE_FOR_OTHER, aside), 7.0);
    p.arm(
        m,
        0.0,
        off(hold, [-4.0, -low, -14.0, 12.0, 0.0, 10.0, 10.0]),
        (9.5, 1.0),
    );
    p.shape(m, 0.04, &p.shapes.hold_cigar, closing(13.0).lag(0.01));
    p.at(0.42, move |p| p.props.cigar.take(m));
    p.arm(
        m,
        0.50,
        off(hold, [0.0, 9.0, 6.0, -4.0, 0.0, -4.0, -4.0]),
        (9.0, 0.76),
    );
    p.arm(m, 0.98, hold, 7.5);
    p.at(0.90, |p| p.props.cigar.lit = true);
    p.arm(
        m,
        1.34,
        off(hold, [-3.0, 3.0, 6.0, 3.0, 0.0, 9.0, 3.0]),
        4.6,
    );
    p.arm(
        m,
        1.92,
        off(hold, [2.0, 6.0, 4.0, -4.0, 0.0, -7.0, -3.0]),
        5.2,
    );
    let down = off(hold, [10.0, -4.0, 14.0, -17.0, 0.0, -8.0, -6.0]);
    p.arm(m, 2.26, down, (9.5, 0.9));
    for (t, crumbs) in ASH_FALLS.into_iter().zip([8usize, 5usize]) {
        p.arm(
            m,
            t - 0.10,
            off(down, [0.0, 7.0, 0.0, 5.0, 0.0, 0.0, 6.0]),
            (17.0, 0.9),
        );
        p.digit(m, t - 0.10, INDEX, index([-9.0, -3.0, -2.0]), 18.0);
        p.arm(
            m,
            t,
            off(down, [0.0, -7.0, 0.0, -6.0, 0.0, 0.0, -9.0]),
            (34.0, 0.8),
        );
        p.digit(m, t, INDEX, index([3.0, 2.0, 1.0]), (34.0, 0.8));
        p.at(t + 0.05, move |p| p.props.cigar.tap(crumbs));
        p.arm(m, t + 0.13, down, (13.0, 0.7));
    }
    p.digit(m, 3.10, INDEX, p.shapes.hold_cigar[INDEX], 10.0);
    p.arm(
        m,
        3.20,
        off(hold, [-6.0, 6.0, 4.0, 7.0, 0.0, 10.0, 6.0]),
        (6.5, 0.88),
    );
    p.arm(m, 3.72, hold, 6.0);
    p.at(4.16, |p| p.props.cigar.lit = false);
    p.arm(
        m,
        4.20,
        off(hold, [-4.0, -low - 20.0, -14.0, 12.0, 0.0, 10.0, 10.0]),
        (7.0, 1.0),
    );
    p.at(4.66, |p| p.props.cigar.shown = false);
    p.shape(m, 4.70, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.back(m, 4.76, 7.5);
    p.back(o, 4.70, 8.0);
    5.6
}

/// When the carrot of [`eat_carrot`] is bitten.
pub const BITES: [f64; 3] = [1.32, 1.74, 2.14];

/// Holds a carrot like a cigar, has it bitten down to the leaves and throws them over its shoulder.
pub fn eat_carrot(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.hold_carrot;
    let side = p.hands[m].mirror();
    let low = p.style.pick(175.0, 160.0);
    let thick = p.style.pick(0.95, 1.15);
    let aside = [p.style.pick(-30.0, -34.0), -10.0, -8.0, 4.0];
    p.arm(o, 0.04, off(ASIDE_FOR_OTHER, aside), 7.0);
    p.hands[m].unwind(&hold);
    p.arm(
        m,
        0.0,
        off(hold, [-8.0, -low, -10.0, -8.0, 0.0, -6.0, -8.0]),
        (9.5, 1.0),
    );
    p.shape(m, 0.04, &p.shapes.hold_carrot, closing(13.0).lag(0.01));
    p.at(0.42, move |p| p.props.carrot.take(m));
    p.arm(
        m,
        0.50,
        off(hold, [0.0, 9.0, 4.0, 4.0, 0.0, 4.0, 4.0]),
        (9.0, 0.76),
    );
    p.arm(m, 0.96, hold, 8.0);
    for (t, eaten) in BITES.into_iter().zip([24.0, 46.0, 66.0]) {
        p.arm(
            m,
            t - 0.20,
            off(hold, [17.0, 5.0, 4.0, -6.0, 0.0, -4.0, -4.0]),
            (15.0, 0.95),
        );
        p.at(t, move |p| {
            if let Some((at, ahead)) = p.props.carrot.bite(eaten) {
                let turn = (-ahead.y).atan2(-ahead.x).to_degrees();
                let rays = [turn - 62.0, turn, turn + 62.0];
                let spark = Spark::new(at, &rays, 0.018, 0.020).width(thick).lasts(0.15);
                p.props.sparks.hit(spark);
            }
        });
        p.arm(
            m,
            t + 0.01,
            off(hold, [-9.0, -3.0, 0.0, 6.0, 0.0, 3.0, 5.0]),
            (27.0, 0.66),
        );
        p.arm(m, t + 0.24, hold, 9.0);
    }
    p.arm(
        m,
        2.50,
        off(hold, [2.0, 3.0, 4.0, -3.0, 0.0, 10.0, 2.0]),
        7.0,
    );
    p.arm(
        m,
        2.84,
        off(hold, [12.0, -8.0, 6.0, -18.0, 0.0, 0.0, -12.0]),
        (15.0, 1.0),
    );
    p.arm(
        m,
        3.02,
        off(hold, [-10.0, 12.0, -4.0, 22.0, 0.0, 0.0, 18.0]),
        (27.0, 0.7),
    );
    p.at(3.08, move |p| {
        p.props
            .carrot
            .toss(vec3(-0.42 * side, 0.62, -0.10), 11.0 * side);
        for (f, d) in p.shapes.throw_carrot.into_iter().enumerate() {
            p.hands[m].set_digit(f, d, (24.0, 0.62).into());
        }
    });
    p.arm(
        m,
        3.36,
        off(hold, [-6.0, 4.0, 0.0, 12.0, 0.0, 0.0, 6.0]),
        8.0,
    );
    p.shape(m, 3.72, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.unwind_to_rest(m, 3.77);
    p.back(m, 3.78, 7.5);
    p.back(o, 3.82, 8.0);
    4.6
}

/// Carries in a jug with three flowers that nod, and holds it out to you.
pub fn carry_vase(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.arms.hold_vase;
    let low = p.style.pick(230.0, 215.0);
    let petal = if m == RIGHT { 1usize } else { 4usize };
    let aside = [p.style.pick(-42.0, -44.0), -8.0, -8.0, 4.0];
    p.arm(o, 0.06, off(ASIDE_FOR_OTHER, aside), 7.0);
    p.arm(
        m,
        0.0,
        off(hold, [6.0, -low, -10.0, 12.0, 0.0, 6.0, 8.0]),
        (9.5, 1.0),
    );
    p.shape(m, 0.04, &p.shapes.handle, closing(13.0).lag(0.008));
    p.at(0.46, move |p| p.props.vase.take(m));
    p.arm(
        m,
        0.54,
        off(hold, [0.0, 10.0, 4.0, -4.0, 0.0, 0.0, -4.0]),
        (8.6, 0.76),
    );
    p.arm(m, 1.06, hold, 7.0);
    p.arm(
        m,
        1.60,
        off(hold, [-2.0, -6.0, -6.0, 5.0, -3.0, 0.0, 4.0]),
        7.0,
    );
    p.arm(
        m,
        1.86,
        off(hold, [4.0, 6.0, 44.0, -7.0, 7.0, 2.0, -4.0]),
        (6.6, 0.8),
    );
    p.at(2.10, move |p| p.props.vase.drop_petal(0usize, petal));
    p.arm(
        m,
        2.50,
        off(hold, [4.0, 5.0, 40.0, 5.0, 6.0, 0.0, 3.0]),
        (7.0, 0.8),
    );
    p.arm(
        m,
        2.84,
        off(hold, [4.0, 5.0, 40.0, -4.0, 6.0, 0.0, -2.0]),
        (7.0, 0.8),
    );
    p.arm(m, 3.24, hold, 6.0);
    p.arm(
        m,
        3.78,
        off(hold, [6.0, -low - 24.0, -10.0, 12.0, 0.0, 6.0, 8.0]),
        (7.0, 1.0),
    );
    p.at(4.32, |p| p.props.vase.shown = false);
    p.shape(m, 4.36, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.back(m, 4.42, 7.5);
    p.back(o, 4.36, 8.0);
    5.3
}

/// He loves me, he loves me not: the left hand holds a flower and the right one plucks its petals
/// and throws them away. It thinks twice about the last one.
pub fn pluck_petals(p: &mut Puppet) -> f64 {
    p.both_busy();
    let (a, b) = (LEFT, RIGHT);
    let up = p.style.pick(20.0, 14.0);
    let hold = off(p.arms.hold_flower, [-24.0, up - 4.0]);
    p.arm(
        a,
        0.0,
        off(hold, [6.0, -130.0 - up, -14.0, 12.0, 0.0, 10.0, 10.0]),
        (9.5, 1.0),
    );
    p.shape(a, 0.04, &p.shapes.hold_stem, closing(13.0).lag(0.01));
    p.at(0.40, move |p| p.props.flower.take(a, 0.74));
    p.arm(
        a,
        0.46,
        off(hold, [0.0, 8.0, 4.0, -3.0, 0.0, 0.0, -4.0]),
        (9.5, 0.74),
    );
    p.at(0.84, |p| p.props.flower.open = true);
    p.arm(a, 0.92, hold, 8.0);
    p.steady(a, 1.0);
    p.steady(b, 1.0);
    p.arm(
        b,
        0.04,
        off(ASIDE_FOR_OTHER, [-26.0, 6.0, 0.0, -34.0, 0.0, 14.0]),
        6.0,
    );
    p.shape(b, 0.10, &p.shapes.pluck_ready, closing(8.0));
    let mut t = 1.14;
    for (petal, waits, rises) in [(4usize, 0.0, 0.5), (5usize, 0.0, 1.0), (3usize, 0.42, -0.4)] {
        t = pluck_one(p, petal, t, waits, rises);
    }
    p.arm(a, t - 0.62, off(hold, [6.0, 6.0, 6.0, 5.0, 4.0, 14.0]), 6.0);
    p.shape(b, t - 0.06, &p.shapes.relaxed, opening(7.0).lag(0.03));
    p.back(b, t, 7.0);
    p.arm(
        a,
        t + 0.62,
        off(hold, [6.0, -150.0 - up, -14.0, 12.0, 0.0, 10.0, 10.0]),
        (7.5, 1.0),
    );
    p.at(t + 1.04, |p| p.props.flower.shown = false);
    p.shape(a, t + 1.06, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.back(a, t + 1.12, 7.5);
    t + 1.95
}

/// The right hand plucks a petal from `t` on, waits before it pulls and says when it is ready for
/// the next one.
fn pluck_one(p: &mut Puppet, petal: usize, t: f64, waits: f64, rises: f32) -> f64 {
    let h = RIGHT;
    // Where the arm is when the hand is this far from the edge of the petal, in millimetres.
    let to = move |p: &Puppet, by: [f32; 3]| {
        let edge = p.props.flower.petal_edge(petal);
        off(
            p.aim(h, &p.shapes.pluck, p.arms.pluck, edge),
            [-by[0], by[1], by[2]],
        )
    };
    let put = move |p: &mut Puppet, t: f64, by: [f32; 3], speed: f32, damping: f32| {
        p.at(t, move |p| {
            let arm = to(p, by);
            p.hands[h].set_arm(arm, (speed, damping).into());
        });
    };
    put(p, t, [26.0, 2.0, 10.0], 10.5, 0.92);
    p.shape(h, t, &p.shapes.pluck_ready, closing(12.0).lag(0.008));
    put(p, t + 0.30, [0.0, 0.0, 0.0], 13.0, 1.0);
    p.shape(
        h,
        t + 0.38,
        &p.shapes.pluck,
        closing(18.0).lag(0.003).damping(1.0),
    );
    let pull = t + 0.60 + waits;
    p.at(pull - 0.06, move |p| {
        p.props.flower.pull = vec3(0.010, rises * 0.006, 0.002)
    });
    put(p, pull - 0.06, [11.0, rises * 6.0, 0.0], 16.0, 1.0);
    p.at(pull + 0.07, move |p| {
        let arm = to(p, [50.0, rises * 10.0 - 4.0, 16.0]);
        p.props.flower.pluck(petal, h);
        p.hands[h].set_arm(arm, (19.0, 0.72).into());
    });
    p.at(pull + 0.46, move |p| {
        p.props.flower.let_go();
        let hand = &mut p.hands[h];
        hand.set_digit(INDEX, p.shapes.pluck_ready[INDEX], (26.0, 0.7).into());
        hand.set_digit(THUMB, p.shapes.pluck_ready[THUMB], (26.0, 0.7).into());
        let arm = off(hand.arm_goal(), [-7.0, 2.0, 0.0, 12.0, 0.0, 0.0, 8.0]);
        hand.set_arm(arm, (15.0, 0.7).into());
    });
    pull + 0.72
}
