//! The drawing parameters of every style.
//!
//! Every parameter is named for what it changes in the picture. None of them knows about
//! stations, moods or audio features: a caller turns those into these values. Fractions run
//! from 0 to 1 unless a field says otherwise.

use serde::{Deserialize, Serialize};

/// One cover style with its drawing parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "style", rename_all = "snake_case")]
pub enum Style {
    /// Lenses and crescents of light spread out from a source and blur with distance.
    Glow(Glow),
    /// Soft colour fields surround one key light, and noise warps them.
    Aura(Aura),
    /// A curved LED panel shows a spectrum; the camera sees it at an angle with a shallow focus.
    DotScreen(DotScreen),
    /// Light comes through a window or filter and lands on the back wall of a small room.
    WindowLight(WindowLight),
    /// Colour control points sit on a warped grid and blend smoothly.
    MeshGradient(MeshGradient),
    /// The silhouette of an instrument in fog.
    Fog(Fog),
    /// Thick lines following a smooth flow field without touching.
    FlowField(FlowField),
    /// A two-pendulum harmonograph draws a trace that builds up like light on film.
    Harmonograph(Harmonograph),
    /// Three knitted strands braided across the cover.
    Braid(Braid),
    /// Domain-warped noise in the bands of a marbled paper.
    Marble(Marble),
    /// Sand gathered on the nodal lines of a vibrating plate.
    Chladni(Chladni),
    /// A screen of dots growing along a gradient.
    Halftone(Halftone),
    /// A grid of flat geometric tiles.
    Bauhaus(Bauhaus),
    /// Quarter-circle Truchet tiles in two colours.
    Truchet(Truchet),
    /// Tilted flat stripes.
    Stripes(Stripes),
    /// Stacked triangular layers pointing to one side.
    Prism(Prism),
    /// Vertical columns of soft colour bands are shifted against each other.
    OffsetBands(OffsetBands),
    /// A treemap of tiles, and each tile holds a flat shape.
    Mosaic(Mosaic),
    /// A quarter of a step sequencer ring with its pattern and playhead.
    Sequencer(Sequencer),
    /// One word or number set large and cropped by the edges, over a column grid, with a
    /// number and a caption in the corner.
    BigGlyph(BigGlyph),
}

/// Where the main light of a scene sits. Each position spreads a little with the seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LightPosition {
    LowLeft,
    High,
    LowRight,
    Below,
    Top,
    /// Anywhere on a ring around the centre.
    Anywhere,
}

/// The arrangement of the glow shapes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GlowLayout {
    /// The seed picks one of the others.
    Auto,
    /// Lenses stacked upwards, growing as they go.
    Swell,
    /// Crescents going up and down from a source in the middle.
    Broadcast,
    /// Crescents from a source beyond the left or right edge.
    Side,
    /// Crescents from a source beyond a corner.
    Corner,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Glow {
    pub layout: GlowLayout,
    /// Distance between waves, 0.5 to 1.7.
    pub spacing: f64,
    /// Thickness of each wave.
    pub thickness: f64,
    /// How unevenly the waves are spaced and sized.
    pub irregularity: f64,
    /// Depth-of-field blur.
    pub defocus: f64,
    /// Strength of the glowing source in the broadcast layout; above 0.4 it is drawn.
    pub source_glow: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Aura {
    pub light: LightPosition,
    pub light_size: f64,
    pub light_strength: f64,
    /// A small bright spot near the main light.
    pub spark: bool,
    pub warp: f64,
    pub grain: f64,
}

/// A raised part of the spectrum shown by the dot screen.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpectrumPeak {
    /// Position on the frequency axis, 0 low to 1 high.
    pub center: f64,
    /// Width of the peak on the same axis.
    pub width: f64,
    /// Height added to the bars, in panel heights.
    pub gain: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DotScreen {
    /// Number of spectrum bars, 10 to 15.
    pub bars: u32,
    /// Overall height of the bars.
    pub level: f64,
    /// How quickly the bars fall towards the high end.
    pub rolloff: f64,
    pub peaks: Vec<SpectrumPeak>,
    /// Phase of the small ripple along the bars; any number.
    pub phase: f64,
    /// Shifts which bars show their peak-hold dot one step higher; any whole number.
    pub hold_offset: u32,
    /// Depth-of-field blur.
    pub defocus: f64,
}

/// The window or light filter of the window light style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowScene {
    /// A sheer curtain drawn to one side or both.
    Curtain,
    /// A window divided by a cross of glazing bars.
    Cross,
    /// Venetian blinds, part raised.
    Blinds,
    /// Glass with raindrops and trails.
    Rain,
    /// A round window with bamboo outside.
    Round,
    /// Sun spots through leaves.
    Leaves,
    /// Caustics reflected up from water.
    Pool,
    /// Stained glass in an arched window.
    #[serde(rename = "stained")]
    StainedGlass,
    /// A paper screen with a lattice.
    Shoji,
    /// A pair of louvred doors, one open.
    Shutters,
    /// An arched window with a curtain at one side.
    Arch,
    /// Glass blocks.
    #[serde(rename = "glass")]
    GlassBlock,
    /// A close crop of wide blind stripes.
    Bands,
}

/// What lights the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LightSource {
    /// Low sun: a long patch with a flat top edge.
    LowSun,
    /// High sun: a narrow patch falling steeply.
    HighSun,
    /// Sun at no particular height.
    Sun,
    /// Moonlight: dimmer and softer.
    Moon,
    /// A street lamp outside: a point light, so the patch spreads out from it.
    Lamp,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowLight {
    pub window: WindowScene,
    pub light: LightSource,
    /// Where the light comes from in the [`WindowScene::Bands`] scene.
    pub light_pos: LightPosition,
    /// Number of slats of blinds and shutters.
    pub slats: f64,
    /// How far blinds and shutters are open.
    pub slat_open: f64,
    /// Softness of the shadow edges.
    pub softness: f64,
    /// Brightness of the light.
    pub intensity: f64,
    /// Wind in the plant outside; above 0.6 it doubles into a moving shadow.
    pub wind: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshGradient {
    /// Direction of the light-to-dark run, in turns.
    pub direction: f64,
    /// How far the control points are pushed off the grid.
    pub warp: f64,
}

/// A shape the fog style can draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Silhouette {
    Piano,
    #[serde(rename = "acoustic")]
    AcousticGuitar,
    #[serde(rename = "electric")]
    ElectricGuitar,
    #[serde(rename = "bass")]
    BassGuitar,
    Cello,
    #[serde(rename = "mic")]
    Microphone,
    Drums,
    /// A pad controller.
    Pads,
    /// A keyboard synthesizer with knobs.
    Synth,
    #[serde(rename = "epiano")]
    ElectricPiano,
    Flute,
    /// A trumpet.
    #[serde(rename = "brass")]
    Trumpet,
    #[serde(rename = "sax")]
    Saxophone,
    Harp,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fog {
    pub subject: Silhouette,
    /// Tilt of the shape in radians, about -0.27 to 0.27.
    pub lean: f64,
    /// Density of the fog.
    pub fog: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowField {
    /// How much the field bends.
    pub bend: f64,
    /// Main direction of the field, in half turns.
    pub direction: f64,
    /// Two line widths instead of three.
    pub uniform_width: bool,
    /// Gap between lines, 0.5 to 1.7.
    pub gap: f64,
}

/// The frequency ratio of the two pendulums.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrequencyRatio {
    #[serde(rename = "3:2")]
    R3_2,
    #[serde(rename = "5:4")]
    R5_4,
    #[serde(rename = "4:3")]
    R4_3,
    #[serde(rename = "5:3")]
    R5_3,
    #[serde(rename = "6:5")]
    R6_5,
    #[serde(rename = "8:5")]
    R8_5,
    #[serde(rename = "7:5")]
    R7_5,
    #[serde(rename = "9:7")]
    R9_7,
}

impl FrequencyRatio {
    pub fn terms(self) -> (f64, f64) {
        match self {
            Self::R3_2 => (3.0, 2.0),
            Self::R5_4 => (5.0, 4.0),
            Self::R4_3 => (4.0, 3.0),
            Self::R5_3 => (5.0, 3.0),
            Self::R6_5 => (6.0, 5.0),
            Self::R8_5 => (8.0, 5.0),
            Self::R7_5 => (7.0, 5.0),
            Self::R9_7 => (9.0, 7.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Harmonograph {
    pub ratio: FrequencyRatio,
    /// How far the pendulums drift off the ratio; more drift turns the figure more.
    pub detune: f64,
    /// How long the pen runs.
    pub turns: f64,
    /// Rotation of the figure, in half turns.
    pub rotation: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Braid {
    /// Thickness of each of the three strands.
    pub widths: [f64; 3],
    /// Crossings along the braid, 1.5 to 2.8.
    pub twists: f64,
    /// How tightly the strands are pulled together.
    pub tightness: f64,
    /// Side-to-side sway of the braid.
    pub sway: f64,
    /// Rising angle in radians, about 0.3 to 0.9.
    pub slope: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Marble {
    pub warp: f64,
    pub edge_softness: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chladni {
    /// Complexity of the vibration mode.
    pub complexity: f64,
    /// Weight of the second mode mixed in.
    pub second_mode: f64,
    /// Width of the sand lines.
    pub sand_width: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Halftone {
    /// Screen angle in degrees.
    pub angle: f64,
    /// Density of the dot screen.
    pub density: f64,
    /// Ground from the middle of the ramp instead of its light end (light ramps only).
    pub strong_ground: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bauhaus {
    /// Tiles per side, 2 to 4.
    pub grid: u32,
    /// The first tile is one large circle.
    pub hero: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Truchet {
    /// Tiles per side, 3 to 5.
    pub cells: u32,
    /// Swaps which colour is ground and which is shape.
    pub invert: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stripes {
    /// Tilt in degrees.
    pub angle: f64,
    /// Number of stripes.
    pub count: u32,
    /// All stripes the same width.
    pub uniform: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prism {
    /// Number of layers, 4 to 7.
    pub layers: u32,
    /// Distance between layers, 0.5 to 1.7.
    pub spacing: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OffsetBands {
    /// Columns, 3 or 4.
    pub columns: u32,
    /// Bands per column height, 4 to 6.
    pub bands: u32,
    /// How far the columns are shifted against each other, 0 to 0.75.
    pub stagger: f64,
    /// Random extra shift per column.
    pub jitter: f64,
    /// Where the colour sequence starts, 0 to 6.
    pub start_step: u32,
    /// Which side the columns brighten towards.
    pub light_pos: LightPosition,
}

/// A shape inside a mosaic tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TileShape {
    /// Piano keys.
    Keys,
    /// A guitar body and neck.
    Guitar,
    /// A wave filling the lower part.
    Wave,
    /// A half disc standing on the bottom edge.
    Arch,
    /// A row of holes.
    Holes,
    /// A four by four step pattern.
    Steps,
    /// A pair of crossed drumsticks.
    Sticks,
    /// A square wave.
    Square,
    /// Four strings of decreasing gauge.
    Bass,
    /// A microphone on a stand.
    Mic,
    /// A quarter ring in the corner.
    Bell,
}

/// One mosaic tile: its shape and its share of the area.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MosaicTile {
    pub shape: TileShape,
    pub weight: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mosaic {
    /// Tiles from largest share to smallest; the first takes the strong colour.
    pub tiles: Vec<MosaicTile>,
}

/// The step pattern of the sequencer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Groove {
    /// Sixteen steps with a strong beat on every fourth.
    FourFloor,
    /// Sixteen steps with a rock kick pattern.
    Backbeat,
    /// Twelve steps in triplets.
    Swing,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sequencer {
    pub groove: Groove,
    /// Quiet hits on the offbeats (sixteen-step grooves only).
    pub offbeats: bool,
    /// The step the playhead is on; counted modulo the number of steps.
    pub playhead: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BigGlyph {
    /// What the large lettering says.
    pub lettering: Lettering,
    /// Set large in the top right corner; empty for none. It is drawn with the Latin glyphs:
    /// letters, digits, signs, `♯` and `♭`.
    pub corner_number: String,
    /// One small line under the corner number, with the same glyphs; empty for none.
    pub caption: String,
}

/// What a [`BigGlyph`] cover says in large letters. A single Chinese, Japanese or Korean
/// character is set larger than the cover and cropped; anything longer is fitted to the width,
/// one line for each part between `|` marks. A character without a glyph is left out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Lettering {
    /// A word from the built-in list (see [`crate::words`]), in one language. An id that is not
    /// on the list draws no lettering.
    Word { word: String, language: Language },
    /// A number in Latin digits.
    Number { digits: String },
}

/// A language a built-in word can be lettered in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Language {
    /// Traditional characters. Every Chinese interface uses them, Simplified ones included.
    Chinese,
    Japanese,
    Korean,
    /// Capital letters. Every interface language without glyphs of its own uses them.
    English,
}
