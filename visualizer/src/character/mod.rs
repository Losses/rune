//! The character runtime: a desktop assistant's own animation catalog, request queue and clock.
//!
//! Each character brings its own list of animation names (see `characters/`); the runtime only
//! knows the names the current character's catalog declares, and a `Play` of any other name is a
//! typed error. Requests run one at a time in the order they arrive. The runtime drives them on
//! its own clock of 20 ticks a second through [`CharacterRuntime::tick`], free of the visualizer
//! worker's playing and visible gates. Events leave through a callback that a later package
//! bridges to rinf; the frames it produces are for that package to draw.

mod bellamy;
mod catalog;
mod hawkin;

use std::collections::{HashMap, VecDeque};
use std::fmt;

use anyhow::{Context, Result, ensure};

pub use bellamy::BellamyDriver;
pub use catalog::{AnimationKind, AnimationSpec, Catalog};
pub use hawkin::HawkinDriver;

/// Seconds of one tick of the character clock (the original sheep's 20 ticks a second).
pub const TICK: f32 = 0.05;
/// The most ticks one [`CharacterRuntime::tick`] takes after a slow frame.
const MAX_TICKS: u32 = 4;
/// Characters a second of speech reads. Slow enough that a track announcement
/// stays on screen long enough to read the whole line.
const CHARS_PER_SECOND: f32 = 7.0;
const MIN_SPEAK_SECONDS: f32 = 4.0;
const MAX_SPEAK_SECONDS: f32 = 30.0;
/// Pixels a second of a `MoveTo` travels. The window package follows the place the frames carry.
const MOVE_SPEED: f32 = 200.0;
const MIN_MOVE_TICKS: i32 = 5;
/// Ticks of a `GestureAt`'s reach: out, hold a beat, and back.
const GESTURE_TICKS: i32 = 21;
/// The direction the character faces: left is the art's natural facing, right is mirrored by the
/// renderer. A travel or a gesture turns the character toward its point.
const FACING_LEFT: i32 = -1;
const FACING_RIGHT: i32 = 1;
/// The most terminal states the ledger keeps. A assistant runs for weeks; older outcomes drop off and
/// a `Wait` on them passes at once, the same as one on a target that already ended.
const LEDGER_CAP: usize = 1024;

/// A request's unique handle, given out when it is queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RequestId(u64);

impl RequestId {
    /// The handle as the number a bridge carries on the wire.
    pub fn as_u64(self) -> u64 {
        self.0
    }

    /// Rebuild a handle from the number a bridge carried. The runtime decides what an unknown
    /// number means: a `Stop` of it does nothing and a `Wait` on it passes at once.
    pub fn from_u64(value: u64) -> Self {
        Self(value)
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// The kind of a request, for filtering a `StopAll`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestType {
    Play,
    MoveTo,
    GestureAt,
    Speak,
    Think,
    Wait,
}

/// What a request asks the character to do.
#[derive(Debug, Clone, PartialEq)]
pub enum RequestKind {
    /// Run an animation from the character's catalog.
    Play { animation: String },
    /// Travel to a point, stepping while the window package follows the place.
    MoveTo { x: f32, y: f32 },
    /// Gesture toward a point without travelling.
    GestureAt { x: f32, y: f32 },
    /// Say text (the bubble comes in a later package).
    Speak { text: String },
    /// Think text (the bubble comes in a later package).
    Think { text: String },
    /// Hold the queue until another request reaches a terminal state.
    Wait { target: RequestId },
}

impl RequestKind {
    pub fn request_type(&self) -> RequestType {
        match self {
            Self::Play { .. } => RequestType::Play,
            Self::MoveTo { .. } => RequestType::MoveTo,
            Self::GestureAt { .. } => RequestType::GestureAt,
            Self::Speak { .. } => RequestType::Speak,
            Self::Think { .. } => RequestType::Think,
            Self::Wait { .. } => RequestType::Wait,
        }
    }

    fn is_wait(&self) -> bool {
        matches!(self, Self::Wait { .. })
    }
}

/// A queued or running request.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: RequestId,
    pub kind: RequestKind,
}

/// The one terminal state a request reaches, decided once by the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Cancelled,
}

/// What the character is doing between requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterState {
    /// A request holds the stage.
    Performing,
    /// The queue is empty and the character lives its idle life (it may fall asleep).
    Idle,
    /// The long quiet has put the character to sleep.
    Sleeping,
    /// The queue is empty and `IdleOn` is off: the character holds still.
    Still,
}

/// What the runtime tells the outside world.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    RequestStart { id: RequestId, kind: RequestType },
    RequestComplete { id: RequestId, outcome: Outcome },
    StateChanged(CharacterState),
}

/// The errors the runtime answers with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharacterError {
    /// The current character's catalog has no animation under this name.
    UnknownAnimation { name: String },
}

impl fmt::Display for CharacterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownAnimation { name } => write!(f, "the character has no animation {name}"),
        }
    }
}

impl std::error::Error for CharacterError {}

/// One tick's pose for the renderer: the body's and the head's offsets in the original's pixels,
/// the expression flags, the ears' turns and the wool's spin, together with the packed shader
/// uniform blocks (`blocks`) and per-lane interpolation thresholds (`jumps`) produced by the
/// character's driver.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub hx: f32,
    pub hy: f32,
    pub flags: i32,
    pub ears: [f32; 2],
    pub spin: i32,
    pub blocks: Vec<f32>,
    pub jumps: Vec<f32>,
}

/// What a character's pose machine owes the runtime. Bellamy's runs the scene's pose code; a
/// future character brings its own machine and its own catalog of names.
pub trait Driver {
    /// Whether this character can run the animation.
    fn validate(&self, spec: &AnimationSpec) -> Result<()>;
    /// Begin the animation.
    fn start(&mut self, spec: &AnimationSpec);
    /// Advance one tick and return the frame.
    fn tick(&mut self) -> Frame;
    /// Keep the character stepping while a `MoveTo` travels. The renderer mirrors the art when the
    /// character faces right, so the step poses toward the art's own left and the mirror turns it
    /// into the direction of travel.
    fn walk(&mut self);
    /// Gesture toward a point: reach toward it and come back. `up` says the point lies above the
    /// character. The reach poses toward the art's own left, the same as the step; the renderer's
    /// mirror turns it toward the point.
    fn gesture(&mut self, up: bool);
    /// Let the running animation end on its own.
    fn finish(&mut self);
    /// Cut the running animation short.
    fn interrupt(&mut self);
    /// Whether the character sleeps.
    fn sleeping(&self) -> bool;
    /// Switch the character's outfit/skin by name, returning an updated frame when the driver
    /// repacks its current pose immediately. Drivers without skins ignore this.
    fn set_skin(&mut self, _skin: &str) -> Option<Frame> {
        None
    }
}

/// The animation holding the stage.
struct Running {
    request: Request,
    remaining: i32,
}

/// A wait holding the queue while its target is still pending.
struct Waiting {
    request: Request,
    target: RequestId,
}

/// A travel on stage: the place it left, the place it heads to and the ticks it lasts, so each
/// tick can carry the place between them.
struct Travel {
    from: (f32, f32),
    to: (f32, f32),
    ticks: i32,
}

/// A character's animation queue and clock.
pub struct CharacterRuntime {
    catalog: Catalog,
    driver: Box<dyn Driver>,
    queue: VecDeque<Request>,
    running: Option<Running>,
    waiting: Option<Waiting>,
    /// The latest terminal states, so a terminal is decided once. Entries drop off after
    /// [`LEDGER_CAP`] newer ones.
    ledger: HashMap<RequestId, Outcome>,
    ledger_order: VecDeque<RequestId>,
    next_id: u64,
    idle_on: bool,
    acc: f32,
    frame: Frame,
    state: CharacterState,
    position: (f32, f32),
    travel: Option<Travel>,
    facing: i32,
    sink: Box<dyn FnMut(Event)>,
}

impl CharacterRuntime {
    /// Build a runtime for a character and its catalog. Every animation is checked against the
    /// driver up front.
    pub fn new(
        catalog: Catalog,
        driver: Box<dyn Driver>,
        sink: impl FnMut(Event) + 'static,
    ) -> Result<Self> {
        for spec in catalog.animations() {
            driver
                .validate(spec)
                .with_context(|| format!("animation {}", spec.name))?;
        }
        Ok(Self {
            catalog,
            driver,
            queue: VecDeque::new(),
            running: None,
            waiting: None,
            ledger: HashMap::new(),
            ledger_order: VecDeque::new(),
            next_id: 0,
            idle_on: true,
            acc: 0.0,
            frame: Frame::default(),
            state: CharacterState::Idle,
            position: (0.0, 0.0),
            travel: None,
            facing: FACING_LEFT,
            sink: Box::new(sink),
        })
    }

    /// Bellamy with his compiled-in catalog.
    pub fn bellamy(sink: impl FnMut(Event) + 'static) -> Result<Self> {
        Self::new(
            Catalog::bellamy()?,
            Box::new(BellamyDriver::default()),
            sink,
        )
    }

    /// Hawkin, the hand, with its compiled-in catalog.
    pub fn hawkin(sink: impl FnMut(Event) + 'static) -> Result<Self> {
        Self::new(Catalog::hawkin()?, Box::new(HawkinDriver::default()), sink)
    }

    /// Queue an animation by name. A name the character's catalog does not declare is a typed
    /// error and nothing is queued.
    pub fn play(&mut self, animation: &str) -> Result<RequestId> {
        ensure!(
            self.catalog.get(animation).is_some(),
            CharacterError::UnknownAnimation {
                name: animation.to_string()
            }
        );
        Ok(self.enqueue(RequestKind::Play {
            animation: animation.to_string(),
        }))
    }

    /// Queue a travel to a point. It holds the queue for a time estimated from the distance,
    /// steps while it travels and turns to face the way it goes.
    pub fn move_to(&mut self, x: f32, y: f32) -> RequestId {
        self.enqueue(RequestKind::MoveTo { x, y })
    }

    /// Queue a gesture toward a point. The character turns to face the point and reaches toward
    /// it without travelling.
    pub fn gesture_at(&mut self, x: f32, y: f32) -> RequestId {
        self.enqueue(RequestKind::GestureAt { x, y })
    }

    /// Queue speech. It holds the queue for a time estimated from the text.
    pub fn speak(&mut self, text: &str) -> RequestId {
        self.enqueue(RequestKind::Speak {
            text: text.to_string(),
        })
    }

    /// Queue a thought. It holds the queue for a time estimated from the text.
    pub fn think(&mut self, text: &str) -> RequestId {
        self.enqueue(RequestKind::Think {
            text: text.to_string(),
        })
    }

    /// Queue a wait: it holds the queue until `target` reaches a terminal state. A target that
    /// already ended (or never existed) lets the wait pass at once.
    pub fn wait(&mut self, target: RequestId) -> RequestId {
        self.enqueue(RequestKind::Wait { target })
    }

    /// Cancel one request. A queued one is removed; the running one is interrupted. A request
    /// that already reached a terminal state is left alone.
    pub fn stop(&mut self, id: RequestId) {
        if let Some(at) = self.queue.iter().position(|request| request.id == id) {
            self.queue.remove(at);
            self.complete(id, Outcome::Cancelled);
        } else if self
            .running
            .as_ref()
            .is_some_and(|run| run.request.id == id)
        {
            self.running = None;
            self.travel = None;
            self.driver.interrupt();
            self.complete(id, Outcome::Cancelled);
        } else if self
            .waiting
            .as_ref()
            .is_some_and(|wait| wait.request.id == id)
        {
            self.waiting = None;
            self.complete(id, Outcome::Cancelled);
        }
        self.refresh_state();
    }

    /// Cancel every request of a type, or every request when `filter` is `None`. The running one
    /// is interrupted and the queued ones are removed in their order.
    pub fn stop_all(&mut self, filter: Option<RequestType>) {
        let matches = |kind: &RequestKind| filter.is_none_or(|t| kind.request_type() == t);
        if let Some(run) = self.running.take() {
            if matches(&run.request.kind) {
                self.travel = None;
                self.driver.interrupt();
                self.complete(run.request.id, Outcome::Cancelled);
            } else {
                self.running = Some(run);
            }
        }
        if let Some(wait) = self.waiting.take() {
            if matches(&wait.request.kind) {
                self.complete(wait.request.id, Outcome::Cancelled);
            } else {
                self.waiting = Some(wait);
            }
        }
        let mut kept = VecDeque::new();
        while let Some(request) = self.queue.pop_front() {
            if matches(&request.kind) {
                self.complete(request.id, Outcome::Cancelled);
            } else {
                kept.push_back(request);
            }
        }
        self.queue = kept;
        self.refresh_state();
    }

    /// Whether the character lives its idle life when the queue is empty. Off, it holds still.
    pub fn set_idle_on(&mut self, on: bool) {
        self.idle_on = on;
        self.refresh_state();
    }

    /// Switch the character's outfit/skin by name and repack the current frame if supported.
    pub fn set_skin(&mut self, skin: &str) {
        if let Some(frame) = self.driver.set_skin(skin) {
            self.frame = frame;
        }
    }

    /// Drive the character clock by `dt` seconds. The caller decides when to call this; it does
    /// not depend on the music playing or the window being visible.
    pub fn tick(&mut self, dt: f32) {
        self.acc += dt.max(0.0);
        let mut taken = 0;
        while self.acc >= TICK && taken < MAX_TICKS {
            self.acc -= TICK;
            taken += 1;
            self.clock_tick();
        }
        if taken == MAX_TICKS {
            self.acc = self.acc.min(TICK);
        }
        self.refresh_state();
    }

    /// The latest frame for the renderer.
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    pub fn state(&self) -> CharacterState {
        self.state
    }

    pub fn idle_on(&self) -> bool {
        self.idle_on
    }

    /// The animation holding the stage, if any.
    pub fn running_id(&self) -> Option<RequestId> {
        self.running.as_ref().map(|run| run.request.id)
    }

    /// The wait holding the queue, if any.
    pub fn waiting_id(&self) -> Option<RequestId> {
        self.waiting.as_ref().map(|wait| wait.request.id)
    }

    /// The queued requests, in their order.
    pub fn queued_ids(&self) -> Vec<RequestId> {
        self.queue.iter().map(|request| request.id).collect()
    }

    /// A request's terminal state, if it is one of the latest [`LEDGER_CAP`] to reach one.
    pub fn outcome(&self, id: RequestId) -> Option<Outcome> {
        self.ledger.get(&id).copied()
    }

    /// A queued or running request by id.
    pub fn request(&self, id: RequestId) -> Option<&Request> {
        self.running
            .as_ref()
            .map(|run| &run.request)
            .filter(|request| request.id == id)
            .or_else(|| {
                self.waiting
                    .as_ref()
                    .map(|wait| &wait.request)
                    .filter(|request| request.id == id)
            })
            .or_else(|| self.queue.iter().find(|request| request.id == id))
    }

    /// The point the character stands at: the target of the last completed `MoveTo`, or the place
    /// between them while a travel runs.
    pub fn position(&self) -> (f32, f32) {
        self.position
    }

    /// The direction the character faces: -1 left (the art's natural facing) or 1 right. The
    /// renderer mirrors the art when it faces right.
    pub fn facing(&self) -> i32 {
        self.facing
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    fn enqueue(&mut self, kind: RequestKind) -> RequestId {
        let id = RequestId(self.next_id);
        self.next_id += 1;
        self.queue.push_back(Request { id, kind });
        id
    }

    /// Face the way a point lies, keeping the current facing when it lies straight above or below.
    fn turn_toward(&mut self, x: f32) {
        let dx = x - self.position.0;
        if dx > 0.0 {
            self.facing = FACING_RIGHT;
        } else if dx < 0.0 {
            self.facing = FACING_LEFT;
        }
    }

    fn emit(&mut self, event: Event) {
        (self.sink)(event);
    }

    /// Decide a terminal state once.
    fn complete(&mut self, id: RequestId, outcome: Outcome) {
        if self.ledger.contains_key(&id) {
            return;
        }
        self.ledger.insert(id, outcome);
        self.ledger_order.push_back(id);
        while self.ledger_order.len() > LEDGER_CAP {
            if let Some(old) = self.ledger_order.pop_front() {
                self.ledger.remove(&old);
            }
        }
        self.emit(Event::RequestComplete { id, outcome });
    }

    fn clock_tick(&mut self) {
        // The animation on stage takes its tick.
        if let Some(mut run) = self.running.take() {
            if matches!(run.request.kind, RequestKind::MoveTo { .. }) {
                self.driver.walk();
            }
            self.frame = self.driver.tick();
            run.remaining -= 1;
            if matches!(run.request.kind, RequestKind::MoveTo { .. })
                && let Some(travel) = &self.travel
            {
                let progress = (travel.ticks - run.remaining) as f32 / travel.ticks as f32;
                self.position = (
                    travel.from.0 + (travel.to.0 - travel.from.0) * progress,
                    travel.from.1 + (travel.to.1 - travel.from.1) * progress,
                );
            }
            if run.remaining > 0 {
                self.running = Some(run);
            } else {
                self.driver.finish();
                if let RequestKind::MoveTo { x, y } = run.request.kind {
                    self.position = (x, y);
                    self.travel = None;
                }
                self.complete(run.request.id, Outcome::Completed);
            }
        } else {
            self.frame = self.ambient();
        }

        // A wait at the head begins even while an animation runs: it holds the queue, not the
        // stage.
        if self.waiting.is_none()
            && let Some(head) = self.queue.front()
            && let RequestKind::Wait { target } = head.kind
        {
            let request = self.queue.pop_front().expect("the head was just seen");
            self.emit(Event::RequestStart {
                id: request.id,
                kind: RequestType::Wait,
            });
            if self.wait_satisfied(target, request.id) {
                self.complete(request.id, Outcome::Completed);
            } else {
                self.waiting = Some(Waiting { request, target });
            }
        }

        // A held wait lets go once its target reaches a terminal state.
        if let Some(wait) = self.waiting.take() {
            if self.wait_satisfied(wait.target, wait.request.id) {
                self.complete(wait.request.id, Outcome::Completed);
            } else {
                self.waiting = Some(wait);
            }
        }

        // The next animation starts when the stage and the queue are free.
        if self.running.is_none() && self.waiting.is_none() {
            self.start_animation();
        }
    }

    fn start_animation(&mut self) {
        let Some(head) = self.queue.front() else {
            return;
        };
        if head.kind.is_wait() {
            return;
        }
        let request = self.queue.pop_front().expect("the head was just seen");
        let remaining = self.duration(&request.kind);
        match &request.kind {
            RequestKind::Play { animation } => {
                let spec = self
                    .catalog
                    .get(animation)
                    .expect("checked when queued")
                    .clone();
                self.driver.start(&spec);
            }
            RequestKind::MoveTo { x, y } => {
                self.turn_toward(*x);
                self.travel = Some(Travel {
                    from: self.position,
                    to: (*x, *y),
                    ticks: remaining,
                });
            }
            RequestKind::GestureAt { x, y } => {
                self.turn_toward(*x);
                self.driver.gesture(*y < self.position.1);
            }
            _ => {}
        }
        self.emit(Event::RequestStart {
            id: request.id,
            kind: request.kind.request_type(),
        });
        self.running = Some(Running { request, remaining });
    }

    /// A wait is satisfied when its target is no longer queued or running.
    fn wait_satisfied(&self, target: RequestId, wait_id: RequestId) -> bool {
        target == wait_id || !self.pending(target)
    }

    fn pending(&self, id: RequestId) -> bool {
        self.running
            .as_ref()
            .is_some_and(|run| run.request.id == id)
            || self
                .waiting
                .as_ref()
                .is_some_and(|wait| wait.request.id == id)
            || self.queue.iter().any(|request| request.id == id)
    }

    fn ambient(&mut self) -> Frame {
        if self.idle_on {
            self.driver.tick()
        } else {
            self.frame.clone()
        }
    }

    fn duration(&self, kind: &RequestKind) -> i32 {
        match kind {
            RequestKind::Play { animation } => {
                self.catalog.get(animation).map_or(1, |spec| spec.ticks)
            }
            RequestKind::Speak { text } | RequestKind::Think { text } => {
                let seconds = (text.chars().count() as f32 / CHARS_PER_SECOND)
                    .clamp(MIN_SPEAK_SECONDS, MAX_SPEAK_SECONDS);
                (seconds / TICK).ceil() as i32
            }
            RequestKind::MoveTo { x, y } => {
                let distance = (x - self.position.0).hypot(y - self.position.1);
                ((distance / MOVE_SPEED / TICK).ceil() as i32).max(MIN_MOVE_TICKS)
            }
            RequestKind::GestureAt { .. } => GESTURE_TICKS,
            RequestKind::Wait { .. } => 0,
        }
    }

    fn derive_state(&self) -> CharacterState {
        if self.running.is_some() {
            CharacterState::Performing
        } else if self.driver.sleeping() {
            CharacterState::Sleeping
        } else if !self.idle_on {
            CharacterState::Still
        } else {
            CharacterState::Idle
        }
    }

    fn refresh_state(&mut self) {
        let next = self.derive_state();
        if next != self.state {
            self.state = next;
            self.emit(Event::StateChanged(next));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    type Events = Rc<RefCell<Vec<Event>>>;

    fn runtime() -> (CharacterRuntime, Events) {
        let events: Events = Rc::new(RefCell::new(Vec::new()));
        let sink = {
            let events = Rc::clone(&events);
            move |event| events.borrow_mut().push(event)
        };
        (CharacterRuntime::bellamy(sink).unwrap(), events)
    }

    fn run(rt: &mut CharacterRuntime, ticks: usize) {
        for _ in 0..ticks {
            rt.tick(TICK);
        }
    }

    fn request_events(events: &Events) -> Vec<Event> {
        events
            .borrow()
            .iter()
            .filter(|event| !matches!(event, Event::StateChanged(_)))
            .cloned()
            .collect()
    }

    fn starts(events: &Events) -> Vec<RequestId> {
        request_events(events)
            .iter()
            .filter_map(|event| match event {
                Event::RequestStart { id, .. } => Some(*id),
                _ => None,
            })
            .collect()
    }

    fn completes(events: &Events) -> Vec<(RequestId, Outcome)> {
        request_events(events)
            .iter()
            .filter_map(|event| match event {
                Event::RequestComplete { id, outcome } => Some((*id, *outcome)),
                _ => None,
            })
            .collect()
    }

    fn index_of(events: &[Event], wanted: impl Fn(&Event) -> bool) -> usize {
        events.iter().position(&wanted).expect("the event happened")
    }

    #[test]
    fn requests_run_in_the_order_they_arrive() {
        let (mut rt, events) = runtime();
        let a = rt.play("Bounce").unwrap();
        let b = rt.play("Nod").unwrap();
        let c = rt.play("HeadCircle").unwrap();
        run(&mut rt, 80);
        assert_eq!(starts(&events), [a, b, c]);
        assert_eq!(
            completes(&events),
            [
                (a, Outcome::Completed),
                (b, Outcome::Completed),
                (c, Outcome::Completed)
            ]
        );
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
        assert!(rt.queued_ids().is_empty());
        assert_eq!(rt.running_id(), None);
    }

    #[test]
    fn stop_removes_a_queued_request() {
        let (mut rt, events) = runtime();
        let a = rt.play("Bounce").unwrap();
        let b = rt.play("Nod").unwrap();
        rt.stop(b);
        assert_eq!(rt.outcome(b), Some(Outcome::Cancelled));
        run(&mut rt, 20);
        assert_eq!(starts(&events), [a]);
        assert_eq!(
            completes(&events),
            [(b, Outcome::Cancelled), (a, Outcome::Completed)]
        );
        assert!(rt.queued_ids().is_empty());
    }

    #[test]
    fn stop_interrupts_the_running_request() {
        let (mut rt, _events) = runtime();
        let a = rt.play("HeadCircle").unwrap();
        run(&mut rt, 10);
        assert_eq!(rt.running_id(), Some(a));
        assert!(rt.frame().hx != 0.0);
        rt.stop(a);
        assert_eq!(rt.running_id(), None);
        assert_eq!(rt.outcome(a), Some(Outcome::Cancelled));
        run(&mut rt, 1);
        assert_eq!(rt.frame().hx, 0.0);
        let b = rt.play("Bounce").unwrap();
        run(&mut rt, 10);
        assert_eq!(rt.outcome(b), Some(Outcome::Completed));
    }

    #[test]
    fn stop_all_filters_by_type() {
        let (mut rt, _events) = runtime();
        let a = rt.play("HeadCircle").unwrap();
        run(&mut rt, 1);
        let s1 = rt.speak("hello there");
        let b = rt.play("Nod").unwrap();
        let s2 = rt.speak("again");
        let t1 = rt.think("hmm");
        rt.stop_all(Some(RequestType::Speak));
        assert_eq!(rt.outcome(s1), Some(Outcome::Cancelled));
        assert_eq!(rt.outcome(s2), Some(Outcome::Cancelled));
        assert_eq!(rt.outcome(t1), None);
        assert_eq!(rt.running_id(), Some(a));
        assert_eq!(rt.queued_ids(), [b, t1]);
        run(&mut rt, 160);
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
        assert_eq!(rt.outcome(b), Some(Outcome::Completed));
        assert_eq!(rt.outcome(t1), Some(Outcome::Completed));

        let c = rt.play("HeadCircle").unwrap();
        run(&mut rt, 1);
        let d = rt.play("Nod").unwrap();
        rt.stop_all(None);
        assert_eq!(rt.outcome(c), Some(Outcome::Cancelled));
        assert_eq!(rt.outcome(d), Some(Outcome::Cancelled));
        assert_eq!(rt.running_id(), None);
        assert!(rt.queued_ids().is_empty());
    }

    #[test]
    fn a_wait_holds_the_queue_until_its_target_ends() {
        let (mut rt, events) = runtime();
        let a = rt.play("HeadCircle").unwrap();
        run(&mut rt, 1);
        let w = rt.wait(a);
        let b = rt.play("Nod").unwrap();
        run(&mut rt, 1);
        assert_eq!(rt.waiting_id(), Some(w));
        assert_eq!(starts(&events), [a, w]);
        run(&mut rt, 62);
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
        assert_eq!(rt.outcome(w), Some(Outcome::Completed));
        assert_eq!(rt.running_id(), Some(b));
        let ev = request_events(&events);
        let complete_a = index_of(
            &ev,
            |e| matches!(e, Event::RequestComplete { id, .. } if *id == a),
        );
        let complete_w = index_of(
            &ev,
            |e| matches!(e, Event::RequestComplete { id, .. } if *id == w),
        );
        let start_b = index_of(
            &ev,
            |e| matches!(e, Event::RequestStart { id, .. } if *id == b),
        );
        assert!(complete_a < complete_w && complete_w < start_b);
    }

    #[test]
    fn a_wait_on_a_finished_target_passes_at_once() {
        let (mut rt, _events) = runtime();
        let a = rt.play("Bounce").unwrap();
        run(&mut rt, 10);
        let w = rt.wait(a);
        let b = rt.play("Nod").unwrap();
        run(&mut rt, 1);
        assert_eq!(rt.outcome(w), Some(Outcome::Completed));
        assert_eq!(rt.running_id(), Some(b));
        // A target that never existed passes too.
        let w2 = rt.wait(RequestId(9999));
        run(&mut rt, 20);
        assert_eq!(rt.outcome(w2), Some(Outcome::Completed));
    }

    #[test]
    fn a_wait_releases_when_its_target_is_stopped() {
        let (mut rt, _events) = runtime();
        let a = rt.play("HeadCircle").unwrap();
        run(&mut rt, 1);
        let w = rt.wait(a);
        let b = rt.play("Nod").unwrap();
        run(&mut rt, 1);
        assert_eq!(rt.waiting_id(), Some(w));
        rt.stop(a);
        assert_eq!(rt.outcome(a), Some(Outcome::Cancelled));
        run(&mut rt, 1);
        assert_eq!(rt.outcome(w), Some(Outcome::Completed));
        assert_eq!(rt.running_id(), Some(b));
    }

    #[test]
    fn a_request_reaches_one_terminal_state() {
        let (mut rt, events) = runtime();
        let a = rt.play("Bounce").unwrap();
        run(&mut rt, 10);
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
        rt.stop(a);
        rt.stop_all(None);
        // A second terminal decision for the same request must not land.
        rt.complete(a, Outcome::Cancelled);
        let count = completes(&events).iter().filter(|(id, _)| *id == a).count();
        assert_eq!(count, 1);
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
    }

    #[test]
    fn idle_on_sleeps_after_a_long_quiet() {
        let (mut rt, events) = runtime();
        assert!(rt.idle_on());
        run(&mut rt, 1040);
        assert_eq!(rt.state(), CharacterState::Sleeping);
        assert!(rt.frame().y >= 19.0);
        assert!(
            events
                .borrow()
                .iter()
                .any(|e| matches!(e, Event::StateChanged(CharacterState::Sleeping)))
        );
        let a = rt.play("Bounce").unwrap();
        run(&mut rt, 1);
        assert_eq!(rt.state(), CharacterState::Performing);
        run(&mut rt, 10);
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
        assert_eq!(rt.state(), CharacterState::Idle);
    }

    #[test]
    fn idle_off_holds_the_sheep_still() {
        let (mut rt, _events) = runtime();
        rt.set_idle_on(false);
        assert_eq!(rt.state(), CharacterState::Still);
        let before = rt.frame().clone();
        run(&mut rt, 2000);
        assert_eq!(rt.frame(), &before);
        assert_eq!(rt.state(), CharacterState::Still);
        // Requests still run with the idle life off.
        let a = rt.play("Bounce").unwrap();
        run(&mut rt, 10);
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
        assert_eq!(rt.state(), CharacterState::Still);
        // Turning the idle life off mid-sleep freezes the sleeping pose.
        rt.set_idle_on(true);
        run(&mut rt, 1010);
        assert_eq!(rt.state(), CharacterState::Sleeping);
        rt.set_idle_on(false);
        let asleep = rt.frame().clone();
        run(&mut rt, 100);
        assert_eq!(rt.frame(), &asleep);
    }

    #[test]
    fn an_unknown_animation_is_a_typed_error() {
        let (mut rt, _events) = runtime();
        let err = rt.play("Greet").unwrap_err();
        let typed = err.downcast_ref::<CharacterError>().unwrap();
        assert_eq!(
            typed,
            &CharacterError::UnknownAnimation {
                name: "Greet".to_string()
            }
        );
        assert!(rt.queued_ids().is_empty());
    }

    #[test]
    fn speak_and_think_hold_the_queue_for_their_text() {
        let (mut rt, _events) = runtime();
        let a = rt.speak("hello");
        assert_eq!(
            rt.request(a).unwrap().kind,
            RequestKind::Speak {
                text: "hello".to_string()
            }
        );
        // A short line still holds for the minimum speak time (4s = 80 ticks).
        run(&mut rt, 80);
        assert_eq!(rt.outcome(a), None);
        run(&mut rt, 1);
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
        let long = "x".repeat(1000);
        let b = rt.think(&long);
        run(&mut rt, 600);
        assert_eq!(rt.outcome(b), None);
        run(&mut rt, 1);
        assert_eq!(rt.outcome(b), Some(Outcome::Completed));
    }

    #[test]
    fn move_to_holds_the_queue_for_the_distance() {
        let (mut rt, _events) = runtime();
        let a = rt.move_to(200.0, 0.0);
        assert_eq!(rt.position(), (0.0, 0.0));
        run(&mut rt, 20);
        assert_eq!(rt.outcome(a), None);
        run(&mut rt, 1);
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
        assert_eq!(rt.position(), (200.0, 0.0));
        let b = rt.move_to(0.0, 0.0);
        run(&mut rt, 1);
        rt.stop(b);
        assert_eq!(rt.outcome(b), Some(Outcome::Cancelled));
        assert_eq!(rt.position(), (200.0, 0.0));
    }

    #[test]
    fn move_to_steps_and_faces_the_way_it_travels() {
        let (mut rt, _events) = runtime();
        let a = rt.move_to(200.0, 0.0);
        run(&mut rt, 1);
        assert_eq!(rt.facing(), 1);
        // Every tick of the travel steps, past one cycle of the step pose, and the place rides
        // between the two points.
        let mut steps = Vec::new();
        for _ in 0..19 {
            rt.tick(TICK);
            steps.push(rt.frame().x);
        }
        assert!(steps.iter().all(|x| *x < 0.0), "{steps:?}");
        assert_eq!(rt.position(), (190.0, 0.0));
        rt.tick(TICK);
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
        assert_eq!(rt.position(), (200.0, 0.0));
        run(&mut rt, 1);
        assert_eq!(rt.frame().x, 0.0);
        // The way back turns the character around.
        let b = rt.move_to(0.0, 0.0);
        run(&mut rt, 1);
        assert_eq!(rt.facing(), -1);
        rt.stop(b);
        // A travel straight up or down keeps the facing it had.
        let c = rt.move_to(200.0, 100.0);
        run(&mut rt, 1);
        assert_eq!(rt.facing(), -1);
        rt.stop(c);
    }

    #[test]
    fn a_stopped_travel_leaves_the_character_where_it_got_to() {
        let (mut rt, _events) = runtime();
        let a = rt.move_to(200.0, 0.0);
        run(&mut rt, 6);
        rt.stop(a);
        assert_eq!(rt.outcome(a), Some(Outcome::Cancelled));
        assert_eq!(rt.position(), (50.0, 0.0));
        run(&mut rt, 1);
        assert_eq!(rt.frame().x, 0.0);
    }

    #[test]
    fn gesture_at_reaches_toward_the_point_without_travelling() {
        let (mut rt, _events) = runtime();
        let a = rt.gesture_at(100.0, -50.0);
        run(&mut rt, 1);
        assert_eq!(rt.facing(), 1);
        run(&mut rt, 7);
        let frame = rt.frame();
        assert!(frame.hx < 0.0, "{}", frame.hx);
        assert!(frame.hy < 0.0, "{}", frame.hy);
        assert_eq!(rt.position(), (0.0, 0.0));
        assert_eq!(rt.outcome(a), None);
        run(&mut rt, 14);
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
        assert_eq!(rt.position(), (0.0, 0.0));
        run(&mut rt, 1);
        assert_eq!(rt.frame().hx, 0.0);
        // A point below and to the left turns the character back and reaches down.
        let b = rt.gesture_at(-100.0, 50.0);
        run(&mut rt, 8);
        assert_eq!(rt.facing(), -1);
        assert!(rt.frame().hy > 0.0);
        rt.stop(b);
    }

    #[test]
    fn the_clock_accumulates_partial_frames_and_caps_a_slow_one() {
        let (mut rt, events) = runtime();
        let a = rt.play("Bounce").unwrap();
        rt.tick(0.02);
        rt.tick(0.02);
        assert_eq!(starts(&events), []);
        rt.tick(0.02);
        assert_eq!(starts(&events), [a]);
        let b = rt.play("HeadCircle").unwrap();
        rt.tick(10.0);
        assert_eq!(rt.outcome(b), None);
    }

    #[test]
    fn the_runtime_only_knows_the_current_catalog() {
        let source = "format = 1\nname = \"Other\"\n[[animation]]\nname = \"Wiggle\"\nkind = \"pose\"\npose = 1\nticks = 6\n";
        let catalog = Catalog::from_toml(source).unwrap();
        let events: Events = Rc::new(RefCell::new(Vec::new()));
        let sink = {
            let events = Rc::clone(&events);
            move |event| events.borrow_mut().push(event)
        };
        let mut rt =
            CharacterRuntime::new(catalog, Box::new(BellamyDriver::default()), sink).unwrap();
        let a = rt.play("Wiggle").unwrap();
        assert!(rt.play("Bounce").is_err());
        run(&mut rt, 10);
        assert_eq!(rt.outcome(a), Some(Outcome::Completed));
    }

    #[test]
    fn the_ledger_keeps_only_the_latest_outcomes() {
        let (mut rt, _events) = runtime();
        let first = rt.play("Bounce").unwrap();
        run(&mut rt, 10);
        assert_eq!(rt.outcome(first), Some(Outcome::Completed));
        let mut last = first;
        for _ in 0..LEDGER_CAP {
            last = rt.wait(first);
            run(&mut rt, 1);
        }
        assert_eq!(rt.outcome(first), None);
        assert_eq!(rt.outcome(last), Some(Outcome::Completed));
        // A wait on a dropped outcome still passes at once.
        let wait = rt.wait(first);
        run(&mut rt, 1);
        assert_eq!(rt.outcome(wait), Some(Outcome::Completed));
    }
}
