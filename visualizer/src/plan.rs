//! A song played through ahead of time: what the camera, the looks and the moments of the music
//! will do in it, for a scene lab to show before it happens.
//!
//! The plan is made by stepping a fresh [`Decider`] (see `scene::decider`) over the chart from
//! the start to the end of the song, one 60th of a second at a time, through the same step the
//! scene on screen takes. Everything it reads is the chart and the seed, so the same song and
//! settings plan the same thing each time; the live audio, which the chart replaces wherever it
//! has a value, is left out.

use std::sync::Arc;

use crate::chart::{Chart, SongProfile};
use crate::inspect::LabEventKind;
pub(crate) use crate::lab::PlanLab;
use crate::lab::{PlanSeries, SeriesRecorder};
use crate::rhythm::Rhythm;
use crate::scene::Levels;
use crate::scene::{Decider, ShotSize, Tier};

/// The step of the plan, in seconds: the step the scene on screen decides a song with a chart in.
pub use crate::scene::STEP;

/// The quality the plan's lens is stepped with: the flare gives way only to a low quality, and
/// that changes what is drawn, not what is decided.
const QUALITY: f32 = 1.0;

/// One section of the song.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct PlanSection {
    /// Seconds.
    pub start: f64,
    pub end: f64,
    pub label: String,
    pub energy: f32,
    /// How lively the director takes it to be, by the runtime's decisions: "quiet", "normal" or
    /// "high".
    pub tier: Tier,
}

/// A cut of the camera.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct PlanCut {
    /// Song seconds.
    pub time: f64,
    pub shot: String,
    /// "wide", "medium", "close", "detail" or "top".
    pub size: ShotSize,
    /// 0 for a normal cut, else the position in a burst (1 to 4).
    pub fill: u32,
    /// The cut lands on a strong transition.
    pub strong: bool,
    /// The view jumps, rather than glides.
    pub hard: bool,
    /// The transition that dresses it, by name.
    pub dress: Option<String>,
    /// The scene's first shot, which it begins with.
    pub first: bool,
}

/// A change of look: the first one is the look the scene opens in.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct PlanLook {
    pub time: f64,
    pub look: String,
}

/// A moment of the music that plays an effect.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct PlanMoment {
    pub time: f64,
    /// "medium" or "strong".
    pub strength: crate::moments::Strength,
    /// What it plays, by name: a transition that dresses a cut, or a lens effect; none if the
    /// scene lists nothing that suits the moment.
    pub effect: Option<String>,
}

/// What a scene does in a song, as played through ahead of time (see the module's doc).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct SongPlan {
    /// The song's file, and the scene (its name) the plan is of.
    pub path: String,
    pub scene: String,
    /// Seconds.
    pub length: f64,
    pub sections: Vec<PlanSection>,
    pub cuts: Vec<PlanCut>,
    pub looks: Vec<PlanLook>,
    pub moments: Vec<PlanMoment>,
    /// The song time of each hit the scene's bindings hear (the `hits` source), at the step it
    /// was heard in: one entry per hit, so two in a step are two entries.
    pub hits: Vec<f64>,
    /// The song time of each note the signals tell (`notes` of the music values), at the step it
    /// was told in: one entry per note.
    pub notes: Vec<f64>,
    /// The columns of the lab's catalogue over the song, when the planner was given one.
    pub series: Option<PlanSeries>,
    /// What the chart says of the song and of each of its sections, for the lab (one entry of
    /// `profile.sections` per entry of `sections`). Not part of what the scenes decide.
    pub profile: SongProfile,
}

/// Play `chart` through the built-in scene called `scene` with this `seed` and effect `chances`,
/// with the series of the lab's columns (the scene's own inputs and bindings among them), for a
/// tool that measures plans. Settings other than the chances are the scene's defaults. Fails when
/// no built-in scene has that name.
pub fn plan_builtin(
    chart: &Chart,
    scene: &str,
    seed: u32,
    chances: crate::moments::Chances,
) -> anyhow::Result<(SongPlan, crate::lab::LabColumns)> {
    let source = crate::builtin::find(scene)
        .ok_or_else(|| anyhow::anyhow!("no built-in scene is called {scene:?}"))?
        .source;
    let (mut decider, lab_scene) = source.plan_parts()?;
    decider.set_chances(chances);
    let columns = Arc::new(crate::lab::LabColumns::of(&lab_scene, 0));
    let lab = PlanLab {
        columns: Arc::clone(&columns),
        scene: Arc::new(lab_scene),
    };
    let mut plan = plan_song(chart, decider, seed, Some(&lab), || true)
        .ok_or_else(|| anyhow::anyhow!("the plan was not wanted"))?;
    plan.scene = scene.to_string();
    Ok((plan, crate::lab::LabColumns::clone(&columns)))
}

/// How many steps are taken between two looks at whether the plan is still wanted: a few
/// hundred keep the check cheap and a superseded plan short-lived.
const CHECK_EVERY: u32 = 256;

/// Play `chart` through `decider` (which must not have heard anything yet) from the start to the
/// end of the song with this `seed`. The file and the scene are left for the caller to say.
///
/// With a `lab`, the plan also has the series of the catalogue's columns (see [`crate::lab`]).
///
/// `wanted` is asked every few hundred steps; once it says no (the plan was superseded), the
/// song is not played further and there is no plan.
pub fn plan_song(
    chart: &Chart,
    decider: Decider,
    seed: u32,
    lab: Option<&PlanLab>,
    wanted: impl Fn() -> bool,
) -> Option<SongPlan> {
    play(
        chart,
        decider,
        seed,
        lab,
        |_| (Rhythm::default(), Levels::default()),
        wanted,
    )
}

/// [`plan_song`] with a live tracker and levels at each song time: what the chart leaves of the
/// live audio, which decides nothing in a song with a chart (a test says so).
fn play(
    chart: &Chart,
    mut decider: Decider,
    seed: u32,
    lab: Option<&PlanLab>,
    live: impl Fn(f64) -> (Rhythm, Levels),
    wanted: impl Fn() -> bool,
) -> Option<SongPlan> {
    let mut recorder = lab.map(|lab| SeriesRecorder::new(lab, seed));
    let length = chart.length();
    let levels: Vec<f32> = chart
        .at(0.0)
        .song
        .map_or_else(Vec::new, |song| song.iter().map(|s| s.level).collect());
    let mut plan = SongPlan {
        length,
        profile: chart.profile(),
        sections: chart
            .sections()
            .into_iter()
            .zip(&levels)
            .map(|(section, &level)| PlanSection {
                start: section.start,
                end: section.end,
                label: section.label,
                energy: section.energy,
                tier: decider.tier_at(level),
            })
            .collect(),
        ..SongPlan::default()
    };
    for frame in 0..(length / STEP).ceil() as u32 {
        if frame % CHECK_EVERY == 0 && !wanted() {
            return None;
        }
        let time = f64::from(frame) * STEP;
        let (decision, music) = decider.step_heard(chart, frame, seed, live(time), None, QUALITY);
        plan.hits
            .extend(std::iter::repeat_n(time, music.hits as usize));
        plan.notes
            .extend(std::iter::repeat_n(time, music.notes as usize));
        if let Some(recorder) = &mut recorder {
            // As the scene on screen counts it: a cut, or the first frame of a scene with a
            // director.
            let cut = decision.cut.is_some() || (frame == 0 && decider.director().is_some());
            recorder.roll(chart.in_roll(time));
            recorder.step(frame, &music, &decider.lab_row(&music), cut);
        }
        for event in decider.events(time, &decision, frame == 0) {
            match event.kind {
                LabEventKind::Cut {
                    shot,
                    size,
                    fill,
                    strong,
                    hard,
                    dress,
                    first,
                } => plan.cuts.push(PlanCut {
                    time: event.time,
                    shot,
                    size,
                    fill,
                    strong,
                    hard,
                    dress,
                    first,
                }),
                LabEventKind::Look { look } => plan.looks.push(PlanLook {
                    time: event.time,
                    look,
                }),
                LabEventKind::Moment { strength, effect } => plan.moments.push(PlanMoment {
                    time: event.time,
                    strength,
                    effect,
                }),
            }
        }
    }
    plan.series = recorder.map(SeriesRecorder::finish);
    Some(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bind::{Bindings, Frame, Level, SOURCES};
    use crate::chart::trusted_rhythm;
    use crate::lab::{ColumnGroup, ColumnKind, ColumnPlan, LabColumns};
    use crate::scene::{MusicValues, Pace, fixtures, mix_seed, song_seed};
    use std::{cell::Cell, sync::Arc, time::Instant};

    /// A song of a quiet section and a high one, which the director leads to with a burst.
    const SECTIONS: [(f64, f64, f64); 3] =
        [(0.0, 30.0, 0.2), (30.0, 70.0, 0.9), (70.0, 100.0, 0.3)];

    /// Noise in place of the live audio: kicks, energy and bands that change every frame.
    fn noisy(t: f64) -> (Rhythm, Levels) {
        let h = |k: f64| ((t * 1000.0 + k).sin() * 43758.5453).fract().abs();
        (
            Rhythm {
                bpm: 97.0,
                beat: t * 1.6,
                confidence: 0.9,
                kick: h(1.0),
                snare: h(2.0),
                hat: h(3.0),
                energy: 2.0 * h(4.0),
                audible: h(4.0),
            },
            Levels {
                bass: (3.0 * h(5.0)) as f32,
                mids: (3.0 * h(6.0)) as f32,
                treble: (3.0 * h(7.0)) as f32,
                feel: 6.0,
                song_feel: 6.0,
            },
        )
    }

    fn planned(chart: &Chart, decider: Decider, seed: u32) -> SongPlan {
        plan_song(chart, decider, seed, None, || true).expect("a plan")
    }

    #[test]
    fn the_plan_carries_the_charts_profile() {
        let chart = fixtures::chart(&SECTIONS);
        let plan = planned(&chart, fixtures::decider(), 1);
        assert_eq!(plan.profile, chart.profile());
        assert_eq!(plan.profile.sections.len(), plan.sections.len());
    }

    #[test]
    fn a_superseded_plan_stops_early() {
        let chart = fixtures::chart(&SECTIONS);
        let asked = Cell::new(0);
        let plan = plan_song(&chart, fixtures::decider(), 1, None, || {
            asked.set(asked.get() + 1);
            asked.get() < 3
        });
        assert!(plan.is_none());
        assert_eq!(asked.get(), 3);
    }

    #[test]
    fn a_plan_is_the_same_each_time_whatever_the_live_audio_says() {
        let chart = fixtures::chart(&SECTIONS);
        let seed = song_seed("/music/a.flac");
        let plan = planned(&chart, fixtures::decider(), seed);
        assert!(
            !plan.cuts.is_empty() && !plan.moments.is_empty(),
            "{plan:?}"
        );
        assert_eq!(plan, planned(&chart, fixtures::decider(), seed));
        assert_eq!(
            plan,
            play(&chart, fixtures::decider(), seed, None, noisy, || true).unwrap()
        );
    }

    #[test]
    fn the_plan_describes_the_song() {
        let chart = fixtures::chart(&SECTIONS);
        let plan = planned(&chart, fixtures::decider(), 1);
        assert_eq!(plan.length, 100.0);
        let tiers: Vec<_> = plan.sections.iter().map(|s| s.tier.name()).collect();
        assert_eq!(tiers, ["quiet", "high", "normal"]);
        assert_eq!(
            plan.sections.iter().map(|s| s.tier).collect::<Vec<_>>(),
            [Tier::Quiet, Tier::High, Tier::Normal,]
        );
        assert_eq!(
            plan.sections
                .iter()
                .map(|s| s.label.as_str())
                .collect::<Vec<_>>(),
            ["A", "B", "C"]
        );
        // The scene begins on its first shot, and the looks on their first look.
        assert!(plan.cuts[0].first && plan.cuts[0].time == 0.0);
        assert_eq!(plan.cuts[0].size, ShotSize::Medium);
        assert!(plan.cuts.iter().skip(1).all(|c| !c.first));
        assert_eq!(plan.looks[0].time, 0.0);
    }

    #[test]
    fn a_burst_comes_before_a_lifting_section_and_a_strong_cut_follows() {
        let chart = fixtures::chart(&SECTIONS);
        let plan = planned(&chart, fixtures::decider(), 1);
        let fills: Vec<(u32, bool)> = plan
            .cuts
            .iter()
            .filter(|cut| cut.time < 31.0 && cut.time > 20.0)
            .map(|cut| (cut.fill, cut.strong))
            .collect();
        let burst = fills
            .iter()
            .position(|&(fill, _)| fill == 1)
            .expect("a burst");
        assert_eq!(
            fills[burst..],
            [(1, false), (2, false), (3, false), (4, false), (0, true)]
        );
        let last = plan.cuts.iter().position(|cut| cut.fill == 4).unwrap();
        assert!(plan.cuts[last].hard && plan.cuts[last + 1].hard);
        assert!(
            (30.0..30.05).contains(&plan.cuts[last + 1].time),
            "{plan:?}"
        );
    }

    /// A decider stepped frame by frame at the plan's step (the music's values by the step, then
    /// the decision) gives the cuts, looks and moments the plan says, and so does the event log.
    #[test]
    fn a_decider_stepped_frame_by_frame_decides_what_the_plan_says() {
        let chart = fixtures::chart(&SECTIONS);
        let seed = song_seed("/music/a.flac");
        let plan = planned(&chart, fixtures::decider(), seed);
        let mut decider = fixtures::decider();
        let (mut cuts, mut looks, mut moments) = (Vec::new(), Vec::new(), Vec::new());
        for frame in 0..(plan.length / STEP).ceil() as u32 {
            let time = f64::from(frame) * STEP;
            let state = chart.at(time);
            let rhythm = trusted_rhythm(Rhythm::default(), Some(&state));
            let music = decider.hear(&rhythm, Some(&state), Levels::default(), (time, true), STEP);
            let decision = decider.step(STEP as f32, &music, Some(&state), seed, None, 0.5);
            for event in decider.events(time, &decision, frame == 0) {
                match event.kind {
                    LabEventKind::Cut {
                        shot, fill, strong, ..
                    } => {
                        cuts.push((event.time, shot, fill, strong));
                    }
                    LabEventKind::Look { look } => looks.push((event.time, look)),
                    LabEventKind::Moment { strength, effect } => {
                        moments.push((event.time, strength, effect));
                    }
                }
            }
        }
        let planned: Vec<_> = plan
            .cuts
            .iter()
            .map(|c| (c.time, c.shot.clone(), c.fill, c.strong))
            .collect();
        assert_eq!(cuts, planned);
        let planned: Vec<_> = plan
            .looks
            .iter()
            .map(|l| (l.time, l.look.clone()))
            .collect();
        assert_eq!(looks, planned);
        let planned: Vec<_> = plan
            .moments
            .iter()
            .map(|m| (m.time, m.strength, m.effect.clone()))
            .collect();
        assert_eq!(moments, planned);
    }

    #[test]
    fn a_plan_follows_what_a_lab_set() {
        let chart = fixtures::chart(&SECTIONS);
        let plain = planned(&chart, fixtures::decider(), 1);
        let mut lab = fixtures::decider();
        lab.director_mut()
            .unwrap()
            .set_pace_override(Some(Pace::Sections));
        let slow = planned(&chart, lab.fresh(&fixtures::manifest()), 1);
        assert!(slow.cuts.len() < plain.cuts.len(), "{slow:?} {plain:?}");
    }

    /// The music, the decider's rows and the cut flag of every step of a song, from a decider
    /// stepped frame by frame the way the scene on screen does.
    fn stepped(
        chart: &Chart,
        seed: u32,
        steps: u32,
    ) -> Vec<(crate::scene::MusicValues, crate::scene::LabRow, bool)> {
        let mut decider = fixtures::decider();
        (0..steps)
            .map(|frame| {
                let time = f64::from(frame) * STEP;
                let state = chart.at(time);
                let rhythm = trusted_rhythm(Rhythm::default(), Some(&state));
                let music =
                    decider.hear(&rhythm, Some(&state), Levels::default(), (time, true), STEP);
                let decision = decider.step(STEP as f32, &music, Some(&state), seed, None, 0.5);
                let cut = decision.cut.is_some() || (frame == 0 && decider.director().is_some());
                (music, decider.lab_row(&music), cut)
            })
            .collect()
    }

    fn lab_of(scene: crate::lab::LabScene) -> PlanLab {
        PlanLab {
            columns: Arc::new(LabColumns::of(&scene, 3)),
            scene: Arc::new(scene),
        }
    }

    fn planned_with(chart: &Chart, lab: &PlanLab, seed: u32) -> SongPlan {
        plan_song(chart, fixtures::decider(), seed, Some(lab), || true).expect("a plan")
    }

    /// The column `id` of the plan's series.
    fn series_of<'a>(plan: &'a SongPlan, lab: &PlanLab, id: &str) -> &'a [f32] {
        let at = lab.columns.columns.iter().position(|c| c.id == id).unwrap();
        plan.series.as_ref().unwrap().column(at)
    }

    #[test]
    fn the_roll_column_is_1_inside_a_kick_roll_and_moves_no_other_column() {
        use chart_analyzer::chart::KickRoll;
        let lab = lab_of(fixtures::lab_scene());
        let roll = |start, end| KickRoll {
            start,
            end,
            k: 4,
            bpm: 667.0,
            measured_bpm: 660.0,
            strength: 0.8,
        };
        let plain = fixtures::chart(&SECTIONS);
        let rolled =
            fixtures::chart(&SECTIONS).with_kick_rolls(vec![roll(10.0, 20.0), roll(40.0, 41.0)]);
        let (plain_plan, rolled_plan) = (
            planned_with(&plain, &lab, 1),
            planned_with(&rolled, &lab, 1),
        );
        let (plain_series, series) = (
            plain_plan.series.as_ref().unwrap(),
            rolled_plan.series.as_ref().unwrap(),
        );
        let (plain_roll, roll_column) = (
            plain_series.column(crate::lab::ROLL),
            series.column(crate::lab::ROLL),
        );
        assert_eq!(roll_column.len(), series.buckets as usize);
        assert!(plain_roll.iter().all(|&r| r == 0.0));
        // A bucket is 3 steps of `STEP`, and is as its last step is.
        let bucket = 3.0 * STEP;
        for (b, &r) in roll_column.iter().enumerate() {
            let inside = rolled.in_roll((b as f64 * 3.0 + 2.0) * STEP);
            assert_eq!(r, f32::from(u8::from(inside)), "bucket {b}");
        }
        assert_eq!(roll_column[(15.0 / bucket) as usize], 1.0);
        assert_eq!(roll_column[(30.0 / bucket) as usize], 0.0);
        assert_eq!(roll_column[(40.5 / bucket) as usize], 1.0);
        // The catalogue is that of the chart with no rolls, and no other column of it moves.
        assert_eq!(plain_series.columns_version, series.columns_version);
        assert_eq!(plain_series.values.len(), series.values.len());
        let width = series.values.len() / series.buckets as usize;
        for column in (0..width).filter(|&c| c != crate::lab::ROLL) {
            let same = plain_series
                .column(column)
                .iter()
                .zip(series.column(column))
                .all(|(a, b)| a.to_bits() == b.to_bits());
            assert!(same, "column {column}");
        }
        assert_eq!(plain_plan.hits, rolled_plan.hits);
        assert_eq!(plain_plan.cuts.len(), rolled_plan.cuts.len());
    }

    /// What a column holds in each bucket if its values by step are folded the way a column of
    /// this kind is.
    fn buckets_of(steps: &[f32], fold: impl Fn(&[f32]) -> f32) -> Vec<f32> {
        steps.chunks(3).map(fold).collect()
    }

    fn max(values: &[f32]) -> f32 {
        values.iter().copied().fold(f32::NAN, f32::max)
    }

    /// A chart whose motion is twice its grid: bursts, fades and the effects' beats are in beats
    /// of the grid, so the plan is the one of the same chart with no octave, to the step; only the
    /// speed `tempo` is doubled.
    #[test]
    fn a_motion_octave_leaves_the_plan_on_the_grid_and_doubles_only_the_speed() {
        let flat = fixtures::chart_octave(&SECTIONS, 0);
        let fast = fixtures::chart_octave(&SECTIONS, 1);
        let lab = lab_of(fixtures::lab_scene());
        let (flat_plan, fast_plan) = (planned_with(&flat, &lab, 1), planned_with(&fast, &lab, 1));
        // The burst, the cuts, the looks, the moments with their effects and the hits.
        assert!(
            flat_plan.cuts.iter().any(|cut| cut.fill == 4),
            "{flat_plan:?}"
        );
        assert!(flat_plan.moments.iter().any(|m| m.effect.is_some()));
        assert_eq!(fast_plan.cuts, flat_plan.cuts);
        assert_eq!(fast_plan.looks, flat_plan.looks);
        assert_eq!(fast_plan.moments, flat_plan.moments);
        assert_eq!(fast_plan.hits, flat_plan.hits);
        // They land on the beats of the grid (a beat every 0.5 s), to the plan's step.
        let on_grid = |t: f64| {
            let off = (t / 0.5 - (t / 0.5).round()).abs() * 0.5;
            off < 2.0 * STEP
        };
        let burst: Vec<f64> = fast_plan
            .cuts
            .iter()
            .filter(|cut| cut.fill > 0)
            .map(|cut| cut.time)
            .collect();
        assert_eq!(burst.len(), 4);
        assert!(burst.iter().all(|&t| on_grid(t)), "{burst:?}");
        assert!(fast_plan.hits.iter().all(|&t| on_grid(t)));
        assert!(
            fast_plan.moments.iter().all(|m| on_grid(m.time)),
            "{fast_plan:?}"
        );
        // Every column of the director and the looks (the fades among them) is the same.
        let columns = &lab.columns.columns;
        let at = |id: &str| columns.iter().position(|c| c.id == id).unwrap();
        for (i, c) in columns.iter().enumerate() {
            let same = |a: &SongPlan, b: &SongPlan| {
                let (a, b) = (
                    a.series.as_ref().unwrap().column(i),
                    b.series.as_ref().unwrap().column(i),
                );
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
            };
            if matches!(c.group, ColumnGroup::Director | ColumnGroup::Looks)
                || [
                    "clock",
                    "beat_tempo",
                    "locked",
                    "hits",
                    "beats",
                    "bars",
                    "meter",
                ]
                .contains(&c.id.as_str())
            {
                assert!(same(&flat_plan, &fast_plan), "column {}", c.id);
            }
        }
        // The speed is twice the beat's, once the glide that opens the song is over.
        let (tempo, beat_tempo) = (
            series_of(&fast_plan, &lab, "tempo"),
            series_of(&fast_plan, &lab, "beat_tempo"),
        );
        assert_eq!(at("tempo") + 1, at("beat_tempo"));
        assert!(tempo.len() > 100);
        for i in 100..tempo.len() {
            assert_eq!((tempo[i], beat_tempo[i]), (240.0, 120.0), "bucket {i}");
        }
        let flat_tempo = series_of(&flat_plan, &lab, "tempo");
        assert!(flat_tempo[100..].iter().all(|&t| t == 120.0));
    }

    /// A song that is shown at half beats in its loud middle and in whole beats around it: its
    /// burst, its cuts and its hits land on the beats the scenes count, not on the ones between.
    #[test]
    fn the_plan_of_a_song_with_a_slow_intro_keeps_its_cuts_on_the_visual_grid() {
        let chart = fixtures::chart_felt(&SECTIONS, 170.0, 4.8, &[5.5, 1.5, 5.5]);
        let lab = lab_of(fixtures::lab_scene());
        let plan = planned_with(&chart, &lab, 1);
        // Seconds from `t` to the nearest beat of the visual count.
        let off = |t: f64| {
            let state = chart.at(t);
            let seconds = f64::from(state.visual_pace_divisor) * 60.0 / 170.0;
            let frac = state.visual_grid_beat.rem_euclid(1.0);
            frac.min(1.0 - frac) * seconds
        };
        let burst: Vec<f64> = plan
            .cuts
            .iter()
            .filter(|cut| cut.fill > 0)
            .map(|cut| cut.time)
            .collect();
        assert_eq!(burst.len(), 4, "{plan:?}");
        for &t in &burst {
            assert!(off(t) < 2.0 * STEP, "the burst at {t} is {} off", off(t));
        }
        assert!(plan.hits.len() > 20);
        for &t in &plan.hits {
            assert!(off(t) < 2.0 * STEP, "the hit at {t} is {} off", off(t));
        }
        assert!(
            plan.hits
                .iter()
                .any(|&t| chart.at(t).visual_pace_divisor == 2)
        );
        assert!(
            plan.hits
                .iter()
                .any(|&t| chart.at(t).visual_pace_divisor == 1)
        );
    }

    #[test]
    fn a_moderate_slow_middle_keeps_the_whole_song_at_full_pace() {
        let chart = fixtures::chart_felt(&SECTIONS, 170.0, 4.8, &[5.5, 2.6, 5.5]);
        assert_eq!(chart.visual_pace_divisor(), 1);
        assert!(
            chart
                .profile()
                .sections
                .iter()
                .all(|s| s.visual_pace_divisor == 1)
        );
    }

    /// The same song with a feel that swings around each section's own: the clock, the beats and
    /// the director's decisions are the same to the bit, only the motion speed (`tempo`)
    /// follows the swing.
    #[test]
    fn a_feel_that_swings_in_its_sections_moves_only_the_speed_of_the_plan() {
        let base = [5.5, 2.6, 5.5];
        let flat = fixtures::chart_felt(&SECTIONS, 170.0, 4.8, &base);
        // Each section's median is its own feel: a third of the frames are over it, a third at it
        // and a third under it, so the gears of the sections do not change.
        let swung = fixtures::chart_felt_with(&SECTIONS, 170.0, 4.8, |i, k| {
            base[i] * [1.4, 1.0, 0.6][k % 3]
        });
        let lab = lab_of(fixtures::lab_scene());
        let (flat_plan, swung_plan) = (planned_with(&flat, &lab, 1), planned_with(&swung, &lab, 1));
        assert_eq!(swung_plan.cuts, flat_plan.cuts);
        assert_eq!(swung_plan.looks, flat_plan.looks);
        assert_eq!(swung_plan.moments, flat_plan.moments);
        assert_eq!(swung_plan.hits, flat_plan.hits);
        let columns = &lab.columns.columns;
        let same = |i: usize| {
            let (a, b) = (
                flat_plan.series.as_ref().unwrap().column(i),
                swung_plan.series.as_ref().unwrap().column(i),
            );
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
        };
        for (i, c) in columns.iter().enumerate() {
            let held = matches!(c.group, ColumnGroup::Director | ColumnGroup::Looks)
                || [
                    "clock",
                    "beat_tempo",
                    "locked",
                    "hits",
                    "beats",
                    "bars",
                    "meter",
                ]
                .contains(&c.id.as_str());
            if held {
                assert!(same(i), "column {}", c.id);
            }
            // `flow` also follows the tempo, but a plan has no live bands to move it.
            if c.id == "tempo" {
                assert!(!same(i), "the tempo did not sway");
            }
        }
    }

    #[test]
    fn the_series_has_a_bucket_for_every_three_steps_and_follows_the_catalogue() {
        let chart = fixtures::chart(&SECTIONS);
        let lab = lab_of(fixtures::lab_scene());
        let plan = planned_with(&chart, &lab, 1);
        let series = plan.series.as_ref().unwrap();
        let steps = (plan.length / STEP).ceil() as u32;
        assert_eq!(series.columns_version, 3);
        assert_eq!(series.buckets, steps.div_ceil(3));
        assert_eq!(
            series.values.len(),
            series.buckets as usize * lab.columns.columns.len()
        );
        // Without a catalogue the plan has no series, and the rest is the same.
        let plain = plan_song(&chart, fixtures::decider(), 1, None, || true).unwrap();
        assert!(plain.series.is_none());
        assert_eq!(plain.cuts, plan.cuts);
    }

    #[test]
    fn the_director_and_look_columns_are_what_a_decider_stepped_frame_by_frame_is_in() {
        let chart = fixtures::chart(&SECTIONS);
        let seed = song_seed("/music/a.flac");
        let lab = lab_of(fixtures::lab_scene());
        let plan = planned_with(&chart, &lab, seed);
        let steps = (plan.length / STEP).ceil() as u32;
        let rows = stepped(&chart, seed, steps);
        // Last of each three steps.
        let last = |values: &[f32]| *values.last().unwrap();
        let by = |pick: &dyn Fn(&crate::scene::LabRow) -> f32| {
            let steps: Vec<f32> = rows.iter().map(|(_, row, _)| pick(row)).collect();
            buckets_of(&steps, last)
        };
        let same = |a: &[f32], b: &[f32]| a == b;
        assert!(same(
            series_of(&plan, &lab, "shot"),
            &by(&|r| r.shot.unwrap() as f32)
        ));
        assert!(same(
            series_of(&plan, &lab, "size"),
            &by(&|r| r.size.unwrap() as f32)
        ));
        assert!(same(
            series_of(&plan, &lab, "tier"),
            &by(&|r| r.tier.unwrap() as f32)
        ));
        assert!(same(
            series_of(&plan, &lab, "pace"),
            &by(&|r| r.pace.unwrap() as f32)
        ));
        assert!(same(
            series_of(&plan, &lab, "look"),
            &by(&|r| r.look.unwrap() as f32)
        ));
        let levels: Vec<f32> = rows
            .iter()
            .map(|(music, ..)| Level::of(music).index() as f32)
            .collect();
        assert!(same(
            series_of(&plan, &lab, "level"),
            &buckets_of(&levels, last)
        ));
        // The shots change over the song, and the series says when the plan's cuts came.
        let shots = series_of(&plan, &lab, "shot");
        assert!(shots.windows(2).any(|w| w[0] != w[1]), "{shots:?}");
        // Age and mix are numbers (the most of the three steps), held and look held are bools
        // (the last).
        let age: Vec<f32> = rows.iter().map(|(_, r, _)| r.age.unwrap()).collect();
        let mix: Vec<f32> = rows.iter().map(|(_, r, _)| r.mix.unwrap()).collect();
        assert!(same(series_of(&plan, &lab, "age"), &buckets_of(&age, max)));
        assert!(same(series_of(&plan, &lab, "mix"), &buckets_of(&mix, max)));
        assert!(
            series_of(&plan, &lab, "age").iter().any(|v| *v > 1.0),
            "the shot ages between cuts"
        );
        assert!(same(
            series_of(&plan, &lab, "held"),
            &by(&|r| f32::from(u8::from(r.held.unwrap())))
        ));
        assert!(same(
            series_of(&plan, &lab, "look_held"),
            &by(&|r| f32::from(u8::from(r.look_held.unwrap())))
        ));
    }

    #[test]
    fn a_held_shot_and_a_held_look_are_held_all_song_in_the_plan() {
        let chart = fixtures::chart(&SECTIONS);
        let lab = lab_of(fixtures::lab_scene());
        let free = planned_with(&chart, &lab, 1);
        for id in ["held", "look_held"] {
            assert!(series_of(&free, &lab, id).iter().all(|v| *v == 0.0), "{id}");
        }
        let mut decider = fixtures::decider();
        assert!(decider.hold_shot(1, &MusicValues::default()));
        assert!(decider.hold_look(1, &MusicValues::default()));
        let plan = plan_song(&chart, decider, 1, Some(&lab), || true).unwrap();
        for id in ["held", "look_held"] {
            assert!(series_of(&plan, &lab, id).iter().all(|v| *v == 1.0), "{id}");
        }
    }

    #[test]
    fn a_plannable_source_is_what_the_decider_heard_from_the_chart() {
        let chart = fixtures::chart(&SECTIONS);
        let seed = 9;
        let lab = lab_of(fixtures::lab_scene());
        let plan = planned_with(&chart, &lab, seed);
        let steps = (plan.length / STEP).ceil() as u32;
        let rows = stepped(&chart, seed, steps);
        let mut checked = 0;
        for source in SOURCES {
            let column = lab
                .columns
                .columns
                .iter()
                .find(|c| c.id == source.name && c.plan == ColumnPlan::Yes);
            let Some(column) = column else { continue };
            let values: Vec<f32> = rows
                .iter()
                .map(|(music, _, cut)| {
                    let frame = Frame {
                        cut: *cut,
                        local_time: None,
                    };
                    let reading = source.read_in(music, &frame);
                    match (column.kind, source.name) {
                        (ColumnKind::Event, _) => reading.count as f32,
                        (_, "cue_in") if reading.value < 0.0 => f32::NAN,
                        (ColumnKind::Phase, _) => reading.value.rem_euclid(1.0),
                        _ => reading.value,
                    }
                })
                .collect();
            let expected = match column.kind {
                ColumnKind::Number => buckets_of(&values, max),
                ColumnKind::Event => buckets_of(&values, |v| v.iter().sum()),
                _ => buckets_of(&values, |v| *v.last().unwrap()),
            };
            let got = series_of(&plan, &lab, &column.id);
            assert!(
                got.iter()
                    .zip(&expected)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "{}",
                source.name
            );
            checked += 1;
        }
        assert_eq!(checked, SOURCES.len() - 5);
        // The song has beats, so some of the events fired.
        assert!(series_of(&plan, &lab, "beats").iter().sum::<f32>() > 100.0);
    }

    #[test]
    fn an_input_bound_to_chart_sources_is_what_the_live_bindings_make_of_it() {
        let scene = fixtures::lab_scene_with(
            r#"
[[input]]
id = "energy"
[[input]]
id = "kick"
range = [0.0, 2.0]
[[input]]
id = "live"
[[bind]]
target = "energy"
source = "drive"
how = "follow"
[[bind]]
target = "kick"
source = "hits"
how = "trigger"
when = { release = 0.3 }
[[bind]]
target = "live"
source = "band_low"
how = "follow"
"#,
        );
        let chart = fixtures::chart(&SECTIONS);
        let seed = song_seed("/music/a.flac");
        let lab = lab_of(scene.clone());
        let plan = planned_with(&chart, &lab, seed);
        let steps = (plan.length / STEP).ceil() as u32;
        let rows = stepped(&chart, seed, steps);
        let mut bindings =
            Bindings::with_scope(&scene.inputs, &scene.params, &scene.binds).unwrap();
        let outputs: Vec<Vec<f32>> = rows
            .iter()
            .enumerate()
            .map(|(frame, (music, _, cut))| {
                let seed = mix_seed(seed, frame as u32);
                let frame = Frame {
                    cut: *cut,
                    local_time: None,
                };
                bindings
                    .tick_frame(STEP as f32, music, &scene.param_values, seed, frame)
                    .to_vec()
            })
            .collect();
        for (slot, id) in ["input:energy", "input:kick"].into_iter().enumerate() {
            let values: Vec<f32> = outputs.iter().map(|o| o[slot]).collect();
            let expected = buckets_of(&values, max);
            assert_eq!(series_of(&plan, &lab, id), expected, "{id}");
        }
        assert!(
            series_of(&plan, &lab, "input:kick")
                .iter()
                .any(|v| *v > 0.5)
        );
        assert!(
            series_of(&plan, &lab, "input:live")
                .iter()
                .all(|v| v.is_nan())
        );
    }

    #[test]
    fn the_sources_only_the_live_audio_says_are_not_in_the_plan() {
        let chart = fixtures::chart(&SECTIONS);
        let lab = lab_of(fixtures::lab_scene());
        // Noise for the live audio changes nothing of the series either.
        let plan = planned_with(&chart, &lab, 1);
        let noisy = play(&chart, fixtures::decider(), 1, Some(&lab), noisy, || true).unwrap();
        assert_eq!(plan, noisy);
        for id in ["band_low", "band_mid", "band_high", "flow"] {
            assert!(
                series_of(&plan, &lab, id).iter().all(|v| v.is_nan()),
                "{id}"
            );
        }
        assert!(series_of(&plan, &lab, "drive").iter().any(|v| !v.is_nan()));
    }

    #[test]
    fn a_superseded_plan_with_series_stops_early() {
        let chart = fixtures::chart(&SECTIONS);
        let lab = lab_of(fixtures::lab_scene());
        let asked = Cell::new(0);
        let plan = plan_song(&chart, fixtures::decider(), 1, Some(&lab), || {
            asked.set(asked.get() + 1);
            asked.get() < 3
        });
        assert!(plan.is_none());
        assert_eq!(asked.get(), 3);
    }

    /// Prints how long a plan of five minutes takes with and without the series:
    /// `cargo test -p visualizer planning_a_five_minute -- --nocapture`.
    #[test]
    fn planning_a_five_minute_song_with_series_is_quick() {
        let chart = fixtures::chart(&[(0.0, 100.0, 0.2), (100.0, 200.0, 0.9), (200.0, 300.0, 0.3)]);
        let lab = lab_of(fixtures::lab_scene());
        let time = |lab: Option<&PlanLab>| {
            let start = Instant::now();
            let plan = plan_song(&chart, fixtures::decider(), 1, lab, || true).unwrap();
            (start.elapsed(), plan)
        };
        let (without, _) = time(None);
        let (with, plan) = time(Some(&lab));
        eprintln!("plan of 300 s: {without:.2?} without series, {with:.2?} with");
        assert_eq!(plan.series.unwrap().buckets, 6000);
    }

    #[test]
    fn equal_loudness_dense_section_cuts_more_often_than_sparse_with_same_tier_and_looks() {
        let sections = [(0.0, 80.0, 0.5), (80.0, 160.0, 0.5)];
        let lab = lab_of(fixtures::lab_scene());
        let sparse_then_dense = fixtures::chart_felt(&sections, 120.0, 4.5, &[3.0, 7.0]);
        let flat = fixtures::chart_felt(&sections, 120.0, 4.5, &[4.5, 4.5]);
        let varied = planned_with(&sparse_then_dense, &lab, 1);
        let plain = planned_with(&flat, &lab, 1);

        // Both sections are equal-loudness Normal sections, and tier and looks are unchanged.
        assert_eq!(varied.sections[0].tier, Tier::Normal);
        assert_eq!(varied.sections[1].tier, Tier::Normal);
        assert_eq!(
            varied.sections.iter().map(|s| s.tier).collect::<Vec<_>>(),
            plain.sections.iter().map(|s| s.tier).collect::<Vec<_>>()
        );
        assert_eq!(varied.looks, plain.looks);

        let intervals = |plan: &SongPlan, start: f64, end: f64| -> Vec<f64> {
            let times: Vec<f64> = plan
                .cuts
                .iter()
                .filter(|c| c.fill == 0 && c.time >= start && c.time < end)
                .map(|c| c.time)
                .collect();
            times.windows(2).map(|w| w[1] - w[0]).collect()
        };
        let plain_first = intervals(&plain, 0.0, 80.0);
        let plain_second = intervals(&plain, 80.0, 160.0);
        assert_eq!(plain_first.len(), plain_second.len());
        let sparse = intervals(&varied, 0.0, 80.0);
        let dense = intervals(&varied, 80.0, 160.0);
        let mean = |xs: &[f64]| xs.iter().sum::<f64>() / xs.len() as f64;
        assert!(
            dense.len() > sparse.len(),
            "dense cuts {} vs sparse cuts {}",
            dense.len(),
            sparse.len()
        );
        assert!(
            mean(&dense) < mean(&sparse),
            "dense mean {} vs sparse mean {}",
            mean(&dense),
            mean(&sparse)
        );
    }
}
