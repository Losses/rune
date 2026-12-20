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

/// One node in the pre-order traversal of a bar hierarchy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeterGroup {
    /// First grid slot relative to the phrase downbeat for a repeating meter,
    /// or to the span's first grid slot for a changing meter.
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
    /// Bars and subdivisions of a repeating cycle or each observed changing bar.
    pub groups: Vec<MeterGroup>,
    /// Separate runs of observed downbeats, indexed on this span's grid.
    pub shifting: Vec<Vec<usize>>,
}

/// One primary motion interval; unequal groups can share a tempo but differ in duration.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeterAction {
    /// Start of the action in song seconds.
    pub t: f64,
    /// Exclusive end at the next group start, a free passage or the end of the song.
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
        mut desc: Description,
        cycle: usize,
        state: MeterState,
    ) {
        let unit = if desc.compound { 3 } else { 2 };
        let mut first = self.actions.len();
        if state != MeterState::Free && self.actions.last().is_some_and(|a| a.end == t0) {
            first -= 1;
        }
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
                            grid.bar(
                                start + offset as isize,
                                desc.length,
                                offset,
                                &desc.groups,
                                desc.phrased,
                            );
                        }
                        start += cycle as isize;
                    }
                }
                MeterState::Shifting => {
                    let mut anchor = None;
                    for run in &desc.shifting {
                        grid.pulse(anchor, run[0]);
                        for pair in run.windows(2) {
                            let bar = &points[pair[0]..pair[1]];
                            let index = desc.groups.len();
                            super::form::append_local_groups(bar, pair[0], &mut desc.groups);
                            grid.bar(
                                pair[0] as isize,
                                bar.len(),
                                pair[0],
                                &desc.groups[index..],
                                false,
                            );
                        }
                        anchor = run.last().copied();
                    }
                    grid.pulse(anchor, points.len());
                }
            }
        }
        // A cut between two pulsed spans need not be a group start. Hold the
        // preceding action through the pickup, stopping at the first real attack.
        let mut end = t1;
        for action in self.actions[first..].iter_mut().rev() {
            action.end = end;
            end = action.t;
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

    fn bar(
        &mut self,
        start: isize,
        length: usize,
        offset: usize,
        groups: &[MeterGroup],
        phrased: bool,
    ) {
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
        // Unequal groups set the motion intervals even in an eight-slot bar.
        // Equal groups aligned with the beat leave the regular pulse intact.
        let equal = heads.len() > 1
            && heads[1].is_multiple_of(self.unit)
            && length == heads[1] * heads.len()
            && heads.windows(2).all(|pair| pair[1] - pair[0] == heads[1]);
        // Phrase splits of a long bar are not motion starts: the beat grid keeps
        // one action per beat and a phrase head only raises its beat's strength.
        let phrase_heads = if phrased && length > super::form::BEAT_GROUP_MAX {
            std::mem::take(&mut heads)
        } else {
            Vec::new()
        };
        if equal || heads.len() < 2 {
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
            if self.end <= p.t {
                continue;
            }
            let depth = if phrase_heads.is_empty() {
                groups
                    .iter()
                    .find(|g| g.offset == offset + slot)
                    .map(|g| g.depth)
            } else if phrase_heads.iter().any(|&h| h.abs_diff(slot) < self.unit) {
                groups
                    .iter()
                    .find(|g| {
                        g.offset >= offset
                            && phrase_heads.contains(&(g.offset - offset))
                            && (g.offset - offset).abs_diff(slot) < self.unit
                    })
                    .map(|g| g.depth)
            } else {
                None
            };
            let strength = if pos == 0 {
                1.0
            } else {
                let accent = depth.map_or(0.0, |d| 0.2 / d as f64);
                0.5 + accent + 0.2 * (p.odf / 3.0).clamp(0.0, 1.0)
            };
            self.actions.push(MeterAction {
                t: p.t,
                end: self.end,
                bar: self.last_bar() + i64::from(pos == 0),
                pos,
                beats_per_bar: heads.len(),
                strength,
                confidence: p.confidence,
                bpm,
            });
        }
    }

    /// A run's final downbeat fixes the phase but not the length of its next bar.
    /// Only search for a phase before the first observed bar.
    fn pulse(&mut self, anchor: Option<usize>, end: usize) {
        let first = anchor.unwrap_or_else(|| {
            let score = |i| {
                self.points[i..end]
                    .iter()
                    .step_by(self.unit)
                    .map(|p| p.kick + p.snare)
                    .sum::<f64>()
            };
            (0..end.min(self.unit))
                .max_by(|&a, &b| score(a).total_cmp(&score(b)))
                .unwrap_or(0)
        });
        for i in (first..end).step_by(self.unit) {
            let p = &self.points[i];
            let downbeat = anchor == Some(i);
            let stop = (i + self.unit).min(end);
            if self.end <= p.t {
                continue;
            }
            self.actions.push(MeterAction {
                t: p.t,
                end: self.end,
                bar: self.last_bar() + i64::from(downbeat),
                pos: 0,
                beats_per_bar: 0,
                strength: if downbeat {
                    1.0
                } else {
                    0.5 + 0.3 * (p.odf / 3.0).clamp(0.0, 1.0)
                },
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
    fn eight_slot_bars_follow_measured_accents_or_the_regular_pulse() {
        for (accent, times) in [
            (
                [1.0, 0.0, 0.0, 0.95, 0.0, 0.4, 0.75, 0.0],
                vec![0.0, 0.75, 1.5],
            ),
            (
                [1.0, 0.0, 0.5, 0.0, 0.6, 0.0, 0.5, 0.0],
                vec![0.0, 0.5, 1.0, 1.5],
            ),
        ] {
            let points = pattern(&accent, 0);
            let desc = describe(&points, 8, 8, false);
            let mut timeline = MeterTimeline::default();
            timeline.push(0.0, 8.0, &points, desc, 8, MeterState::Meter);
            let first_bar: Vec<_> = timeline
                .actions
                .iter()
                .take_while(|a| a.bar == 0)
                .map(|a| a.t)
                .collect();
            assert_eq!(first_bar, times);
        }
    }

    #[test]
    fn a_phrase_split_long_bar_keeps_one_action_per_beat() {
        // The 19-slot bar is an odd 5+7+7 one: it is phrase-split like an even one.
        for (length, cuts) in [(16, &[7][..]), (32, &[5]), (19, &[5, 12])] {
            let mut accent = vec![0.0; length];
            accent[0] = 1.0;
            for &cut in cuts {
                accent[cut] = 0.7;
            }
            let points = pattern(&accent, 0);
            let desc = describe(&points, length, length, false);
            assert!(desc.phrased, "{length} slots are phrase-split");
            let mut timeline = MeterTimeline::default();
            timeline.push(0.0, length as f64, &points, desc, length, MeterState::Meter);
            let first_bar: Vec<_> = timeline.actions.iter().take_while(|a| a.bar == 0).collect();
            assert_eq!(first_bar.len(), length / 2, "one action per beat");
            for (pos, a) in first_bar.iter().enumerate() {
                assert_eq!(a.t, pos as f64 * 0.5);
                // The odd bar's last beat holds its tail slot.
                let tail = length % 2 == 1 && pos + 1 == first_bar.len();
                assert_eq!(
                    a.end,
                    if tail {
                        length as f64 * 0.25
                    } else {
                        a.t + 0.5
                    }
                );
                // The bar's tempo is its actions over its slots: an odd tail slot (the 19-slot
                // bar's last) belongs to the last beat's span and lowers it a little.
                let bpm = 60.0 * first_bar.len() as f64 / (length as f64 * 0.25);
                assert_eq!(a.bpm, bpm);
                if length % 2 == 0 {
                    assert_eq!(a.bpm, 120.0);
                }
            }
        }
    }

    #[test]
    fn unequal_quarter_groups_preserve_their_measured_spacing() {
        let mut accents = [0.0; 14];
        accents[0] = 1.0;
        accents[4] = 0.6;
        accents[10] = 0.6;
        let points = pattern(&accents, 0);
        let desc = describe(&points, 14, 14, false);
        let mut timeline = MeterTimeline::default();
        timeline.push(0.0, 14.0, &points, desc, 14, MeterState::Meter);
        let actions = &timeline.actions[..3];
        assert_eq!(
            actions.iter().map(|a| (a.t, a.end)).collect::<Vec<_>>(),
            [(0.0, 1.0), (1.0, 2.5), (2.5, 3.5)]
        );
        assert!(actions.iter().all(|a| a.beats_per_bar == 3));
    }

    #[test]
    fn a_pickup_extends_the_previous_action_only_across_pulsed_spans() {
        let mut timeline = MeterTimeline::default();
        let points = pattern(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 0);
        let desc = describe(&points, 8, 8, false);
        timeline.push(0.0, 8.0, &points, desc, 8, MeterState::Meter);
        assert_eq!(timeline.actions.len(), 16);
        let pickup = |timeline: &mut MeterTimeline, start| {
            let mut points = pattern(&[1.0, 0.0, 0.6, 0.0, 0.6, 0.0, 0.0], 6);
            for p in &mut points {
                p.t += start;
            }
            let desc = describe(&points, 7, 7, false);
            timeline.push(start, start + 7.0, &points, desc, 7, MeterState::Meter);
        };
        pickup(&mut timeline, 8.0);
        timeline.push(15.0, 17.0, &[], Description::free(), 0, MeterState::Free);
        pickup(&mut timeline, 17.0);
        assert_eq!(timeline.actions[15].end, 8.25);
        assert_eq!(timeline.actions[16].t, 8.25);
        let gaps: Vec<_> = timeline
            .actions
            .windows(2)
            .filter(|w| w[0].end != w[1].t)
            .map(|w| (w[0].end, w[1].t))
            .collect();
        assert_eq!(gaps, [(15.0, 17.25)]);
        assert_eq!(timeline.actions.last().unwrap().end, 24.0);
    }

    #[test]
    fn changing_bars_keep_observed_anchors_and_their_internal_accents() {
        let mut points = pattern(&[0.0; 12], 0);
        for i in [0, 5, 12, 17, 24, 33, 38, 46] {
            points[i].kick = 1.0;
        }
        for i in [3, 7, 9, 41, 43] {
            points[i].snare = 0.6;
        }
        // The last observed bar start is followed by a louder offbeat.
        points[47].snare = 1.25;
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
        let tail: Vec<_> = timeline
            .actions
            .iter()
            .filter(|a| a.t >= 9.5)
            .map(|a| (a.t, a.bar))
            .collect();
        assert_eq!(tail, [(9.5, 6), (10.25, 6), (10.75, 6), (11.5, 7)]);
        let last = timeline.actions.last().unwrap();
        assert_eq!((last.beats_per_bar, last.strength), (0, 1.0));
        let second: Vec<_> = timeline.spans[0]
            .groups
            .iter()
            .filter(|g| (5..12).contains(&g.offset))
            .map(|g| (g.offset, g.length, g.depth))
            .collect();
        assert_eq!(second, [(5, 7, 0), (5, 2, 1), (7, 2, 1), (9, 3, 1)]);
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
