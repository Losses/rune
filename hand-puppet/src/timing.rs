//! Bends the time of an act so that its accents fall on beats.

use crate::acts::Accent;

/// How many seconds of an act may pass in a second of the music.
const SLOWEST: f64 = 0.70;
const FASTEST: f64 = 1.45;
/// What it costs to put an accent between two beats, to leave one out, and to be twice as fast.
const BETWEEN: f64 = 0.40;
const LEFT_OUT: f64 = 0.80;
const HURRY: f64 = 0.45;

/// A beat, on the clock of the music, at which the act has to be at a time of its own.
type Knot = (f64, f64);

/// Goes from the clock of the beats to the time of an act.
#[derive(Clone, Debug)]
pub struct Course {
    /// In their order. There is always one.
    knots: Vec<Knot>,
    /// How many seconds a beat has before the first and after the last knot.
    beat: f64,
}

impl Course {
    /// An act with these accents. The one at `first` falls on the beat 0 and the others on beats
    /// or half beats, as far as that does not make it too fast or too slow.
    pub fn bent(accents: &[Accent], first: f64, beat: f64) -> Self {
        let from = |way: f64| -> Vec<Accent> {
            let mut others: Vec<Accent> = accents
                .iter()
                .map(|a| ((a.0 - first) * way, a.1))
                .filter(|a| a.0 > 0.0)
                .collect();
            others.sort_by(|a, b| a.0.total_cmp(&b.0));
            others
        };
        let before = chain(&from(-1.0), beat);
        let after = chain(&from(1.0), beat);
        let mut knots: Vec<Knot> = before.iter().rev().map(|k| (-k.0, first - k.1)).collect();
        knots.push((0.0, first));
        knots.extend(after.iter().map(|k| (k.0, first + k.1)));
        Self { knots, beat }
    }

    /// The same so many beats later.
    pub fn later(mut self, beats: f64) -> Self {
        self.knots.iter_mut().for_each(|k| k.0 += beats);
        self
    }

    /// When the act is at `time`.
    pub fn clock_at(&self, time: f64) -> f64 {
        let i = self.knots.partition_point(|k| k.1 <= time);
        let (clock, there) = self.knots[i.saturating_sub(1)];
        clock + (time - there) / self.pace(i)
    }

    /// Where the act is on the beat `clock`, and how many of its seconds a beat has there.
    pub fn at(&self, clock: f64) -> (f64, f64) {
        let i = self.knots.partition_point(|k| k.0 <= clock);
        let (from, time) = self.knots[i.saturating_sub(1)];
        let pace = self.pace(i);
        (time + (clock - from) * pace, pace)
    }

    /// The seconds of a beat before knot `i`.
    fn pace(&self, i: usize) -> f64 {
        match i.checked_sub(1).and_then(|p| self.knots.get(p..=i)) {
            Some([a, b]) => (b.1 - a.1) / (b.0 - a.0),
            _ => self.beat,
        }
    }
}

/// The best way to an accent: what it costs, where it is, and the one before it.
#[derive(Clone, Copy)]
struct Step {
    cost: f64,
    halves: usize,
    accent: usize,
    before: Option<usize>,
}

/// Puts accents, which are given by their distance from a beat in seconds, on the beats and half
/// beats after it. Returns the distance in beats and in seconds of those that got one.
fn chain(accents: &[Accent], beat: f64) -> Vec<Knot> {
    let half = beat * 0.5;
    // Everything that is left out until `i` or after it.
    let left_out =
        |from: usize, to: usize| -> f64 { accents[from..to].iter().map(|a| a.1 * LEFT_OUT).sum() };
    let mut steps: Vec<Step> = Vec::new();
    for (i, &(at, strong)) in accents.iter().enumerate() {
        let known = steps.len();
        let slowest = (at / SLOWEST / half).floor() as usize;
        for halves in 1..=slowest {
            let on_beat = if halves % 2 == 0 { 0.0 } else { BETWEEN };
            let reach = |from: usize, time: f64, cost: f64, next: usize| {
                let music = halves.checked_sub(from).filter(|n| *n > 0)? as f64 * half;
                let pace = (at - time) / music;
                (SLOWEST..=FASTEST).contains(&pace).then(|| {
                    cost + left_out(next, i) + strong * on_beat + HURRY * pace.log2().abs()
                })
            };
            let direct = reach(0, 0.0, 0.0, 0).map(|cost| (cost, None));
            let over = (0..known).filter_map(|s| {
                let step = steps[s];
                let time = accents[step.accent].0;
                reach(step.halves, time, step.cost, step.accent + 1).map(|cost| (cost, Some(s)))
            });
            if let Some((cost, before)) = direct
                .into_iter()
                .chain(over)
                .min_by(|a, b| a.0.total_cmp(&b.0))
            {
                steps.push(Step {
                    cost,
                    halves,
                    accent: i,
                    before,
                });
            }
        }
    }
    let nothing = left_out(0, accents.len());
    let total = |s: &Step| s.cost + left_out(s.accent + 1, accents.len());
    let mut last = (0..steps.len())
        .min_by(|a, b| total(&steps[*a]).total_cmp(&total(&steps[*b])))
        .filter(|s| total(&steps[*s]) < nothing);
    let mut knots = Vec::new();
    while let Some(s) = last {
        let step = steps[s];
        knots.push((step.halves as f64 * 0.5, accents[step.accent].0));
        last = step.before;
    }
    knots.reverse();
    knots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_come_onto_beats_when_they_are_near_them() {
        let accents = [(0.5, 1.0), (0.95, 1.0), (1.4, 1.0)];
        let course = Course::bent(&accents, 0.5, 0.5);
        for (i, (time, _)) in accents.into_iter().enumerate() {
            assert!((course.clock_at(time) - i as f64).abs() < 1e-9);
            assert!((course.at(i as f64).0 - time).abs() < 1e-9);
        }
    }

    #[test]
    fn no_act_gets_too_fast_or_too_slow_or_goes_back() {
        for tempo in [60.0, 87.0, 128.0, 174.0, 240.0] {
            let beat = 60.0 / tempo;
            let accents: Vec<Accent> = (1..14).map(|i| (f64::from(i) * 0.13, 0.7)).collect();
            let course = Course::bent(&accents, 0.52, beat).later(8.0);
            let mut last = course.at(0.0).0;
            for i in 1..2000 {
                let clock = f64::from(i) * 0.01;
                let (time, pace) = course.at(clock);
                assert!(time > last);
                last = time;
                let speed = pace / beat;
                assert!((SLOWEST - 1e-9..=FASTEST + 1e-9).contains(&speed));
                assert!((course.clock_at(time) - clock).abs() < 1e-6);
            }
        }
    }
}
