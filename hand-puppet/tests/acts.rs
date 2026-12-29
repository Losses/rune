//! Every act from its beginning to its end.

use std::thread;

use hand_puppet::acts::{Act, book};
use hand_puppet::deco::Decoration;
use hand_puppet::puppet::Puppet;
use hand_puppet::style::Style;
use hand_puppet::view::{View, Window};

const DT: f64 = 1.0 / 60.0;

fn all_acts() -> impl Iterator<Item = Act> {
    let poses = (0..book::POSES as u8).map(Act::Book);
    Act::GESTURES.iter().copied().chain(poses)
}

/// Every act with every glove.
fn all_shows() -> impl Iterator<Item = (Style, Act)> {
    Style::ALL
        .into_iter()
        .flat_map(|style| all_acts().map(move |act| (style, act)))
}

fn run(p: &mut Puppet, seconds: f64) {
    for _ in 0..(seconds / DT).ceil() as usize {
        p.advance(DT);
    }
}

#[test]
fn every_act_moves_the_hand_and_ends_at_rest() {
    for (style, act) in all_shows() {
        let mut p = Puppet::new(style);
        p.stay_alone();
        run(&mut p, 1.0);
        let lead = p.lead;
        let rest = *p.rest(lead);
        let length = p.play(act);
        assert!((0.5..20.0).contains(&length), "{} {length}", act.name());
        assert!(act.hits().iter().all(|&h| h > 0.0 && h < length));
        let mut moved = 0.0f32;
        let mut t = 0.0;
        while t < length {
            p.advance(DT);
            t += DT;
            for hand in &p.hands {
                assert!(hand.arm().iter().all(|v| v.is_finite()), "{}", act.name());
            }
            let arm = p.hands[lead].arm();
            let far = arm.iter().zip(rest).map(|(a, b)| (a - b).abs());
            moved = moved.max(far.fold(0.0, f32::max));
        }
        assert!(moved > 4.0, "{style:?} {} moves only {moved}", act.name());
        // A pose of the book is held until something else comes.
        if matches!(act, Act::Book(_)) {
            continue;
        }
        run(&mut p, 2.5);
        for (a, b) in p.hands[lead].arm().iter().zip(rest) {
            assert!(
                (a - b).abs() < 6.0,
                "{style:?} {} ends at {a} for {b}",
                act.name()
            );
        }
    }
}

#[test]
fn numbers_and_names_stand_for_one_act_each() {
    let mut names = Vec::new();
    for act in all_acts() {
        assert_eq!(Act::from_number(act.number()), Some(act));
        names.push(act.name());
    }
    names.sort();
    let count = names.len();
    names.dedup();
    assert_eq!(names.len(), count);
    assert_eq!(Act::from_number(Act::GESTURES.len() as u32), None);
}

#[test]
fn a_stroll_stays_in_its_leeway_and_comes_back() {
    let ways = [([0.6, 0.1], -1.0), ([0.05, 0.25], 1.0)];
    for (style, (leeway, sign)) in Style::ALL
        .into_iter()
        .flat_map(|style| ways.map(|way| (style, way)))
    {
        let mut p = Puppet::new(style);
        p.stay_alone();
        p.leeway = leeway;
        let length = p.play(Act::Stroll);
        let mut farthest = 0.0f32;
        for _ in 0..(length / DT) as usize {
            p.advance(DT);
            assert!(p.travel >= -leeway[0] - 1e-3 && p.travel <= leeway[1] + 1e-3);
            farthest = farthest.max(p.travel * sign);
        }
        assert!(farthest > 0.2, "{farthest}");
        assert!(p.travel.abs() < 1e-3, "{}", p.travel);
    }
}

/// The largest change of the speed of the hand while `act` is on, in millimetres a frame, or in the
/// half second after it was broken off. `None` is for an act that was over before that.
fn jolt(act: Act, broken_off: Option<f64>) -> Option<f32> {
    let mut p = Puppet::new(Style::Toon);
    p.stay_alone();
    p.leeway = [0.4; 2];
    run(&mut p, 0.5);
    let took = p.play(act);
    run(&mut p, broken_off.unwrap_or(0.0));
    p.playing()?;
    let seconds = if broken_off.is_some() { 0.5 } else { took };
    let mut seen = Vec::new();
    for frame in 0..(seconds / DT) as usize {
        if broken_off.is_some() && frame == 2 {
            p.calm();
        }
        p.advance(DT);
        let palm = p.hands[p.lead].bones.palm();
        let tips = palm.at - palm.z * 0.1;
        seen.push([palm.at.x, palm.at.y, tips.x, tips.y].map(|v| v * 1000.0));
    }
    let of = |w: &[[f32; 4]]| {
        let along = |k: usize| (w[2][k] - 2.0 * w[1][k] + w[0][k]).abs();
        (0..4).map(along).fold(0.0, f32::max)
    };
    Some(seen.windows(3).map(of).fold(0.0, f32::max))
}

#[test]
fn an_act_that_is_broken_off_does_not_jerk() {
    let alone = Act::GESTURES.iter().filter(|act| !act.takes_both());
    thread::scope(|s| {
        for &act in alone {
            s.spawn(move || {
                // Some acts strike, and to break them off is no harder than that.
                let own = jolt(act, None).unwrap().max(5.0);
                let mut after = 0.05;
                while let Some(jolt) = jolt(act, Some(after)) {
                    assert!(jolt < own * 1.25, "{act:?}: {jolt} mm after {after} s");
                    after += 0.4;
                }
            });
        }
    });
}

#[test]
fn the_partner_only_shows_itself_in_duets() {
    let window = Window {
        width: 220,
        height: 170,
        middle: [0.0, 0.017],
        half_height: 0.149,
    };
    let acts = [(Act::Clap, true), (Act::Snap, false)];
    for (style, (act, both)) in Style::ALL
        .into_iter()
        .flat_map(|style| acts.map(|act| (style, act)))
    {
        let mut view = View::new(style);
        let mut p = Puppet::new(style);
        p.stay_alone();
        p.play(act);
        run(&mut p, 1.0);
        let picture = view.draw(&p, &window);
        // Two hands cover much more of the picture than one.
        let covered = picture.pixels().iter().filter(|q| q[3] == 255).count();
        let most = style.pick(5200, 7600);
        assert_eq!(
            covered > most,
            both,
            "{style:?} {} covers {covered}",
            act.name()
        );
    }
}

/// Every act is drawn several times, and the decorations, the sizes and the gloves take turns.
#[test]
fn every_act_can_be_drawn_with_every_decoration() {
    let shows: Vec<(Style, Act)> = all_shows().collect();
    let threads = thread::available_parallelism().map_or(1, usize::from);
    thread::scope(|scope| {
        for first in 0..threads {
            let shows = &shows;
            scope.spawn(move || {
                for (i, &(style, act)) in shows.iter().enumerate().skip(first).step_by(threads) {
                    draw_decorated(i, style, act);
                }
            });
        }
    });
}

fn draw_decorated(i: usize, style: Style, act: Act) {
    let mut p = Puppet::new(style);
    if i.is_multiple_of(2) {
        p.stay_alone();
    }
    for h in 0..2 {
        let decoration = Decoration::ALL[(i + h) % Decoration::ALL.len()];
        p.decorations.wear(h, decoration);
    }
    let length = p.play(act);
    let scale = 1 + i % 3;
    let window = Window {
        width: 340 * scale,
        height: 236 * scale,
        middle: [0.0, 0.013],
        half_height: 0.155,
    };
    let mut view = View::new(style);
    for _ in 0..8 {
        run(&mut p, length / 8.0);
        view.draw(&p, &window);
    }
}

/// How many pixels differ clearly.
fn difference(a: &[[u8; 4]], b: &[[u8; 4]]) -> usize {
    let differs =
        |(p, q): &(&[u8; 4], &[u8; 4])| p.iter().zip(*q).any(|(a, b)| a.abs_diff(*b) > 60);
    a.iter().zip(b).filter(differs).count()
}

#[test]
fn every_decoration_is_seen_on_both_gloves() {
    let window = Window {
        width: 340,
        height: 236,
        middle: [0.0, 0.013],
        half_height: 0.155,
    };
    for style in Style::ALL {
        let pictures = Decoration::ALL.map(|decoration| {
            let mut p = Puppet::new(style);
            p.stay_alone();
            p.decorations.wear(p.lead, decoration);
            let length = p.play(Act::Halt);
            run(&mut p, length * 0.5);
            View::new(style).draw(&p, &window).pixels().to_vec()
        });
        for (i, a) in pictures.iter().enumerate() {
            for (k, b) in pictures.iter().enumerate().skip(i + 1) {
                let far = difference(a, b);
                let [one, other] = [i, k].map(|i| Decoration::ALL[i]);
                assert!(far > 80, "{style:?} {one:?} and {other:?}: {far}");
            }
        }
    }
}

#[test]
fn the_filled_part_has_all_that_is_seen_and_not_much_more() {
    let window = Window {
        width: 340,
        height: 236,
        middle: [0.0, 0.013],
        half_height: 0.155,
    };
    let solid = |row: &[[u8; 4]]| row.iter().filter(|p| p[3] != 0).count();
    for style in Style::ALL {
        let mut view = View::new(style);
        for act in [Act::Rock, Act::Stroll, Act::Conduct] {
            let mut p = Puppet::new(style);
            p.play(act);
            for _ in 0..12 {
                run(&mut p, 0.15);
                let picture = view.draw(&p, &window);
                let part = picture.filled();
                let rows: Vec<_> = picture.rows(part).collect();
                assert_eq!(rows.len(), part.height);
                let seen: usize = rows.iter().map(|row| solid(row)).sum();
                assert_eq!(seen, solid(picture.pixels()), "{}", act.name());
                // It is only as much larger as the rounding makes it.
                let used = |line: &dyn Fn(usize) -> bool, size: usize| {
                    let first = (0..size).position(line).unwrap_or(size);
                    let last = (0..size).rposition(line).unwrap_or(0);
                    last + 32 >= first + size
                };
                assert!(used(&|y| solid(rows[y]) > 0, part.height));
                let column = |x: usize| rows.iter().any(|row| row[x][3] != 0);
                assert!(used(&column, part.width));
            }
        }
    }
}
