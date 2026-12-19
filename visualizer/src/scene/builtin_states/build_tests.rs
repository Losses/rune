//! What the `build` input and the `contrast = "dynamics"` of the bindings do to the twelve
//! built-in scenes.

use std::collections::BTreeSet;
use std::time::Instant;

use super::BuiltinSceneState;
use super::testkit::{Parts, frame_input, run};
use crate::builtin::SCENES;
use crate::rhythm::Rhythm;
use crate::scene::rv::DeviceTier;
use crate::scene::{Scene, Source};

/// The manifest of each built-in scene, parsed, with its folder's name.
fn manifests() -> Vec<(&'static str, toml::Table)> {
    SCENES
        .iter()
        .map(|(dir, files)| {
            let (_, bytes) = files
                .iter()
                .find(|(path, _)| *path == "scene.toml")
                .expect("a scene has a manifest");
            let text = std::str::from_utf8(bytes).unwrap();
            (*dir, text.parse::<toml::Table>().unwrap())
        })
        .collect()
}

fn binds(table: &toml::Table) -> &[toml::Value] {
    table["bind"].as_array().unwrap()
}

/// The `contrast = "dynamics"` of the bindings is on every `follow` of `intensity` and on nothing
/// else (the rule DYN): 14 of them in the 12 scenes.
#[test]
fn the_rule_dyn_holds_for_every_intensity_follow_and_for_nothing_else() {
    let mut contrasts = 0;
    for (dir, table) in manifests() {
        for bind in binds(&table) {
            let target = bind["target"].as_str().unwrap();
            let on = bind
                .get("when")
                .and_then(|when| when.get("contrast"))
                .and_then(toml::Value::as_str);
            let follows_intensity = bind["source"].as_str() == Some("intensity")
                && bind["how"].as_str() == Some("follow");
            if follows_intensity {
                assert_eq!(on, Some("dynamics"), "{dir}: {target} follows intensity");
            } else {
                assert_eq!(on, None, "{dir}: {target} is not a follow of intensity");
            }
            contrasts += usize::from(on.is_some());
        }
    }
    assert_eq!(contrasts, 14);
}

/// `build` is the last input of every scene, so that no index a shader reads moves, and it is
/// bound the same way in each (Neon Street's own param is called `build`: the input is
/// `build_signal` there, an id being one name for inputs and params alike).
#[test]
fn build_is_the_last_input_of_every_scene_and_bound_the_same_way() {
    for (dir, table) in manifests() {
        let inputs = table["input"].as_array().unwrap();
        let id = if dir == "neon-street" {
            "build_signal"
        } else {
            "build"
        };
        assert_eq!(inputs.last().unwrap()["id"].as_str(), Some(id), "{dir}");
        let bind = binds(&table)
            .iter()
            .find(|bind| bind["target"].as_str() == Some(id))
            .unwrap_or_else(|| panic!("{dir} has no bind of {id}"));
        assert_eq!(bind["source"].as_str(), Some("build"), "{dir}");
        assert_eq!(bind["how"].as_str(), Some("follow"), "{dir}");
        assert_eq!(bind["when"]["smooth"].as_float(), Some(0.5), "{dir}");
        assert_eq!(bind["fallback"].as_str(), Some("rest"), "{dir}");
        assert_eq!(
            binds(&table)
                .iter()
                .filter(|bind| bind["source"].as_str() == Some("build"))
                .count(),
            1,
            "{dir}: only this bind reads build"
        );
    }
}

/// Neon Street keeps the slots its shaders read by position: the param `build_bars` and the
/// inputs `next_energy` and `cue_in` stay though nothing reads them any more.
#[test]
fn neon_street_keeps_the_slots_it_no_longer_reads() {
    let (_, table) = manifests()
        .into_iter()
        .find(|(dir, _)| *dir == "neon-street")
        .unwrap();
    let has = |key: &str, id: &str| {
        table[key]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"].as_str() == Some(id))
    };
    assert!(has("param", "build_bars"));
    assert!(has("input", "next_energy"));
    assert!(has("input", "cue_in"));
}

/// The bindings of `table` with `contrast` taken off, as the bindings text `set_bindings` takes.
fn without_contrast(table: &toml::Table) -> String {
    let mut text = toml::Table::new();
    text.insert("input".into(), table["input"].clone());
    let mut binds = table["bind"].clone();
    for bind in binds.as_array_mut().unwrap() {
        if let Some(when) = bind.get_mut("when").and_then(toml::Value::as_table_mut) {
            when.remove("contrast");
        }
    }
    text.insert("bind".into(), binds);
    toml::to_string(&text).unwrap()
}

/// Where the music cannot be measured, `dynamics` is its neutral value and the bindings read what
/// they read before `contrast` was on them: a cold start gives the same inputs, bit for bit, and
/// `build` is 0 (I-C).
#[test]
fn a_cold_start_gives_the_inputs_it_gave_before() {
    for ((dir, table), (_, files)) in manifests().into_iter().zip(SCENES.iter()) {
        let load = || Scene::load_from(Source::Embedded(files), 48_000).unwrap();
        let (mut with, mut without) = (load(), load());
        without.set_bindings(&without_contrast(&table)).unwrap();
        let rhythm = Rhythm::default();
        let base = Instant::now();
        for index in 0..90 {
            let input = frame_input(&rhythm, base, index, [320.0, 180.0], DeviceTier::T0);
            let a = with.step(&input, 1.0).inputs;
            let b = without.step(&input, 1.0).inputs;
            let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&a), bits(&b), "{dir}, frame {index}");
            assert_eq!(*a.last().unwrap(), 0.0, "{dir}: build with no chart");
        }
    }
}

/// The scenes' names with the frames to run them for (the software rasters are slow).
const SCENES_RUN: [(&str, u32); 12] = [
    ("Aquarium", 30),
    ("Armillary", 6),
    ("Bellamy", 12),
    ("City Craft", 30),
    ("CRT Wall", 6),
    ("Emoji Tunnel", 6),
    ("Endless Subway", 12),
    ("Growth", 6),
    ("Meadow", 6),
    ("Neon Street", 6),
    ("Paperclip", 6),
    ("Torii Sea", 6),
];

fn run_scene(parts: &Parts, b: f32, frames: u32) -> Vec<super::testkit::Out> {
    let state = BuiltinSceneState::from_name(&parts.name).unwrap();
    run(parts, state, |_| (b, 0), frames, |s, c| s.update(c)).1
}

/// `build` drives geometry and motion, never the picture's exposure, bloom, tone or grain: the
/// first nine floats of `post` are the same with `build` at 0 and at 1, in every scene.
#[test]
fn build_does_not_reach_the_post_parameters() {
    for (name, frames) in SCENES_RUN {
        let parts = Parts::of(name);
        let (rest, full) = (
            run_scene(&parts, 0.0, frames),
            run_scene(&parts, 1.0, frames),
        );
        for (i, (a, b)) in rest.iter().zip(&full).enumerate() {
            let bits = |post: &[f32]| post[..9].iter().map(|v| v.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&a.post), bits(&b.post), "{name}, frame {i}");
        }
    }
}

/// What a CPU scene's picture is made of: its set of colours (without alpha), its alpha and its
/// mean brightness.
fn picture(out: &super::testkit::Out) -> (BTreeSet<[u8; 3]>, Vec<u8>, f64) {
    let rgba = &out
        .surface
        .as_ref()
        .expect("a CPU scene draws a surface")
        .rgba;
    let pixels = rgba.as_chunks::<4>().0;
    let colours = pixels.iter().map(|p| [p[0], p[1], p[2]]).collect();
    let alpha = pixels.iter().map(|p| p[3]).collect();
    let luma = |p: &[u8; 4]| {
        (0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])) / 255.0
    };
    let mean = pixels.iter().map(luma).sum::<f64>() / pixels.len() as f64;
    (colours, alpha, mean)
}

/// The three CPU rasters: what `build` moves is geometry, so their alpha stays the same and the
/// mean brightness of the picture moves by no more than one step of an 8-bit display. (The
/// palettes they draw in are held by a test in each scene's module: the picture's own set of
/// colours is a different one when the geometry moves, as it shades and blends.)
#[test]
fn build_leaves_the_palette_the_alpha_and_the_mean_brightness_of_the_cpu_scenes() {
    let step = 1.0 / 255.0;
    for (name, frames) in SCENES_RUN {
        if !matches!(name, "Aquarium" | "City Craft" | "Endless Subway") {
            continue;
        }
        let parts = Parts::of(name);
        let rest = run_scene(&parts, 0.0, frames);
        let full = run_scene(&parts, 1.0, frames);
        for (i, (a, b)) in rest.iter().zip(&full).enumerate() {
            let ((colours_a, alpha_a, mean_a), (colours_b, alpha_b, mean_b)) =
                (picture(a), picture(b));
            assert_eq!(alpha_a, alpha_b, "{name}, frame {i}: alpha");
            let difference = (mean_a - mean_b).abs();
            println!(
                "{name}, frame {i}: {} against {} colours, mean {mean_a:.6} against {mean_b:.6} \
                 (difference {:.3} steps)",
                colours_a.len(),
                colours_b.len(),
                difference / step
            );
            assert!(
                difference <= step,
                "{name}, frame {i}: the mean brightness moved by {} steps",
                difference / step
            );
        }
    }
}

/// Paperclip and Bellamy draw on the GPU: what `build` changes in the state is geometry. In
/// Paperclip it is the lens alone; in Bellamy every colour, theme and word slot stays as it was.
#[test]
fn build_moves_no_colour_slot_of_paperclip_or_bellamy() {
    let paperclip = Parts::of("Paperclip");
    let (rest, full) = (run_scene(&paperclip, 0.0, 6), run_scene(&paperclip, 1.0, 6));
    for (i, (a, b)) in rest.iter().zip(&full).enumerate() {
        assert_eq!(a.state.len(), b.state.len());
        for (at, (x, y)) in a.state.iter().zip(&b.state).enumerate() {
            if at != 3 {
                assert_eq!(x.to_bits(), y.to_bits(), "Paperclip, frame {i}, slot {at}");
            }
        }
    }
    assert!(full.last().unwrap().state[3] < rest.last().unwrap().state[3]);

    use super::bellamy::blocks;
    let bellamy = Parts::of("Bellamy");
    let (rest, full) = (run_scene(&bellamy, 0.0, 12), run_scene(&bellamy, 1.0, 12));
    // The lanes that hold a colour, a theme value or a word.
    let mut colour_lanes = vec![
        blocks::CANVAS * 4 + 2,
        blocks::CANVAS * 4 + 3,
        blocks::CLOCK * 4 + 1,
        blocks::FACE * 4 + 2,
    ];
    for mark in 0..16 {
        colour_lanes.push((blocks::MARKS + 2 * mark + 1) * 4 + 2);
        colour_lanes.push((blocks::MARKS + 2 * mark + 1) * 4 + 3);
    }
    let mut moved = false;
    for (i, (a, b)) in rest.iter().zip(&full).enumerate() {
        for &lane in &colour_lanes {
            assert_eq!(
                a.state[lane].to_bits(),
                b.state[lane].to_bits(),
                "Bellamy, frame {i}, lane {lane}"
            );
        }
        moved |= a.state != b.state;
    }
    assert!(moved, "the sheep does crouch");
}

/// `build` never reaches what carries over from one frame to the next: after many frames at full
/// `build` the camera of Aquarium and City Craft, and the place of every fish, are bit for bit
/// what they are with `build` at 0.
#[test]
fn build_leaves_the_camera_and_the_fish_that_carry_over_as_they_were() {
    let frames = 60;
    let aquarium = Parts::of("Aquarium");
    let after = |b: f32| {
        let state = BuiltinSceneState::from_name("Aquarium").unwrap();
        match run(&aquarium, state, |_| (b, 0), frames, |s, c| s.update(c)).0 {
            BuiltinSceneState::Aquarium(st) => st.carried_over(),
            _ => unreachable!(),
        }
    };
    let (rest, full) = (after(0.0), after(1.0));
    assert!(rest.len() > 3, "the reef has fish");
    assert_eq!(rest, full, "Aquarium: camera, pace or fish moved by build");

    let city = Parts::of("City Craft");
    let after = |b: f32| {
        let state = BuiltinSceneState::from_name("City Craft").unwrap();
        match run(&city, state, |_| (b, 0), frames, |s, c| s.update(c)).0 {
            BuiltinSceneState::PixelCity(st) => st.carried_over(),
            _ => unreachable!(),
        }
    };
    assert_eq!(
        after(0.0),
        after(1.0),
        "City Craft: the camera moved by build"
    );
}

/// The three CPU scenes move a little with `build` (the walk, the look-ahead, the crouch): the
/// pictures are not the same ones.
#[test]
fn build_moves_the_cpu_scenes() {
    for name in ["Aquarium", "City Craft", "Endless Subway"] {
        let parts = Parts::of(name);
        let frames = 30;
        let rest = run_scene(&parts, 0.0, frames);
        let full = run_scene(&parts, 1.0, frames);
        let a = rest.last().unwrap();
        let b = full.last().unwrap();
        assert!(
            a.surface != b.surface || a.state != b.state,
            "{name}: build changes nothing"
        );
    }
}

/// The bindings of `table` as they were before `build` and `contrast`: no `contrast`, and no `build` input or bind.
fn before_build_and_contrast(table: &toml::Table) -> String {
    let mut text: toml::Table = without_contrast(table).parse().unwrap();
    let id = if table["input"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["id"].as_str() == Some("build_signal"))
    {
        "build_signal"
    } else {
        "build"
    };
    text["input"]
        .as_array_mut()
        .unwrap()
        .retain(|i| i["id"].as_str() != Some(id));
    text["bind"]
        .as_array_mut()
        .unwrap()
        .retain(|b| b["target"].as_str() != Some(id));
    toml::to_string(&text).unwrap()
}

/// The 99th percentile of the time of a frame, in microseconds.
fn p99(mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() * 99 / 100]
}

/// The cost of the `build` and `contrast` bindings (the `contrast` of 14 of them and the `build` bind of each
/// scene), by `Scene::step` over 10 000 frames of each scene with and without them, in the order
/// A B B A against drift. The median over the scenes of the ratio of the 99th percentiles has to
/// be 1.05 or less. `cargo test --release -p visualizer -- --ignored the_build_and_contrast_bindings --nocapture`
#[test]
#[ignore = "a benchmark: run it in release"]
fn the_build_and_contrast_bindings_cost_no_more_than_five_percent_of_a_frame() {
    const FRAMES: u32 = 10_000;
    let mut ratios = Vec::new();
    for ((dir, table), (_, files)) in manifests().into_iter().zip(SCENES.iter()) {
        let load = |text: Option<String>| {
            let mut scene = Scene::load_from(Source::Embedded(files), 48_000).unwrap();
            if let Some(text) = text {
                scene.set_bindings(&text).unwrap();
            }
            scene
        };
        let mut before = load(Some(before_build_and_contrast(&table)));
        let mut after = load(None);
        let rhythm = Rhythm::default();
        let base = Instant::now();
        let mut index = 0;
        let mut time = |scene: &mut Scene, frames: u32| {
            let mut times = Vec::new();
            for _ in 0..frames {
                let input = frame_input(&rhythm, base, index, [320.0, 180.0], DeviceTier::T0);
                let started = Instant::now();
                std::hint::black_box(scene.step(&input, 1.0));
                times.push(started.elapsed().as_secs_f64() * 1e6);
                index += 1;
            }
            times
        };
        let (mut a, mut b) = (Vec::new(), Vec::new());
        a.extend(time(&mut before, FRAMES / 2));
        b.extend(time(&mut after, FRAMES / 2));
        b.extend(time(&mut after, FRAMES / 2));
        a.extend(time(&mut before, FRAMES / 2));
        let ratio = p99(b.clone()) / p99(a.clone());
        println!(
            "{dir}: p99 {:.1} us before, {:.1} us after, ratio {ratio:.3}",
            p99(a),
            p99(b)
        );
        ratios.push(ratio);
    }
    ratios.sort_by(f64::total_cmp);
    let median = ratios[ratios.len() / 2];
    println!("median ratio of the 99th percentiles: {median:.3}");
    assert!(median <= 1.05, "the median ratio is {median:.3}");
}
