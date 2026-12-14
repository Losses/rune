# Station covers

The `generative-art` crate draws the cover art of smart radio stations. It runs on the CPU, has no platform code, and returns plain RGBA pixels, so the hub can render covers on every platform Rune builds for.

This document explains how a cover is made, how to turn a station's recommendation profile into drawing parameters, and what rendering costs.

## How a cover is made

A cover comes from one call:

```rust
use generative_art::{Ramp, RampName, Style, render, seed_from_key};

let style: Style = serde_json::from_str(
    r#"{"style": "braid", "widths": [0.3, 0.24, 0.2], "twists": 1.8,
        "tightness": 0.45, "sway": 0.46, "slope": 0.6}"#,
)?;
let cover = render(&style, &Ramp::named(RampName::Dusk), seed_from_key("braid/dusk/1"), 512);
// cover.rgba: opaque 8-bit sRGB, rows top to bottom, cover.width * cover.height * 4 bytes
```

It takes three inputs, and each decides a different part of the picture:

- The style and its drawing parameters decide what is drawn: which shapes, how dense, how sharp. Every parameter is named for what it changes in the picture. None of them knows about stations, moods or audio features.
- The ramp decides every colour. A style never invents a colour: it reads positions along the ramp and its accent.
- The seed decides everything left to chance: exact positions, which of several shapes, small jitters.

Straight edges of upright rectangles land on whole pixels at every size, so tile borders and keys stay crisp on small covers and shapes that meet leave no seam. Curves and features thinner than a pixel are anti-aliased.

The same inputs always give the same pixels, whatever the number of threads. On another platform the maths library can round the last bit of a sine or an exponential differently. That moves a few pixels by a level or two, and in rare places it can shift an edge.

Parameters are plain serde data. A `Style` is a JSON object tagged by `style` (`glow`, `aura`, `dot_screen`, `window_light`, `mesh_gradient`, `fog`, `flow_field`, `harmonograph`, `braid`, `marble`, `chladni`, `halftone`, `bauhaus`, `truchet`, `stripes`, `prism`, `offset_bands`, `mosaic`, `sequencer`, `big_glyph`) with its fields in camelCase. Fractions run from 0 to 1 unless a parameter says otherwise. The look was tuned inside the ranges given below; values outside them still render without errors.

## From a station to a cover

1. Choose the style for the station. That is a product decision. Every style can draw every station.
2. Fill in the style's parameters from the station profile with the rules under "Styles" below.
3. Choose the ramp.
4. Make the seed.
5. Render at the size the cover is shown at, and cache the result.

### The station profile

The rules read these fields of a station's recommendation profile:

- The Tone dimensions: valence, energy, danceability, acousticness and instrumentalness, each from 0 to 1.
- BPM.
- The key as a pitch class from 0 (C) to 11 (B), and whether the mode is minor.
- Instrument weights: each instrument's share of the station, adding up to about 1. The instruments the rules know are piano, electric piano, acoustic guitar, electric guitar, bass, strings, vocals, drums, percussion, electronic beats, synth, flute, brass, saxophone and harp.
- The hour, for the five time stations only: dawn 6, day 13, dusk 18, night 21, midnight 0.

Two rules are shared by several styles:

- Light position from the hour: 6 gives `lowLeft`, 13 gives `high`, 18 gives `lowRight`, 21 gives `below` and 0 gives `top`. A station without an hour gets `anywhere`, a spot on a ring around the centre that the seed picks.
- Top instruments are the instruments sorted by weight, largest first.

### Ramps

A ramp is five OKLCH stops from dark to light, an accent colour, and a flag that says whether covers sit on the dark end (night ramps) or on the light end. There are 33 built-in ramps, all reachable through `RampName`:

- Thirteen station ramps, each named after its station: `dawn`, `day`, `dusk`, `night`, `midnight`, `energy`, `relax`, `happy`, `soft`, `jazz`, `lyric`, `dance` and `burn`. A built-in station uses the ramp of its own name.
- Twelve light library ramps: `terracotta`, `celadon`, `wheat`, `lavender`, `coral`, `glacier`, `sakura`, `sage`, `dune`, `lagoon`, `olive` and `smoke`.
- Eight dark library ramps: `deepsea`, `aurora`, `embers`, `wine`, `rain`, `pine`, `amethyst` and `verdigris`.

Each library ramp follows one real light or material and keeps the even lightness steps and the moderate chroma of the station ramps. Its accent sits at a contrasting hue. The library is for stations without a ramp of their own; which station gets which ramp is a product decision. A caller can also build a ramp with `Ramp::new`.

### Seeds

`seed_from_key` turns a text key into a seed. Use the key `<style key>/<station>/<n>` with `n` starting at 1; to offer another variant of a cover, count `n` up. A station's cover then stays the same across launches and devices.

The covers were curated with these style keys, and using them gives exactly the curated pictures: `glow`, `aura`, `dots` (dot screen), `blinds` (window light), `mesh` (mesh gradient), `fog`, `flow` (flow field), `harmo` (harmonograph), `braid`, `warp` (marble), `chladni`, `halftone`, `bauhaus`, `truchet`, `bands` (stripes), `prism`, `offset` (offset bands), `mosaic` and `seq` (sequencer).

## Styles

Each style lists its parameters with their range and the rule that fills them from the station profile.

### Glow (`glow`)

Lenses and crescents of light spread out from a source and blur with distance.

- `layout` (`auto`, `swell`, `broadcast`, `side`, `corner`): `auto`, which lets the seed pick one of the other four.
- `spacing` (0.5 to 1.7, distance between waves): 100 / BPM.
- `thickness` (thickness of each wave): energy.
- `irregularity` (how unevenly waves are spaced and sized): 1 - danceability.
- `defocus` (depth-of-field blur): acousticness.
- `sourceGlow` (the glowing source of the broadcast layout, drawn above 0.4): 1 - instrumentalness.

### Aura (`aura`)

Soft colour fields surround one key light, and noise warps them.

- `light` (light position): from the hour.
- `lightSize`: acousticness.
- `lightStrength`: energy.
- `spark` (a small bright spot near the light): true, except for the night station.
- `warp`: energy.
- `grain`: acousticness.

### Dot screen (`dot_screen`)

A curved LED panel shows a spectrum. The camera looks at it from an angle with a shallow focus.

- `bars` (10 to 15): round(10 + 5 × danceability).
- `level` (overall bar height): energy.
- `rolloff` (how fast bars fall towards the high end): acousticness.
- `peaks` (raised parts of the spectrum, each `{center, width, gain}`): one peak for each of the four top instruments, at the instrument's band, with gain = weight × 1.35. Bands as center and width: bass 0.10 and 0.07, drums 0.16 and 0.08, electronic beats 0.18 and 0.09, synth 0.38 and 0.16, electric piano 0.42 and 0.11, piano 0.44 and 0.13, acoustic guitar 0.50 and 0.10, saxophone 0.50 and 0.08, electric guitar 0.52 and 0.10, brass 0.55 and 0.09, vocals 0.56 and 0.08, strings 0.60 and 0.12, harp 0.66 and 0.10, percussion 0.72 and 0.10, flute 0.76 and 0.07. Any other instrument gets 0.50 and 0.12.
- `phase` (ripple phase along the bars, any number): BPM.
- `holdOffset` (which bars show their peak dot one step higher, any whole number): the key.
- `defocus`: acousticness.

### Window light (`window_light`)

Light comes through a window or filter and lands on the back wall of a small room. The edge of a shadow is crisp near the window frame and softens with the distance the light travels, as real shadows do.

- `window`: the scene. The built-in stations each have their own: dawn `curtain`, day `cross`, dusk `blinds`, night `rain`, midnight `round` (bamboo outside a round window), energy `leaves`, relax `pool` (caustics from water), happy `stained` (stained glass), soft `shoji`, jazz `shutters`, lyric `arch`, dance `glass` (glass blocks), burn `bands` (a close crop of wide blind stripes). Other stations: `shoji` when acousticness is above 0.6, else `leaves` when energy is above 0.7, else `blinds`.
- `light` (`lowSun`, `highSun`, `sun`, `moon`, `lamp`): hour 21 gives `lamp` (a street lamp outside), 0 gives `moon`, 6 and 18 give `lowSun`, 13 gives `highSun`, anything else `sun`.
- `lightPos` (where the light comes from in the `bands` scene): from the hour.
- `slats` (number of slats of blinds and shutters): danceability.
- `slatOpen` (how far blinds and shutters are open): valence.
- `softness` (softness of shadow edges): acousticness.
- `intensity` (brightness of the light): energy.
- `wind` (the plant outside moves; above 0.6 its shadow doubles): energy.

### Mesh gradient (`mesh_gradient`)

Colour control points sit on a warped grid and blend smoothly.

- `direction` (direction of the light-to-dark run, in turns): key / 12.
- `warp` (how far control points leave the grid): energy.

### Fog (`fog`)

The silhouette of an instrument stands in fog. It is sharp near one focus point and fades into haze away from it.

- `subject` (`piano`, `acoustic`, `electric`, `bass`, `cello`, `mic`, `drums`, `pads`, `synth`, `epiano`, `flute`, `brass`, `sax`, `harp`): the instrument whose weight most exceeds its average over the thirteen built-in stations, so each station shows what sets it apart. Piano draws `piano`, acoustic guitar `acoustic`, electric guitar `electric`, bass `bass`, strings `cello`, vocals `mic`, drums and percussion `drums`, electronic beats `pads`, synth `synth`, electric piano `epiano`, flute `flute`, brass `brass`, saxophone `sax` and harp `harp`. Any other instrument draws `mic`.
- `lean` (tilt in radians, -0.27 to 0.27): ((key mod 7) - 3) × 0.09.
- `fog` (fog density): acousticness.

### Flow field (`flow_field`)

Thick lines following a smooth flow field without touching.

- `bend` (how much the field bends): energy.
- `direction` (main direction, in half turns): key / 12.
- `uniformWidth` (two line widths instead of three): danceability above 0.6.
- `gap` (0.5 to 1.7, gap between lines): 100 / BPM.

### Harmonograph (`harmonograph`)

A two-pendulum harmonograph draws a trace that builds up like light on film.

- `ratio` (frequency ratio of the pendulums): for a major key, `3:2`, `5:4`, `4:3` or `5:3`; for a minor key, `6:5`, `8:5`, `7:5` or `9:7`; in both cases the one at position key mod 4.
- `detune` (drift off the ratio, which turns the figure): 1 - danceability.
- `turns` (how long the pen runs): energy.
- `rotation` (in half turns): key / 12.

### Braid (`braid`)

Three knitted strands are braided across the cover and lie on the ground under a soft window light. The shadows come from the strands' heights, so they are sharp next to a strand and soften further away.

- `widths` (thickness of each strand, three numbers): the weights of the three top instruments; a station with fewer than three instruments fills the rest with 0.12.
- `twists` (1.5 to 2.8, crossings along the braid): 1.2 + (BPM - 60) / 70, clamped to the range.
- `tightness` (how tightly the strands are pulled together): energy.
- `sway` (side-to-side sway): danceability.
- `slope` (rising angle in radians, about 0.3 to 0.9): 0.48 + 0.3 × valence - ((key mod 5) - 2) × 0.03.

### Marble (`marble`)

Domain-warped noise in the bands of a marbled paper.

- `warp`: energy.
- `edgeSoftness` (how soft the band edges are): acousticness.

### Chladni (`chladni`)

Sand gathered on the nodal lines of a vibrating plate.

- `complexity` (complexity of the vibration mode): energy.
- `secondMode` (weight of a second mode mixed in): 1 for a minor key, 0 for a major key.
- `sandWidth` (width of the sand lines): acousticness.

### Halftone (`halftone`)

A screen of round dots that grow along a gentle gradient.

- `angle` (screen angle in degrees, 15 to 180 in steps of 15): key × 15 + 15.
- `density` (density of the dot screen): danceability.
- `strongGround` (the ground comes from the middle of the ramp; light ramps only): true for the energy station, false for the others.

### Bauhaus (`bauhaus`)

A grid of flat geometric tiles.

- `grid` (tiles per side, 2 to 4): 2 + round(2 × danceability).
- `hero` (the first tile is one large circle): instrumentalness below 0.45.

### Truchet (`truchet`)

Quarter-circle Truchet tiles in two colours.

- `cells` (tiles per side, 3 to 5): 3 + min(2, round((BPM - 60) / 45)).
- `invert` (swaps which colour is ground and which is shape): true for a minor key.

### Stripes (`stripes`)

Tilted flat stripes.

- `angle` (tilt in degrees, 25 to 65): 25 + (key mod 6) × 8.
- `count` (number of stripes, 4 to 9): 4 + round((BPM - 60) / 25), clamped to the range.
- `uniform` (all stripes the same width): danceability above 0.6.

### Prism (`prism`)

Stacked triangular layers pointing to one side.

- `layers` (4 to 7): 4 + round(3 × energy).
- `spacing` (0.5 to 1.7, distance between layers): 100 / BPM.

### Offset bands (`offset_bands`)

Vertical columns of soft colour bands are shifted against each other.

- `columns` (3 or 4): 3 when danceability is below 0.42, else 4.
- `bands` (bands per column height, 4 to 6): 4 + round(2 × energy).
- `stagger` (0 to 0.75, how far columns shift against each other): 0.5 × danceability × (0.5 + energy).
- `jitter` (random extra shift per column): 1 - danceability.
- `startStep` (0 to 6, where the colour sequence starts): key mod 7.
- `lightPos` (which side the columns brighten towards): from the hour.

### Mosaic (`mosaic`)

A treemap of tiles is sized by weight, and each tile holds a flat shape. The first tile takes the strong colour.

- `tiles` (a list of `{shape, weight}`): the four top instruments with their weights, largest first. Piano and electric piano draw `keys`, acoustic and electric guitar `guitar`, strings `wave`, harp `arch`, flute `holes`, electronic beats `steps`, drums and percussion `sticks`, synth `square`, bass `bass`, vocals `mic`, and any other instrument `bell`.

### Sequencer (`sequencer`)

A quarter of a step sequencer ring with its pattern and playhead.

- `groove` (`fourFloor`, `backbeat`, `swing`): `swing` when danceability is below 0.45 and acousticness above 0.5; otherwise `fourFloor` when danceability is above 0.6; otherwise `backbeat`.
- `offbeats` (quiet hits on the offbeats of sixteen-step grooves): energy above 0.5.
- `playhead` (the step the playhead is on): round(BPM) mod 12 for `swing`, mod 16 for the others.

### Big glyph (`big_glyph`)

A Swiss poster: one character or word is set larger than the cover and runs off its edges, over six thin columns, with a large number and a small caption in the top right corner. Half the covers repeat the lettering as an outline shifted up and to the right; the others cut one thin band out of it and shift the band sideways in the accent colour. The seed picks which, and where the lettering sits.

- `lettering`: what the large letters say, one of two kinds:
  - `{"kind": "word", "word": …, "language": …}`: a built-in word (see "Lettering" below). The word is the station's channel in the audio analysis: dawn `morning`, day `daytime`, dusk `evening`, night `night`, midnight `midnight`, energy `energetic`, relax `relax`, happy `upbeat`, soft `mellow`, jazz `lounge`, lyric `emotional`, dance `dance`, burn `extreme`. The language follows the interface: `chinese` for every Chinese interface language, `japanese`, `korean`, and `english` for every other language.
  - `{"kind": "number", "digits": …}`: the hour with two digits for time stations (`06`), the rounded BPM for the others.
- `cornerNumber` (set large in the corner): the rounded BPM, empty when the lettering is the number.
- `caption` (one small line under it): `BPM`, two spaces and the key, with `m` for minor, for example `BPM  A♭m`. The keys are C, C♯, D, E♭, E, F, F♯, G, A♭, A, B♭ and B.

A single Chinese, Japanese or Korean character is set larger than the cover and cropped. Anything longer is fitted to the cover width, one line for each part between `|` marks. Whether a station shows its word or its number is a product decision.

### Lettering

Covers draw text only from a fixed set of glyph outlines stored in the crate, so they need no fonts on the device and look the same on every platform.

- The words are the names the audio analysis uses for its channels, moods, genres and instruments: 161 in all, in `generative-art/src/lettering/words.rs`. `generative_art::words()` lists them and `generative_art::word(id)` finds one. Each has an English form in capitals, a Chinese form in Traditional characters, a Japanese form and a Korean form; a `|` marks where it breaks onto a new line. Channels and moods are mostly one character in Chinese and Japanese and one or two syllables in Korean. Genres and instruments are short words.
- Latin text (English words, digits, the corner number and the caption) can use every printable ASCII character except the backtick, plus `♯` and `♭`. A character without a glyph is left out.
- The outlines come from the LINE Seed fonts by LY Corporation, under the SIL Open Font License 1.1: LINE Seed TW ExtraBold for Chinese, LINE Seed JP ExtraBold for Japanese, LINE Seed Sans KR Bold for Korean and LINE Seed Sans Heavy and Bold for Latin text. `♯` and `♭` come from LINE Seed JP, because LINE Seed Sans has neither. The licence and copyright notices sit next to the data in `src/lettering/OFL.txt`.
- Korean is lighter than Chinese and Japanese: Bold is the heaviest weight of LINE Seed Sans KR. Stroking the Korean outlines to match was measured and rejected. Neighbouring jamo in syllables such as 셜, 영 and 렬 touch after 0.004 to 0.010 em on each side, and matching the other scripts needs about 0.027 em.
- `src/lettering/glyphs.bin` holds 742 glyphs in 194 KB: 198 Chinese, 145 Japanese, 207 Korean and twice 96 Latin glyphs, with points in half font units so the curves stay exact. Its format is described in `src/lettering/mod.rs`.

To change a word, edit `words.rs`, then write `glyphs.bin` again from the fonts, which are downloaded from <https://seed.line.me> (the TrueType files):

```text
cargo run -p generative_art --example extract_glyphs -- \
    chinese=LINESeedTW_TTF_Eb.ttf japanese=LINESeedJP_TTF_Eb.ttf \
    japanese-bold=LINESeedJP_TTF_Bd.ttf korean=LINESeedKR-Bd.ttf \
    latin=LINESeedSans_He.ttf latin-bold=LINESeedSans_Bd.ttf
```

The tool takes exactly the characters the words use and fails if a font lacks one.

## Performance

Every style renders on the CPU with rayon, in parallel rows. Times below are the median and the slowest of the thirteen station covers, in milliseconds, measured with the release build on an AMD Ryzen 7 8845HS (8 cores, 16 threads) with `RAYON_NUM_THREADS` set to the thread count shown. They include drawing only, without PNG encoding. The machine was running other work at a load average of about 9, which adds roughly a fifth to the single-thread times.

| Style | 512 px, 16 threads | 512 px, 4 threads | 512 px, 1 thread | 1024 px, 16 threads |
|---|---|---|---|---|
| Glow | 15 / 26 | 20 / 27 | 50 / 66 | 58 / 80 |
| Aura | 4 / 4 | 6 / 7 | 22 / 24 | 14 / 19 |
| Dot screen | 3 / 4 | 8 / 9 | 17 / 20 | 14 / 16 |
| Window light | 7 / 20 | 14 / 37 | 51 / 146 | 26 / 77 |
| Mesh gradient | 6 / 7 | 10 / 11 | 32 / 35 | 28 / 31 |
| Fog | 6 / 8 | 7 / 13 | 22 / 27 | 18 / 22 |
| Flow field | 3 / 3 | 3 / 4 | 4 / 4 | 5 / 7 |
| Harmonograph | 14 / 19 | 16 / 23 | 33 / 40 | 41 / 48 |
| Braid | 42 / 53 | 81 / 102 | 269 / 336 | 157 / 195 |
| Marble | 8 / 12 | 18 / 20 | 57 / 63 | 31 / 36 |
| Chladni | 6 / 8 | 12 / 15 | 44 / 48 | 21 / 25 |
| Halftone | 1 / 2 | 1 / 2 | 1 / 2 | 2 / 4 |
| Bauhaus | 1 / 2 | 1 / 2 | 1 / 2 | 4 / 5 |
| Truchet | 2 / 3 | 5 / 6 | 18 / 19 | 9 / 10 |
| Stripes | 1 / 2 | 1 / 1 | 2 / 4 | 3 / 4 |
| Prism | 7 / 8 | 7 / 8 | 8 / 9 | 26 / 32 |
| Offset bands | 3 / 4 | 5 / 6 | 19 / 19 | 9 / 10 |
| Mosaic | 2 / 4 | 2 / 3 | 2 / 4 | 7 / 9 |
| Sequencer | 1 / 1 | 1 / 2 | 2 / 2 | 2 / 4 |
| Big glyph | 1 / 2 | 1 / 2 | 1 / 2 | 3 / 4 |

The slowest window light covers are the leaves and rain scenes. Braid is the most expensive style because it ray-marches its own shadows. Times have not been measured on ARM boards yet.

What keeps rendering fast:

- Per-pixel work runs in parallel rows. Randomness drawn inside a pixel loop comes from a counter-based generator that can jump to any position, so rows run in any order and still draw the numbers a single pass would.
- Blurs are three box passes with running sums, so their cost does not grow with the radius. Rows are summed four at a time, each with its own `f64` running sum. Columns are summed with `fearless_simd`, which picks the widest vector instructions the processor has at run time (SSE4.2, AVX2, AVX-512 or NEON). Column sums round every value to a power-of-two grid chosen from the largest value, which keeps them exact. A block of rows can then start its own sum, and the result is the same on any number of threads.
- Film grain draws eight random values at a time with `fearless_simd`, the same values the generator gives one by one.
- Heavy fields are computed at reduced resolution where the picture allows it (aura at half size, upscaled with a bicubic filter in parallel bands).
- Braid's shadow rays stop as soon as a precomputed bound on the strands ahead proves that no later sample can change the result, and its sky occlusion uses a table of sample distances.
- Inner loops avoid `floor`, which is a library call on baseline x86-64, and keep data that a ray reads together in one cache line.

Every optimisation was checked against the plain output and changes no pixel. The one exception is the blur's grid, which rounds away float residue far below one 8-bit step; the covers still match the reference renders at 512 pixels.

## Integration notes

- Render once and cache the image. Covers do not animate.
- Render at the size the cover is shown at in device pixels. 512 px covers grid tiles up to 256 logical pixels at a device pixel ratio of 2.
- Rendering blocks the calling thread and uses rayon's global pool. In the hub, call it from a blocking task (`tokio::task::spawn_blocking`).
- Key the cache by the style's JSON, the ramp, the seed, the size and the app version, so a release that changes a style replaces its old covers.
- The output is sRGB RGBA8 with alpha 255 everywhere, so straight and premultiplied alpha agree. Flutter can take it as raw pixels (`decodeImageFromPixels`) or as an encoded PNG.

## Tests

`cargo test -p generative_art` runs these checks, and unit tests that hold the blur to plain running sums bit for bit, to the same result on any number of threads, and to exact zeros out of its reach:

- Every style draws every one of the thirteen stations with the parameters in `generative-art/tests/data/stations.json`, and each cover is compared with its recorded reference. A reference has three parts: a 16 by 16 thumbnail of block means for colour and composition, 256 single pixels at scattered places for fine structure, and the mean difference between neighbouring pixels for grain and sharpness. The thumbnails and pixels are stored as images in `tests/data/` and can be looked at. The limits were checked by mutation: changing a light direction, a grain strength, a slat count, a slat opening or the dither makes the test fail. They leave room for the last-bit rounding differences between maths libraries.
- The same inputs give the same pixels.
- Another seed gives another cover.
- Small and odd sizes (1, 2, 3, 7 and 33 pixels) render and stay opaque.
- Every parameter set to zero, past its range or to an empty list still renders.
- Every cover comes out byte for byte the same on one thread and on four.
- Four stations of every style drawn at 256 pixels shrink to the same thumbnail as at 128 pixels, within 6 levels on average. This catches faults that only show on large covers. A blur that summed in `f32` left streaks across empty parts of the harmonograph at 256 pixels and above, and failed both this test and the one before.
- Every ramp gives its own colours.
- Every built-in word is lettered in every language, and unit tests check that every character of every word has a glyph, that outlines decode to the shapes in the fonts, and that Latin characters inside a Chinese, Japanese or Korean word come from the Latin face.

After an intended change to a style, record new references with `GENERATIVE_ART_BLESS=1 cargo test -p generative_art --test golden` and look at `tests/data/thumbnails.png` before committing.

## Dependencies

- `tiny-skia` 0.11 (with `std` and `simd`) fills and strokes vector shapes with anti-aliasing, clips and blends. It is pure Rust.
- `rayon` runs rows in parallel.
- `fearless_simd` 1.2 writes vector code once for every instruction set and chooses at run time. The visualizer uses it already.
- `serde` reads and writes the parameters.
- `ttf-parser` 0.25 reads the fonts in the glyph extraction tool only. It is a development dependency and is not built into the library.
