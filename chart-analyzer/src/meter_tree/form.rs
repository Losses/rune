//! Infer the accent hierarchy of a segment on its local subdivision grid.

use super::{Point, timeline::MeterGroup};
use crate::front::EPS;
use crate::np::{argmax, mean, round_to, std};

/// Longest bar, in grid slots, that is split into beat groups; longer bars are
/// split into phrases.
pub(super) const BEAT_GROUP_MAX: usize = 14;

/// Meter labels and measurements at the selected bar length, in grid slots.
#[derive(Default)]
pub(super) struct Description {
    pub(super) meter: String,
    pub(super) tree: String,
    pub(super) sync: f64,
    pub(super) rest: f64,
    pub(super) compound: bool,
    pub(super) length: usize,
    pub(super) phase: usize,
    pub(super) groups: Vec<MeterGroup>,
    pub(super) shifting: Vec<Vec<usize>>,
    /// The bar is longer than one beat-group can span, so its groups are phrases.
    pub(super) phrased: bool,
}

impl Description {
    pub(super) fn free() -> Self {
        Self {
            meter: "FREE".into(),
            tree: "FREE".into(),
            ..Self::default()
        }
    }
}

/// Loud bass attacks are possible downbeats; the spacing determines whether
/// they provide evidence for a bar or a sequence of changing bars.
fn bars(points: &[Point]) -> Vec<usize> {
    let kick = points.iter().map(|p| p.kick).fold(0.0, f64::max);
    let loud = points.iter().map(|p| p.loud).fold(0.0, f64::max);
    points
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            (p.pulsed && p.kick > 0.65 * kick && p.loud > 0.93 * loud).then_some(i)
        })
        .collect()
}

/// Find every local run of irregular bar lengths. Merge overlapping windows,
/// keeping separate series of downbeats on either side of a steady passage.
pub(super) fn variable_bars(points: &[Point]) -> Vec<Vec<usize>> {
    let mut runs = Vec::new();
    let anchors = bars(points);
    for run in anchors.chunk_by(|a, b| (5..=16).contains(&(b - a))) {
        let gaps: Vec<_> = run.windows(2).map(|w| w[1] - w[0]).collect();
        let periodic = |g: &[usize]| (2..=8.min(g.len() / 2)).any(|n| g[n..] == g[..g.len() - n]);
        if gaps.len() < 6 || periodic(&gaps) {
            continue;
        }
        let mut active = vec![false; gaps.len()];
        for (i, local) in gaps.windows(6).enumerate() {
            let changes = local.windows(2).filter(|w| w[0] != w[1]).count();
            if changes >= 3 && !periodic(local) {
                active[i..i + local.len()].fill(true);
            }
        }
        let mut start = 0;
        for group in active.chunk_by(|a, b| a == b) {
            let end = start + group.len();
            if group[0] {
                let mut a = start;
                let mut b = end;
                // A window straddling a boundary can include steady bars.
                while a > 0 && a + 1 < b && gaps[a] == gaps[a - 1] {
                    a += 1;
                }
                while b < gaps.len() && b > a + 1 && gaps[b - 1] == gaps[b] {
                    b -= 1;
                }
                runs.push(run[a..=b].to_vec());
            }
            start = end;
        }
    }
    runs
}

/// Fraction of kick variance explained by repeating the same beat every
/// two or three slots. A single fill need not imply a change of beat.
fn phase_fit(points: &[Point], period: usize) -> f64 {
    let mut sums = [0.0; 3];
    let mut counts = [0; 3];
    let mut squares = 0.0;
    for (i, p) in points.iter().enumerate() {
        sums[i % period] += p.kick;
        counts[i % period] += 1;
        squares += p.kick * p.kick;
    }
    let baseline = sums.iter().sum::<f64>().powi(2) / points.len() as f64;
    let fitted = (0..period)
        .map(|i| sums[i].powi(2) / counts[i] as f64)
        .sum::<f64>();
    (fitted - baseline) / ((squares - baseline).max(0.0) + EPS)
}

fn normalize(values: &mut [f64]) {
    let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    for v in values {
        *v = (*v - lo) / (hi - lo + EPS);
    }
}

/// Divide a short meter into groups of two, three or four slots; a
/// single extra slot can close the bar. Weak boundaries pay a penalty.
fn small_groups(accent: &[f64]) -> Vec<usize> {
    if accent.len() <= 4 {
        return Vec::new();
    }
    let mut salience = accent.to_vec();
    normalize(&mut salience);
    let threshold = mean(&salience[1..]) + 0.10 * std(&salience[1..]);
    let mut score = vec![f64::NEG_INFINITY; accent.len() + 1];
    let mut previous = vec![0; score.len()];
    score[0] = 0.0;
    for end in 1..score.len() {
        for (size, cost) in [(2, 0.02), (3, 0.0), (4, 0.06), (1, 0.25)] {
            if size > end || (size == 1 && end != accent.len()) {
                continue;
            }
            let start = end - size;
            let weight = if start == 0 {
                0.0
            } else {
                salience[start] - threshold
            };
            let candidate = score[start] + weight - cost;
            if candidate > score[end] {
                score[end] = candidate;
                previous[end] = start;
            }
        }
    }
    let mut end = accent.len();
    if score[end] <= 0.0 {
        return Vec::new();
    }
    let mut groups = Vec::new();
    while end > 0 {
        groups.push(end - previous[end]);
        end = previous[end];
    }
    groups.reverse();
    groups
}

/// An isolated changing bar has no repeated profile to fold. Use its own
/// measured accents to choose the group starts within the observed anchors.
pub(super) fn append_local_groups(points: &[Point], offset: usize, groups: &mut Vec<MeterGroup>) {
    let accents: Vec<_> = points
        .iter()
        .map(|p| p.kick + p.snare + p.odf + p.hchg)
        .collect();
    groups.push(MeterGroup {
        offset,
        length: points.len(),
        depth: 0,
    });
    groups.extend(groups_at(&small_groups(&accents), offset, 1));
}

fn groups_at(
    lengths: &[usize],
    mut offset: usize,
    scale: usize,
) -> impl Iterator<Item = MeterGroup> {
    lengths.iter().map(move |n| {
        let group = MeterGroup {
            offset,
            length: n * scale,
            depth: 1,
        };
        offset += group.length;
        group
    })
}

/// Write the score in its own units while keeping all offsets on the common grid.
fn grouped(lengths: &[usize], offset: usize, scale: usize, groups: &mut Vec<MeterGroup>) -> String {
    groups.extend(groups_at(lengths, offset, scale));
    lengths
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join("+")
}

/// Split a phrase at similarly strong downbeats, then inspect each child
/// on its own accent scale. The five-slot minimum is the shortest meter.
fn phrase(
    accents: &[f64],
    offset: usize,
    depth: usize,
    groups: &mut Vec<MeterGroup>,
) -> Option<String> {
    let n = accents.len();
    if n < 10 {
        return None;
    }
    let spread = std(&accents[1..]);
    let floor = mean(&accents[1..]) + spread;
    let mut peaks: Vec<_> = (5..=n - 5).filter(|&i| accents[i] > floor + EPS).collect();
    peaks.sort_unstable_by(|&i, &j| accents[j].total_cmp(&accents[i]));
    let highest = accents[*peaks.first()?];
    let mut cuts = vec![0, n];
    for i in peaks {
        if highest - accents[i] > 0.5 * spread {
            break;
        }
        if cuts.iter().all(|&j| i.abs_diff(j) >= 5) {
            cuts.push(i);
        }
    }
    cuts.sort_unstable();
    let parts: Vec<_> = cuts
        .windows(2)
        .map(|w| {
            let child = &accents[w[0]..w[1]];
            let length = child.len();
            let offset = offset + w[0];
            groups.push(MeterGroup {
                offset,
                length,
                depth,
            });
            match phrase(child, offset, depth + 1, groups) {
                Some(groups) => format!("{length}[{groups}]"),
                None => length.to_string(),
            }
        })
        .collect();
    Some(parts.join("+"))
}

fn bar_tree(
    meter: &str,
    accent: &[f64],
    downbeat: &[f64],
    compound: bool,
    offbeat: f64,
    offset: usize,
    hierarchy: &mut Vec<MeterGroup>,
) -> String {
    let length = accent.len();
    hierarchy.push(MeterGroup {
        offset,
        length,
        depth: 0,
    });
    if compound && length.is_multiple_of(3) {
        let groups = grouped(&vec![3; length / 3], offset, 1, hierarchy);
        return format!("{meter}[{groups}]");
    }
    if length == 8 && !compound {
        if offbeat >= 0.42 && accent[3] + accent[6] > accent[2] + accent[4] + 0.20 {
            let groups = grouped(&[3, 3, 2], offset, 1, hierarchy);
            return format!("{meter}[套拍 {groups}]");
        }
        if offbeat >= 0.46 {
            return format!("{meter}[强切分]");
        }
        return meter.to_owned();
    }
    let in_quarters = !compound && length.is_multiple_of(2);
    let use_beats = in_quarters && length <= BEAT_GROUP_MAX && offbeat < 0.47;
    let groups = if use_beats {
        let beats: Vec<_> = accent.iter().step_by(2).copied().collect();
        grouped(&small_groups(&beats), offset, 2, hierarchy)
    } else if let Some(children) = phrase(downbeat, offset, 1, hierarchy) {
        children
    } else if length <= BEAT_GROUP_MAX {
        grouped(&small_groups(accent), offset, 1, hierarchy)
    } else {
        String::new()
    };
    if groups.is_empty() {
        meter.to_owned()
    } else if in_quarters && !use_beats {
        format!("{meter}({length}/8:{groups})")
    } else {
        format!("{meter}[{groups}]")
    }
}

/// Interpret the pulse and accent profile of one final interval.
pub(super) fn describe(
    points: &[Point],
    fundamental: usize,
    cycle: usize,
    triple_grid: bool,
) -> Description {
    if fundamental == 0 {
        let mut tree = "SHIFTING".to_owned();
        let shifting = variable_bars(points);
        for starts in &shifting {
            let lengths: Vec<_> = starts
                .windows(2)
                .map(|w| (w[1] - w[0]).to_string())
                .collect();
            tree.push_str(&format!("[{}]", lengths.join("+")));
        }
        return Description {
            meter: "SHIFTING".into(),
            tree,
            compound: triple_grid,
            shifting,
            ..Description::default()
        };
    }

    let compound = triple_grid
        || (fundamental.is_multiple_of(3)
            && points.len() >= 12
            && phase_fit(points, 3) > 0.50_f64.max(1.5 * phase_fit(points, 2)));
    let mut length = fundamental;
    if compound && cycle > length && points.len() >= 2 * cycle {
        let starts = bars(points);
        let aligned = starts.windows(2).filter(|w| w[1] - w[0] == cycle).count();
        if aligned >= 2 && 2 * aligned >= starts.len() {
            length = cycle;
        }
    }
    let meter = if compound || !length.is_multiple_of(2) {
        format!("{length}/8")
    } else {
        format!("{}/4", length / 2)
    };

    // Frame zero has no preceding spectrum for measuring an onset. Keep its
    // position on the grid, but infer its accent from later cycles.
    let first_measured = usize::from(points[0].t == 0.0);
    let fold = |feature: fn(&Point) -> f64| {
        let mut profile = vec![0.0; cycle];
        for (i, p) in points.iter().enumerate().skip(first_measured) {
            profile[i % cycle] += feature(p);
        }
        for (i, v) in profile.iter_mut().enumerate() {
            let count = (points.len() - i).div_ceil(cycle) - usize::from(i < first_measured);
            *v /= count as f64;
        }
        profile
    };
    let mut kick = fold(|p| p.kick);
    let mut snare = fold(|p| p.snare);
    let mut odf = fold(|p| p.odf);
    let mut change = fold(|p| p.hchg);
    let loud = fold(|p| p.loud);
    let quiet = 0.35 * (loud.iter().copied().fold(0.0, f64::max) + EPS);
    let rest = loud.iter().filter(|&&v| v < quiet).count() as f64 / cycle as f64;
    let mut energy: Vec<_> = (0..cycle).map(|i| odf[i] + kick[i]).collect();
    for v in [&mut kick, &mut snare, &mut odf, &mut change] {
        normalize(v);
    }
    let mut downbeat: Vec<_> = (0..cycle)
        .map(|i| kick[i] + 1.2 * change[i] + 0.6 * odf[i] - 0.25 * snare[i])
        .collect();
    let mut accent: Vec<_> = (0..cycle)
        .map(|i| 0.9 * kick[i] + 0.8 * change[i] + 0.8 * odf[i] + 0.4 * snare[i])
        .collect();
    let first = argmax(&downbeat);
    for v in [&mut downbeat, &mut accent, &mut energy] {
        v.rotate_left(first);
    }

    let beat = if compound { 3 } else { 2 };
    let mut sync = 0.0;
    let mut children = Vec::new();
    let mut groups = Vec::new();
    for i in (0..cycle).step_by(length) {
        let e = &energy[i..i + length];
        let a = &accent[i..i + length];
        let offbeat = if length.is_multiple_of(beat) {
            let total = e.iter().sum::<f64>();
            (total - e.iter().step_by(beat).sum::<f64>()) / (total + EPS)
        } else {
            0.0
        };
        sync += offbeat;
        children.push(bar_tree(
            &meter,
            a,
            &downbeat[i..i + length],
            compound,
            offbeat,
            i,
            &mut groups,
        ));
    }
    let tree = if children.len() == 1 {
        children.pop().unwrap()
    } else {
        format!("{}bar[{}]", children.len(), children.join("+"))
    };
    Description {
        meter,
        tree,
        sync: round_to(sync * length as f64 / cycle as f64, 2),
        rest: round_to(rest, 2),
        compound,
        length,
        phase: first,
        groups,
        shifting: Vec::new(),
        phrased: !compound && length > BEAT_GROUP_MAX,
    }
}
