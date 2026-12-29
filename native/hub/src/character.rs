//! The desktop assistant host: the characters the app drives and the thread that runs their clocks.
//!
//! A [`CharacterRuntime`] is not `Send` (its driver and its event sink are not), so it lives on one
//! thread of its own, as the visualizer worker does. Commands reach that thread over a channel and
//! its events and frames leave through rinf signals. The synchronous [`CharacterStore`] holds the
//! dispatch and mapping logic. Tests drive it tick by tick and read the signals it would send,
//! without a thread or rinf sending.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{LazyLock, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, ensure};
use rinf::RustSignal;
use tokio::sync::oneshot;

use ::visualizer::character::TICK;
use ::visualizer::{CharacterRuntime, Event, RequestId, RequestType};

use crate::messages::{
    CharacterCommand, CharacterEvent, CharacterEventSignal, CharacterFrameSignal,
    CharacterRequestType, CharacterStatusResponse,
};

/// The host's internal form of a command.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Action {
    Play(String),
    Speak(String),
    Think(String),
    MoveTo { x: f32, y: f32 },
    GestureAt { x: f32, y: f32 },
    Wait(u64),
    Stop(u64),
    StopAll(Option<RequestType>),
    SetIdleOn(bool),
    SetSkin(String),
    Show,
    Hide,
    Load,
    Unload,
}

impl From<CharacterCommand> for Action {
    fn from(command: CharacterCommand) -> Self {
        match command {
            CharacterCommand::Play { animation } => Self::Play(animation),
            CharacterCommand::Speak { text } => Self::Speak(text),
            CharacterCommand::Think { text } => Self::Think(text),
            CharacterCommand::MoveTo { x, y } => Self::MoveTo { x, y },
            CharacterCommand::GestureAt { x, y } => Self::GestureAt { x, y },
            CharacterCommand::Wait { target } => Self::Wait(target),
            CharacterCommand::Stop { id } => Self::Stop(id),
            CharacterCommand::StopAll { filter } => Self::StopAll(filter.map(request_type)),
            CharacterCommand::SetIdleOn { on } => Self::SetIdleOn(on),
            CharacterCommand::SetSkin { skin } => Self::SetSkin(skin),
            CharacterCommand::Show => Self::Show,
            CharacterCommand::Hide => Self::Hide,
            CharacterCommand::Load => Self::Load,
            CharacterCommand::Unload => Self::Unload,
        }
    }
}

fn request_type(value: CharacterRequestType) -> RequestType {
    match value {
        CharacterRequestType::Play => RequestType::Play,
        CharacterRequestType::MoveTo => RequestType::MoveTo,
        CharacterRequestType::GestureAt => RequestType::GestureAt,
        CharacterRequestType::Speak => RequestType::Speak,
        CharacterRequestType::Think => RequestType::Think,
        CharacterRequestType::Wait => RequestType::Wait,
    }
}

/// A signal the host sends to Dart: an event or a frame.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Output {
    Event(CharacterEventSignal),
    Frame(CharacterFrameSignal),
}

struct Loaded {
    runtime: CharacterRuntime,
    events: Rc<RefCell<Vec<Event>>>,
    visible: bool,
}

/// The characters the host drives. Synchronous and free of rinf sending so tests can drive it tick
/// by tick and read the signals it would send.
pub(crate) struct CharacterStore {
    characters: BTreeMap<String, Loaded>,
}

impl CharacterStore {
    pub(crate) fn new() -> Self {
        Self {
            characters: BTreeMap::new(),
        }
    }

    /// Apply a command, returning the queued request's handle (if any) and the signals it produced.
    pub(crate) fn dispatch(
        &mut self,
        character: &str,
        action: Action,
    ) -> Result<(Option<u64>, Vec<Output>)> {
        let mut outputs = Vec::new();
        let id = match action {
            Action::Load => {
                self.load(character)?;
                None
            }
            Action::Unload => {
                self.unload(character)?;
                None
            }
            action => {
                let loaded = self.loaded_mut(character)?;
                match action {
                    Action::Play(animation) => Some(loaded.runtime.play(&animation)?.as_u64()),
                    Action::Speak(text) => Some(loaded.runtime.speak(&text).as_u64()),
                    Action::Think(text) => Some(loaded.runtime.think(&text).as_u64()),
                    Action::MoveTo { x, y } => Some(loaded.runtime.move_to(x, y).as_u64()),
                    Action::GestureAt { x, y } => Some(loaded.runtime.gesture_at(x, y).as_u64()),
                    Action::Wait(target) => {
                        Some(loaded.runtime.wait(RequestId::from_u64(target)).as_u64())
                    }
                    Action::Stop(id) => {
                        loaded.runtime.stop(RequestId::from_u64(id));
                        None
                    }
                    Action::StopAll(filter) => {
                        loaded.runtime.stop_all(filter);
                        None
                    }
                    Action::SetIdleOn(on) => {
                        loaded.runtime.set_idle_on(on);
                        None
                    }
                    Action::SetSkin(skin) => {
                        loaded.runtime.set_skin(&skin);
                        if loaded.visible {
                            outputs.push(Output::Frame(frame_signal(character, loaded)));
                        }
                        None
                    }
                    Action::Show => {
                        loaded.visible = true;
                        outputs.push(event(character, CharacterEvent::Show));
                        None
                    }
                    Action::Hide => {
                        loaded.visible = false;
                        outputs.push(event(character, CharacterEvent::Hide));
                        None
                    }
                    Action::Load | Action::Unload => unreachable!("managed above"),
                }
            }
        };
        self.drain(character, &mut outputs);
        Ok((id, outputs))
    }

    /// Whether any loaded character requires periodic ticking (visible, or has active/queued work).
    pub(crate) fn needs_tick(&self) -> bool {
        self.characters.values().any(|loaded| {
            loaded.visible
                || loaded.runtime.running_id().is_some()
                || loaded.runtime.waiting_id().is_some()
                || !loaded.runtime.queued_ids().is_empty()
        })
    }

    /// Drive every character's clock by `dt` seconds and collect the events and frames it produced.
    pub(crate) fn tick(&mut self, dt: f32) -> Vec<Output> {
        let mut outputs = Vec::new();
        for (character, loaded) in &mut self.characters {
            loaded.runtime.tick(dt);
            let events: Vec<Event> = loaded.events.borrow_mut().drain(..).collect();
            for event in events {
                outputs.push(Output::Event(CharacterEventSignal {
                    character: character.clone(),
                    event: event.into(),
                }));
            }
            outputs.push(Output::Frame(frame_signal(character, loaded)));
        }
        outputs
    }

    /// Read a character's properties and the animation names its catalog declares.
    pub(crate) fn status(&self, character: &str) -> Result<CharacterStatusResponse> {
        let loaded = self.loaded(character)?;
        let (left, top) = loaded.runtime.position();
        Ok(CharacterStatusResponse {
            character: character.to_string(),
            visible: loaded.visible,
            left,
            top,
            idle_on: loaded.runtime.idle_on(),
            state: loaded.runtime.state().into(),
            running_id: loaded.runtime.running_id().map(RequestId::as_u64),
            waiting_id: loaded.runtime.waiting_id().map(RequestId::as_u64),
            queued_ids: loaded
                .runtime
                .queued_ids()
                .iter()
                .map(|id| id.as_u64())
                .collect(),
            animations: loaded
                .runtime
                .catalog()
                .animations()
                .iter()
                .map(|spec| spec.name.clone())
                .collect(),
            call_id: None,
        })
    }

    fn loaded(&self, character: &str) -> Result<&Loaded> {
        self.characters
            .get(character)
            .ok_or_else(|| not_loaded(character))
    }

    fn loaded_mut(&mut self, character: &str) -> Result<&mut Loaded> {
        self.characters
            .get_mut(character)
            .ok_or_else(|| not_loaded(character))
    }

    fn load(&mut self, character: &str) -> Result<()> {
        ensure!(
            !self.characters.contains_key(character),
            "the character {character} is already loaded"
        );
        let events: Rc<RefCell<Vec<Event>>> = Rc::new(RefCell::new(Vec::new()));
        let runtime = build(character, {
            let events = Rc::clone(&events);
            move |event| events.borrow_mut().push(event)
        })?;
        self.characters.insert(
            character.to_string(),
            Loaded {
                runtime,
                events,
                visible: false,
            },
        );
        Ok(())
    }

    fn unload(&mut self, character: &str) -> Result<()> {
        self.characters
            .remove(character)
            .ok_or_else(|| not_loaded(character))?;
        Ok(())
    }

    fn drain(&self, character: &str, outputs: &mut Vec<Output>) {
        let Some(loaded) = self.characters.get(character) else {
            return;
        };
        let events: Vec<Event> = loaded.events.borrow_mut().drain(..).collect();
        for event in events {
            outputs.push(Output::Event(CharacterEventSignal {
                character: character.to_string(),
                event: event.into(),
            }));
        }
    }
}

fn not_loaded(character: &str) -> anyhow::Error {
    anyhow!("the character {character} is not loaded")
}

fn event(character: &str, event: CharacterEvent) -> Output {
    Output::Event(CharacterEventSignal {
        character: character.to_string(),
        event,
    })
}

fn frame_signal(character: &str, loaded: &Loaded) -> CharacterFrameSignal {
    let frame = loaded.runtime.frame();
    let (left, top) = loaded.runtime.position();
    CharacterFrameSignal {
        character: character.to_string(),
        x: frame.x,
        y: frame.y,
        hx: frame.hx,
        hy: frame.hy,
        flags: frame.flags,
        ears: frame.ears.to_vec(),
        spin: frame.spin,
        left,
        top,
        facing: loaded.runtime.facing(),
        state: loaded.runtime.state().into(),
        visible: loaded.visible,
        idle_on: loaded.runtime.idle_on(),
        blocks: frame.blocks.clone(),
        jumps: frame.jumps.clone(),
    }
}

/// Bring a character's runtime up by name. The characters in `visualizer/characters/` are compiled
/// in.
fn build(character: &str, sink: impl FnMut(Event) + 'static) -> Result<CharacterRuntime> {
    if character.eq_ignore_ascii_case("bellamy") {
        CharacterRuntime::bellamy(sink)
    } else if character.eq_ignore_ascii_case("hawkin") {
        CharacterRuntime::hawkin(sink)
    } else {
        Err(anyhow!("there is no character {character}"))
    }
}

/// A command on its way to the host thread, with the channel its reply comes back on.
enum HostCommand {
    Dispatch {
        character: String,
        action: Action,
        reply: oneshot::Sender<Result<Option<u64>>>,
    },
    Status {
        character: String,
        reply: oneshot::Sender<Result<CharacterStatusResponse>>,
    },
}

/// The host thread's handle. Commands reach the thread over a channel kept behind a mutex, so two
/// requests handled at once queue in order.
struct CharacterHost {
    commands: Mutex<mpsc::Sender<HostCommand>>,
}

impl CharacterHost {
    fn send(&self, command: HostCommand) -> Result<()> {
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(command)
            .map_err(|_| anyhow!("the character host has stopped"))
    }
}

static HOST: LazyLock<CharacterHost> = LazyLock::new(|| CharacterHost {
    commands: Mutex::new(spawn()),
});

fn spawn() -> mpsc::Sender<HostCommand> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("character".to_string())
        .spawn(move || run(rx))
        .expect("the character host thread");
    tx
}

/// The host thread: take the commands waiting, drive one tick of the character clock, then wait for
/// the next command or the next tick. The runtime caps a slow frame's catch-up itself.
fn run(rx: mpsc::Receiver<HostCommand>) {
    let mut store = CharacterStore::new();
    let mut last = Instant::now();
    let interval = Duration::from_secs_f32(TICK);
    loop {
        if !store.needs_tick() {
            match rx.recv() {
                Ok(command) => {
                    apply(&mut store, command);
                    last = Instant::now();
                }
                Err(_) => return,
            }
            continue;
        }
        loop {
            match rx.try_recv() {
                Ok(command) => apply(&mut store, command),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
        if !store.needs_tick() {
            continue;
        }
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f32();
        last = now;
        for output in store.tick(dt) {
            send(output);
        }
        match rx.recv_timeout(interval) {
            Ok(command) => apply(&mut store, command),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn apply(store: &mut CharacterStore, command: HostCommand) {
    match command {
        HostCommand::Dispatch {
            character,
            action,
            reply,
        } => match store.dispatch(&character, action) {
            Ok((id, outputs)) => {
                for output in outputs {
                    send(output);
                }
                let _ = reply.send(Ok(id));
            }
            Err(error) => {
                let _ = reply.send(Err(error));
            }
        },
        HostCommand::Status { character, reply } => {
            let _ = reply.send(store.status(&character));
        }
    }
}

fn send(output: Output) {
    match output {
        Output::Event(signal) => signal.send_signal_to_dart(),
        Output::Frame(signal) => signal.send_signal_to_dart(),
    }
}

/// Tell a character to do something, driving it on the host thread. Returns the queued request's
/// handle, or none for a command that queues nothing.
pub(crate) async fn command(character: &str, action: Action) -> Result<Option<u64>> {
    let (reply, wait) = oneshot::channel();
    HOST.send(HostCommand::Dispatch {
        character: character.to_string(),
        action,
        reply,
    })?;
    wait.await
        .map_err(|_| anyhow!("the character host has stopped"))?
}

/// Read a character's properties and catalog names from the host thread.
pub(crate) async fn status(character: &str) -> Result<CharacterStatusResponse> {
    let (reply, wait) = oneshot::channel();
    HOST.send(HostCommand::Status {
        character: character.to_string(),
        reply,
    })?;
    wait.await
        .map_err(|_| anyhow!("the character host has stopped"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{CharacterOutcome, CharacterState};
    use ::visualizer::CharacterError;

    fn loaded_store() -> CharacterStore {
        let mut store = CharacterStore::new();
        store.dispatch("Bellamy", Action::Load).unwrap();
        store
    }

    fn events(outputs: &[Output]) -> Vec<CharacterEvent> {
        outputs
            .iter()
            .filter_map(|output| match output {
                Output::Event(signal) => Some(signal.event.clone()),
                Output::Frame(_) => None,
            })
            .collect()
    }

    fn frames(outputs: &[Output]) -> Vec<CharacterFrameSignal> {
        outputs
            .iter()
            .filter_map(|output| match output {
                Output::Frame(signal) => Some(signal.clone()),
                Output::Event(_) => None,
            })
            .collect()
    }

    fn run(store: &mut CharacterStore, ticks: usize) -> Vec<Output> {
        let mut outputs = Vec::new();
        for _ in 0..ticks {
            outputs.extend(store.tick(TICK));
        }
        outputs
    }

    fn completes(outputs: &[Output]) -> Vec<(u64, CharacterOutcome)> {
        events(outputs)
            .iter()
            .filter_map(|event| match event {
                CharacterEvent::RequestComplete { id, outcome } => Some((*id, *outcome)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_played_animation_starts_and_completes_on_the_clock() {
        let mut store = loaded_store();
        let (id, _) = store
            .dispatch("Bellamy", Action::Play("Bounce".into()))
            .unwrap();
        let id = id.expect("Play queues a request");
        let outputs = run(&mut store, 10);
        assert!(events(&outputs).contains(&CharacterEvent::RequestStart {
            id,
            kind: CharacterRequestType::Play,
        }));
        assert!(completes(&outputs).contains(&(id, CharacterOutcome::Completed)));
        assert!(!frames(&outputs).is_empty());
        let status = store.status("Bellamy").unwrap();
        assert!(status.animations.contains(&"Bounce".to_string()));
        assert_eq!(status.running_id, None);
    }

    #[test]
    fn a_command_for_an_unloaded_character_is_an_error() {
        let mut store = CharacterStore::new();
        assert!(
            store
                .dispatch("Bellamy", Action::Play("Bounce".into()))
                .is_err()
        );
        assert!(store.status("Bellamy").is_err());
    }

    #[test]
    fn an_unknown_character_cannot_load() {
        let mut store = CharacterStore::new();
        assert!(store.dispatch("Nobody", Action::Load).is_err());
    }

    #[test]
    fn hawkin_loads_and_tells_the_window_which_act_is_on() {
        let mut store = CharacterStore::new();
        store.dispatch("Hawkin", Action::Load).unwrap();
        store.dispatch("Hawkin", Action::Show).unwrap();
        let names = store.status("Hawkin").unwrap().animations;
        assert!(names.len() > 200 && names.contains(&"Stroll".to_string()));
        let cues = |outputs: Vec<Output>| -> Vec<Vec<f32>> {
            let frames = outputs.into_iter().filter_map(|output| match output {
                Output::Frame(frame) => Some(frame.blocks),
                Output::Event(_) => None,
            });
            frames.collect()
        };
        let before = cues(store.tick(TICK));
        store
            .dispatch("Hawkin", Action::Play("Rock".into()))
            .unwrap();
        store.tick(TICK);
        let after = cues(store.tick(TICK));
        assert_eq!(after[0][0], before[0][0] + 1.0);
        assert_ne!(after[0][1], before[0][1]);
    }

    #[test]
    fn an_unknown_animation_is_a_typed_error() {
        let mut store = loaded_store();
        let error = store
            .dispatch("Bellamy", Action::Play("Greet".into()))
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<CharacterError>(),
            Some(&CharacterError::UnknownAnimation {
                name: "Greet".to_string()
            })
        );
    }

    #[test]
    fn stop_cancels_a_queued_request() {
        let mut store = loaded_store();
        let (a, _) = store
            .dispatch("Bellamy", Action::Play("Bounce".into()))
            .unwrap();
        let (b, _) = store
            .dispatch("Bellamy", Action::Play("Nod".into()))
            .unwrap();
        let b = b.unwrap();
        let (_, outputs) = store.dispatch("Bellamy", Action::Stop(b)).unwrap();
        assert!(completes(&outputs).contains(&(b, CharacterOutcome::Cancelled)));
        let outputs = run(&mut store, 20);
        assert!(completes(&outputs).contains(&(a.unwrap(), CharacterOutcome::Completed)));
        assert!(!completes(&outputs).iter().any(|(id, _)| *id == b));
    }

    #[test]
    fn stop_all_filters_by_kind() {
        let mut store = loaded_store();
        let (play, _) = store
            .dispatch("Bellamy", Action::Play("HeadCircle".into()))
            .unwrap();
        run(&mut store, 1);
        let (speak, _) = store
            .dispatch("Bellamy", Action::Speak("hello there".into()))
            .unwrap();
        let (think, _) = store
            .dispatch("Bellamy", Action::Think("hmm".into()))
            .unwrap();
        let (_, outputs) = store
            .dispatch("Bellamy", Action::StopAll(Some(RequestType::Speak)))
            .unwrap();
        assert!(completes(&outputs).contains(&(speak.unwrap(), CharacterOutcome::Cancelled)));
        let outputs = run(&mut store, 160);
        assert!(completes(&outputs).contains(&(play.unwrap(), CharacterOutcome::Completed)));
        assert!(completes(&outputs).contains(&(think.unwrap(), CharacterOutcome::Completed)));
    }

    #[test]
    fn show_and_hide_toggle_visibility_and_emit_events() {
        let mut store = loaded_store();
        assert!(!store.status("Bellamy").unwrap().visible);
        let (_, outputs) = store.dispatch("Bellamy", Action::Show).unwrap();
        assert!(events(&outputs).contains(&CharacterEvent::Show));
        assert!(store.status("Bellamy").unwrap().visible);
        let (_, outputs) = store.dispatch("Bellamy", Action::Hide).unwrap();
        assert!(events(&outputs).contains(&CharacterEvent::Hide));
        assert!(!store.status("Bellamy").unwrap().visible);
        assert!(!frames(&run(&mut store, 1)).is_empty());
        assert!(!run(&mut store, 1).iter().any(|output| match output {
            Output::Frame(signal) => signal.visible,
            Output::Event(_) => false,
        }));
    }

    #[test]
    fn a_wait_holds_the_queue_until_its_target_completes() {
        let mut store = loaded_store();
        let (target, _) = store
            .dispatch("Bellamy", Action::Play("HeadCircle".into()))
            .unwrap();
        let target = target.unwrap();
        run(&mut store, 1);
        let (wait, _) = store.dispatch("Bellamy", Action::Wait(target)).unwrap();
        let wait = wait.unwrap();
        let (next, _) = store
            .dispatch("Bellamy", Action::Play("Nod".into()))
            .unwrap();
        let outputs = run(&mut store, 70);
        let completes = completes(&outputs);
        let at = |id: u64| completes.iter().position(|(seen, _)| *seen == id).unwrap();
        assert!(at(target) < at(wait));
        assert!(completes.contains(&(wait, CharacterOutcome::Completed)));
        assert!(events(&outputs).contains(&CharacterEvent::RequestStart {
            id: next.unwrap(),
            kind: CharacterRequestType::Play,
        }));
    }

    #[test]
    fn gesture_at_gestures_toward_the_point_without_travelling() {
        let mut store = loaded_store();
        let (id, _) = store
            .dispatch("Bellamy", Action::GestureAt { x: 200.0, y: 0.0 })
            .unwrap();
        let id = id.expect("GestureAt queues a request");
        let outputs = run(&mut store, 8);
        assert!(events(&outputs).contains(&CharacterEvent::RequestStart {
            id,
            kind: CharacterRequestType::GestureAt,
        }));
        let all_frames = frames(&outputs);
        assert!(all_frames.iter().any(|frame| frame.hx < 0.0));
        assert!(all_frames.iter().all(|frame| frame.facing == 1));
        let status = store.status("Bellamy").unwrap();
        assert_eq!((status.left, status.top), (0.0, 0.0));
        let outputs = run(&mut store, 20);
        assert!(completes(&outputs).contains(&(id, CharacterOutcome::Completed)));
    }

    #[test]
    fn idle_off_holds_the_character_still() {
        let mut store = loaded_store();
        store.dispatch("Bellamy", Action::SetIdleOn(false)).unwrap();
        let outputs = run(&mut store, 5);
        let all_frames = frames(&outputs);
        let frame = all_frames.last().unwrap();
        assert_eq!(frame.state, CharacterState::Still);
        assert!(!frame.idle_on);
        assert_eq!(
            store.status("Bellamy").unwrap().state,
            CharacterState::Still
        );
    }

    #[test]
    fn unload_takes_the_character_out_of_the_collection() {
        let mut store = loaded_store();
        store.dispatch("Bellamy", Action::Unload).unwrap();
        assert!(store.status("Bellamy").is_err());
        assert!(store.tick(TICK).is_empty());
    }

    #[test]
    fn loading_twice_is_an_error() {
        let mut store = loaded_store();
        assert!(store.dispatch("Bellamy", Action::Load).is_err());
    }

    #[test]
    fn a_frame_carries_the_pose_the_place_and_the_state() {
        let mut store = loaded_store();
        store.dispatch("Bellamy", Action::Show).unwrap();
        store
            .dispatch("Bellamy", Action::MoveTo { x: 40.0, y: 10.0 })
            .unwrap();
        let outputs = run(&mut store, 30);
        let all_frames = frames(&outputs);
        let frame = all_frames.last().unwrap();
        assert_eq!(frame.character, "Bellamy");
        assert!(frame.visible);
        assert_eq!((frame.left, frame.top), (40.0, 10.0));
        assert_eq!(frame.facing, 1);
        assert_eq!(frame.ears.len(), 2);
        assert_eq!(frame.state, CharacterState::Idle);
    }

    #[test]
    fn the_wire_command_maps_to_the_action_the_host_drives() {
        assert_eq!(
            Action::from(CharacterCommand::StopAll {
                filter: Some(CharacterRequestType::Speak),
            }),
            Action::StopAll(Some(RequestType::Speak))
        );
        assert_eq!(
            Action::from(CharacterCommand::MoveTo { x: 1.0, y: 2.0 }),
            Action::MoveTo { x: 1.0, y: 2.0 }
        );
        assert_eq!(
            Action::from(CharacterCommand::GestureAt { x: 3.0, y: 4.0 }),
            Action::GestureAt { x: 3.0, y: 4.0 }
        );
        assert_eq!(Action::from(CharacterCommand::Show), Action::Show);
        assert_eq!(
            Action::from(CharacterCommand::Wait { target: 7 }),
            Action::Wait(7)
        );
    }

    #[test]
    fn a_runtime_event_maps_to_the_wire_event() {
        let id = RequestId::from_u64(3);
        assert_eq!(
            CharacterEvent::from(Event::RequestStart {
                id,
                kind: RequestType::Play,
            }),
            CharacterEvent::RequestStart {
                id: 3,
                kind: CharacterRequestType::Play,
            }
        );
        assert_eq!(
            CharacterEvent::from(Event::RequestComplete {
                id,
                outcome: ::visualizer::Outcome::Cancelled,
            }),
            CharacterEvent::RequestComplete {
                id: 3,
                outcome: CharacterOutcome::Cancelled,
            }
        );
        assert_eq!(
            CharacterEvent::from(Event::StateChanged(::visualizer::CharacterState::Sleeping)),
            CharacterEvent::StateChanged {
                state: CharacterState::Sleeping,
            }
        );
    }
}
