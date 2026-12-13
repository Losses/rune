//! The desktop assistant's bridge to Dart, in the shape of the Microsoft Agent character object.
//!
//! A command tells a character to do something now. The runtime queues it and answers with its
//! handle. The character's own clock drives events and frames out through signals. That clock runs
//! regardless of the visualizer worker's playing and visible gates. The assistant window draws the pose a
//! frame carries, and the window package maps a `MoveTo` or `GestureAt` point onto the screen.

use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

/// The kind of a request, for filtering a `StopAll` and for naming the request an event is about.
#[derive(Serialize, Deserialize, SignalPiece, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CharacterRequestType {
    Play,
    MoveTo,
    GestureAt,
    Speak,
    Think,
    Wait,
}

impl From<::visualizer::RequestType> for CharacterRequestType {
    fn from(value: ::visualizer::RequestType) -> Self {
        match value {
            ::visualizer::RequestType::Play => Self::Play,
            ::visualizer::RequestType::MoveTo => Self::MoveTo,
            ::visualizer::RequestType::GestureAt => Self::GestureAt,
            ::visualizer::RequestType::Speak => Self::Speak,
            ::visualizer::RequestType::Think => Self::Think,
            ::visualizer::RequestType::Wait => Self::Wait,
        }
    }
}

/// The one terminal state a request reaches.
#[derive(Serialize, Deserialize, SignalPiece, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CharacterOutcome {
    Completed,
    Cancelled,
}

impl From<::visualizer::Outcome> for CharacterOutcome {
    fn from(value: ::visualizer::Outcome) -> Self {
        match value {
            ::visualizer::Outcome::Completed => Self::Completed,
            ::visualizer::Outcome::Cancelled => Self::Cancelled,
        }
    }
}

/// What the character is doing between requests.
#[derive(Serialize, Deserialize, SignalPiece, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CharacterState {
    Performing,
    Idle,
    Sleeping,
    Still,
}

impl From<::visualizer::CharacterState> for CharacterState {
    fn from(value: ::visualizer::CharacterState) -> Self {
        match value {
            ::visualizer::CharacterState::Performing => Self::Performing,
            ::visualizer::CharacterState::Idle => Self::Idle,
            ::visualizer::CharacterState::Sleeping => Self::Sleeping,
            ::visualizer::CharacterState::Still => Self::Still,
        }
    }
}

/// Something a character is told to do now. `Load` and `Unload` manage the character itself; the
/// rest drive one that is loaded. `Speak` and `Think` carry text only: the speech bubble and any
/// voice come in a later package.
#[derive(Serialize, Deserialize, SignalPiece, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CharacterCommand {
    /// Run an animation the character's own catalog declares.
    Play { animation: String },
    /// Say text (the bubble comes in a later package).
    Speak { text: String },
    /// Think text (the bubble comes in a later package).
    Think { text: String },
    /// Travel to a point. The window package turns the point into a place on the screen.
    MoveTo { x: f32, y: f32 },
    /// Gesture toward a point: the character turns to face the point and reaches toward it
    /// without travelling.
    GestureAt { x: f32, y: f32 },
    /// Hold the queue until the request `target` reaches a terminal state.
    Wait { target: u64 },
    /// Cancel one request by its handle.
    Stop { id: u64 },
    /// Cancel every request of a kind, or every request when `filter` is none.
    StopAll {
        filter: Option<CharacterRequestType>,
    },
    /// Whether the character lives its idle life when the queue is empty.
    SetIdleOn { on: bool },
    /// Switch the character's outfit/skin by name.
    SetSkin { skin: String },
    /// Make the character visible.
    Show,
    /// Hide the character.
    Hide,
    /// Bring the character into the collection.
    Load,
    /// Take the character out of the collection.
    Unload,
}

/// What the runtime tells the outside world, with the host's own `Show` and `Hide` beside it. The
/// window package adds the pointer events (click, double click, drag) over its own surface.
#[derive(Serialize, Deserialize, SignalPiece, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CharacterEvent {
    RequestStart { id: u64, kind: CharacterRequestType },
    RequestComplete { id: u64, outcome: CharacterOutcome },
    StateChanged { state: CharacterState },
    Show,
    Hide,
}

impl From<::visualizer::Event> for CharacterEvent {
    fn from(value: ::visualizer::Event) -> Self {
        match value {
            ::visualizer::Event::RequestStart { id, kind } => Self::RequestStart {
                id: id.as_u64(),
                kind: kind.into(),
            },
            ::visualizer::Event::RequestComplete { id, outcome } => Self::RequestComplete {
                id: id.as_u64(),
                outcome: outcome.into(),
            },
            ::visualizer::Event::StateChanged(state) => Self::StateChanged {
                state: state.into(),
            },
        }
    }
}

/// Tell a character to do something. The reply carries the queued request's handle, or none for a
/// command that queues nothing (`Show`, `Hide`, `Stop`, `StopAll`, `SetIdleOn`, `Load`, `Unload`).
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct CharacterCommandRequest {
    pub character: String,
    pub command: CharacterCommand,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct CharacterCommandResponse {
    pub character: String,
    pub request_id: Option<u64>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Read a character's properties and the animation names its catalog declares. The assistant's width and
/// height belong to the window that draws it, and its speed and popup commands come in a later
/// package, so none of those are read here.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct CharacterStatusRequest {
    pub character: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct CharacterStatusResponse {
    pub character: String,
    pub visible: bool,
    pub left: f32,
    pub top: f32,
    pub idle_on: bool,
    pub state: CharacterState,
    pub running_id: Option<u64>,
    pub waiting_id: Option<u64>,
    pub queued_ids: Vec<u64>,
    pub animations: Vec<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// A character event, sent as it happens.
#[derive(Serialize, Deserialize, RustSignal, Clone, Debug, PartialEq)]
pub struct CharacterEventSignal {
    pub character: String,
    pub event: CharacterEvent,
}

/// One tick's pose for the renderer: the body's and the head's offsets in the original's pixels,
/// the expression flags, the ears' turns and the wool's spin, with the character's place, state and
/// visibility beside them. `facing` is -1 left (the art's natural facing) or 1 right; the renderer
/// mirrors the art when it faces right. The window package draws this and maps the place onto the
/// screen.
#[derive(Serialize, Deserialize, RustSignal, Clone, Debug, PartialEq)]
pub struct CharacterFrameSignal {
    pub character: String,
    pub x: f32,
    pub y: f32,
    pub hx: f32,
    pub hy: f32,
    pub flags: i32,
    pub ears: Vec<f32>,
    pub spin: i32,
    pub left: f32,
    pub top: f32,
    pub facing: i32,
    pub state: CharacterState,
    pub visible: bool,
    pub idle_on: bool,
    pub blocks: Vec<f32>,
    pub jumps: Vec<f32>,
}
