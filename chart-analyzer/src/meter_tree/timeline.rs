//! Time the primary actions at the grid slots selected by the accent tree.
//! Bar and group lengths are slot counts; times come from the measured grid.

use super::{Point, form::Description};
use serde::{Deserialize, Serialize};

/// What the analysis could establish about a passage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MeterState {
    /// A repeating bar or phrase.
    Meter,
    /// A pulse with changing or unresolved bar lengths.
    Shifting,
    /// No reliable pulse.
    #[default]
    Free,
}

/// One node in the pre-order traversal of a repeating phrase.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeterGroup {
    /// First slot relative to the phrase downbeat.
    pub offset: usize,
    /// Number of grid slots in this group.
    pub length: usize,
    /// Zero for a bar, increasing at each subdivision.
    pub depth: usize,
}

/// Inferred organization of a contiguous interval of the song.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MeterSpan {
    /// Inclusive start in song seconds.
    pub t0: f64,
    /// Exclusive end in song seconds.
    pub t1: f64,
    /// Meter, changing bars or no pulse.
    pub state: MeterState,
    /// Score label for display.
    pub tree: String,
    /// Slots in the repeating phrase, or zero without a fixed cycle.
    pub cycle_eighths: usize,
    /// Slots in a bar, or zero without a fixed bar length.
    pub fundamental_eighths: usize,
    /// Subdivisions per regular beat (zero without a pulse).
    pub slots_per_beat: usize,
    /// Index of the first phrase downbeat on this span's grid.
    pub phase: usize,
    /// Bars and their subdivisions in one complete cycle.
    pub groups: Vec<MeterGroup>,
    /// Separate runs of observed downbeats, indexed on this span's grid.
    pub shifting: Vec<Vec<usize>>,
}

/// One primary motion interval; unequal groups can share a tempo but differ in duration.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeterAction {
    /// Start of the action in song seconds.
    pub t: f64,
    /// Exclusive end, clipped at the next span.
    pub end: f64,
    /// Bar number in the song. A pickup precedes bar zero.
    pub bar: i64,
    /// Zero-based group position in this bar.
    pub pos: usize,
    /// Number of actions in this bar, zero for a pulse without a known bar.
    pub beats_per_bar: usize,
    /// Downbeats are strongest; intervening accents depend on the local signal.
    pub strength: f64,
    /// Local pulse clarity from zero to one.
    pub confidence: f64,
    /// Mean group tempo over the bar in actions per minute.
    pub bpm: f64,
}

/// Time-ordered score and its performance on the measured audio grid.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MeterTimeline {
    /// Consecutive meter intervals, including unpulsed passages.
    pub spans: Vec<MeterSpan>,
    /// Group starts across the whole song, absent during free passages.
    pub actions: Vec<MeterAction>,
}

impl MeterTimeline {
    pub(super) fn push(
        &mut self,
        t0: f64,
        t1: f64,
        points: &[Point],
        desc: Description,
        cycle: usize,
        state: MeterState,
    ) {
        let unit = if desc.compound { 3 } else { 2 };
        let mut grid = Grid {
            points,
            unit,
            end: t1,
            actions: &mut self.actions,
        };
        if points.len() >= 2 {
            match state {
                MeterState::Free => {}
                MeterState::Meter => {
                    // The first grid slot can fall anywhere inside the folded cycle.
                    // Include the preceding cycle's tail, keeping its true positions.
                    let mut start = desc.phase as isize - cycle as isize;
                    while start < points.len() as isize {
                        for offset in (0..cycle).step_by(desc.length) {
                            grid.bar(start + offset as isize, desc.length, offset, &desc.groups);
                        }
                        start += cycle as isize;
                    }
                }
                MeterState::Shifting => {
                    let mut from = 0;
                    for run in &desc.shifting {
                        grid.pulse(from, run[0]);
                        for pair in run.windows(2) {
                            let bar = &points[pair[0]..pair[1]];
                            let groups = super::form::local_groups(bar);
                            grid.bar(pair[0] as isize, bar.len(), 0, &groups);
                        }
                        from = run[run.len() - 1];
                    }
                    grid.pulse(from, points.len());
                }
            }
        }
        self.spans.push(MeterSpan {
            t0,
            t1,
            state,
            tree: desc.tree,
            cycle_eighths: cycle,
            fundamental_eighths: desc.length,
            slots_per_beat: if state == MeterState::Free { 0 } else { unit },
            phase: desc.phase,
            groups: desc.groups,
            shifting: desc.shifting,
        });
    }
}

struct Grid<'a> {
    points: &'a [Point],
    unit: usize,
    end: f64,
    actions: &'a mut Vec<MeterAction>,
}

impl Grid<'_> {
    fn time(&self, slot: usize) -> f64 {
        self.points.get(slot).map_or(self.end, |p| p.t)
    }

    /// Measure tempo from actual slot intervals. A track's trailing audio can
    /// end arbitrarily soon after the last slot and is not a timing sample.
    fn slot_duration(&self, a: usize, b: usize) -> f64 {
        let b = b.min(self.points.len() - 1);
        let a = a.min(b - 1);
        (self.points[b].t - self.points[a].t) / (b - a) as f64
    }

    fn last_bar(&self) -> i64 {
        self.actions.last().map_or(-1, |a| a.bar)
    }

    fn bar(&mut self, start: isize, length: usize, offset: usize, groups: &[MeterGroup]) {
        let stop = start + length as isize;
        if stop <= 0 || start >= self.points.len() as isize {
            return;
        }
        let mut heads: Vec<_> = groups
            .iter()
            .filter(|g| g.offset >= offset && g.offset < offset + length)
            .map(|g| g.offset - offset)
            .collect();
        heads.dedup();
        // An ordinary beat remains a beat even with a syncopated pattern above it.
        // In an asymmetric bar the groups themselves set the motion intervals.
        let regular = length.is_multiple_of(self.unit)
            && (length == 8 || heads.iter().all(|h| h.is_multiple_of(self.unit)));
        if regular || heads.len() < 2 {
            heads = (0..length).step_by(self.unit).collect();
            if length - heads[heads.len() - 1] == 1 {
                heads.pop();
            }
        }
        let a = start.max(0) as usize;
        let b = self.points.len().min(stop as usize);
        let bpm = 60.0 * heads.len() as f64 / (length as f64 * self.slot_duration(a, b));
        for (pos, &slot) in heads.iter().enumerate() {
            let i = start + slot as isize;
            if i < 0 || i >= b as isize {
                continue;
            }
            let p = &self.points[i as usize];
            let next = heads.get(pos + 1).copied().unwrap_or(length);
            let end = self.time((start + next as isize) as usize);
            if end <= p.t {
                continue;
            }
            let depth = groups
                .iter()
                .find(|g| g.offset == offset + slot)
                .map(|g| g.depth);
            let strength = if pos == 0 {
                1.0
            } else {
                let accent = depth.map_or(0.0, |d| 0.2 / d as f64);
                0.5 + accent + 0.2 * (p.odf / 3.0).clamp(0.0, 1.0)
            };
            self.actions.push(MeterAction {
                t: p.t,
                end,
                bar: self.last_bar() + i64::from(pos == 0),
                pos,
                beats_per_bar: heads.len(),
                strength,
                confidence: p.confidence,
                bpm,
            });
        }
    }

    /// Without reliable bar anchors follow the strongest pulse phase only.
    fn pulse(&mut self, start: usize, end: usize) {
        let phase = (start..end.min(start + self.unit)).max_by(|&a, &b| {
            let score = |i| {
                self.points[i..end]
                    .iter()
                    .step_by(self.unit)
                    .map(|p| p.kick + p.snare)
                    .sum::<f64>()
            };
            score(a).total_cmp(&score(b))
        });
        let Some(first) = phase else { return };
        for i in (first..end).step_by(self.unit) {
            let p = &self.points[i];
            let stop = (i + self.unit).min(end);
            let until = self.time(stop);
            if until <= p.t {
                continue;
            }
            self.actions.push(MeterAction {
                t: p.t,
                end: until,
                bar: self.last_bar(),
                pos: 0,
                beats_per_bar: 0,
                strength: 0.5 + 0.3 * (p.odf / 3.0).clamp(0.0, 1.0),
                confidence: p.confidence,
                bpm: 60.0 / (self.slot_duration(i, stop) * self.unit as f64),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meter_tree::form::describe;

    fn pattern(accent: &[f64], phase: usize) -> Vec<Point> {
        (0..accent.len() * 4)
            .map(|i| {
                let kick = accent[(i + phase) % accent.len()];
                Point {
                    t: i as f64 * 0.25,
                    kick,
                    snare: 0.0,
                    hat: 0.0,
                    odf: kick,
                    hchg: 0.0,
                    loud: 1.0,
                    chroma: [0.0; 12],
                    pulsed: true,
                    confidence: 0.95,
                }
            })
            .collect()
    }

    #[test]
    fn grouped_seven_follows_measured_slots_and_respects_the_pickup() {
        let mut points = pattern(&[1.0, 0.0, 0.6, 0.0, 0.6, 0.0, 0.0], 4);
        points[5].t += 0.03;
        let desc = describe(&points, 7, 7, false);
        let mut timeline = MeterTimeline::default();
        timeline.push(0.0, 7.0, &points, desc, 7, MeterState::Meter);
        let actions = &timeline.actions;
        assert_eq!((actions[0].bar, actions[0].pos), (-1, 2));
        let bar = &actions[1..4];
        assert_eq!(
            bar.iter().map(|a| (a.t, a.end)).collect::<Vec<_>>(),
            [(0.75, 1.28), (1.28, 1.75), (1.75, 2.5)]
        );
        assert!(
            bar.iter()
                .all(|a| a.beats_per_bar == 3 && a.bpm == bar[0].bpm)
        );
        assert!(bar[1..].iter().all(|a| a.strength < bar[0].strength));
        assert_eq!((actions[4].bar, actions[4].pos), (1, 0));
    }

    #[test]
    fn changing_bars_keep_observed_anchors_and_their_internal_accents() {
        let mut points = pattern(&[0.0; 12], 0);
        for i in [0, 5, 12, 17, 24, 33, 38, 46] {
            points[i].kick = 1.0;
        }
        for i in [3, 7, 9] {
            points[i].snare = 0.6;
        }
        let desc = describe(&points, 0, 0, false);
        let mut timeline = MeterTimeline::default();
        timeline.push(0.0, 12.0, &points, desc, 0, MeterState::Shifting);
        let first: Vec<_> = timeline
            .actions
            .iter()
            .take(5)
            .map(|a| (a.t, a.beats_per_bar))
            .collect();
        assert_eq!(
            first,
            [(0.0, 2), (0.75, 2), (1.25, 3), (1.75, 3), (2.25, 3)]
        );
        assert_eq!(timeline.actions.last().unwrap().beats_per_bar, 0);
    }

    #[test]
    fn compound_meter_has_one_action_per_three_slots() {
        let points = pattern(
            &[1.0, 0.0, 0.0, 0.6, 0.0, 0.0, 0.6, 0.0, 0.0, 0.6, 0.0, 0.0],
            0,
        );
        let desc = describe(&points, 12, 12, false);
        let mut timeline = MeterTimeline::default();
        timeline.push(0.0, 12.0, &points, desc, 12, MeterState::Meter);
        assert!(
            timeline
                .actions
                .iter()
                .all(|a| a.beats_per_bar == 4 && a.end - a.t == 0.75)
        );
        assert_eq!(timeline.actions.len(), 16);
    }
}
