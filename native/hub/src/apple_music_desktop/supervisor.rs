//! Resident desktop Apple Music supervisor state machine and ordered Actor runtime.
//!
//! Enforces every RFC v2, PoC 4, and T2 R1 invariant:
//! - Preserves `(raw_key, logical_index, added_revision, queue_gen)` and always emits `raw_key`.
//! - Tracks `playback_revision` (`Set`/`Clear`/`Skip`/`Stop`) and validates
//!   `(queue_gen, applied_revision, added_revision, logical_index)` on browser events.
//! - Rust supervisor is the single queue authority: on `trackEnded` it advances and immediately
//!   replies with `syncQueue` (including `ended`).
//! - Uses `probe_browser` 2s buffering heartbeats, `ready_deadline`, `profile.try_exited()`, and
//!   `initFailed` handling so cold starts or crashes never stall past `HOST_STATUS_TIMEOUT`.
//! - Uses `CancellationToken` so shutdown and sign-out interrupt auth/probe waits immediately.
//! - Uses `/proc/net/route` & `/proc/net/ipv6_route` for zero-dependency Linux reachability.

#[cfg(target_os = "linux")]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::Result;
use database::credentials::CredentialStore;
use log::{info, warn};
use playback::hosted::{HostAction, HostCommand, HostEvent, HostFailure};
use rinf::RustSignal;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::apple_music_binding::APPLE_MUSIC_HOST;
use crate::apple_music_desktop::browser::{
    BrowserFamily, BrowserLaunchMode, DiscoveredBrowser, FIREFOX_COLD_WARMUP_TIMEOUT,
    build_launch_command, discover_browsers,
};
use crate::apple_music_desktop::developer_token::{DevTokenVerification, DeveloperTokenStore};
use crate::apple_music_desktop::loopback::LoopbackServer;
use crate::apple_music_desktop::process_tree::{
    DedicatedSpawnerThread, ProfileController, ProfileMode,
};
use crate::apple_music_desktop::token_store::{DesktopTokenStore, now_epoch_secs};
use crate::messages::DesktopAppleMusicHostChanged;
use crate::node::NodeContext;
use crate::session::PlayerSession;
use crate::session::hosted::{dispatch_host_event_for_session, dispatch_host_event_value};

/// Target heartbeat interval while playing or buffering.
pub(crate) const REPORT_EVERY: Duration = Duration::from_secs(2);

/// Idle timeout after `Stop` before reclaiming the headless browser process group.
const IDLE_STOP_TIMEOUT: Duration = Duration::from_secs(60);

/// Probe and ready timeout for Chromium-family browsers.
const CHROMIUM_PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Maximum wait for interactive sign-in before timing out.
const AUTH_TIMEOUT: Duration = Duration::from_secs(300);

/// Poll network route table every 3 heartbeat ticks (6 seconds).
const NETWORK_POLL_EVERY_TICKS: u32 = 3;

/// Outcome of a headless EME capability probe (only `FailedDefinitive` populates negative cache).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeOutcome {
    Passed,
    FailedDefinitive,
    Inconclusive,
}

/// Logical entry tracked by [`DesktopAppleMusicSupervisor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueueEntry {
    pub(crate) raw_key: String,
    pub(crate) logical_index: u32,
    pub(crate) added_revision: u64,
    pub(crate) queue_gen: u64,
}

/// Errors reported by the browser / MusicKit JS backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BrowserError {
    ContentRestricted,
    Unplayable,
    Network,
    NoSubscription,
    CdmLicense,
}

/// Developer token check outcome for `credentialRejected`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DevTokenProbe {
    ExpiredRefreshed,
    Valid,
    Unverified,
}

/// Outcome of handling `credentialRejected`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CredentialRecovery {
    DeveloperTokenRefreshed,
    UserTokenClearedRefused,
    UnverifiedKept,
}

/// Authorization state exposed by the supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthState {
    Authorized,
    Refused,
}

/// Network reachability snapshot reported to `session::hosted`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NetworkSnapshot {
    pub(crate) host: String,
    pub(crate) online: bool,
}

impl NetworkSnapshot {
    pub(crate) fn to_json_value(&self) -> Value {
        json!({
            "type": "networkState",
            "host": self.host,
            "online": self.online,
            "downloaded": if self.online { Value::Null } else { json!([]) },
        })
    }
}

/// Replay payload emitted on W2 session attach without resetting active queues.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SessionAttachReplay {
    pub(crate) host_ready_json: Value,
    pub(crate) network_state: NetworkSnapshot,
}

/// Parses Linux `/proc/net/route` and `/proc/net/ipv6_route` to detect an active default route.
/// Rejects loopback (`lo`) and IPv6 reject routes (`RTF_REJECT = 0x00200000`).
pub(crate) fn has_default_route(v4_proc: &str, v6_proc: &str) -> bool {
    let v4_default = v4_proc.lines().skip(1).any(|line| {
        let mut fields = line.split_whitespace();
        let iface = fields.next();
        let dest = fields.next();
        let _gw = fields.next();
        let flags = fields.next();
        iface.is_some_and(|i| i != "lo")
            && dest == Some("00000000")
            && flags
                .and_then(|f| u32::from_str_radix(f, 16).ok())
                .is_some_and(|bits| bits & 0x1 != 0)
    });
    if v4_default {
        return true;
    }
    v6_proc.lines().any(|line| {
        let mut fields = line.split_whitespace();
        let dest = fields.next();
        let prefix = fields.next();
        let _src = fields.next();
        let _src_prefix = fields.next();
        let _next_hop = fields.next();
        let _metric = fields.next();
        let _refcnt = fields.next();
        let _use = fields.next();
        let flags = fields.next();
        let iface = fields.next();
        iface.is_some_and(|i| i != "lo")
            && dest == Some("00000000000000000000000000000000")
            && prefix == Some("00")
            && flags
                .and_then(|f| u32::from_str_radix(f, 16).ok())
                .is_some_and(|bits| bits & 0x1 != 0 && bits & 0x0020_0000 == 0)
    })
}

#[cfg(target_os = "linux")]
fn probe_system_online() -> bool {
    let v4 = fs::read_to_string("/proc/net/route").ok();
    let v6 = fs::read_to_string("/proc/net/ipv6_route").ok();
    match (v4, v6) {
        (None, None) => true,
        (v4, v6) => has_default_route(v4.as_deref().unwrap_or(""), v6.as_deref().unwrap_or("")),
    }
}

#[cfg(not(target_os = "linux"))]
fn probe_system_online() -> bool {
    true
}

/// Pure, deterministic state machine for desktop Apple Music hosted playback.
#[derive(Debug)]
pub(crate) struct DesktopAppleMusicSupervisor {
    host: String,
    queue_gen: u64,
    latest_revision: u64,
    playback_revision: u64,
    queue: Vec<QueueEntry>,
    current_index: Option<u32>,
    playing: bool,
    buffering: bool,
    ended: bool,
    position_ms: u64,
    gain: f32,
    browser_connected: bool,
    failover_count_for_current: u8,
    last_heartbeat_at: Option<Duration>,
    auth_state: AuthState,
    developer_token: String,
    music_user_token: Option<String>,
    network_state: NetworkSnapshot,
    can_play: bool,
    #[cfg(test)]
    auto_popup_on_startup: bool,
    #[cfg(test)]
    dropped_stale_events: u32,
    #[cfg(test)]
    ignored_current_removals: u32,
    #[cfg(test)]
    browser_failovers: u32,
}

impl DesktopAppleMusicSupervisor {
    /// Creates a new supervisor with `auto_popup_on_startup == false`.
    pub(crate) fn new(
        host: impl Into<String>,
        developer_token: impl Into<String>,
        music_user_token: Option<String>,
        online: bool,
        can_play_here: bool,
    ) -> Self {
        let host = host.into();
        let authorized = music_user_token.is_some();
        Self {
            host: host.clone(),
            queue_gen: 0,
            latest_revision: 0,
            playback_revision: 0,
            queue: Vec::new(),
            current_index: None,
            playing: false,
            buffering: false,
            ended: false,
            position_ms: 0,
            gain: 1.0,
            browser_connected: false,
            failover_count_for_current: 0,
            last_heartbeat_at: None,
            auth_state: if authorized {
                AuthState::Authorized
            } else {
                AuthState::Refused
            },
            developer_token: developer_token.into(),
            music_user_token,
            network_state: NetworkSnapshot { host, online },
            can_play: authorized && can_play_here,
            #[cfg(test)]
            auto_popup_on_startup: false,
            #[cfg(test)]
            dropped_stale_events: 0,
            #[cfg(test)]
            ignored_current_removals: 0,
            #[cfg(test)]
            browser_failovers: 0,
        }
    }

    pub(crate) fn is_authorized(&self) -> bool {
        self.auth_state == AuthState::Authorized
    }

    pub(crate) fn is_playing(&self) -> bool {
        self.playing
    }

    pub(crate) fn online(&self) -> bool {
        self.network_state.online
    }

    pub(crate) fn set_online(&mut self, online: bool) -> bool {
        let prev = self.network_state.online;
        self.network_state.online = online;
        prev != online
    }

    pub(crate) fn current_entry(&self) -> Option<&QueueEntry> {
        let idx = self.current_index?;
        self.queue.iter().find(|entry| entry.logical_index == idx)
    }

    pub(crate) fn developer_token(&self) -> &str {
        &self.developer_token
    }

    pub(crate) fn music_user_token(&self) -> Option<&str> {
        self.music_user_token.as_deref()
    }

    pub(crate) fn set_capabilities(&mut self, can_play_here: bool) {
        self.can_play = self.is_authorized() && can_play_here;
    }

    pub(crate) fn set_developer_token(&mut self, token: String) -> bool {
        if self.developer_token == token {
            return false;
        }
        self.developer_token = token;
        true
    }

    /// Updates authorization state and returns `true` when `(authorized, can_play)` changed.
    pub(crate) fn set_authorized(
        &mut self,
        user_token: Option<String>,
        can_play_here: bool,
    ) -> bool {
        let prev = (self.is_authorized(), self.can_play);
        let authorized = user_token.is_some();
        self.music_user_token = user_token;
        self.auth_state = if authorized {
            AuthState::Authorized
        } else {
            self.playing = false;
            self.buffering = false;
            AuthState::Refused
        };
        self.can_play = authorized && can_play_here;
        prev != (self.is_authorized(), self.can_play)
    }

    pub(crate) fn set_browser_connected(&mut self, connected: bool) {
        self.browser_connected = connected;
    }

    pub(crate) fn host_ready_json(&self) -> Value {
        json!({
            "type": "hostReady",
            "host": self.host,
            "authorized": self.is_authorized(),
            "canPlay": self.can_play,
            "showsInMediaControls": false,
            "ownVolume": true,
        })
    }

    /// Replays `hostReady` + `networkState` on W2 session attach without resetting active queues.
    pub(crate) fn on_session_attached(&self) -> SessionAttachReplay {
        SessionAttachReplay {
            host_ready_json: self.host_ready_json(),
            network_state: self.network_state.clone(),
        }
    }

    /// Builds a `syncQueue` message preserving exact `(queueGen, logicalIndex, addedRevision)`
    /// and authoritative `ended` state.
    pub(crate) fn build_sync_queue_message(&self) -> Option<Value> {
        if self.queue.is_empty() && !self.ended {
            return None;
        }
        let entries: Vec<Value> = self
            .queue
            .iter()
            .map(|e| {
                json!({
                    "rawKey": e.raw_key,
                    "logicalIndex": e.logical_index,
                    "addedRevision": e.added_revision,
                })
            })
            .collect();
        Some(json!({
            "type": "syncQueue",
            "queueGen": self.queue_gen,
            "revision": self.latest_revision,
            "entries": entries,
            "currentIndex": self.current_index,
            "positionMs": self.position_ms,
            "gain": self.gain,
            "playing": self.playing && !self.ended,
            "ended": self.ended,
        }))
    }

    fn current_status_event(&self) -> HostEvent {
        let (current_index, current_id) = match self.current_entry() {
            Some(entry) => (Some(entry.logical_index), Some(entry.raw_key.clone())),
            None => (None, None),
        };
        HostEvent::JukeboxStatus {
            host: self.host.clone(),
            revision: self.latest_revision,
            current_index,
            current_id,
            playing: self.playing,
            position_ms: self.position_ms,
            buffering: self.buffering,
        }
    }

    fn emit_status(&mut self, now: Duration) -> HostEvent {
        self.last_heartbeat_at = Some(now);
        self.current_status_event()
    }

    /// Validates that an inbound browser event belongs to the current queue generation,
    /// playback revision, entry addedRevision, and logical index.
    fn validate_event_entry(
        &mut self,
        queue_gen: u64,
        applied_revision: u64,
        added_revision: u64,
        logical_index: u32,
        require_current: bool,
    ) -> Option<QueueEntry> {
        if applied_revision < self.playback_revision {
            #[cfg(test)]
            {
                self.dropped_stale_events += 1;
            }
            return None;
        }
        let entry = if require_current {
            let current = self.current_entry()?;
            if current.logical_index != logical_index {
                #[cfg(test)]
                {
                    self.dropped_stale_events += 1;
                }
                return None;
            }
            current.clone()
        } else {
            self.queue
                .iter()
                .find(|e| e.logical_index == logical_index)?
                .clone()
        };
        if entry.queue_gen != queue_gen || entry.added_revision != added_revision {
            #[cfg(test)]
            {
                self.dropped_stale_events += 1;
            }
            return None;
        }
        Some(entry)
    }

    /// Applies an inbound `HostCommand` batch and returns synchronous events to emit.
    pub(crate) fn apply_command(&mut self, cmd: HostCommand, now: Duration) -> Vec<HostEvent> {
        if cmd.host != self.host {
            return Vec::new();
        }
        self.latest_revision = cmd.revision;
        let has_set = cmd
            .actions
            .iter()
            .any(|action| matches!(action, HostAction::Set { .. }));

        if self.ended && !has_set {
            let last_index = self.queue.last().map(|entry| entry.logical_index);
            return vec![HostEvent::JukeboxEnded {
                host: self.host.clone(),
                revision: self.latest_revision,
                index: last_index,
            }];
        }

        let moves_playback = cmd.actions.iter().any(|action| {
            matches!(
                action,
                HostAction::Set { .. }
                    | HostAction::Clear
                    | HostAction::Skip { .. }
                    | HostAction::Stop
            )
        });
        if moves_playback {
            self.playback_revision = cmd.revision;
        }

        let mut emit_status_now = false;
        for action in cmd.actions {
            match action {
                HostAction::Set { ids } => {
                    self.queue_gen += 1;
                    let qgen = self.queue_gen;
                    self.queue = ids
                        .into_iter()
                        .enumerate()
                        .map(|(idx, raw_key)| QueueEntry {
                            raw_key,
                            logical_index: idx as u32,
                            added_revision: cmd.revision,
                            queue_gen: qgen,
                        })
                        .collect();
                    self.current_index = if self.queue.is_empty() { None } else { Some(0) };
                    self.position_ms = 0;
                    self.ended = false;
                    self.failover_count_for_current = 0;
                    emit_status_now = true;
                }
                HostAction::Add { ids } => {
                    let qgen = self.queue_gen;
                    for raw_key in ids {
                        let next_idx = self
                            .queue
                            .last()
                            .map_or(0, |entry| entry.logical_index.saturating_add(1));
                        self.queue.push(QueueEntry {
                            raw_key,
                            logical_index: next_idx,
                            added_revision: cmd.revision,
                            queue_gen: qgen,
                        });
                    }
                }
                HostAction::Remove { index } => {
                    if self.current_index == Some(index) {
                        #[cfg(test)]
                        {
                            self.ignored_current_removals += 1;
                        }
                        continue;
                    }
                    if let Some(pos) = self.queue.iter().position(|e| e.logical_index == index) {
                        self.queue.remove(pos);
                    }
                }
                HostAction::Clear => {
                    self.queue_gen += 1;
                    self.queue.clear();
                    self.current_index = None;
                    self.playing = false;
                    self.buffering = false;
                    self.ended = false;
                    self.position_ms = 0;
                    emit_status_now = true;
                }
                HostAction::Skip { index, offset_ms } => {
                    if self.queue.iter().any(|entry| entry.logical_index == index) {
                        if self.current_index != Some(index) {
                            self.failover_count_for_current = 0;
                        }
                        self.current_index = Some(index);
                        self.position_ms = offset_ms;
                        self.ended = false;
                        emit_status_now = true;
                    }
                }
                HostAction::Start => {
                    self.playing = true;
                    self.buffering = !self.browser_connected;
                    emit_status_now = true;
                }
                HostAction::Stop => {
                    self.playing = false;
                    self.buffering = false;
                    emit_status_now = true;
                }
                HostAction::SetGain { gain } => {
                    self.gain = gain.clamp(0.0, 1.0);
                }
            }
        }

        if emit_status_now {
            vec![self.emit_status(now)]
        } else {
            Vec::new()
        }
    }

    /// Drives the periodic `REPORT_EVERY` (2s) status/buffering heartbeat.
    pub(crate) fn on_tick(&mut self, now: Duration) -> Vec<HostEvent> {
        if !self.playing || self.ended || self.current_entry().is_none() {
            return Vec::new();
        }
        let due = match self.last_heartbeat_at {
            None => true,
            Some(last) => now.saturating_sub(last) >= REPORT_EVERY,
        };
        if due {
            vec![self.emit_status(now)]
        } else {
            Vec::new()
        }
    }

    /// Applies a browser progress report after validating generation, revision, and logical index.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_browser_progress(
        &mut self,
        queue_gen: u64,
        applied_revision: u64,
        added_revision: u64,
        logical_index: u32,
        position_ms: u64,
        buffering: bool,
        now: Duration,
    ) -> Vec<HostEvent> {
        if self
            .validate_event_entry(
                queue_gen,
                applied_revision,
                added_revision,
                logical_index,
                true,
            )
            .is_none()
        {
            return Vec::new();
        }
        self.browser_connected = true;
        self.position_ms = position_ms;
        self.buffering = buffering;
        vec![self.emit_status(now)]
    }

    /// Advances the authoritative queue on natural track completion, or marks `ended = true`.
    pub(crate) fn on_browser_track_ended(
        &mut self,
        queue_gen: u64,
        applied_revision: u64,
        added_revision: u64,
        finished_logical_index: u32,
        now: Duration,
    ) -> (bool, Vec<HostEvent>) {
        if !self.playing || self.ended {
            return (false, Vec::new());
        }
        let Some(current) = self.validate_event_entry(
            queue_gen,
            applied_revision,
            added_revision,
            finished_logical_index,
            true,
        ) else {
            return (false, Vec::new());
        };
        if let Some(pos) = self
            .queue
            .iter()
            .position(|entry| entry.logical_index == current.logical_index)
            && let Some(next) = self.queue.get(pos + 1).cloned()
        {
            self.current_index = Some(next.logical_index);
            self.position_ms = 0;
            self.failover_count_for_current = 0;
            self.buffering = true;
            return (true, vec![self.emit_status(now)]);
        }
        self.playing = false;
        self.buffering = false;
        self.ended = true;
        (
            true,
            vec![HostEvent::JukeboxEnded {
                host: self.host.clone(),
                revision: self.latest_revision,
                index: Some(current.logical_index),
            }],
        )
    }

    /// Handles a validated browser playback error.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_browser_error(
        &mut self,
        queue_gen: u64,
        applied_revision: u64,
        added_revision: u64,
        logical_index: u32,
        error: BrowserError,
        has_fallback_browser: bool,
        now: Duration,
    ) -> (bool, Vec<HostEvent>) {
        if self
            .validate_event_entry(
                queue_gen,
                applied_revision,
                added_revision,
                logical_index,
                false,
            )
            .is_none()
        {
            return (false, Vec::new());
        }
        let is_current = self.current_index == Some(logical_index);

        match error {
            BrowserError::ContentRestricted | BrowserError::Unplayable => {
                if is_current {
                    self.playing = false;
                    self.buffering = false;
                }
                (
                    false,
                    vec![HostEvent::JukeboxItemFailed {
                        host: self.host.clone(),
                        revision: self.latest_revision,
                        index: logical_index,
                        reason: HostFailure::Unplayable,
                    }],
                )
            }
            BrowserError::Network => {
                if is_current {
                    self.playing = false;
                    self.buffering = false;
                }
                (
                    false,
                    vec![HostEvent::JukeboxItemFailed {
                        host: self.host.clone(),
                        revision: self.latest_revision,
                        index: logical_index,
                        reason: HostFailure::Network,
                    }],
                )
            }
            BrowserError::NoSubscription => {
                if is_current {
                    self.playing = false;
                    self.buffering = false;
                }
                (
                    false,
                    vec![HostEvent::JukeboxItemFailed {
                        host: self.host.clone(),
                        revision: self.latest_revision,
                        index: logical_index,
                        reason: HostFailure::NotAuthorized,
                    }],
                )
            }
            BrowserError::CdmLicense => {
                if is_current && has_fallback_browser && self.failover_count_for_current == 0 {
                    self.failover_count_for_current = 1;
                    #[cfg(test)]
                    {
                        self.browser_failovers += 1;
                    }
                    self.browser_connected = false;
                    self.buffering = true;
                    return (true, vec![self.emit_status(now)]);
                }
                if is_current {
                    self.playing = false;
                    self.buffering = false;
                }
                (
                    false,
                    vec![HostEvent::JukeboxItemFailed {
                        host: self.host.clone(),
                        revision: self.latest_revision,
                        index: logical_index,
                        reason: HostFailure::Unknown,
                    }],
                )
            }
        }
    }

    /// Fails the active item immediately with `reason`.
    pub(crate) fn fail_current(&mut self, reason: HostFailure) -> Vec<HostEvent> {
        let Some(entry) = self.current_entry().cloned() else {
            self.playing = false;
            self.buffering = false;
            return Vec::new();
        };
        if !self.playing && !self.buffering {
            return Vec::new();
        }
        self.playing = false;
        self.buffering = false;
        self.browser_connected = false;
        vec![HostEvent::JukeboxItemFailed {
            host: self.host.clone(),
            revision: self.latest_revision,
            index: entry.logical_index,
            reason,
        }]
    }

    /// Handles `credentialRejected`: never clears `musicUserToken` when verification is `Unverified`.
    pub(crate) fn on_credential_rejected(
        &mut self,
        dev_probe: DevTokenProbe,
        refreshed_dev_token: Option<&str>,
    ) -> (CredentialRecovery, Vec<Value>) {
        match dev_probe {
            DevTokenProbe::ExpiredRefreshed => {
                if let Some(token) = refreshed_dev_token {
                    self.developer_token = token.to_owned();
                }
                (CredentialRecovery::DeveloperTokenRefreshed, Vec::new())
            }
            DevTokenProbe::Valid => {
                self.music_user_token = None;
                self.auth_state = AuthState::Refused;
                self.can_play = false;
                self.browser_connected = false;
                self.playing = false;
                self.buffering = false;
                (
                    CredentialRecovery::UserTokenClearedRefused,
                    vec![self.host_ready_json()],
                )
            }
            DevTokenProbe::Unverified => (CredentialRecovery::UnverifiedKept, Vec::new()),
        }
    }
}

/// Status snapshot exposed over `rinf` to the Dart thin adapter.
#[derive(Debug, Clone)]
pub(crate) struct DesktopStatusSnapshot {
    pub(crate) available: bool,
    pub(crate) can_authorize: bool,
    pub(crate) can_play: bool,
    pub(crate) authorized: bool,
    pub(crate) online: bool,
    pub(crate) failure_reason: Option<String>,
}

/// Outcome of an authorization request.
#[derive(Debug, Clone)]
pub(crate) struct DesktopAuthOutcome {
    pub(crate) authorized: bool,
    pub(crate) user_token: Option<String>,
    pub(crate) developer_token: Option<String>,
    pub(crate) failure: Option<String>,
}

/// Outcome of a `credentialRejected` recovery call.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DesktopCredentialRejectionOutcome {
    pub(crate) developer_token_refreshed: bool,
    pub(crate) user_token_cleared: bool,
}

#[derive(Clone)]
enum EventSink {
    Unbound,
    Node(Weak<NodeContext>),
    #[cfg(test)]
    Test(mpsc::UnboundedSender<Value>),
}

impl EventSink {
    async fn emit_value(&self, value: Value) {
        match self {
            Self::Unbound => {}
            Self::Node(weak) => {
                if let Some(node) = weak.upgrade() {
                    dispatch_host_event_value(&node, value).await;
                }
            }
            #[cfg(test)]
            Self::Test(tx) => {
                let _ = tx.send(value);
            }
        }
    }

    async fn emit_event(&self, event: HostEvent) {
        if let Ok(value) = serde_json::to_value(event) {
            self.emit_value(value).await;
        }
    }

    fn update_apple_music_developer_token(&self, token: &str) {
        if let Self::Node(weak) = self
            && let Some(node) = weak.upgrade()
        {
            node.services.update_apple_music_developer_token(token);
        }
    }
}

enum ActorMsg {
    AttachNode {
        node: Weak<NodeContext>,
        reply: oneshot::Sender<()>,
    },
    Command {
        command: HostCommand,
    },
    UpdateDeveloperToken {
        token: String,
    },
    Authorize {
        interactive: bool,
        cancel: CancellationToken,
        reply: oneshot::Sender<DesktopAuthOutcome>,
    },
    CredentialRejected {
        reply: oneshot::Sender<DesktopCredentialRejectionOutcome>,
    },
    SignOutAndWipe {
        reply: oneshot::Sender<Result<()>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
    #[cfg(test)]
    AttachTestTransport {
        sink: EventSink,
        outbound_tx: mpsc::UnboundedSender<Value>,
        inbound_rx: mpsc::UnboundedReceiver<Value>,
        browser_paths: Vec<PathBuf>,
        ready_deadline: Option<Instant>,
    },
}

struct ActiveSession {
    loopback: Option<LoopbackServer>,
    outbound_tx: mpsc::UnboundedSender<Value>,
    inbound_rx: mpsc::UnboundedReceiver<Value>,
    browser_path: Option<PathBuf>,
    browser_ready: bool,
    ready_deadline: Option<Instant>,
}

impl ActiveSession {
    fn send(&self, value: Value) -> bool {
        self.outbound_tx.send(value).is_ok()
    }
}

struct ActorState {
    developer_tokens: Arc<DeveloperTokenStore>,
    token_store: Arc<DesktopTokenStore>,
    supervisor: Arc<Mutex<DesktopAppleMusicSupervisor>>,
    sink: EventSink,
    spawner: Option<DedicatedSpawnerThread>,
    profile: ProfileController,
    active: Option<ActiveSession>,
    idle_stop_deadline: Option<Instant>,
    started_at: Instant,
    shutdown_token: CancellationToken,
    probe_cancel: Arc<Mutex<CancellationToken>>,
    last_pushed_developer_token: String,
    rejected_user_token: Option<String>,
    wipe_blocked: bool,
    available_browsers_override: Option<Vec<PathBuf>>,
    last_failed_browser_paths: Vec<PathBuf>,
    retried_preferred_port: bool,
}

impl ActorState {
    fn current_probe_cancel(&self) -> CancellationToken {
        self.probe_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn reset_probe_cancel(&self) {
        let mut guard = self.probe_cancel.lock().unwrap_or_else(|e| e.into_inner());
        *guard = self.shutdown_token.child_token();
    }

    fn current_browsers(&self) -> Vec<DiscoveredBrowser> {
        discover_browsers()
    }

    fn has_fallback_browser(&self) -> bool {
        let current = self.active.as_ref().and_then(|s| s.browser_path.as_ref());
        if let Some(paths) = &self.available_browsers_override {
            return paths
                .iter()
                .any(|p| Some(p) != current && !self.last_failed_browser_paths.contains(p));
        }
        self.current_browsers().iter().any(|b| {
            Some(&b.canonical_path) != current
                && !self.last_failed_browser_paths.contains(&b.canonical_path)
        })
    }

    fn broadcast_changed(&self, access_lost: bool, network_back: bool) {
        let sup = self.supervisor.lock().unwrap_or_else(|e| e.into_inner());
        DesktopAppleMusicHostChanged {
            authorized: sup.is_authorized(),
            can_play: sup.can_play,
            online: sup.online(),
            access_lost,
            network_back,
        }
        .send_signal_to_dart();
    }

    async fn emit_all(&self, events: Vec<HostEvent>) {
        for event in events {
            self.sink.emit_event(event).await;
        }
    }

    async fn stop_active(&mut self) {
        let _ = self.profile.stop_async(Duration::from_secs(2)).await;
        if let Some(session) = self.active.take()
            && let Some(loopback) = session.loopback
        {
            loopback.shutdown().await;
        }
        self.supervisor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_browser_connected(false);
    }

    async fn bind_loopback_preferring(
        &self,
        preferred_port: u16,
    ) -> Result<(LoopbackServer, mpsc::UnboundedReceiver<Value>)> {
        let runtime_dir = self.token_store.runtime_dir();
        if preferred_port != 0 {
            match LoopbackServer::start(&runtime_dir, preferred_port).await {
                Ok(pair) => return Ok(pair),
                Err(error) => {
                    warn!(
                        "Preferred loopback port {preferred_port} unavailable ({error:#}); falling back to ephemeral port"
                    );
                }
            }
        }
        LoopbackServer::start(&runtime_dir, 0).await
    }

    async fn probe_browser(&mut self, browser: &DiscoveredBrowser) -> bool {
        let probe_cancel = self.current_probe_cancel();
        if probe_cancel.is_cancelled() || self.shutdown_token.is_cancelled() {
            return false;
        }
        let now_secs = now_epoch_secs();
        if let Some(cached) = self
            .token_store
            .cached_browser(&browser.fingerprint, now_secs)
        {
            return cached.capability_passed;
        }
        let Some(spawner) = self.spawner.as_ref() else {
            return false;
        };
        let Ok((loopback, mut inbound_rx)) = self.bind_loopback_preferring(0).await else {
            return false;
        };
        let Ok(cmd) = build_launch_command(
            browser,
            &self.token_store.profile_dir(),
            loopback.bootstrap_file_url(),
            BrowserLaunchMode::Headless,
        ) else {
            loopback.shutdown().await;
            return false;
        };
        #[cfg(unix)]
        let launched = self
            .profile
            .transition_async(
                spawner,
                ProfileMode::HeadlessPlaying,
                cmd,
                Duration::from_secs(2),
            )
            .await;
        #[cfg(not(unix))]
        let launched: std::io::Result<()> = Err(std::io::Error::other("unsupported"));
        if launched.is_err() {
            loopback.shutdown().await;
            return false;
        }
        loopback.send(json!({ "type": "init", "mode": "probe" }));
        let timeout = if browser.family == BrowserFamily::Firefox {
            FIREFOX_COLD_WARMUP_TIMEOUT
        } else {
            CHROMIUM_PROBE_TIMEOUT
        };
        let deadline = Instant::now() + timeout;
        let mut heartbeat = tokio::time::interval_at(Instant::now() + REPORT_EVERY, REPORT_EVERY);
        heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let outcome = loop {
            tokio::select! {
                _ = self.shutdown_token.cancelled() => break ProbeOutcome::Inconclusive,
                _ = probe_cancel.cancelled() => break ProbeOutcome::Inconclusive,
                _ = tokio::time::sleep_until(deadline) => break ProbeOutcome::Inconclusive,
                _ = heartbeat.tick() => {
                    let now = self.started_at.elapsed();
                    let events = self
                        .supervisor
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .on_tick(now);
                    self.emit_all(events).await;
                }
                msg = inbound_rx.recv() => {
                    let Some(msg) = msg else { break ProbeOutcome::Inconclusive };
                    match msg.get("type").and_then(Value::as_str) {
                        Some("probeResult") => {
                            let passed = msg
                                .get("report")
                                .and_then(|r| r.get("capabilityPassed"))
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            break if passed {
                                ProbeOutcome::Passed
                            } else {
                                ProbeOutcome::FailedDefinitive
                            };
                        }
                        Some("wsClosed") => break ProbeOutcome::Inconclusive,
                        _ => {}
                    }
                }
            }
        };
        let _ = self.profile.stop_async(Duration::from_secs(2)).await;
        loopback.shutdown().await;

        match outcome {
            ProbeOutcome::Passed => {
                let _ = self.token_store.record_browser_probe(
                    browser.fingerprint.clone(),
                    true,
                    false,
                    None,
                    now_epoch_secs(),
                );
                true
            }
            ProbeOutcome::FailedDefinitive => {
                let _ = self.token_store.record_browser_probe(
                    browser.fingerprint.clone(),
                    false,
                    false,
                    Some("eme_probe_failed".to_owned()),
                    now_epoch_secs(),
                );
                false
            }
            ProbeOutcome::Inconclusive => false,
        }
    }

    async fn select_probed_browser(
        &mut self,
        excluding: Option<&Path>,
    ) -> Option<DiscoveredBrowser> {
        let candidates: Vec<DiscoveredBrowser> = self
            .current_browsers()
            .into_iter()
            .filter(|b| {
                Some(b.canonical_path.as_path()) != excluding
                    && !self.last_failed_browser_paths.contains(&b.canonical_path)
            })
            .collect();
        for candidate in candidates {
            if self.current_probe_cancel().is_cancelled() || self.shutdown_token.is_cancelled() {
                return None;
            }
            if self.probe_browser(&candidate).await {
                return Some(candidate);
            }
        }
        None
    }

    async fn ensure_headless_playing(&mut self, excluding: Option<&Path>) -> bool {
        if self.active.is_some() && excluding.is_none() {
            return true;
        }
        if self.available_browsers_override.is_some() {
            return self.active.is_some();
        }
        self.stop_active().await;

        let Some(browser) = self.select_probed_browser(excluding).await else {
            let events = self
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .fail_current(HostFailure::Unknown);
            self.emit_all(events).await;
            return false;
        };

        let (dev_token, user_token) = {
            let sup = self.supervisor.lock().unwrap_or_else(|e| e.into_inner());
            (
                sup.developer_token().to_owned(),
                sup.music_user_token().map(str::to_owned),
            )
        };
        if dev_token.is_empty() || user_token.is_none() {
            let events = self
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .fail_current(HostFailure::Unknown);
            self.emit_all(events).await;
            return false;
        }

        let state = self.token_store.load_state();
        let preferred_port = if state.use_preferred_port {
            state.preferred_port.unwrap_or(0)
        } else {
            0
        };
        let Ok((loopback, inbound_rx)) = self.bind_loopback_preferring(preferred_port).await else {
            let events = self
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .fail_current(HostFailure::Unknown);
            self.emit_all(events).await;
            return false;
        };

        let Ok(cmd) = build_launch_command(
            &browser,
            &self.token_store.profile_dir(),
            loopback.bootstrap_file_url(),
            BrowserLaunchMode::Headless,
        ) else {
            loopback.shutdown().await;
            let events = self
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .fail_current(HostFailure::Unknown);
            self.emit_all(events).await;
            return false;
        };

        let Some(spawner) = self.spawner.as_ref() else {
            loopback.shutdown().await;
            let events = self
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .fail_current(HostFailure::Unknown);
            self.emit_all(events).await;
            return false;
        };
        #[cfg(unix)]
        let launched = self
            .profile
            .transition_async(
                spawner,
                ProfileMode::HeadlessPlaying,
                cmd,
                Duration::from_secs(2),
            )
            .await;
        #[cfg(not(unix))]
        let launched: std::io::Result<()> = Err(std::io::Error::other("unsupported"));
        if let Err(error) = launched {
            warn!("Could not launch headless Apple Music browser: {error}");
            loopback.shutdown().await;
            let events = self
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .fail_current(HostFailure::Unknown);
            self.emit_all(events).await;
            return false;
        }

        let outbound_tx = loopback.outbound_sender();
        let _ = outbound_tx.send(json!({
            "type": "init",
            "mode": "play",
            "developerToken": dev_token,
            "userToken": user_token,
        }));
        let ready_timeout = if browser.family == BrowserFamily::Firefox {
            FIREFOX_COLD_WARMUP_TIMEOUT
        } else {
            CHROMIUM_PROBE_TIMEOUT
        };
        self.active = Some(ActiveSession {
            loopback: Some(loopback),
            outbound_tx,
            inbound_rx,
            browser_path: Some(browser.canonical_path),
            browser_ready: false,
            ready_deadline: Some(Instant::now() + ready_timeout),
        });
        true
    }

    async fn handle_attach_node(&mut self, node: Weak<NodeContext>) {
        self.sink = EventSink::Node(node);
        if self.token_store.has_pending_cleanup()
            && let Err(error) = self.token_store.retry_pending_cleanup().await
        {
            warn!("Could not finish pending desktop Apple Music cleanup on attach: {error:#}");
        }
        let can_play_here = !self.current_browsers().is_empty();
        let online = probe_system_online();
        let saved = self.token_store.load_user_token().await.ok().flatten();
        {
            let mut sup = self.supervisor.lock().unwrap_or_else(|e| e.into_inner());
            sup.set_capabilities(can_play_here);
            sup.set_online(online);
            if let Some(tok) = saved {
                sup.set_authorized(Some(tok), can_play_here);
            }
        }
        // Do NOT emit hostReady here before local_session exists; PlayerSession::new calls
        // on_session_attached right after initialization to deliver hostReady + networkState.
        self.broadcast_changed(false, false);
    }

    async fn handle_command(&mut self, command: HostCommand) {
        let now = self.started_at.elapsed();
        let has_clear = command
            .actions
            .iter()
            .any(|a| matches!(a, HostAction::Clear));
        let has_start = command
            .actions
            .iter()
            .any(|a| matches!(a, HostAction::Start));
        let has_stop = command
            .actions
            .iter()
            .any(|a| matches!(a, HostAction::Stop));

        let events = self
            .supervisor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .apply_command(command.clone(), now);
        self.emit_all(events).await;

        if has_clear {
            self.idle_stop_deadline = None;
            self.last_failed_browser_paths.clear();
            self.retried_preferred_port = false;
            self.stop_active().await;
            return;
        }

        if has_start {
            self.idle_stop_deadline = None;
            if self.active.is_none() {
                let _ = self.ensure_headless_playing(None).await;
            } else if let Some(session) = self.active.as_ref()
                && session.browser_ready
            {
                session.send(json!({ "type": "command", "command": command }));
            }
            return;
        }

        if has_stop {
            if let Some(session) = self.active.as_ref()
                && session.browser_ready
            {
                session.send(json!({ "type": "command", "command": command }));
            }
            self.idle_stop_deadline = Some(Instant::now() + IDLE_STOP_TIMEOUT);
            return;
        }

        if let Some(session) = self.active.as_ref()
            && session.browser_ready
        {
            session.send(json!({ "type": "command", "command": command }));
        }
    }

    async fn send_sync_queue(&self) {
        let sync_msg = self
            .supervisor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .build_sync_queue_message();
        if let (Some(session), Some(msg)) = (self.active.as_ref(), sync_msg) {
            session.send(msg);
        }
    }

    async fn push_developer_token_to_browser(&mut self, token: &str) {
        if token.is_empty() {
            return;
        }
        self.last_pushed_developer_token = token.to_owned();
        self.sink.update_apple_music_developer_token(token);
        if let Some(session) = self.active.as_ref() {
            session.send(json!({
                "type": "updateDeveloperToken",
                "developerToken": token,
            }));
            if session.browser_ready {
                self.send_sync_queue().await;
            }
        }
    }

    async fn handle_browser_message(&mut self, msg: Value) {
        let now = self.started_at.elapsed();
        let Some(kind) = msg.get("type").and_then(Value::as_str) else {
            return;
        };

        match kind {
            "ready" => {
                if let Some(session) = self.active.as_mut() {
                    session.browser_ready = true;
                    session.ready_deadline = None;
                }
                let authorized = msg
                    .get("authorized")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let is_playing = self
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_playing();
                if !authorized && is_playing {
                    let events = self
                        .supervisor
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .fail_current(HostFailure::NotAuthorized);
                    self.stop_active().await;
                    self.emit_all(events).await;
                    return;
                }
                self.send_sync_queue().await;
            }
            "initFailed" => {
                let reason = msg
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("init_failed");
                let failure =
                    if reason.contains("musickit_load_failed") || reason.contains("network") {
                        HostFailure::Network
                    } else {
                        HostFailure::Unknown
                    };
                let events = self
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .fail_current(failure);
                self.stop_active().await;
                self.emit_all(events).await;
            }
            "progress" => {
                let (Some(qgen), Some(applied_rev), Some(added_rev), Some(idx)) = (
                    msg.get("queueGen").and_then(Value::as_u64),
                    msg.get("revision").and_then(Value::as_u64),
                    msg.get("addedRevision").and_then(Value::as_u64),
                    msg.get("logicalIndex").and_then(Value::as_u64),
                ) else {
                    return;
                };
                let pos_ms = msg.get("positionMs").and_then(Value::as_u64).unwrap_or(0);
                let buffering = msg
                    .get("buffering")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let events = self
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .on_browser_progress(
                        qgen,
                        applied_rev,
                        added_rev,
                        idx as u32,
                        pos_ms,
                        buffering,
                        now,
                    );
                self.emit_all(events).await;
            }
            "trackEnded" | "ended" => {
                let (Some(qgen), Some(applied_rev), Some(added_rev), Some(idx)) = (
                    msg.get("queueGen").and_then(Value::as_u64),
                    msg.get("revision").and_then(Value::as_u64),
                    msg.get("addedRevision").and_then(Value::as_u64),
                    msg.get("logicalIndex").and_then(Value::as_u64),
                ) else {
                    return;
                };
                let (accepted, events) = self
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .on_browser_track_ended(qgen, applied_rev, added_rev, idx as u32, now);
                self.emit_all(events).await;
                if accepted {
                    self.send_sync_queue().await;
                }
            }
            "error" => {
                let (Some(qgen), Some(applied_rev), Some(added_rev), Some(idx)) = (
                    msg.get("queueGen").and_then(Value::as_u64),
                    msg.get("revision").and_then(Value::as_u64),
                    msg.get("addedRevision").and_then(Value::as_u64),
                    msg.get("logicalIndex").and_then(Value::as_u64),
                ) else {
                    return;
                };
                let valid = self
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .validate_event_entry(qgen, applied_rev, added_rev, idx as u32, false)
                    .is_some();
                if !valid {
                    return;
                }

                let category = msg
                    .get("category")
                    .and_then(Value::as_str)
                    .unwrap_or("unplayable");
                if category == "notAuthorized" {
                    let outcome = self.handle_credential_rejected().await;
                    if outcome.developer_token_refreshed {
                        let is_playing = self
                            .supervisor
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .is_playing();
                        if is_playing && self.active.is_none() {
                            let events = self
                                .supervisor
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .fail_current(HostFailure::Unknown);
                            self.emit_all(events).await;
                        }
                    } else if outcome.user_token_cleared {
                        let revision = self
                            .supervisor
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .latest_revision;
                        self.sink
                            .emit_event(HostEvent::JukeboxItemFailed {
                                host: APPLE_MUSIC_HOST.to_owned(),
                                revision,
                                index: idx as u32,
                                reason: HostFailure::NotAuthorized,
                            })
                            .await;
                    } else {
                        let events = self
                            .supervisor
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .fail_current(HostFailure::Network);
                        self.emit_all(events).await;
                    }
                    return;
                }

                let err = match category {
                    "contentRestricted" => BrowserError::ContentRestricted,
                    "network" => BrowserError::Network,
                    "noSubscription" => BrowserError::NoSubscription,
                    "cdmLicense" => BrowserError::CdmLicense,
                    _ => BrowserError::Unplayable,
                };
                let has_fallback = self.has_fallback_browser();
                let (do_failover, events) = self
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .on_browser_error(
                        qgen,
                        applied_rev,
                        added_rev,
                        idx as u32,
                        err,
                        has_fallback,
                        now,
                    );
                self.emit_all(events).await;
                if do_failover {
                    let failed_path = self.active.as_ref().and_then(|s| s.browser_path.clone());
                    if let Some(ref p) = failed_path {
                        self.last_failed_browser_paths.push(p.clone());
                    }
                    #[cfg(test)]
                    if self.available_browsers_override.is_some() {
                        return;
                    }
                    let _ = self.ensure_headless_playing(failed_path.as_deref()).await;
                }
            }
            "userTokenChanged" => {
                let authorized = msg
                    .get("authorized")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let token = msg
                    .get("userToken")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if authorized && let Some(token) = token {
                    if let Err(error) = self.token_store.save_user_token(&token).await {
                        warn!("Could not persist updated musicUserToken from browser: {error:#}");
                        return;
                    }
                    self.rejected_user_token = None;
                    let can_play = !self.current_browsers().is_empty();
                    let (changed, ready) = {
                        let mut sup = self.supervisor.lock().unwrap_or_else(|e| e.into_inner());
                        let changed = sup.set_authorized(Some(token), can_play);
                        (changed, sup.host_ready_json())
                    };
                    if changed {
                        self.sink.emit_value(ready).await;
                        self.broadcast_changed(false, false);
                    }
                } else {
                    let _ = self.handle_credential_rejected().await;
                }
            }
            "setterUnsupported" => {
                let _ = self.token_store.set_use_preferred_port(true);
                info!("musicUserToken setter unavailable; switched to Option (b) preferred port");
                let has_pref = self.token_store.load_state().preferred_port.is_some();
                let is_playing = self
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_playing();
                if has_pref && !self.retried_preferred_port && is_playing {
                    self.retried_preferred_port = true;
                    self.stop_active().await;
                    let _ = self.ensure_headless_playing(None).await;
                }
            }
            "wsClosed" => {
                let events = self
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .fail_current(HostFailure::Unknown);
                self.stop_active().await;
                self.emit_all(events).await;
            }
            _ => {}
        }
    }

    async fn handle_authorize(
        &mut self,
        interactive: bool,
        auth_cancel: CancellationToken,
    ) -> DesktopAuthOutcome {
        if self.wipe_blocked {
            match self.token_store.wipe_all().await {
                Ok(()) => {
                    self.wipe_blocked = false;
                    self.rejected_user_token = None;
                }
                Err(error) => {
                    warn!(
                        "Could not finish blocked desktop Apple Music wipe before auth: {error:#}"
                    );
                    return DesktopAuthOutcome {
                        authorized: false,
                        user_token: None,
                        developer_token: None,
                        failure: Some("credential_store_failed".to_owned()),
                    };
                }
            }
        }
        if self.token_store.has_pending_cleanup()
            && let Err(error) = self.token_store.retry_pending_cleanup().await
        {
            warn!("Could not finish pending desktop Apple Music cleanup before auth: {error:#}");
            if self.token_store.has_pending_wipe() {
                return DesktopAuthOutcome {
                    authorized: false,
                    user_token: None,
                    developer_token: None,
                    failure: Some("credential_store_failed".to_owned()),
                };
            }
        }
        let _ = self.developer_tokens.refresh(false).await;
        let dev_token = self.developer_tokens.current();
        if dev_token.is_empty() {
            return DesktopAuthOutcome {
                authorized: false,
                user_token: None,
                developer_token: None,
                failure: Some("missing_developer_token".to_owned()),
            };
        }
        let browsers = self.current_browsers();
        let has_browser = !browsers.is_empty();
        {
            let mut sup = self.supervisor.lock().unwrap_or_else(|e| e.into_inner());
            sup.set_developer_token(dev_token.clone());
            sup.set_capabilities(has_browser);
        }
        if dev_token != self.last_pushed_developer_token {
            self.push_developer_token_to_browser(&dev_token).await;
        }

        if let Ok(Some(saved)) = self.token_store.load_user_token().await
            && self.rejected_user_token.as_deref() != Some(saved.as_str())
        {
            let (changed, ready) = {
                let mut sup = self.supervisor.lock().unwrap_or_else(|e| e.into_inner());
                let changed = sup.set_authorized(Some(saved.clone()), has_browser);
                (changed, sup.host_ready_json())
            };
            if changed {
                self.sink.emit_value(ready).await;
                self.broadcast_changed(false, false);
            }
            return DesktopAuthOutcome {
                authorized: true,
                user_token: Some(saved),
                developer_token: Some(dev_token),
                failure: None,
            };
        }

        if !interactive {
            return DesktopAuthOutcome {
                authorized: false,
                user_token: None,
                developer_token: Some(dev_token),
                failure: Some("sign_in_required".to_owned()),
            };
        }

        let Some(browser) = browsers.first().cloned() else {
            return DesktopAuthOutcome {
                authorized: false,
                user_token: None,
                developer_token: Some(dev_token),
                failure: Some("no_supported_browser".to_owned()),
            };
        };

        self.stop_active().await;

        let preferred_port = self.token_store.load_state().preferred_port.unwrap_or(0);
        let (loopback, mut inbound_rx) = match self.bind_loopback_preferring(preferred_port).await {
            Ok(pair) => pair,
            Err(error) => {
                warn!("Could not start loopback server for auth: {error:#}");
                return DesktopAuthOutcome {
                    authorized: false,
                    user_token: None,
                    developer_token: Some(dev_token),
                    failure: Some("loopback_failed".to_owned()),
                };
            }
        };
        let bound_port = loopback.port();

        let cmd = match build_launch_command(
            &browser,
            &self.token_store.profile_dir(),
            loopback.bootstrap_file_url(),
            BrowserLaunchMode::InteractiveAuth,
        ) {
            Ok(cmd) => cmd,
            Err(error) => {
                loopback.shutdown().await;
                warn!("Could not prepare interactive browser command: {error:#}");
                return DesktopAuthOutcome {
                    authorized: false,
                    user_token: None,
                    developer_token: Some(dev_token),
                    failure: Some("browser_launch_failed".to_owned()),
                };
            }
        };

        let Some(spawner) = self.spawner.as_ref() else {
            loopback.shutdown().await;
            return DesktopAuthOutcome {
                authorized: false,
                user_token: None,
                developer_token: Some(dev_token),
                failure: Some("spawner_unavailable".to_owned()),
            };
        };
        #[cfg(unix)]
        let launched = self
            .profile
            .transition_async(
                spawner,
                ProfileMode::InteractiveAuth,
                cmd,
                Duration::from_secs(2),
            )
            .await;
        #[cfg(not(unix))]
        let launched: std::io::Result<()> = Err(std::io::Error::other("unsupported"));
        if let Err(error) = launched {
            loopback.shutdown().await;
            warn!("Could not launch interactive browser: {error}");
            return DesktopAuthOutcome {
                authorized: false,
                user_token: None,
                developer_token: Some(dev_token),
                failure: Some("browser_launch_failed".to_owned()),
            };
        }

        loopback.send(json!({
            "type": "init",
            "mode": "auth",
            "developerToken": dev_token,
        }));

        let auth_result = wait_for_auth_result(
            &mut inbound_rx,
            &mut self.profile,
            AUTH_TIMEOUT,
            &auth_cancel,
        )
        .await;
        let _ = self.profile.stop_async(Duration::from_secs(2)).await;
        loopback.shutdown().await;

        match auth_result {
            (true, Some(user_token), _) if !user_token.is_empty() => {
                if let Err(error) = self.token_store.save_user_token(&user_token).await {
                    warn!("Could not persist musicUserToken after interactive auth: {error:#}");
                    return DesktopAuthOutcome {
                        authorized: false,
                        user_token: None,
                        developer_token: Some(dev_token),
                        failure: Some("credential_store_failed".to_owned()),
                    };
                }
                self.rejected_user_token = None;
                self.retried_preferred_port = false;
                let _ = self.token_store.set_preferred_port(Some(bound_port));
                let ready = {
                    let mut sup = self.supervisor.lock().unwrap_or_else(|e| e.into_inner());
                    sup.set_authorized(Some(user_token.clone()), true);
                    sup.host_ready_json()
                };
                self.sink.emit_value(ready).await;
                self.broadcast_changed(false, false);
                DesktopAuthOutcome {
                    authorized: true,
                    user_token: Some(user_token),
                    developer_token: Some(dev_token),
                    failure: None,
                }
            }
            (_, _, err) => DesktopAuthOutcome {
                authorized: false,
                user_token: None,
                developer_token: Some(dev_token),
                failure: err.or_else(|| Some("auth_failed".to_owned())),
            },
        }
    }

    async fn handle_credential_rejected(&mut self) -> DesktopCredentialRejectionOutcome {
        let verification = self
            .developer_tokens
            .verify_or_refresh_for_rejection()
            .await;
        let (probe, refreshed_token) = match verification {
            DevTokenVerification::Refreshed(token) => {
                (DevTokenProbe::ExpiredRefreshed, Some(token))
            }
            DevTokenVerification::ConfirmedValid => (DevTokenProbe::Valid, None),
            DevTokenVerification::Unverified => (DevTokenProbe::Unverified, None),
        };
        let (rejected_token, recovery, events) = {
            let mut sup = self.supervisor.lock().unwrap_or_else(|e| e.into_inner());
            let prior = sup.music_user_token().map(str::to_owned);
            let (recovery, events) = sup.on_credential_rejected(probe, refreshed_token.as_deref());
            (prior, recovery, events)
        };

        match recovery {
            CredentialRecovery::DeveloperTokenRefreshed => {
                if let Some(ref token) = refreshed_token {
                    self.push_developer_token_to_browser(token).await;
                }
                DesktopCredentialRejectionOutcome {
                    developer_token_refreshed: true,
                    user_token_cleared: false,
                }
            }
            CredentialRecovery::UserTokenClearedRefused => {
                let cleared = match self.token_store.clear_user_token().await {
                    Ok(()) => {
                        self.rejected_user_token = None;
                        true
                    }
                    Err(error) => {
                        warn!("Could not clear rejected musicUserToken: {error:#}");
                        if let Some(tok) = rejected_token {
                            self.rejected_user_token = Some(tok);
                        }
                        false
                    }
                };
                self.stop_active().await;
                for event in events {
                    self.sink.emit_value(event).await;
                }
                self.broadcast_changed(true, false);
                DesktopCredentialRejectionOutcome {
                    developer_token_refreshed: false,
                    user_token_cleared: cleared,
                }
            }
            CredentialRecovery::UnverifiedKept => DesktopCredentialRejectionOutcome {
                developer_token_refreshed: false,
                user_token_cleared: false,
            },
        }
    }

    async fn handle_sign_out_and_wipe(&mut self) -> Result<()> {
        self.idle_stop_deadline = None;
        self.retried_preferred_port = false;
        self.stop_active().await;
        let ready = {
            let mut sup = self.supervisor.lock().unwrap_or_else(|e| e.into_inner());
            sup.set_authorized(None, false);
            sup.host_ready_json()
        };
        let res = self.token_store.wipe_all().await;
        self.wipe_blocked = res.is_err();
        if res.is_ok() {
            self.rejected_user_token = None;
        }
        self.reset_probe_cancel();
        self.sink.emit_value(ready).await;
        // User-initiated sign-out is not an access-loss error.
        self.broadcast_changed(false, false);
        if res.is_ok() {
            info!("Cleared desktop Apple Music credentials and dedicated browser profile");
        }
        res
    }

    async fn poll_network_state(&self) {
        let online = probe_system_online();
        let (changed, was_online, snapshot) = {
            let mut sup = self.supervisor.lock().unwrap_or_else(|e| e.into_inner());
            let was_online = sup.online();
            let changed = sup.set_online(online);
            (changed, was_online, sup.network_state.clone())
        };
        if changed {
            self.sink.emit_value(snapshot.to_json_value()).await;
            self.broadcast_changed(false, !was_online && online);
        }
    }
}

async fn wait_for_auth_result(
    inbound_rx: &mut mpsc::UnboundedReceiver<Value>,
    profile: &mut ProfileController,
    timeout: Duration,
    cancel: &CancellationToken,
) -> (bool, Option<String>, Option<String>) {
    let deadline = Instant::now() + timeout;
    let mut exit_poll = tokio::time::interval_at(
        Instant::now() + Duration::from_millis(250),
        Duration::from_millis(250),
    );
    exit_poll.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                return (false, None, Some("auth_cancelled".to_owned()));
            }
            _ = tokio::time::sleep_until(deadline) => {
                return (false, None, Some("auth_timeout".to_owned()));
            }
            _ = exit_poll.tick() => {
                if profile.try_exited() {
                    return (false, None, Some("auth_window_closed".to_owned()));
                }
            }
            msg = inbound_rx.recv() => {
                let Some(msg) = msg else {
                    return (false, None, Some("auth_window_closed".to_owned()));
                };
                match msg.get("type").and_then(Value::as_str) {
                    Some("authResult") => {
                        let authorized = msg
                            .get("authorized")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let user_token = msg
                            .get("userToken")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        let error = msg.get("error").and_then(Value::as_str).map(str::to_owned);
                        return (authorized, user_token, error);
                    }
                    Some("initFailed") => {
                        let reason = msg
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("init_failed")
                            .to_owned();
                        return (false, None, Some(reason));
                    }
                    Some("wsClosed") => {
                        return (false, None, Some("auth_window_closed".to_owned()));
                    }
                    _ => {}
                }
            }
        }
    }
}

async fn run_actor(mut state: ActorState, mut rx: mpsc::UnboundedReceiver<ActorMsg>) {
    let mut heartbeat = tokio::time::interval(REPORT_EVERY);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut tick_count: u32 = 0;

    loop {
        tokio::select! {
            _ = state.shutdown_token.cancelled() => {
                state.stop_active().await;
                break;
            }
            Some(msg) = rx.recv() => {
                match msg {
                    ActorMsg::AttachNode { node, reply } => {
                        state.handle_attach_node(node).await;
                        let _ = reply.send(());
                    }
                    ActorMsg::Command { command } => state.handle_command(command).await,
                    ActorMsg::UpdateDeveloperToken { token } => {
                        state
                            .supervisor
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .set_developer_token(token.clone());
                        if token == state.last_pushed_developer_token {
                            continue;
                        }
                        state.push_developer_token_to_browser(&token).await;
                    }
                    ActorMsg::Authorize { interactive, cancel, reply } => {
                        let outcome = state.handle_authorize(interactive, cancel).await;
                        let _ = reply.send(outcome);
                    }
                    ActorMsg::CredentialRejected { reply } => {
                        let outcome = state.handle_credential_rejected().await;
                        let _ = reply.send(outcome);
                    }
                    ActorMsg::SignOutAndWipe { reply } => {
                        let res = state.handle_sign_out_and_wipe().await;
                        let _ = reply.send(res);
                    }
                    ActorMsg::Shutdown { reply } => {
                        state.stop_active().await;
                        let _ = reply.send(());
                        break;
                    }
                    #[cfg(test)]
                    ActorMsg::AttachTestTransport {
                        sink,
                        outbound_tx,
                        inbound_rx,
                        browser_paths,
                        ready_deadline,
                    } => {
                        state.sink = sink;
                        state.available_browsers_override = Some(browser_paths);
                        state.active = Some(ActiveSession {
                            loopback: None,
                            outbound_tx,
                            inbound_rx,
                            browser_path: Some(PathBuf::from("/fake/browser-primary")),
                            browser_ready: false,
                            ready_deadline,
                        });
                    }
                }
            }
            Some(browser_msg) = async {
                match state.active.as_mut() {
                    Some(session) => session.inbound_rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                state.handle_browser_message(browser_msg).await;
            }
            _ = heartbeat.tick() => {
                tick_count = tick_count.wrapping_add(1);
                let now = state.started_at.elapsed();

                // Detect crashed browser process or ready_deadline timeout.
                let active_failed = if let Some(session) = state.active.as_ref() {
                    let exited = state.available_browsers_override.is_none()
                        && state.profile.try_exited();
                    let ready_timed_out = !session.browser_ready
                        && session.ready_deadline.is_some_and(|d| Instant::now() >= d);
                    exited || ready_timed_out
                } else {
                    false
                };
                if active_failed {
                    let events = state
                        .supervisor
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .fail_current(HostFailure::Unknown);
                    state.stop_active().await;
                    state.emit_all(events).await;
                }

                let events = state
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .on_tick(now);
                state.emit_all(events).await;

                if tick_count.is_multiple_of(NETWORK_POLL_EVERY_TICKS) {
                    state.poll_network_state().await;
                }

                if let Some(deadline) = state.idle_stop_deadline
                    && Instant::now() >= deadline
                {
                    state.idle_stop_deadline = None;
                    state.stop_active().await;
                }
            }
            else => break,
        }
    }
}

/// Resident desktop Apple Music host owned by `NodeContext` on Linux.
pub struct DesktopAppleMusicHost {
    supervisor: Arc<Mutex<DesktopAppleMusicSupervisor>>,
    tx: mpsc::UnboundedSender<ActorMsg>,
    shutdown_token: CancellationToken,
    auth_cancel: Mutex<Option<CancellationToken>>,
    probe_cancel: Arc<Mutex<CancellationToken>>,
    actor_started: AtomicBool,
}

impl Drop for DesktopAppleMusicHost {
    fn drop(&mut self) {
        self.shutdown_token.cancel();
        if let Ok(mut guard) = self.auth_cancel.lock()
            && let Some(cancel) = guard.take()
        {
            cancel.cancel();
        }
        if let Ok(guard) = self.probe_cancel.lock() {
            guard.cancel();
        }
    }
}

impl DesktopAppleMusicHost {
    /// Initializes the resident desktop host on Linux without launching any browser window.
    pub(crate) fn new(config_dir: &Path, credentials: Arc<CredentialStore>) -> Arc<Self> {
        let developer_tokens = Arc::new(DeveloperTokenStore::open(config_dir));
        let token_store = Arc::new(DesktopTokenStore::new(config_dir, credentials));
        let can_play_here = !discover_browsers().is_empty();
        let spawner = match DedicatedSpawnerThread::start() {
            Ok(spawner) => Some(spawner),
            Err(error) => {
                warn!("Could not start Apple Music browser spawner thread: {error}");
                None
            }
        };
        let initial_dev_token = developer_tokens.current();
        let supervisor = Arc::new(Mutex::new(DesktopAppleMusicSupervisor::new(
            APPLE_MUSIC_HOST,
            initial_dev_token.clone(),
            None,
            probe_system_online(),
            can_play_here,
        )));

        let shutdown_token = CancellationToken::new();
        let probe_cancel = Arc::new(Mutex::new(shutdown_token.child_token()));
        let (tx, rx) = mpsc::unbounded_channel();
        let state = ActorState {
            developer_tokens: Arc::clone(&developer_tokens),
            token_store,
            supervisor: Arc::clone(&supervisor),
            sink: EventSink::Unbound,
            spawner,
            profile: ProfileController::new(),
            active: None,
            idle_stop_deadline: None,
            started_at: Instant::now(),
            shutdown_token: shutdown_token.clone(),
            probe_cancel: Arc::clone(&probe_cancel),
            last_pushed_developer_token: initial_dev_token,
            rejected_user_token: None,
            wipe_blocked: false,
            available_browsers_override: None,
            last_failed_browser_paths: Vec::new(),
            retried_preferred_port: false,
        };

        let actor_started = if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(run_actor(state, rx));
            true
        } else {
            false
        };

        let host = Arc::new(Self {
            supervisor,
            tx,
            shutdown_token,
            auth_cancel: Mutex::new(None),
            probe_cancel,
            actor_started: AtomicBool::new(actor_started),
        });

        let tx_update = host.tx.clone();
        developer_tokens.on_updated(Arc::new(move |token| {
            let _ = tx_update.send(ActorMsg::UpdateDeveloperToken {
                token: token.to_owned(),
            });
        }));

        host
    }

    /// Binds the owning `NodeContext`, preloads any encrypted `musicUserToken`, and samples initial
    /// network state before returning (never launches a browser window).
    pub(crate) async fn attach_node(&self, node: Weak<NodeContext>) {
        if !self.actor_started.load(Ordering::Acquire) {
            return;
        }
        let (reply, rx) = oneshot::channel();
        if self.tx.send(ActorMsg::AttachNode { node, reply }).is_ok() {
            let _ = rx.await;
        }
    }

    /// Returns a capability/auth snapshot for `DesktopAppleMusicStatusResponse`.
    pub(crate) fn status(&self) -> DesktopStatusSnapshot {
        let has_browser = !discover_browsers().is_empty();
        let failure_reason = (!has_browser).then(|| "no_supported_browser".to_owned());
        let sup = self.supervisor.lock().unwrap_or_else(|e| e.into_inner());
        DesktopStatusSnapshot {
            available: true,
            can_authorize: has_browser,
            can_play: sup.is_authorized() && has_browser,
            authorized: sup.is_authorized(),
            online: sup.online(),
            failure_reason,
        }
    }

    /// W2 session attach handshake: replays `hostReady` and `networkState` without resetting queue.
    pub(crate) async fn on_session_attached(
        self: &Arc<Self>,
        node: &Arc<NodeContext>,
        session: &Arc<PlayerSession>,
    ) {
        let replay = self
            .supervisor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_session_attached();
        dispatch_host_event_for_session(node, session, replay.host_ready_json).await;
        dispatch_host_event_for_session(node, session, replay.network_state.to_json_value()).await;
    }

    /// Non-blocking FIFO command enqueue called by `RoutingHostBridge`.
    pub(crate) fn send_command(self: &Arc<Self>, _node: Arc<NodeContext>, command: HostCommand) {
        let _ = self.tx.send(ActorMsg::Command { command });
    }

    /// Handles silent (`interactive: false`) or interactive (`interactive: true`) sign-in.
    pub(crate) async fn authorize(&self, interactive: bool) -> DesktopAuthOutcome {
        let cancel = self.shutdown_token.child_token();
        if let Ok(mut guard) = self.auth_cancel.lock() {
            *guard = Some(cancel.clone());
        }
        let (reply, rx) = oneshot::channel();
        if self
            .tx
            .send(ActorMsg::Authorize {
                interactive,
                cancel,
                reply,
            })
            .is_err()
        {
            return DesktopAuthOutcome {
                authorized: false,
                user_token: None,
                developer_token: None,
                failure: Some("host_stopped".to_owned()),
            };
        }
        let outcome = rx.await.unwrap_or(DesktopAuthOutcome {
            authorized: false,
            user_token: None,
            developer_token: None,
            failure: Some("host_stopped".to_owned()),
        });
        if let Ok(mut guard) = self.auth_cancel.lock() {
            *guard = None;
        }
        outcome
    }

    /// Handles `credentialRejected` by verifying/refreshing `developerToken` first.
    pub(crate) async fn handle_credential_rejected(
        &self,
        _node: &Arc<NodeContext>,
    ) -> DesktopCredentialRejectionOutcome {
        let (reply, rx) = oneshot::channel();
        if self
            .tx
            .send(ActorMsg::CredentialRejected { reply })
            .is_err()
        {
            return DesktopCredentialRejectionOutcome {
                developer_token_refreshed: false,
                user_token_cleared: false,
            };
        }
        rx.await.unwrap_or(DesktopCredentialRejectionOutcome {
            developer_token_refreshed: false,
            user_token_cleared: false,
        })
    }

    /// Stops any active auth/browser, deletes the encrypted credential, wipes the dedicated profile,
    /// and broadcasts `hostReady { authorized: false, canPlay: false }` without `access_lost`.
    pub(crate) async fn sign_out_and_wipe(&self, _node: &Arc<NodeContext>) -> Result<()> {
        if let Ok(mut guard) = self.auth_cancel.lock()
            && let Some(cancel) = guard.take()
        {
            cancel.cancel();
        }
        if let Ok(guard) = self.probe_cancel.lock() {
            guard.cancel();
        }
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ActorMsg::SignOutAndWipe { reply })
            .map_err(|_| anyhow::anyhow!("desktop Apple Music host stopped"))?;
        rx.await
            .map_err(|_| anyhow::anyhow!("desktop Apple Music host dropped sign-out reply"))?
    }

    /// Cancels active auth/probes, shuts down the actor, and reaps any browser process group.
    pub(crate) async fn shutdown(&self) {
        self.shutdown_token.cancel();
        if let Ok(mut guard) = self.auth_cancel.lock()
            && let Some(cancel) = guard.take()
        {
            cancel.cancel();
        }
        if let Ok(guard) = self.probe_cancel.lock() {
            guard.cancel();
        }
        let (reply, rx) = oneshot::channel();
        if self.tx.send(ActorMsg::Shutdown { reply }).is_ok() {
            let _ = rx.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apple_music_desktop::hmac_auth::{client_proof_hex, hex_decode, server_proof_hex};
    use futures_util::{SinkExt, StreamExt};
    use tempfile::TempDir;
    use tokio_tungstenite::tungstenite::Message as ClientMsg;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    const HOST: &str = "appleMusic";

    #[test]
    fn default_route_parser_handles_ipv4_and_ipv6() {
        let v4_up = "Iface\tDestination\tGateway\tFlags\neth0\t00000000\t0101A8C0\t0003\n";
        let v4_down = "Iface\tDestination\tGateway\tFlags\neth0\t0000A8C0\t00000000\t0001\n";
        let v4_lo = "Iface\tDestination\tGateway\tFlags\nlo\t00000000\t00000000\t0003\n";
        let v6_up = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe800000000000000000000000000001 00000064 00000001 00000000 00000003 eth0\n";
        let v6_reject_lo = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 ffffffff 00000001 00000001 00200201 lo\n";
        assert!(has_default_route(v4_up, ""));
        assert!(has_default_route(v4_down, v6_up));
        assert!(!has_default_route(v4_down, ""));
        assert!(!has_default_route(v4_lo, v6_reject_lo));
        assert!(!has_default_route("", v6_reject_lo));
    }

    #[test]
    fn cold_start_buffering_revision_guard_and_no_subscription_hold() {
        let mut sup =
            DesktopAppleMusicSupervisor::new(HOST, "dev-1", Some("mut-1".into()), true, true);
        assert!(!sup.auto_popup_on_startup);

        let emitted = sup.apply_command(
            HostCommand {
                host: HOST.into(),
                revision: 2,
                actions: vec![
                    HostAction::Set {
                        ids: vec!["i.raw1".into()],
                    },
                    HostAction::Start,
                ],
            },
            Duration::ZERO,
        );
        assert!(matches!(
            &emitted[0],
            HostEvent::JukeboxStatus {
                playing: true,
                buffering: true,
                current_id: Some(id),
                ..
            } if id == "i.raw1"
        ));

        // Stale applied_revision (< playback_revision 2) is dropped.
        assert!(
            sup.on_browser_progress(1, 1, 2, 0, 500, false, Duration::from_secs(1))
                .is_empty()
        );
        // Mismatched logical_index is dropped.
        assert!(
            sup.on_browser_progress(1, 2, 2, 99, 500, false, Duration::from_secs(1))
                .is_empty()
        );
        assert_eq!(sup.dropped_stale_events, 2);

        // NoSubscription reports NotAuthorized without clearing music_user_token.
        let (_, sub_evs) = sup.on_browser_error(
            1,
            2,
            2,
            0,
            BrowserError::NoSubscription,
            true,
            Duration::from_secs(2),
        );
        assert!(matches!(
            &sub_evs[0],
            HostEvent::JukeboxItemFailed {
                reason: HostFailure::NotAuthorized,
                ..
            }
        ));
        assert!(sup.is_authorized());
        assert_eq!(sup.music_user_token(), Some("mut-1"));
    }

    #[test]
    fn mixed_queue_26_items_content_restricted_failover_and_unverified_dev_token() {
        let mut sup =
            DesktopAppleMusicSupervisor::new(HOST, "dev-1", Some("mut-1".into()), true, true);
        let ids: Vec<String> = (0..26)
            .map(|i| match i {
                3 | 17 => "i.dupA".to_owned(),
                7 | 21 => "catalog:dupB".to_owned(),
                n if n % 2 == 0 => format!("i.lib-{n}"),
                n => format!("catalog:cat-{n}"),
            })
            .collect();
        sup.apply_command(
            HostCommand {
                host: HOST.into(),
                revision: 1,
                actions: vec![HostAction::Set { ids }, HostAction::Start],
            },
            Duration::ZERO,
        );
        assert_eq!(sup.queue.len(), 26);

        sup.apply_command(
            HostCommand {
                host: HOST.into(),
                revision: 2,
                actions: vec![HostAction::Remove { index: 0 }],
            },
            Duration::ZERO,
        );
        assert_eq!(sup.ignored_current_removals, 1);

        let replay = sup.on_session_attached();
        assert_eq!(replay.host_ready_json["authorized"], true);
        assert_eq!(replay.host_ready_json["ownVolume"], true);
        assert_eq!(replay.network_state.online, true);
        assert_eq!(sup.queue.len(), 26);

        // Single browser CDM error fails immediately.
        let (fo_single, single_evs) = sup.on_browser_error(
            1,
            2,
            1,
            0,
            BrowserError::CdmLicense,
            false,
            Duration::from_secs(1),
        );
        assert!(!fo_single);
        assert!(matches!(
            &single_evs[0],
            HostEvent::JukeboxItemFailed {
                reason: HostFailure::Unknown,
                ..
            }
        ));

        // Dual browser CDM error triggers at most one failover.
        sup.apply_command(
            HostCommand {
                host: HOST.into(),
                revision: 3,
                actions: vec![HostAction::Start],
            },
            Duration::from_secs(2),
        );
        let (fo1, _) = sup.on_browser_error(
            1,
            3,
            1,
            0,
            BrowserError::CdmLicense,
            true,
            Duration::from_secs(2),
        );
        assert!(fo1);
        assert_eq!(sup.browser_failovers, 1);
        let (fo2, _) = sup.on_browser_error(
            1,
            3,
            1,
            0,
            BrowserError::CdmLicense,
            true,
            Duration::from_secs(3),
        );
        assert!(!fo2);

        // CONTENT_RESTRICTED maps directly to Unplayable with zero auto-skip.
        sup.apply_command(
            HostCommand {
                host: HOST.into(),
                revision: 4,
                actions: vec![HostAction::Skip {
                    index: 1,
                    offset_ms: 0,
                }],
            },
            Duration::from_secs(4),
        );
        let (_, restricted) = sup.on_browser_error(
            1,
            4,
            1,
            1,
            BrowserError::ContentRestricted,
            true,
            Duration::from_secs(4),
        );
        assert!(matches!(
            &restricted[0],
            HostEvent::JukeboxItemFailed {
                index: 1,
                reason: HostFailure::Unplayable,
                ..
            }
        ));

        // Unverified developer token keeps user token intact.
        let (rec_u, evs_u) = sup.on_credential_rejected(DevTokenProbe::Unverified, None);
        assert_eq!(rec_u, CredentialRecovery::UnverifiedKept);
        assert!(evs_u.is_empty());
        assert!(sup.is_authorized());

        let (rec1, _) = sup.on_credential_rejected(DevTokenProbe::ExpiredRefreshed, Some("dev-2"));
        assert_eq!(rec1, CredentialRecovery::DeveloperTokenRefreshed);
        assert!(sup.is_authorized());

        let (rec2, evs2) = sup.on_credential_rejected(DevTokenProbe::Valid, None);
        assert_eq!(rec2, CredentialRecovery::UserTokenClearedRefused);
        assert!(!sup.is_authorized());
        assert_eq!(evs2[0]["authorized"], false);
    }

    #[tokio::test]
    async fn actor_loopback_sync_queue_revision_ended_and_init_failed() {
        let dir = TempDir::new().unwrap();
        let (server, inbound_rx) = LoopbackServer::start(dir.path(), 0).await.unwrap();
        let port = server.port();
        let secret_hex = server.secret_hex_for_test();
        let outbound_tx = server.outbound_sender();

        let mut req = format!("ws://127.0.0.1:{port}/ws")
            .into_client_request()
            .unwrap();
        req.headers_mut().insert(
            "Origin",
            format!("http://127.0.0.1:{port}").parse().unwrap(),
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let challenge_raw = match ws.next().await.unwrap().unwrap() {
            ClientMsg::Text(t) => t,
            other => panic!("unexpected challenge frame: {other:?}"),
        };
        let challenge: Value = serde_json::from_str(&challenge_raw).unwrap();
        let nonce = challenge["serverNonce"].as_str().unwrap();
        let server_proof = challenge["serverProof"].as_str().unwrap();
        let secret = hex_decode(&secret_hex).unwrap();
        assert_eq!(server_proof, server_proof_hex(&secret, port, nonce));
        ws.send(ClientMsg::Text(
            json!({
                "type": "clientProof",
                "proof": client_proof_hex(&secret, port, nonce),
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

        let creds = Arc::new(CredentialStore::open(dir.path()));
        let host = DesktopAppleMusicHost::new(dir.path(), creds);
        let (sink_tx, mut sink_rx) = mpsc::unbounded_channel();
        host.tx
            .send(ActorMsg::AttachTestTransport {
                sink: EventSink::Test(sink_tx),
                outbound_tx,
                inbound_rx,
                browser_paths: vec![PathBuf::from("/fake/browser-primary")],
                ready_deadline: None,
            })
            .unwrap();

        // Advance supervisor to queue_gen == 2 with Remove/Add BEFORE browser reports ready.
        host.tx
            .send(ActorMsg::Command {
                command: HostCommand {
                    host: HOST.into(),
                    revision: 1,
                    actions: vec![HostAction::Set {
                        ids: vec!["i.stale".into()],
                    }],
                },
            })
            .unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(2), sink_rx.recv())
            .await
            .unwrap()
            .unwrap();

        host.tx
            .send(ActorMsg::Command {
                command: HostCommand {
                    host: HOST.into(),
                    revision: 2,
                    actions: vec![
                        HostAction::Set {
                            ids: vec!["i.track0".into(), "i.removed".into()],
                        },
                        HostAction::Start,
                    ],
                },
            })
            .unwrap();
        let initial = tokio::time::timeout(Duration::from_secs(2), sink_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(initial["type"], "jukeboxStatus");
        assert_eq!(initial["buffering"], true);

        host.tx
            .send(ActorMsg::Command {
                command: HostCommand {
                    host: HOST.into(),
                    revision: 3,
                    actions: vec![
                        HostAction::Remove { index: 1 },
                        HostAction::Add {
                            ids: vec!["catalog:tail9".into()],
                        },
                    ],
                },
            })
            .unwrap();

        // ready -> exact syncQueue with ended: false.
        ws.send(ClientMsg::Text(
            json!({ "type": "ready", "mode": "play", "authorized": true })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let sync_raw = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let sync: Value = serde_json::from_str(&sync_raw.into_text().unwrap()).unwrap();
        assert_eq!(sync["type"], "syncQueue");
        assert_eq!(sync["queueGen"], 2);
        assert_eq!(sync["revision"], 3);
        assert_eq!(sync["ended"], false);
        assert_eq!(sync["entries"][1]["rawKey"], "catalog:tail9");
        assert_eq!(sync["entries"][1]["addedRevision"], 3);

        // Stale revision progress (revision=1 < playback_revision=2) is dropped; revision=3 accepted.
        ws.send(ClientMsg::Text(
            json!({
                "type": "progress",
                "queueGen": 2,
                "revision": 1,
                "addedRevision": 2,
                "logicalIndex": 0,
                "positionMs": 500,
                "buffering": false,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        ws.send(ClientMsg::Text(
            json!({
                "type": "progress",
                "queueGen": 2,
                "revision": 3,
                "addedRevision": 2,
                "logicalIndex": 0,
                "positionMs": 1234,
                "buffering": false,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let prog = tokio::time::timeout(Duration::from_secs(2), sink_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(prog["positionMs"], 1234);
        assert_eq!(prog.get("buffering").and_then(Value::as_bool), None);

        // trackEnded on track 0 -> advances AND sends syncQueue for index 1.
        ws.send(ClientMsg::Text(
            json!({
                "type": "trackEnded",
                "queueGen": 2,
                "revision": 3,
                "addedRevision": 2,
                "logicalIndex": 0,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let advanced = tokio::time::timeout(Duration::from_secs(2), sink_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(advanced["currentId"], "catalog:tail9");
        let sync2_raw = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let sync2: Value = serde_json::from_str(&sync2_raw.into_text().unwrap()).unwrap();
        assert_eq!(sync2["type"], "syncQueue");
        assert_eq!(sync2["currentIndex"], 1);
        assert_eq!(sync2["ended"], false);

        // trackEnded on tail9 -> JukeboxEnded AND syncQueue with ended: true.
        ws.send(ClientMsg::Text(
            json!({
                "type": "trackEnded",
                "queueGen": 2,
                "revision": 3,
                "addedRevision": 3,
                "logicalIndex": 1,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let ended = tokio::time::timeout(Duration::from_secs(2), sink_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ended["type"], "jukeboxEnded");
        assert_eq!(ended["index"], 1);
        let sync3_raw = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let sync3: Value = serde_json::from_str(&sync3_raw.into_text().unwrap()).unwrap();
        assert_eq!(sync3["type"], "syncQueue");
        assert_eq!(sync3["ended"], true);
        assert_eq!(sync3["playing"], false);

        // initFailed(musickit_load_failed) on an active playing track emits Network and clears active session.
        host.tx
            .send(ActorMsg::Command {
                command: HostCommand {
                    host: HOST.into(),
                    revision: 4,
                    actions: vec![
                        HostAction::Set {
                            ids: vec!["i.retry".into()],
                        },
                        HostAction::Start,
                    ],
                },
            })
            .unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(2), sink_rx.recv())
            .await
            .unwrap()
            .unwrap();
        ws.send(ClientMsg::Text(
            json!({ "type": "initFailed", "reason": "musickit_load_failed" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let failed = tokio::time::timeout(Duration::from_secs(2), sink_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(failed["type"], "jukeboxItemFailed");
        assert_eq!(failed["reason"], "network");

        host.shutdown().await;
        server.shutdown().await;
    }

    #[test]
    fn track_ended_add_race_and_stale_skip_revision_are_handled_correctly() {
        let mut sup =
            DesktopAppleMusicSupervisor::new(HOST, "dev-1", Some("mut-1".into()), true, true);
        sup.apply_command(
            HostCommand {
                host: HOST.into(),
                revision: 1,
                actions: vec![
                    HostAction::Set {
                        ids: vec!["i.only".into()],
                    },
                    HostAction::Start,
                ],
            },
            Duration::ZERO,
        );
        // Counterexample A: Add arrives before trackEnded -> advances to added track instead of ending.
        sup.apply_command(
            HostCommand {
                host: HOST.into(),
                revision: 2,
                actions: vec![HostAction::Add {
                    ids: vec!["catalog:added".into()],
                }],
            },
            Duration::from_secs(1),
        );
        let (accepted, evs) = sup.on_browser_track_ended(1, 2, 1, 0, Duration::from_secs(2));
        assert!(accepted);
        assert!(matches!(
            &evs[0],
            HostEvent::JukeboxStatus {
                current_index: Some(1),
                current_id: Some(id),
                ..
            } if id == "catalog:added"
        ));

        // Duplicate trackEnded for index 0 is ignored.
        let (dup, dup_evs) = sup.on_browser_track_ended(1, 2, 1, 0, Duration::from_secs(2));
        assert!(!dup);
        assert!(dup_evs.is_empty());

        // Counterexample C: Skip bumps playback_revision to 3; stale trackEnded with revision=2 is dropped.
        sup.apply_command(
            HostCommand {
                host: HOST.into(),
                revision: 3,
                actions: vec![HostAction::Skip {
                    index: 0,
                    offset_ms: 0,
                }],
            },
            Duration::from_secs(3),
        );
        let (stale, stale_evs) = sup.on_browser_track_ended(1, 2, 1, 0, Duration::from_secs(4));
        assert!(!stale);
        assert!(stale_evs.is_empty());

        // Natural completion on index 1 emits JukeboxEnded once; duplicate end is dropped.
        sup.apply_command(
            HostCommand {
                host: HOST.into(),
                revision: 4,
                actions: vec![HostAction::Skip {
                    index: 1,
                    offset_ms: 0,
                }],
            },
            Duration::from_secs(5),
        );
        let (done, done_evs) = sup.on_browser_track_ended(1, 4, 2, 1, Duration::from_secs(6));
        assert!(done);
        assert!(matches!(&done_evs[0], HostEvent::JukeboxEnded { .. }));
        let (done2, done2_evs) = sup.on_browser_track_ended(1, 4, 2, 1, Duration::from_secs(7));
        assert!(!done2);
        assert!(done2_evs.is_empty());
    }

    #[tokio::test]
    async fn init_failed_and_cancel_abort_auth_wait_immediately() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut profile = ProfileController::new();
        let cancel = CancellationToken::new();
        tx.send(json!({ "type": "initFailed", "reason": "musickit_load_failed" }))
            .unwrap();
        let (ok, _, err) = tokio::time::timeout(
            Duration::from_secs(2),
            wait_for_auth_result(&mut rx, &mut profile, Duration::from_secs(300), &cancel),
        )
        .await
        .unwrap();
        assert!(!ok);
        assert_eq!(err.as_deref(), Some("musickit_load_failed"));

        let cancel2 = CancellationToken::new();
        let cancel_trigger = cancel2.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            cancel_trigger.cancel();
        });
        let (ok2, _, err2) = tokio::time::timeout(
            Duration::from_secs(2),
            wait_for_auth_result(&mut rx, &mut profile, Duration::from_secs(300), &cancel2),
        )
        .await
        .unwrap();
        assert!(!ok2);
        assert_eq!(err2.as_deref(), Some("auth_cancelled"));
    }

    #[tokio::test]
    async fn ws_closed_cancels_auth_wait_immediately() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut profile = ProfileController::new();
        let cancel = CancellationToken::new();
        #[cfg(unix)]
        let _spawner = {
            let spawner = DedicatedSpawnerThread::start().unwrap();
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.args(["-c", "sleep 60"]);
            profile
                .transition_async(
                    &spawner,
                    ProfileMode::InteractiveAuth,
                    cmd,
                    Duration::from_millis(150),
                )
                .await
                .unwrap();
            assert!(!profile.try_exited(), "child must be alive before wsClosed");
            spawner
        };
        tx.send(json!({ "type": "wsClosed" })).unwrap();
        let (ok, token, err) = tokio::time::timeout(
            Duration::from_secs(2),
            wait_for_auth_result(&mut rx, &mut profile, Duration::from_secs(300), &cancel),
        )
        .await
        .expect("wsClosed must abort auth wait immediately");
        assert!(!ok);
        assert!(token.is_none());
        assert_eq!(err.as_deref(), Some("auth_window_closed"));
        let _ = profile.stop_async(Duration::from_millis(150)).await;
    }

    #[tokio::test]
    async fn credential_rejected_refresh_pushes_token_then_sync_queue_while_playing_and_paused() {
        use axum::{Router, routing::get};
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        use tokio::net::TcpListener;

        fn make_jwt(exp: i64) -> String {
            let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"ES256","typ":"JWT"}"#);
            let payload = URL_SAFE_NO_PAD.encode(format!(r#"{{"iss":"TEAM","exp":{exp}}}"#));
            let sig = URL_SAFE_NO_PAD.encode("sig-bytes");
            format!("{header}.{payload}.{sig}")
        }

        let now = 1_700_000_000_i64;
        let old_jwt = make_jwt(now + 24 * 3600);
        let jwt_v2 = make_jwt(now + 30 * 24 * 3600);
        let jwt_v3 = make_jwt(now + 60 * 24 * 3600);

        let served = Arc::new(Mutex::new(jwt_v2.clone()));
        let served_srv = Arc::clone(&served);
        let app = Router::new().route(
            "/token.jwt",
            get(move || {
                let body = served_srv.lock().unwrap().clone();
                async move { body }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = TempDir::new().unwrap();
        use std::sync::atomic::AtomicI64;
        let mono_secs = Arc::new(AtomicI64::new(0));
        let mono_clock = Arc::clone(&mono_secs);
        let developer_tokens = Arc::new(DeveloperTokenStore::with_config(
            dir.path(),
            old_jwt.clone(),
            format!("http://{addr}/token.jwt"),
            Arc::new(move || now),
            Arc::new(move || Duration::from_secs(mono_clock.load(Ordering::SeqCst) as u64)),
        ));
        let creds = Arc::new(CredentialStore::open(dir.path()));
        let token_store = Arc::new(DesktopTokenStore::new(dir.path(), creds));
        let supervisor = Arc::new(Mutex::new(DesktopAppleMusicSupervisor::new(
            HOST,
            old_jwt.clone(),
            Some("mut-1".into()),
            true,
            true,
        )));

        let (outbound_tx, mut outbound_rx) = mpsc::unbounded_channel();
        let (inbound_tx, inbound_rx) = mpsc::unbounded_channel();
        let (sink_tx, mut sink_rx) = mpsc::unbounded_channel();
        let shutdown_token = CancellationToken::new();
        let (tx, rx) = mpsc::unbounded_channel();
        let state = ActorState {
            developer_tokens,
            token_store,
            supervisor,
            sink: EventSink::Test(sink_tx),
            spawner: None,
            profile: ProfileController::new(),
            active: Some(ActiveSession {
                loopback: None,
                outbound_tx,
                inbound_rx,
                browser_path: Some(PathBuf::from("/fake/browser-primary")),
                browser_ready: false,
                ready_deadline: None,
            }),
            idle_stop_deadline: None,
            started_at: Instant::now(),
            shutdown_token: shutdown_token.clone(),
            probe_cancel: Arc::new(Mutex::new(shutdown_token.child_token())),
            last_pushed_developer_token: old_jwt,
            rejected_user_token: None,
            wipe_blocked: false,
            available_browsers_override: Some(vec![PathBuf::from("/fake/browser-primary")]),
            last_failed_browser_paths: Vec::new(),
            retried_preferred_port: false,
        };
        let actor_task = tokio::spawn(run_actor(state, rx));

        // 1. Playing state: Set + Start, mark browser ready.
        tx.send(ActorMsg::Command {
            command: HostCommand {
                host: HOST.into(),
                revision: 1,
                actions: vec![
                    HostAction::Set {
                        ids: vec!["i.track0".into()],
                    },
                    HostAction::Start,
                ],
            },
        })
        .unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(2), sink_rx.recv())
            .await
            .unwrap()
            .unwrap();
        inbound_tx
            .send(json!({ "type": "ready", "mode": "play", "authorized": true }))
            .unwrap();
        let initial_sync = tokio::time::timeout(Duration::from_secs(2), outbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(initial_sync["type"], "syncQueue");
        assert_eq!(initial_sync["playing"], true);

        // Dart-initiated CredentialRejected while playing -> updateDeveloperToken then syncQueue(playing=true).
        let (reply1, rx1) = oneshot::channel();
        tx.send(ActorMsg::CredentialRejected { reply: reply1 })
            .unwrap();
        let outcome1 = tokio::time::timeout(Duration::from_secs(2), rx1)
            .await
            .unwrap()
            .unwrap();
        assert!(outcome1.developer_token_refreshed);
        assert!(!outcome1.user_token_cleared);
        let msg1 = tokio::time::timeout(Duration::from_secs(2), outbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let msg2 = tokio::time::timeout(Duration::from_secs(2), outbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(msg1["type"], "updateDeveloperToken");
        assert_eq!(msg1["developerToken"], jwt_v2);
        assert_eq!(msg2["type"], "syncQueue");
        assert_eq!(msg2["playing"], true);

        // 2. Paused state: Stop, advance monotonic clock past FORCED_INTERVAL (5m), serve v3.
        tx.send(ActorMsg::Command {
            command: HostCommand {
                host: HOST.into(),
                revision: 2,
                actions: vec![HostAction::Stop],
            },
        })
        .unwrap();
        let _stop_cmd = tokio::time::timeout(Duration::from_secs(2), outbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        *served.lock().unwrap() = jwt_v3.clone();
        mono_secs.store(301, Ordering::SeqCst);

        // Dart-initiated CredentialRejected while paused -> updateDeveloperToken then syncQueue(playing=false).
        let (reply2, rx2) = oneshot::channel();
        tx.send(ActorMsg::CredentialRejected { reply: reply2 })
            .unwrap();
        let outcome2 = tokio::time::timeout(Duration::from_secs(2), rx2)
            .await
            .unwrap()
            .unwrap();
        assert!(outcome2.developer_token_refreshed);
        assert!(!outcome2.user_token_cleared);
        let msg3 = tokio::time::timeout(Duration::from_secs(2), outbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let msg4 = tokio::time::timeout(Duration::from_secs(2), outbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(msg3["type"], "updateDeveloperToken");
        assert_eq!(msg3["developerToken"], jwt_v3);
        assert_eq!(msg4["type"], "syncQueue");
        assert_eq!(msg4["playing"], false);

        let (shut_tx, shut_rx) = oneshot::channel();
        tx.send(ActorMsg::Shutdown { reply: shut_tx }).unwrap();
        let _ = shut_rx.await;
        let _ = actor_task.await;
        server.abort();
    }

    #[tokio::test]
    async fn handle_authorize_refresh_pushes_developer_token_and_drop_stops_actor() {
        use axum::{Router, routing::get};
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        use tokio::net::TcpListener;

        fn make_jwt(exp: i64) -> String {
            let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"ES256","typ":"JWT"}"#);
            let payload = URL_SAFE_NO_PAD.encode(format!(r#"{{"iss":"TEAM","exp":{exp}}}"#));
            let sig = URL_SAFE_NO_PAD.encode("sig-bytes");
            format!("{header}.{payload}.{sig}")
        }

        let now = 1_700_000_000_i64;
        let old_jwt = make_jwt(now + 24 * 3600);
        let fresh_jwt = make_jwt(now + 40 * 24 * 3600);
        let served = fresh_jwt.clone();
        let app = Router::new().route(
            "/token.jwt",
            get(move || {
                let body = served.clone();
                async move { body }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = TempDir::new().unwrap();
        let developer_tokens = Arc::new(DeveloperTokenStore::with_config(
            dir.path(),
            old_jwt.clone(),
            format!("http://{addr}/token.jwt"),
            Arc::new(move || now),
            Arc::new(|| Duration::ZERO),
        ));
        let creds = Arc::new(CredentialStore::open(dir.path()));
        let token_store = Arc::new(DesktopTokenStore::new(dir.path(), creds));
        token_store.save_user_token("mut-1").await.unwrap();
        let supervisor = Arc::new(Mutex::new(DesktopAppleMusicSupervisor::new(
            HOST,
            old_jwt.clone(),
            Some("mut-1".into()),
            true,
            true,
        )));

        let (outbound_tx, mut outbound_rx) = mpsc::unbounded_channel();
        let (_inbound_tx, inbound_rx) = mpsc::unbounded_channel();
        let (sink_tx, _sink_rx) = mpsc::unbounded_channel();
        let shutdown_token = CancellationToken::new();
        let (tx, rx) = mpsc::unbounded_channel();
        let tx_cb = tx.clone();
        developer_tokens.on_updated(Arc::new(move |tok| {
            let _ = tx_cb.send(ActorMsg::UpdateDeveloperToken {
                token: tok.to_owned(),
            });
        }));
        let state = ActorState {
            developer_tokens,
            token_store,
            supervisor,
            sink: EventSink::Test(sink_tx),
            spawner: None,
            profile: ProfileController::new(),
            active: Some(ActiveSession {
                loopback: None,
                outbound_tx,
                inbound_rx,
                browser_path: Some(PathBuf::from("/fake/browser-primary")),
                browser_ready: true,
                ready_deadline: None,
            }),
            idle_stop_deadline: None,
            started_at: Instant::now(),
            shutdown_token: shutdown_token.clone(),
            probe_cancel: Arc::new(Mutex::new(shutdown_token.child_token())),
            last_pushed_developer_token: old_jwt,
            rejected_user_token: None,
            wipe_blocked: false,
            available_browsers_override: Some(vec![PathBuf::from("/fake/browser-primary")]),
            last_failed_browser_paths: Vec::new(),
            retried_preferred_port: false,
        };
        let actor_task = tokio::spawn(run_actor(state, rx));

        // Silent authorize refreshes expiring old_jwt -> fresh_jwt; browser must receive it once.
        let (reply, rx_auth) = oneshot::channel();
        tx.send(ActorMsg::Authorize {
            interactive: false,
            cancel: shutdown_token.child_token(),
            reply,
        })
        .unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(2), rx_auth)
            .await
            .unwrap()
            .unwrap();
        assert!(outcome.authorized);
        assert_eq!(outcome.developer_token.as_deref(), Some(fresh_jwt.as_str()));

        let pushed = tokio::time::timeout(Duration::from_secs(2), outbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pushed["type"], "updateDeveloperToken");
        assert_eq!(pushed["developerToken"], fresh_jwt.as_str());
        // Queued callback UpdateDeveloperToken must not push a duplicate update.
        assert!(
            tokio::time::timeout(Duration::from_millis(120), outbound_rx.recv())
                .await
                .is_err()
        );

        // Cancelling shutdown_token (as Drop on DesktopAppleMusicHost does) exits the actor loop.
        shutdown_token.cancel();
        tokio::time::timeout(Duration::from_secs(2), actor_task)
            .await
            .unwrap()
            .unwrap();
        server.abort();
    }
}
