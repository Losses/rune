//! Node-owned render state. Catalog resources are leased only while resolving an item.
pub(crate) mod hosted;
pub(crate) mod hosted_visuals;
mod item_capabilities;
mod prior_cache;
pub(crate) mod store;

use std::{
    collections::{HashMap, HashSet},
    future::{pending, ready},
    path::{Path, PathBuf},
    slice::from_ref,
    sync::{
        Arc, Mutex as StdMutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicU8, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Error, Result};
use chrono::{DateTime, Local, Utc};
use database::{
    actions::{
        file::file_ids_by_uuid,
        history::{
            MediaSourceKind, PlaySourceContext, PlaybackOrigin as HistoryPlaybackOrigin,
            RecordPlayInput, RecordingPolicy, canonical_track_key, record_playback_event,
        },
        logging::{LogLevel, insert_log},
    },
    connection::MainDbConnection,
    error::ExpectedError,
    library_registry::LibraryRecordId,
    playing_item::{PlayingItemMetadataSummary, dispatcher::PlayingItemActionDispatcher},
};
use discovery::access_policy::{AccessPolicy, PeerIdentity};
use fsio::FsIo;
use futures::future::BoxFuture;
use playback::{
    InternalLog, MediaPlayback, MediaPosition, PlaybackMode,
    controller::{MediaControlManager, handle_media_control_event},
    hosted::is_hosted_path,
    player::{
        HandoffBlockId, InterruptedItem, Playable, PlaybackOrigin as PlayerPlaybackOrigin,
        PlaybackSource, PlaybackState, PlayedThrough, Player, PlayerCommandError, PlayerStatus,
        PlayingItem, PlaylistStatus, QueueEntry, TakeBackBlockResult, TrackEndedEvent,
        UnavailableReason,
    },
    stream_audio::{StreamAudios, WeakStreamAudio},
};
use scrobbling::{
    ScrobblingTrack,
    manager::{LoginStatus, ScrobblingError, ScrobblingManager, ScrobblingServiceManager},
};
use sea_orm::TransactionTrait;
use tokio::{
    sync::{Mutex, Notify, mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    handlers::{history::notify_history_changed, playback::playing_item_requests},
    messages::{
        AttachedControllerInfo, ControllersUpdated, CrashResponse, PlaybackStatus, PlayingItemRef,
        PlaylistItem, PlaylistUnavailableReason, PlaylistUpdate, RealtimeFFT, RequestErrorKind,
        RequestFailedResponse, ScrobbleServiceStatus, ScrobbleServiceStatusUpdated,
        VisualizerFeedChart, VisualizerFeedCovers,
    },
    node::{HiddenLocalSession, NodeContext},
    request_error::{ExpectedRequestError, player_command_error},
    request_owner::{Implementation, dispatched_item_metadata},
    server::PairedAudioResolver,
    service::ServiceBinding,
    utils::{
        Broadcaster, library_item_metadata, library_items_metadata,
        playback_implementation_for_item,
        player::{
            metadata_summary_to_scrobbling_track, update_media_controls_metadata,
            update_media_controls_progress,
        },
        report_item_played_through,
    },
    visualizer::{
        FeedChartStep, FeedWaiter, StreamFeedChart, feed_cover_bytes, playing_cover_changed,
    },
};
use store::{SessionState, StoredPlaybackOwner};
use tokio::task;

/// One renderer and its durable queue, with node-scoped event listeners.
pub(crate) struct HandoffLoadParams {
    pub expected_revision: Option<u64>,
    pub tracks: Vec<(PlayingItem, PlaybackSource)>,
    pub block: HandoffBlockId,
    pub start_index: Option<usize>,
    pub position: Duration,
    pub play: bool,
    pub playback_mode: Option<PlaybackMode>,
    pub origin: Option<PlayerPlaybackOrigin>,
    /// Who started this load when it starts playback: the controller device's identity for a
    /// remote load, `None` for one this device itself made.
    pub initiator: Option<PeerIdentity>,
}

/// Builds the player a session plays through from the real one.
pub(crate) type PlayerWrap = Box<dyn FnOnce(Player) -> Arc<Mutex<dyn Playable>> + Send>;

struct FftSubscriptionRequest {
    enabled: bool,
    ack: oneshot::Sender<()>,
}

struct FftForwarder {
    slot: Arc<StdMutex<Option<Vec<f32>>>>,
    notify: Arc<Notify>,
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl Drop for FftForwarder {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl FftForwarder {
    fn spawn(broadcaster: Arc<dyn Broadcaster>, parent_cancel: &CancellationToken) -> Self {
        let slot = Arc::new(StdMutex::new(None::<Vec<f32>>));
        let notify = Arc::new(Notify::new());
        let cancel = parent_cancel.child_token();
        let task_slot = Arc::clone(&slot);
        let task_notify = Arc::clone(&notify);
        let task_cancel = cancel.clone();
        let task = tokio::spawn(async move {
            let _ = task_cancel
                .run_until_cancelled(async {
                    loop {
                        task_notify.notified().await;
                        let value = task_slot.lock().unwrap_or_else(|e| e.into_inner()).take();
                        if let Some(value) = value
                            && !value.is_empty()
                        {
                            broadcaster.broadcast(&RealtimeFFT { value });
                        }
                    }
                })
                .await;
        });
        Self {
            slot,
            notify,
            cancel,
            task: Some(task),
        }
    }

    async fn shutdown(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take()
            && let Err(error) = task.await
            && error.is_panic()
        {
            log::warn!("Realtime FFT forwarder task panicked: {error}");
        }
    }
}

pub struct PlayerSession {
    pub player: Arc<Mutex<dyn Playable>>,
    pub scrobbler: Arc<Mutex<dyn ScrobblingServiceManager>>,
    controls: Mutex<Option<Arc<Mutex<MediaControlManager>>>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    cancel: CancellationToken,
    state: Arc<Mutex<SessionState>>,
    path: PathBuf,
    node: Weak<NodeContext>,
    persistence_writes: Arc<AtomicUsize>,
    attached_controllers: StdMutex<Vec<ControllerEntry>>,
    /// Asks the event loop to show this session in the UI again.
    show_requests: mpsc::Sender<ShowRequest>,
    /// Lazily subscribes/unsubscribes `player.subscribe_realtime_fft()` only while enabled.
    fft_subscription_requests: mpsc::Sender<FftSubscriptionRequest>,
    /// Serializes enable/disable transitions across session subscription and player FFT state.
    fft_toggle_lock: tokio::sync::Mutex<()>,
    /// Wakes the event loop to name the current track again.
    rename_items: Arc<Notify>,
    /// Wakes the event loop to name the current track and the queue again.
    rename_queue: Arc<Notify>,
    /// Wakes the event loop to tell the UI again what the current item supports.
    item_capabilities_changed: Arc<Notify>,
    /// Wakes the persistence task when the playback owner changes, so the owner reaches the
    /// session store whether or not any player event follows.
    playback_owner_changed: Arc<Notify>,
    /// The chart of the streamed track the session plays, as it goes to the controllers: shared
    /// by the event loop and the session shown again, so that they analyse a download once.
    stream_feed_chart: Arc<StreamFeedChart>,
    /// Controls whether playback events, stats, and scrobbles are recorded (`0` = Normal, `1` = Incognito).
    recording_policy: Arc<AtomicU8>,
}

const RECORDING_POLICY_NORMAL: u8 = 0;
const RECORDING_POLICY_INCOGNITO: u8 = 1;

fn decode_recording_policy(raw: u8) -> RecordingPolicy {
    if raw == RECORDING_POLICY_INCOGNITO {
        RecordingPolicy::Incognito
    } else {
        RecordingPolicy::Normal
    }
}

fn encode_recording_policy(policy: RecordingPolicy) -> u8 {
    match policy {
        RecordingPolicy::Normal => RECORDING_POLICY_NORMAL,
        RecordingPolicy::Incognito => RECORDING_POLICY_INCOGNITO,
    }
}

/// Asks the event loop to show this session in the UI again once it has handled everything the
/// player reported before. The loop drops `hidden` then and answers `shown`.
struct ShowRequest {
    hidden: HiddenLocalSession,
    shown: oneshot::Sender<()>,
}

struct ControllerEntry {
    controller: AttachedController,
    cancel: CancellationToken,
    /// Cancelled once the entry has left the list.
    removed: CancellationToken,
}

#[derive(Clone)]
struct AttachedController {
    id: Uuid,
    fingerprint: String,
    alias: String,
    connected_at: u64,
}

/// How long detaching a controller waits for its connection to finish closing.
const DETACH_CONTROLLER_DEADLINE: Duration = Duration::from_secs(5);

/// How long a switch back to this device's player waits for its session to be shown again. Tests
/// wait as long as for any other step, so that a slow run never stops waiting early.
#[cfg(not(test))]
const SHOW_AGAIN_WAIT: Duration = Duration::from_secs(5);
#[cfg(test)]
const SHOW_AGAIN_WAIT: Duration = crate::test_wait::TEST_DEADLINE;

/// Owns one attached controller entry for the lifetime of its WebSocket.
pub(crate) struct AttachedControllerGuard {
    session: Arc<PlayerSession>,
    id: Uuid,
    cancel: CancellationToken,
}

impl AttachedControllerGuard {
    pub(crate) fn cancellation_token(&self) -> CancellationToken {
        self.cancel.clone()
    }
}

impl Drop for AttachedControllerGuard {
    fn drop(&mut self) {
        self.session.remove_controller(self.id);
    }
}

impl PlayerSession {
    pub(crate) fn attach_controller(
        self: &Arc<Self>,
        fingerprint: String,
        alias: String,
    ) -> AttachedControllerGuard {
        let id = Uuid::new_v4();
        let cancel = CancellationToken::new();
        let connected_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        let controller = AttachedController {
            id,
            fingerprint,
            alias,
            connected_at,
        };
        self.controllers().push(ControllerEntry {
            controller,
            cancel: cancel.clone(),
            removed: CancellationToken::new(),
        });
        self.broadcast_controllers_updated();
        self.try_sync_low_power_progress();
        AttachedControllerGuard {
            session: self.clone(),
            id,
            cancel,
        }
    }

    /// The controller list stays consistent even if a holder panicked: every
    /// critical section only pushes, retains or reads.
    fn controllers(&self) -> MutexGuard<'_, Vec<ControllerEntry>> {
        self.attached_controllers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn attached_controller_count(&self) -> usize {
        self.controllers().len()
    }

    pub(crate) fn attached_controllers(&self) -> Vec<AttachedControllerInfo> {
        self.controllers()
            .iter()
            .map(|entry| AttachedControllerInfo {
                id: entry.controller.id.to_string(),
                fingerprint: entry.controller.fingerprint.clone(),
                alias: entry.controller.alias.clone(),
                connected_at: entry.controller.connected_at,
            })
            .collect()
    }

    /// Closes the controller's connection and returns once it is no longer listed. When the
    /// connection does not finish closing within `DETACH_CONTROLLER_DEADLINE`, the entry is
    /// removed from the list here.
    pub(crate) async fn detach_controller(&self, id: Uuid) -> Result<()> {
        let removed = {
            let controllers = self.controllers();
            let Some(entry) = controllers.iter().find(|entry| entry.controller.id == id) else {
                return Err(ExpectedError::NotFound { what: "controller" }.into());
            };
            entry.cancel.cancel();
            entry.removed.clone()
        };
        if timeout(DETACH_CONTROLLER_DEADLINE, removed.cancelled())
            .await
            .is_err()
        {
            self.remove_controller(id);
        }
        Ok(())
    }

    fn remove_controller(&self, id: Uuid) {
        let removed = {
            let mut controllers = self.controllers();
            let before = controllers.len();
            controllers.retain(|entry| {
                let keep = entry.controller.id != id;
                if !keep {
                    entry.removed.cancel();
                }
                keep
            });
            controllers.len() != before
        };
        if removed {
            self.broadcast_controllers_updated();
            self.try_sync_low_power_progress();
        }
    }

    pub(crate) async fn sync_low_power_progress(&self) {
        let ui_visible = self.node.upgrade().is_none_or(|node| node.is_ui_visible());
        let low_power = !ui_visible && self.attached_controller_count() == 0;
        self.player.lock().await.set_low_power_progress(low_power);
    }

    fn try_sync_low_power_progress(&self) {
        let Some(node) = self.node.upgrade() else {
            return;
        };
        if let Ok(mut player) = self.player.try_lock() {
            let low_power = !node.is_ui_visible() && self.attached_controller_count() == 0;
            player.set_low_power_progress(low_power);
        }
    }

    fn broadcast_controllers_updated(&self) {
        if let Some(node) = self.node.upgrade() {
            node.broadcaster.broadcast(&ControllersUpdated {
                controllers: self.attached_controllers(),
            });
        }
    }

    pub async fn edit_queue<F>(&self, expected_revision: Option<u64>, edit: F) -> Result<()>
    where
        F: FnOnce(&mut dyn Playable) -> bool + Send,
    {
        self.edit_queue_inner(expected_revision, None, |player, _started_report| {
            (edit(player), false, false, None)
        })
        .await
    }

    /// An edit that loads playback records who started it: `initiator` is the controller
    /// device's identity for a remote load, or `Some(None)` for one this device itself made.
    /// The edit closure answers `(changed, starts_playback, displaces, completion)` and wires
    /// the report channel it receives into its playlist edit, as in [`Self::edit_queue_inner`].
    pub(crate) async fn edit_queue_with_load<F>(
        &self,
        expected_revision: Option<u64>,
        initiator: Option<PeerIdentity>,
        edit: F,
    ) -> Result<()>
    where
        F: FnOnce(
                &mut dyn Playable,
                oneshot::Sender<bool>,
            ) -> (
                bool,
                bool,
                bool,
                Option<BoxFuture<'static, Result<(), PlayerCommandError>>>,
            ) + Send,
    {
        self.edit_queue_inner(expected_revision, Some(initiator), edit)
            .await
    }

    /// Applies the edit under both locks, so ownership moves in the same serialized step that
    /// starts playback: the initiator is written before the edit's commands go out, in the
    /// order the edits themselves take effect. A load whose completion never returns — the
    /// connection revoked mid-load drops its handler — still owns the playback it started,
    /// and an interrupted load hands the ownership back only while no newer load has taken it,
    /// which the generation tells apart.
    ///
    /// An initiator the policy no longer grants control is refused before anything is sent:
    /// the revocation pass ran before this write, and nothing after it could catch the load.
    /// A revocation inside the write's own serialization window — after the admission check,
    /// before the ownership write — is re-checked where the ownership is written and paused
    /// inline, once, behind the load's commands; everything after the locks release is the
    /// revocation watcher's. Since ownership bookkeeping for a revocation is settled inside
    /// the write itself, nothing of it is lost when the caller's task is cancelled while the
    /// load completes.
    ///
    /// The edit closure answers `(changed, starts_playback, displaces, completion)` and
    /// receives the report channel the player answers with whether the edit started playback,
    /// which the closure wires into its playlist edit; the completion is the explicit one the
    /// edit's load command comes with, so the rollback decision is made from whether that
    /// command itself succeeded, not only from whether the player thread is still answering.
    /// The caller does not await the completion again: its error is this call's error.
    async fn edit_queue_inner<F>(
        &self,
        expected_revision: Option<u64>,
        initiator: Option<Option<PeerIdentity>>,
        edit: F,
    ) -> Result<()>
    where
        F: FnOnce(
                &mut dyn Playable,
                oneshot::Sender<bool>,
            ) -> (
                bool,
                bool,
                bool,
                Option<BoxFuture<'static, Result<(), PlayerCommandError>>>,
            ) + Send,
    {
        let mut state = self.state.lock().await;
        if let Some(expected) = expected_revision
            && expected != state.queue_revision
        {
            return Err(ExpectedRequestError::StaleQueueRevision {
                expected,
                current: state.queue_revision,
            }
            .into());
        }
        // A remote initiator the policy no longer grants control never writes at all: the
        // revocation's pass over the owner already ran before the edit could be authorized
        // here, so nothing the edit would send can be caught after it, and a request that
        // slips through the admission check in that window is refused rather than paused
        // after the fact. The initiator stays in the admission window only while its access
        // stands.
        if let Some(Some(initiator)) = &initiator
            && let Some(node) = self.node.upgrade()
        {
            node.access_policy.check(
                &PeerIdentity {
                    fingerprint: initiator.fingerprint.clone(),
                    public_key: initiator.public_key.clone(),
                },
                &crate::access_policy::Action::Control,
            )?;
        }
        let mut player = self.player.lock().await;
        // The revision is committed before the edit's commands go out, because they must carry
        // it: a playlist snapshot the player reports pairs its items with the revision it was
        // stamped with where the edit was applied. An edit that ends up changing nothing rolls
        // the bump back.
        let candidate = state
            .queue_revision
            .checked_add(1)
            .context("Queue revision overflow")?;
        let previous_revision = state.queue_revision;
        state.queue_revision = candidate;
        player.tag_queue_revision(candidate);
        let (started_report, started_rx) = oneshot::channel();
        let (edit_made_changes, starts_playback, displaces, explicit_completion) =
            edit(&mut *player, started_report);
        player.clear_queue_revision_tag();
        if !edit_made_changes {
            state.queue_revision = previous_revision;
        } else {
            state.bump_structure_gen();
        }
        // Whether the edit started playback is the player's own answer where the edit applies
        // when it carries the report channel; the player's decision cannot be mirrored from
        // outside, since a track loaded paused without output reads externally exactly like a
        // user-paused one while the player counts it as having no current item. An edit that
        // wires no report falls back to what its closure declared.
        let started = match started_rx.await {
            Ok(started) => started,
            Err(_) => starts_playback,
        };
        let mut ownership = None;
        if (started || displaces)
            && let Some(initiator) = initiator
        {
            let generation = state.playback_owner_generation + 1;
            ownership = Some((
                generation,
                state.playback_owner.clone(),
                state.playback_owner_generation,
            ));
            if started {
                state.set_playback_owner(initiator.map(|initiator| StoredPlaybackOwner {
                    fingerprint: initiator.fingerprint,
                    public_key: initiator.public_key,
                }));
            } else {
                // A load that displaces the current track without starting playback ends the
                // playback the previous owner started: whatever plays the new track later —
                // a resume, which never moves the ownership — is no longer it. A plain pause
                // and play on the untouched queue displaces nothing and keeps the owner.
                state.set_playback_owner(None);
            }
            state.playback_owner_generation = generation;
            // A revocation landing between the admission check above and this write cannot be
            // seen by the watcher — it passes while the owner here is not yet written, and the
            // load's commands are already out. The re-check happens under the same lock hold
            // the watcher serializes against, so a revoked owner is caught with certainty and
            // paused inline, once, behind the load's own commands. The pause is fire-and-forget:
            // the release is written in the same step, so a re-approved controller's newer load
            // can never be caught by it, and the revocation work does not depend on this
            // request's task surviving the wait for the load's completion.
            if let Some(owner) = state.playback_owner.clone()
                && self.node.upgrade().is_some_and(|node| {
                    node.access_policy
                        .check(
                            &PeerIdentity {
                                fingerprint: owner.fingerprint.clone(),
                                public_key: owner.public_key.clone(),
                            },
                            &crate::access_policy::Action::Control,
                        )
                        .is_err()
                })
            {
                log::info!(
                    "Pausing playback: controller {} lost control access as its load was written",
                    owner.fingerprint
                );
                player.pause();
                state.set_playback_owner(None);
                ownership = None;
            }
        }
        let completion = player.command_completion();
        drop(player);
        drop(state);
        if ownership.is_some() {
            self.playback_owner_changed.notify_one();
        }
        let failure = match completion.await {
            Err(error) => Some(error),
            Ok(_) => match explicit_completion {
                Some(explicit) => explicit.await.err(),
                None => None,
            },
        };
        if let Some(error) = failure {
            // `Superseded` propagates to the caller, as it always did, but it never rolls the
            // ownership back: a newer load's ownership is already safe behind its generation,
            // and a pause — the revocation watcher's, or one the device made mid-load — leaves
            // the edit's queue applied and playing nothing, so the ownership of the playback
            // the load started must survive its interruption exactly where the edit put it.
            if error != PlayerCommandError::Superseded {
                self.rollback_playback_owner(ownership).await;
            }
            return Err(Error::new(player_command_error(error)));
        }
        Ok(())
    }

    /// Hands the ownership back to what it was before the load whose completion failed, but
    /// only while no newer load has taken it: the generation the load stamped is still the
    /// current one. A newer load's ownership is never rolled back by an older load's failure.
    async fn rollback_playback_owner(
        &self,
        ownership: Option<(u64, Option<StoredPlaybackOwner>, u64)>,
    ) {
        let Some((generation, previous_owner, previous_generation)) = ownership else {
            return;
        };
        let mut state = self.state.lock().await;
        if state.playback_owner_generation == generation {
            state.set_playback_owner(previous_owner);
            state.playback_owner_generation = previous_generation;
            drop(state);
            self.playback_owner_changed.notify_one();
        }
    }

    pub(crate) async fn handoff_load_queue(&self, params: HandoffLoadParams) -> Result<()> {
        let mut state = self.state.lock().await;
        if let Some(expected) = params.expected_revision
            && expected != state.queue_revision
        {
            return Err(ExpectedRequestError::StaleQueueRevision {
                expected,
                current: state.queue_revision,
            }
            .into());
        }
        // The same admission rule as in `edit_queue_inner`: an initiator already revoked when
        // the handoff is written is refused rather than dispatched and paused after the fact.
        if let Some(initiator) = &params.initiator
            && let Some(node) = self.node.upgrade()
        {
            node.access_policy.check(
                &PeerIdentity {
                    fingerprint: initiator.fingerprint.clone(),
                    public_key: initiator.public_key.clone(),
                },
                &crate::access_policy::Action::Control,
            )?;
        }
        let initiator_fingerprint = params.initiator.as_ref().map(|i| i.fingerprint.clone());
        let stale_blocks = initiator_fingerprint
            .as_deref()
            .map(|source| {
                state
                    .handoff_blocks_from_source(source)
                    .into_iter()
                    .filter(|block| block.id != params.block.0)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let replace_blocks = stale_blocks
            .iter()
            .map(|block| HandoffBlockId(block.id))
            .collect::<Vec<_>>();
        let mut player = self.player.lock().await;
        player.tag_queue_revision(
            state
                .queue_revision
                .checked_add(1)
                .context("Queue revision overflow")?,
        );
        let response = player.handoff_load_with_origin(
            params.tracks,
            params.block,
            params.start_index,
            params.position,
            params.play,
            params.playback_mode,
            params.origin,
            replace_blocks,
        );
        player.clear_queue_revision_tag();
        // Ownership moves with the command itself, in the same serialized step as in
        // `edit_queue_inner`: a handoff load interrupted after this point still owns the
        // playback it started. The player only loads when a start index comes with the
        // command, so playback starts exactly when both are set, and any start displaces the
        // current track, ending the previous owner's playback the same way an edit's load does.
        let starts = params.play && params.start_index.is_some();
        let displaces = params.start_index.is_some();
        let mut ownership = None;
        if starts || displaces {
            let generation = state.playback_owner_generation + 1;
            ownership = Some((
                generation,
                state.playback_owner.clone(),
                state.playback_owner_generation,
            ));
            if starts {
                state.set_playback_owner(params.initiator.map(|initiator| StoredPlaybackOwner {
                    fingerprint: initiator.fingerprint,
                    public_key: initiator.public_key,
                }));
            } else {
                state.set_playback_owner(None);
            }
            state.playback_owner_generation = generation;
            // The same revocation window re-check as in `edit_queue_inner`.
            if let Some(owner) = state.playback_owner.clone()
                && self.node.upgrade().is_some_and(|node| {
                    node.access_policy
                        .check(
                            &PeerIdentity {
                                fingerprint: owner.fingerprint.clone(),
                                public_key: owner.public_key.clone(),
                            },
                            &crate::access_policy::Action::Control,
                        )
                        .is_err()
                })
            {
                log::info!(
                    "Pausing playback: controller {} lost control access as its handoff load was written",
                    owner.fingerprint
                );
                player.pause();
                state.set_playback_owner(None);
                ownership = None;
            }
        }
        drop(player);
        if ownership.is_some() {
            self.playback_owner_changed.notify_one();
        }
        let result = response.await;
        if result.is_err() {
            drop(state);
            self.rollback_playback_owner(ownership).await;
            return result
                .context("Handoff load player command failed")
                .map(|_| ());
        }
        let result = result.context("Handoff load player command failed")?;
        let final_interrupted = result
            .replaced_active_block
            .and_then(|active_id| {
                stale_blocks
                    .iter()
                    .find(|block| block.id == active_id.0)
                    .map(|block| block.interrupted.clone().into())
            })
            .unwrap_or(result.interrupted);
        for stale in &stale_blocks {
            state.remove_handoff_block(HandoffBlockId(stale.id));
        }
        state.add_handoff_block(params.block, final_interrupted, initiator_fingerprint);
        state.update_queue(&result.items);
        let next_revision = state
            .queue_revision
            .checked_add(1)
            .context("Queue revision overflow")?;
        state.set_queue_revision(next_revision);
        drop(state);
        Ok(())
    }

    pub(crate) async fn take_back_handoff_block(
        &self,
        block: HandoffBlockId,
        resume: bool,
    ) -> Result<(TakeBackBlockResult, u64)> {
        let mut state = self.state.lock().await;
        let interrupted: InterruptedItem = state
            .handoff_block(block)
            .map(|record| record.interrupted.into())
            // A renderer can still have the tagged queue block after its session
            // metadata was refreshed. In that case the player command can remove
            // the block while preserving any current item outside it.
            .unwrap_or(InterruptedItem::Nothing {
                playback_mode: None,
            });
        let mut player = self.player.lock().await;
        player.tag_queue_revision(
            state
                .queue_revision
                .checked_add(1)
                .context("Queue revision overflow")?,
        );
        let response = player.take_back_block(block, interrupted, resume);
        player.clear_queue_revision_tag();
        drop(player);
        let result = response
            .await
            .context("Take-back player command failed")?
            .ok_or(ExpectedRequestError::Unavailable {
                what: "handoff block",
            })?;
        state.update_queue(&result.remaining);
        state.remove_handoff_block(block);
        state.sync_cursor(result.remaining_index, result.remaining_position);
        let next_revision = state
            .queue_revision
            .checked_add(1)
            .context("Queue revision overflow")?;
        state.set_queue_revision(next_revision);
        let new_revision = state.queue_revision;
        drop(state);
        Ok((result, new_revision))
    }

    pub(crate) async fn clear_handoff_blocks(&self) -> Result<()> {
        let mut state = self.state.lock().await;
        let mut player = self.player.lock().await;
        player.tag_queue_revision(
            state
                .queue_revision
                .checked_add(1)
                .context("Queue revision overflow")?,
        );
        let response = player.clear_handoff_blocks();
        player.clear_queue_revision_tag();
        drop(player);
        let result = response
            .await
            .context("Clear handoff block tags player command failed")?;
        if !result.changed {
            return Ok(());
        }
        state.update_queue(&result.items);
        state.clear_handoff_blocks();
        let next_revision = state
            .queue_revision
            .checked_add(1)
            .context("Queue revision overflow")?;
        state.set_queue_revision(next_revision);
        drop(state);
        Ok(())
    }

    pub async fn session_id(&self) -> String {
        self.state.lock().await.session_id.to_string()
    }

    pub async fn queue_revision(&self) -> u64 {
        self.state.lock().await.queue_revision
    }

    pub(crate) async fn playback_snapshot(&self) -> (PlayerStatus, u64) {
        // Locks are taken in the same order as queue edits (state then player): taking them
        // together serializes this read against every edit, so the revision pairs with exactly
        // the edits the snapshot waits for, none half applied. The barrier enqueued while the
        // locks are held cannot slip behind an edit the revision already counts.
        let state = self.state.lock().await;
        let player = self.player.lock().await;
        let revision = state.queue_revision;
        let status_after_pending = player.status_after_pending();
        drop(player);
        drop(state);
        (status_after_pending.await, revision)
    }

    /// The tracks of `library_id` in the queue, by the keys they carry.
    pub(crate) async fn queued_tracks(&self, library_id: Uuid) -> Vec<String> {
        self.player
            .lock()
            .await
            .get_playlist()
            .into_iter()
            .filter_map(|item| match item {
                PlayingItem::LibraryTrack {
                    library_id: item_library,
                    track,
                } if item_library == library_id => Some(track),
                _ => None,
            })
            .collect()
    }

    /// Names the current track and the queue again, for a library that signed in since they
    /// were last named. The player bar and the queue are sent anew from the event loop, which
    /// keeps what it found for the track playing.
    pub(crate) fn rename_queue(&self) {
        self.rename_queue.notify_one();
    }

    /// Tells the UI anew what the current item supports, for what it depends on that changed
    /// without a status: a service library that signed in or lost its sign-in, or the library
    /// the UI opened or closed.
    pub(crate) fn item_capabilities_changed(&self) {
        self.item_capabilities_changed.notify_one();
    }

    /// Re-send this session's current player bar and queue after renderer control ends.
    pub(crate) async fn reemit_current(&self) -> Result<()> {
        let Some(node) = self.node.upgrade() else {
            return Ok(());
        };
        self.reemit_to(&node.gui_broadcaster).await
    }

    /// Asks the event loop, before this returns, to show this session in the UI again after this
    /// device's player became current again, and `hidden` keeps it out of the UI until then. The
    /// loop shows it once it has handled everything the player reported before, whether or not
    /// anyone still waits. The returned future waits for that no longer than `SHOW_AGAIN_WAIT`,
    /// and a session still catching up by then stays hidden until it has.
    pub(crate) fn show_again(&self, hidden: HiddenLocalSession) -> impl Future<Output = ()> {
        let (shown, answer) = oneshot::channel();
        // A stopped event loop sends nothing more. The request comes back and is dropped, which
        // shows the session and answers at once.
        let _ = self.show_requests.try_send(ShowRequest { hidden, shown });
        async move {
            if timeout(SHOW_AGAIN_WAIT, answer).await.is_err() {
                log::warn!(
                    "The session is still catching up with its player after {SHOW_AGAIN_WAIT:?}, \
                     and is shown again once it has"
                );
            }
        }
    }

    pub(crate) async fn reemit_to(&self, broadcaster: &Arc<dyn Broadcaster>) -> Result<()> {
        let Some(node) = self.node.upgrade() else {
            return Ok(());
        };
        // Taken in the same order as queue edits (state then player) and held across both
        // reads, so that a queue edit cannot slip between them: it would show the queue from
        // before the edit under the revision the edit already committed. The status waits for
        // the commands enqueued so far, matching the revision exactly.
        let state = self.state.lock().await;
        let player = self.player.lock().await;
        let (session_id, revision) = (state.session_id.to_string(), state.queue_revision);
        let status = player.status_after_pending().await;
        let stream_audios = player.stream_audios();
        drop(player);
        drop(state);
        #[cfg(target_os = "linux")]
        let controls = None;
        #[cfg(not(target_os = "linux"))]
        let controls = self.controls.lock().await.clone();
        let mut item_state = ItemEventState {
            re_show: true,
            stream_audios,
            stream_feed_chart: Arc::clone(&self.stream_feed_chart),
            ..ItemEventState::default()
        };
        handle_status_event(
            &node,
            status.clone(),
            &mut item_state,
            &controls,
            None,
            broadcaster,
            &session_id,
        )
        .await;
        let playlist = PlaylistStatus {
            items: status.playlist.to_vec(),
            unavailable: (*status.unavailable_reasons).clone(),
            revision,
        };
        send_playlist(&node, &playlist, broadcaster.as_ref(), &session_id).await;
        Ok(())
    }

    pub async fn queue_for_library(&self, library_id: Uuid) -> Result<Vec<i32>> {
        let items = self
            .player
            .lock()
            .await
            .get_status()
            .playlist
            .iter()
            .filter_map(|entry| match &entry.item {
                PlayingItem::LibraryTrack {
                    library_id: item_library,
                    track,
                } if *item_library == library_id => Some(track.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let items = items
            .into_iter()
            .map(|track| Uuid::parse_str(&track).context("Queue contains an invalid track UUID"))
            .collect::<Result<Vec<_>>>()?;
        let node = self
            .node
            .upgrade()
            .ok_or(ExpectedRequestError::Unavailable {
                what: "player node",
            })?;
        let library = node
            .library_pool
            .acquire(library_id)
            .await
            .map_err(|error| {
                Error::new(ExpectedRequestError::Unavailable { what: "library" })
                    .context(format!("{error:#}"))
            })?;
        let ids = file_ids_by_uuid(&library.main_db, &items).await?;
        Ok(items
            .iter()
            .filter_map(|uuid| ids.get(uuid).copied())
            .collect())
    }

    /// Track keys of `library_id` currently in this device's own player queue, for protecting
    /// queued streaming-service tracks from offline cache cleanup.
    pub async fn service_queue_for_library(&self, library_id: Uuid) -> Result<HashSet<String>> {
        let items = self
            .player
            .lock()
            .await
            .get_status()
            .playlist
            .iter()
            .filter_map(|entry| match &entry.item {
                PlayingItem::LibraryTrack {
                    library_id: item_library,
                    track,
                } if *item_library == library_id => Some(track.clone()),
                _ => None,
            })
            .collect();
        Ok(items)
    }

    /// The player a session plays through, made of the real one. Production uses the real
    /// player as it is; tests put a player of their own around it.
    pub(crate) fn real_player() -> PlayerWrap {
        Box::new(|player| Arc::new(Mutex::new(player)))
    }

    pub(crate) async fn new(
        node: &Arc<NodeContext>,
        name: &str,
        os_media_controls: bool,
        wrap_player: PlayerWrap,
    ) -> Result<Arc<Self>> {
        let path = Path::new(&*node.config_path)
            .join("sessions")
            .join(format!("{name}.json"));
        let state = SessionState::read(&path)?;
        let cancel = node.token.child_token();
        #[cfg(not(target_os = "android"))]
        let fsio = FsIo::new();
        #[cfg(target_os = "android")]
        let fsio = FsIo::new(Path::new(".rune/.android-fs.db"), "")?;
        let player = wrap_player(Player::new(Arc::new(fsio), Some(cancel.child_token())));
        player
            .lock()
            .await
            .set_source_resolver(Arc::new(PairedAudioResolver::new(
                Arc::downgrade(node),
                String::new(),
            )));
        // Only this device's own player: the host that plays a hosted track is the app here.
        player
            .lock()
            .await
            .set_host_bridge(Arc::new(hosted::JsonHostBridge::to_app()));
        let controls = if os_media_controls {
            // Flatpak grants org.mpris.MediaPlayer2.rune_player.*; a UUID can start with a digit,
            // so give the instance component a letter prefix.
            match MediaControlManager::with_name(&format!(
                "rune_player.instance_{}_{}",
                node.node_id.replace('-', "_"),
                name
            ))
            .and_then(|mut manager| {
                manager.initialize()?;
                Ok(manager)
            }) {
                Ok(manager) => Some(Arc::new(Mutex::new(manager))),
                Err(error) => {
                    log::warn!("OS media controls unavailable: {error:#}");
                    None
                }
            }
        } else {
            None
        };
        let (show_requests, show_receiver) = mpsc::channel(32);
        let (fft_subscription_requests, fft_subscription_receiver) = mpsc::channel(16);
        let session = Arc::new(Self {
            player,
            scrobbler: Arc::new(Mutex::new(ScrobblingManager::new(
                10,
                Duration::from_secs(5),
            ))),
            controls: Mutex::new(controls),
            tasks: Mutex::new(Vec::new()),
            cancel,
            state: Arc::new(Mutex::new(state.clone())),
            path,
            node: Arc::downgrade(node),
            persistence_writes: Arc::new(AtomicUsize::new(0)),
            attached_controllers: StdMutex::new(Vec::new()),
            show_requests,
            fft_subscription_requests,
            fft_toggle_lock: tokio::sync::Mutex::new(()),
            rename_items: Arc::new(Notify::new()),
            rename_queue: Arc::new(Notify::new()),
            item_capabilities_changed: Arc::new(Notify::new()),
            playback_owner_changed: Arc::new(Notify::new()),
            stream_feed_chart: Arc::default(),
            recording_policy: Arc::new(AtomicU8::new(RECORDING_POLICY_NORMAL)),
        });
        session
            .start_events(node, show_receiver, fft_subscription_receiver)
            .await;
        // The restored queue is the queue the persisted revision describes: restore is no
        // edit and bumps nothing, but it must carry the revision edits continue from.
        session.player.lock().await.restore_tagged(
            state.queue_entries(),
            state.index,
            state.position,
            state.playback_mode(),
            state.queue_revision,
        );
        Ok(session)
    }

    /// Returns the current playback recording policy (`Normal` or `Incognito`).
    pub fn recording_policy(&self) -> RecordingPolicy {
        decode_recording_policy(self.recording_policy.load(Ordering::Acquire))
    }

    /// Updates the playback recording policy (`Normal` or `Incognito`).
    pub fn set_recording_policy(&self, policy: RecordingPolicy) {
        self.recording_policy
            .store(encode_recording_policy(policy), Ordering::Release);
    }

    /// Flush durable state and await the event listeners before terminating playback.
    pub async fn shutdown(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            return Ok(());
        }
        let status = self.player.lock().await.get_status();
        self.cancel.cancel();
        for task in self.tasks.lock().await.drain(..) {
            task.await.context("Player session listener failed")?;
        }
        if let Some(manager) = self.controls.lock().await.take()
            && let Err(error) = manager.lock().await.controls.detach()
        {
            log::warn!("Could not detach OS media controls: {error:?}");
        }
        let snapshot = {
            let mut state = self.state.lock().await;
            state.update(&status);
            state.cursor_epoch = state.cursor_epoch.wrapping_add(1);
            state.clone()
        };
        let path = self.path.clone();
        let result = task::spawn_blocking(move || snapshot.write(&path))
            .await
            .context("Player session shutdown persistence task failed")
            .and_then(|res| res);
        self.player.lock().await.terminate();
        result
    }

    /// Brings the setting for the visuals of Apple Music's tracks to this session's player.
    async fn start_hosted_visuals(&self, node: &NodeContext, can_capture: bool) {
        let mut enabled = false;
        if let Err(error) = node.update_hosted_visuals(|visuals| {
            visuals.can_capture(can_capture);
            enabled = visuals.enabled();
        }) {
            log::warn!("Could not note whether hosted tracks can be captured: {error:#}");
        }
        self.player
            .lock()
            .await
            .set_hosted_capture(hosted::captured_host(enabled), false);
    }

    /// Serializes concurrent `set_realtime_fft_enabled` and player FFT command transitions.
    pub async fn lock_realtime_fft_toggle(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.fft_toggle_lock.lock().await
    }

    /// Activates or tears down the session's `subscribe_realtime_fft()` receiver and forwarder
    /// task so `PlayerInternal`'s subscriber check stays `false` when realtime FFT is unused.
    ///
    /// Callers must not hold `self.player.lock()` while awaiting this method, because the event
    /// loop acquires `self.player.lock()` before acknowledging an enable request.
    pub async fn set_realtime_fft_enabled(&self, enabled: bool) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .fft_subscription_requests
            .send(FftSubscriptionRequest {
                enabled,
                ack: ack_tx,
            })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    async fn start_events(
        &self,
        node: &Arc<NodeContext>,
        mut show_requests: mpsc::Receiver<ShowRequest>,
        mut fft_subscription_requests: mpsc::Receiver<FftSubscriptionRequest>,
    ) {
        let player = self.player.lock().await;
        // The one stream keeps statuses and completions in the order the player produced them,
        // so a completion handled here really preceded every status handled after it, and a
        // completion that still plays out after a status belongs to its occurrence.
        let playback_events = player.subscribe_playback_events();
        let playlist = player.subscribe_playlist();
        let crash = player.subscribe_crash();
        let logs = player.subscribe_log();
        let can_capture_hosted = player.can_capture_hosted();
        drop(player);
        self.start_hosted_visuals(node, can_capture_hosted).await;
        let scrobbler = self.scrobbler.lock().await;
        let errors = scrobbler.subscribe_error();
        let login = scrobbler.subscribe_login_status();
        drop(scrobbler);
        let controls = self.controls.lock().await.clone();
        let controller = if let Some(manager) = &controls {
            Some(manager.lock().await.subscribe_controller_events())
        } else {
            None
        };
        // On Linux the desktop follows the selected player's reports. The local
        // session still owns the media control event receiver above.
        #[cfg(target_os = "linux")]
        if let (Some(manager), Some(sender)) = (&controls, &node.mpris_status) {
            self.tasks.lock().await.push(tokio::spawn(run_mpris(
                Arc::clone(manager),
                sender.subscribe(),
                self.cancel.clone(),
            )));
        }
        #[cfg(target_os = "linux")]
        let status_controls = None;
        #[cfg(not(target_os = "linux"))]
        let status_controls = controls.clone();
        let weak = self.node.clone();
        let broadcaster = node.broadcaster.clone();
        let player = self.player.clone();
        let scrobbler = self.scrobbler.clone();
        let cancel = self.cancel.clone();
        let session_id = self.state.lock().await.session_id.to_string();
        let rename_items = self.rename_items.clone();
        let rename_queue = self.rename_queue.clone();
        let item_capabilities_changed = self.item_capabilities_changed.clone();
        let (persist_status_tx, mut persist_status_rx) = mpsc::channel(32);
        let (persist_playlist_tx, mut persist_playlist_rx) = mpsc::channel(32);
        // Authentication can hold the scrobbler lock across network retries; latest-wins slot
        // avoids unbounded backlog while keeping the current track accurate without Clone.
        let now_playing_tx = Arc::new(StdMutex::new(None::<ScrobblingTrack>));
        let now_playing_notify = Arc::new(Notify::new());
        let now_playing_slot = Arc::clone(&now_playing_tx);
        let now_playing_wait = Arc::clone(&now_playing_notify);
        let report_scrobbler = self.scrobbler.clone();
        let report_cancel = self.cancel.clone();
        let now_playing_policy = Arc::clone(&self.recording_policy);
        let now_playing_task = tokio::spawn(async move {
            let _ = report_cancel
                .run_until_cancelled(async {
                    loop {
                        now_playing_wait.notified().await;
                        let track = now_playing_slot
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .take();
                        if let Some(track) = track
                            && decode_recording_policy(now_playing_policy.load(Ordering::Acquire))
                                == RecordingPolicy::Normal
                        {
                            report_scrobbler.lock().await.update_now_playing_all(track);
                        }
                    }
                })
                .await;
        });
        let (late_cover_tx, mut late_cover_rx) = mpsc::channel(32);
        let stream_audios = self.player.lock().await.stream_audios();
        let stream_feed_chart = Arc::clone(&self.stream_feed_chart);
        let recording_policy = Arc::clone(&self.recording_policy);
        let fft_broadcaster = broadcaster.clone();
        let event_task = tokio::spawn(async move {
            let mut fft_rx: Option<playback::SimpleReceiver<Vec<f32>>> = None;
            let mut fft_forwarder: Option<FftForwarder> = None;
            let mut item_state = ItemEventState {
                late_covers: Some(late_cover_tx),
                late_names: Some(rename_items.clone()),
                stream_audios,
                stream_feed_chart,
                ..ItemEventState::default()
            };
            // The requests to show the session again that are still waiting, and the status
            // barrier they wait for. The player answers a barrier once it has queued its reports
            // of everything it did before, so one sent after the last request comes after every
            // report from before this device's player became current again.
            let mut shows = Vec::new();
            let mut barrier: Option<BoxFuture<'static, PlayerStatus>> = None;
            // The status the barrier answered with, for the node to note once the session shows.
            let mut answered: Option<PlayerStatus> = None;
            // The status the loop handled last, and whether a track named late waits to go out
            // again on it.
            let mut last_status: Option<PlayerStatus> = None;
            let mut late_name = false;
            // The queue the loop handled last, and whether it waits to go out again, named anew.
            let mut last_playlist: Option<PlaylistStatus> = None;
            let mut late_queue = false;
            let mut persist_throttle = PersistStatusThrottle::default();
            loop {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        drop(fft_rx);
                        if let Some(forwarder) = fft_forwarder.take() {
                            forwarder.shutdown().await;
                        }
                        if let Some(manager) = &controls { let _ = manager.lock().await.controls.detach(); }
                        return;
                    },
                    Some(request) = fft_subscription_requests.recv() => {
                        if request.enabled {
                            if fft_rx.is_none() {
                                fft_rx = Some(player.lock().await.subscribe_realtime_fft());
                                fft_forwarder = Some(FftForwarder::spawn(
                                    fft_broadcaster.clone(),
                                    &cancel,
                                ));
                            }
                        } else {
                            fft_rx = None;
                            if let Some(forwarder) = fft_forwarder.take() {
                                forwarder.shutdown().await;
                            }
                        }
                        let _ = request.ack.send(());
                    }
                    Some(show) = show_requests.recv() => {
                        shows.push(show);
                        barrier = Some(player.lock().await.status_after_pending());
                    }
                    answer = async { match barrier.as_mut() { Some(barrier) => barrier.await, None => pending().await } } => {
                        barrier = None;
                        answered = Some(answer);
                    }
                    Ok(event) = playback_events.recv() => {
                        let Some(node) = weak.upgrade() else { return };
                        match event {
                            playback::player::PlaybackEvent::Played(played) => {
                                handle_played_event(&node, played, &mut item_state, &scrobbler, &recording_policy).await;
                            }
                            playback::player::PlaybackEvent::TrackEnded(ended) => {
                                handle_track_ended_event(&node, ended, &recording_policy).await;
                            }
                            playback::player::PlaybackEvent::HostedCapture(state) => {
                                if let Err(error) = node.update_hosted_visuals(|visuals| visuals.captured(&state)) {
                                    log::warn!("Could not follow the capture of hosted tracks: {error:#}");
                                }
                            }
                            playback::player::PlaybackEvent::Status(value) => {
                                let cursor = StatusCursor::from(&value);
                                if persist_throttle.should_send(cursor, Instant::now())
                                    && persist_status_tx.send(cursor).await.is_err()
                                {
                                    return;
                                }
                                let track_identity_changed = last_status.as_ref().is_none_or(|prev| {
                                    prev.item != value.item || prev.path != value.path
                                });
                                last_status = Some(value.clone());
                                // A report handled after the barrier answered says at least as much as the
                                // answer, so the session shows again without noting the answer over it.
                                let had_barrier_answer = answered.take().is_some();
                                if track_identity_changed || had_barrier_answer {
                                    note_local_track(&node, &value);
                                }
                                handle_status_event(&node, value, &mut item_state, &status_controls, Some((&now_playing_tx, &now_playing_notify)), &broadcaster, &session_id).await;
                            }
                        }
                    }
                    Some(late) = late_cover_rx.recv() => {
                        let Some(node) = weak.upgrade() else { return };
                        if show_late_cover(&node, late, &mut item_state, &status_controls).await {
                            let status = player.lock().await.get_status();
                            // Statuses still queued come before this snapshot. If the player has
                            // moved to another item, they report that change in order.
                            if status.item == item_state.last_item {
                                last_status = Some(status.clone());
                                handle_status_event(&node, status, &mut item_state, &status_controls, Some((&now_playing_tx, &now_playing_notify)), &broadcaster, &session_id).await;
                            }
                        }
                    }
                    Ok(value) = playlist.recv() => {
                        if persist_playlist_tx.send(value.clone()).await.is_err() { return; }
                        last_playlist = Some(value.clone());
                        if let Some(node) = weak.upgrade() {
                            // The player stamped the snapshot with the revision of the edit that
                            // produced it, where the edit was applied, so the queue and the
                            // revision it goes out with describe the same queue state.
                            handle_playlist_event(&node, value, broadcaster.as_ref(), &session_id).await;
                        }
                    }
                    // Taken in a later pass than the one that saw the barrier answered, and only
                    // when no status or queue report is waiting, so the loop has handled every
                    // report the player queued before answering.
                    _ = ready(()), if barrier.is_none() && !shows.is_empty() => {
                        // Dropping the hidden sessions lets the session's events reach the UI.
                        let answers: Vec<_> = shows
                            .drain(..)
                            .map(|ShowRequest { hidden, shown }| {
                                drop(hidden);
                                shown
                            })
                            .collect();
                        if let Some(node) = weak.upgrade() {
                            // Every report from before the barrier is handled, so its status is
                            // what this device's player holds as the session shows again.
                            if let Some(status) = answered.take() {
                                note_local_track(&node, &status);
                            }
                            if let Ok(session) = node.session()
                                && let Err(error) = session.reemit_to(&broadcaster).await
                            {
                                log::warn!("Could not show the session again: {error:#}");
                            }
                        }
                        for shown in answers {
                            let _ = shown.send(());
                        }
                    }
                    // A track named late goes out again only when no status report waits, and on
                    // the status handled last: a snapshot taken from the player now could be newer
                    // than reports still queued, which would then take the UI back.
                    _ = ready(()), if late_name => {
                        late_name = false;
                        let Some(node) = weak.upgrade() else { return };
                        if name_late_track(&mut item_state, &status_controls, true).await
                            && let Some(status) = last_status.clone()
                        {
                            note_local_track(&node, &status);
                            handle_status_event(&node, status, &mut item_state, &status_controls, Some((&now_playing_tx, &now_playing_notify)), &broadcaster, &session_id).await;
                        }
                    }
                    // The queue goes out again the same way, as handled last, once no report waits.
                    _ = ready(()), if late_queue => {
                        late_queue = false;
                        let Some(node) = weak.upgrade() else { return };
                        if let Some(playlist) = last_playlist.clone() {
                            handle_playlist_event(&node, playlist, broadcaster.as_ref(), &session_id).await;
                        }
                    }
                    res = async {
                        match fft_rx.as_ref() {
                            Some(receiver) => receiver.recv().await,
                            None => pending().await,
                        }
                    }, if fft_rx.is_some() => {
                        match res {
                            Ok(value) => {
                                if !value.is_empty()
                                    && let Some(forwarder) = fft_forwarder.as_ref()
                                {
                                    *forwarder.slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some(value);
                                    forwarder.notify.notify_one();
                                }
                            }
                            Err(_) => {
                                fft_rx = None;
                                if let Some(forwarder) = fft_forwarder.take() {
                                    forwarder.shutdown().await;
                                }
                            }
                        }
                    }
                    Ok(detail) = crash.recv() => broadcaster.broadcast(&CrashResponse { detail }),
                    Ok(error) = logs.recv() => {
                        if let Some(node) = weak.upgrade() {
                            handle_log_event(&node, error, broadcaster.as_ref()).await;
                        }
                    }
                    Ok(error) = errors.recv() => {
                        handle_scrobbler_error(weak.upgrade(), error).await;
                    }
                    Ok(value) = login.recv() => handle_login_event(value, broadcaster.as_ref()),
                    // A service named a track late. Only its status goes out again, once no report
                    // waits: the queue names its tracks as it is read, and reading it again would
                    // ask the service about every queued track.
                    _ = rename_items.notified() => late_name = true,
                    // A library signed in, and the tracks of it in the queue were read together
                    // first. The queue goes out again too, its rows of the library named from what
                    // the library's binding holds now, without a request each.
                    _ = rename_queue.notified() => {
                        late_name = true;
                        late_queue = true;
                    }
                    _ = item_capabilities_changed.notified() => {
                        item_state.ui_library_resolved = false;
                        let Some(node) = weak.upgrade() else { return };
                        item_capabilities::changed(&node, &mut item_state, broadcaster.as_ref()).await;
                    }
                    Some(value) = async { match &controller { Some(receiver) => receiver.recv().await.ok(), None => pending().await } } => { let _ = handle_media_control_event(&player, value).await; }
                }
            }
        });
        let state = self.state.clone();
        let path = self.path.clone();
        let persistence_writes = self.persistence_writes.clone();
        let cancel = self.cancel.clone();
        let owner_changed = self.playback_owner_changed.clone();
        let persistence_task = tokio::spawn(async move {
            let mut written = state.lock().await.clone();
            let mut dirty_deadline = None;
            let mut last_playback_state = None;
            loop {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        flush_session_state(&state, &path, &mut written, &persistence_writes).await;
                        return;
                    },
                    // The owner moves without any player event — a revocation that releases a
                    // paused playback's owner emits none — so it must mark the store dirty
                    // itself instead of riding the load's queue and status reports.
                    _ = owner_changed.notified() => {
                        schedule_persist_deadline(&mut dirty_deadline, PERSIST_DEBOUNCE);
                    }
                    Some(value) = persist_playlist_rx.recv() => {
                        record_playlist_change(&state, value.items, &written, &mut dirty_deadline).await;
                    }
                    Some(value) = persist_status_rx.recv() => {
                        record_status_change(
                            &state,
                            value,
                            &mut last_playback_state,
                            &mut dirty_deadline,
                        )
                        .await;
                    }
                    _ = sleep_until(dirty_deadline.unwrap_or_else(Instant::now)), if dirty_deadline.is_some() =>
                        persist_when_due(&state, &path, &mut written, &mut dirty_deadline, &persistence_writes).await,
                }
            }
        });
        // Revoking a controller's control access stops the playback it started, wherever its
        // connection is by then. The owner persists with the queue, so the playback stays the
        // controller's own across pauses, reconnects and restarts; a playback the device
        // itself or another controller loaded survives the revocation. The owner is released
        // once the revocation has acted — playback already paused needs no acting on — so
        // what the device resumes afterwards is its own again. The first pass runs before
        // waiting for a change because the revocation may have finished while the session was
        // down or still starting.
        let state = self.state.clone();
        let player = self.player.clone();
        let revoke_weak = self.node.clone();
        let revoke_cancel = self.cancel.clone();
        let owner_notify = self.playback_owner_changed.clone();
        let revoke_task = tokio::spawn(async move {
            let Some(node) = revoke_weak.upgrade() else {
                return;
            };
            let policy = node.access_policy.clone();
            drop(node);
            let mut changes = policy.changes();
            loop {
                revoke_playback_owner_once(&state, &player, &owner_notify, &revoke_weak).await;
                tokio::select! {
                    biased;
                    _ = revoke_cancel.cancelled() => return,
                    result = changes.changed() => if result.is_err() { return },
                }
            }
        });
        self.tasks.lock().await.extend([
            event_task,
            persistence_task,
            now_playing_task,
            revoke_task,
        ]);
    }
}

/// Pauses the playback the current owner started and releases the ownership when that owner no
/// longer holds control access. The owner is read again under both locks, in the same order the
/// load edits take them, so the pause is serialized with the loads that move ownership: playback
/// another controller or the device itself started is never paused here. The pause is not
/// conditioned on the player state — a load that has not reached Playing yet would otherwise
/// slip past it — and pausing what already stands paused is a no-op. The generation is
/// remembered with the pause: while it is awaited the locks are off, and a load a re-approved
/// controller started meanwhile must survive the release, so the release is conditioned on both
/// the owner and its generation standing unchanged. The revocation watcher runs this pass on
/// every access-policy change; the load edits run it after their completion when the owner they
/// recorded was already revoked while the load was in flight, a revocation no policy change can
/// wake the watcher for again.
async fn revoke_playback_owner_once(
    state: &Mutex<SessionState>,
    player: &Mutex<dyn Playable>,
    owner_notify: &Notify,
    node: &Weak<NodeContext>,
) {
    let Some(node) = node.upgrade() else {
        return;
    };
    let policy = node.access_policy.clone();
    drop(node);
    let revoked = {
        let owner = state.lock().await.playback_owner.clone();
        owner.filter(|owner| {
            policy
                .check(
                    &PeerIdentity {
                        fingerprint: owner.fingerprint.clone(),
                        public_key: owner.public_key.clone(),
                    },
                    &crate::access_policy::Action::Control,
                )
                .is_err()
        })
    };
    let Some(owner) = revoked else {
        return;
    };
    let fingerprint = owner.fingerprint.clone();
    let completion = {
        let state = state.lock().await;
        if state.playback_owner.as_ref() != Some(&owner) {
            drop(state);
            None
        } else {
            let generation = state.playback_owner_generation;
            let mut player = player.lock().await;
            let completion = player.command_with_completion(playback::PlayerCommand::Pause);
            drop(player);
            drop(state);
            Some((completion, generation))
        }
    };
    if let Some((completion, generation)) = completion {
        if let Err(error) = completion.await {
            log::warn!(
                "Could not pause playback of the revoked controller {fingerprint}: {error:?}"
            );
        } else {
            log::info!("Paused playback: controller {fingerprint} lost control access");
        }
        let mut state = state.lock().await;
        if state.playback_owner.as_ref() == Some(&owner)
            && state.playback_owner_generation == generation
        {
            state.set_playback_owner(None);
            drop(state);
            owner_notify.notify_one();
        } else {
            drop(state);
        }
    }
}

const PERSIST_DEBOUNCE: Duration = Duration::from_millis(300);
const PLAYING_POSITION_PERSIST_INTERVAL: Duration = Duration::from_secs(20);

#[derive(Default)]
struct PersistStatusThrottle {
    last_sent: Option<StatusCursor>,
    last_position_sent_at: Option<Instant>,
}

impl PersistStatusThrottle {
    fn should_send(&mut self, cursor: StatusCursor, now: Instant) -> bool {
        let send = match self.last_sent {
            None => true,
            Some(prev) => {
                let structural = prev.index != cursor.index
                    || prev.playback_mode != cursor.playback_mode
                    || prev.state != cursor.state;
                if structural {
                    true
                } else if prev.position != cursor.position {
                    if cursor.state == PlaybackState::Playing {
                        self.last_position_sent_at.is_none_or(|at| {
                            now.duration_since(at) >= PLAYING_POSITION_PERSIST_INTERVAL
                        })
                    } else {
                        true
                    }
                } else {
                    false
                }
            }
        };
        if send {
            self.last_sent = Some(cursor);
            self.last_position_sent_at = Some(now);
        }
        send
    }
}

#[derive(Clone, Copy, Debug)]
struct StatusCursor {
    index: Option<usize>,
    position: Duration,
    playback_mode: PlaybackMode,
    state: PlaybackState,
}

impl From<&PlayerStatus> for StatusCursor {
    fn from(status: &PlayerStatus) -> Self {
        Self {
            index: status.index,
            position: status.position,
            playback_mode: status.playback_mode,
            state: status.state,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CursorChange {
    None,
    PositionOnly,
    Structural,
}

fn schedule_persist_deadline(deadline: &mut Option<Instant>, delay: Duration) {
    let target = Instant::now() + delay;
    *deadline = Some(match *deadline {
        Some(existing) => existing.min(target),
        None => target,
    });
}

async fn update_persisted_cursor(
    state: &Mutex<SessionState>,
    cursor: StatusCursor,
) -> CursorChange {
    let mut state = state.lock().await;
    let next_mode: crate::messages::PlaybackMode = cursor.playback_mode.into();
    let structural = state.index != cursor.index || state.mode != next_mode;
    let position_changed = state.position != cursor.position;
    if !structural && !position_changed {
        return CursorChange::None;
    }
    state.update_cursor_fields(cursor.index, cursor.position, cursor.playback_mode);
    if structural {
        CursorChange::Structural
    } else {
        CursorChange::PositionOnly
    }
}

async fn record_playlist_change(
    state: &Mutex<SessionState>,
    items: Vec<QueueEntry>,
    written: &SessionState,
    deadline: &mut Option<Instant>,
) {
    let mut state = state.lock().await;
    state.update_queue(&items);
    // A queue command can have already updated the session before the player's
    // playlist report arrives. Compare generations with disk, not the pre-report state.
    if state.structure_gen != written.structure_gen || state.cursor_gen != written.cursor_gen {
        schedule_persist_deadline(deadline, PERSIST_DEBOUNCE);
    }
}

async fn record_status_change(
    state: &Mutex<SessionState>,
    cursor: StatusCursor,
    last_playback_state: &mut Option<PlaybackState>,
    deadline: &mut Option<Instant>,
) {
    let was_playing = *last_playback_state == Some(PlaybackState::Playing);
    let stopped_playing = was_playing && cursor.state != PlaybackState::Playing;
    *last_playback_state = Some(cursor.state);

    match update_persisted_cursor(state, cursor).await {
        CursorChange::Structural => {
            schedule_persist_deadline(deadline, PERSIST_DEBOUNCE);
        }
        CursorChange::PositionOnly => {
            let delay = if cursor.state == PlaybackState::Playing {
                PLAYING_POSITION_PERSIST_INTERVAL
            } else {
                PERSIST_DEBOUNCE
            };
            schedule_persist_deadline(deadline, delay);
        }
        CursorChange::None => {
            if stopped_playing && deadline.is_some() {
                schedule_persist_deadline(deadline, PERSIST_DEBOUNCE);
            }
        }
    }
}

async fn persist_when_due(
    state: &Mutex<SessionState>,
    path: &Path,
    written: &mut SessionState,
    deadline: &mut Option<Instant>,
    writes: &AtomicUsize,
) {
    if deadline.take().is_some()
        && let Err(error) = persist_session_state(state, path, written, writes, false).await
    {
        log::error!("Could not persist player session: {error:#}");
        schedule_persist_deadline(deadline, PERSIST_DEBOUNCE);
    }
}

async fn flush_session_state(
    state: &Mutex<SessionState>,
    path: &Path,
    written: &mut SessionState,
    writes: &AtomicUsize,
) {
    if let Err(error) = persist_session_state(state, path, written, writes, true).await {
        log::error!("Could not flush player session: {error:#}");
    }
}

enum PersistWork {
    Structural(SessionState),
    Cursor {
        cursor: store::SessionCursor,
        cursor_gen: u64,
    },
}

async fn persist_session_state(
    state: &Mutex<SessionState>,
    path: &Path,
    written: &mut SessionState,
    writes: &AtomicUsize,
    force_structural: bool,
) -> Result<()> {
    let work = {
        let mut current = state.lock().await;
        let structure_dirty = current.structure_gen != written.structure_gen;
        let cursor_dirty = current.cursor_gen != written.cursor_gen;
        if !structure_dirty && !cursor_dirty {
            return Ok(());
        }
        if force_structural || structure_dirty {
            current.cursor_epoch = current.cursor_epoch.wrapping_add(1);
            PersistWork::Structural(current.clone())
        } else {
            PersistWork::Cursor {
                cursor: current.cursor(),
                cursor_gen: current.cursor_gen,
            }
        }
    };
    let write_path = path.to_path_buf();
    let outcome = task::spawn_blocking(move || -> Result<PersistWork> {
        match work {
            PersistWork::Structural(snapshot) => {
                snapshot.write(&write_path)?;
                Ok(PersistWork::Structural(snapshot))
            }
            PersistWork::Cursor { cursor, cursor_gen } => {
                cursor.write(&write_path)?;
                Ok(PersistWork::Cursor { cursor, cursor_gen })
            }
        }
    })
    .await
    .context("Session persistence task failed")??;
    writes.fetch_add(1, Ordering::AcqRel);
    match outcome {
        PersistWork::Structural(snapshot) => {
            *written = snapshot;
        }
        PersistWork::Cursor { cursor, cursor_gen } => {
            written.index = cursor.index;
            written.position = cursor.position;
            written.mode = cursor.mode;
            written.cursor_gen = cursor_gen;
        }
    }
    Ok(())
}

#[derive(Clone)]
struct CachedStatusFields {
    artist: Option<String>,
    album: Option<String>,
    title: Option<String>,
    duration: f64,
    item: Option<String>,
    item_request: Option<PlayingItemRef>,
    cover_art_path: Option<String>,
    root: String,
}

#[derive(Default)]
struct ItemEventState {
    last_item: Option<PlayingItem>,
    library: Option<ResolvedLibrary>,
    metadata: PlayingItemMetadataSummary,
    cover: Option<String>,
    now_playing_pending: bool,
    track_started: bool,
    /// `last_item` as sent to Dart, valid for `request_ui_library`.
    request: Option<PlayingItemRef>,
    request_ui_library: Option<Uuid>,
    /// Whether `request_ui_library` has been resolved for the current UI attachment.
    ui_library_resolved: bool,
    /// Cached formatted fields for `last_item` while `item_changed` is `false`.
    cached_fields: Option<Box<CachedStatusFields>>,
    /// What the UI was last told `request` supports.
    capabilities: item_capabilities::Declared,
    feed_item: Option<PlayingItemRef>,
    /// The prior key of the chart last sent to the controllers for `feed_item`: a prior that
    /// resolves to another key later (a failed lookup that came right) sends it again.
    feed_prior_key: Option<String>,
    feed_controller_count: usize,
    /// The semantic prior of the playing file, resolved once (see `prior_cache`).
    prior_cache: prior_cache::PriorCache,
    /// Which feed analysis may still deliver: a newer one, or a change of item, makes the ones
    /// in flight stale.
    feed_generation: prior_cache::FeedGeneration,
    /// Where a cover that finishes downloading after its track started is sent, when the
    /// caller follows the player and can show it.
    late_covers: Option<mpsc::Sender<LateCover>>,
    /// Told when a service names a track only after its status went out unnamed, when the
    /// caller follows the player and can name the track again.
    late_names: Option<Arc<Notify>>,
    /// Whether `metadata` was found for `last_item`.
    metadata_found: bool,
    /// Whether the system's Now Playing still lacks what `metadata` says.
    controls_behind: bool,
    /// Whether Rune's own Now Playing gave way to a platform host that plays the track and shows
    /// itself in the system's media controls.
    controls_yielded: bool,
    /// Whether the media controls were last told that a platform host plays the current track.
    audio_hosted: bool,
    /// Whether this state only shows the current state again, outside the session's event loop.
    /// It does not know whether Now Playing gave way to a host, so it hands nothing over: only
    /// the loop does.
    re_show: bool,
    /// The audio of the streamed tracks the player plays, which the visualizer analyses.
    stream_audios: Option<Arc<StreamAudios>>,
    /// The audio of `last_item` as the visualizer was last given it, which does not keep the
    /// audio.
    stream_audio: Option<Arc<dyn visualizer::WholeAudio>>,
    /// The chart of the streamed track the session plays, as it goes to the controllers.
    stream_feed_chart: Arc<StreamFeedChart>,
    /// The download whose chart this state asked to go to its broadcaster, for the controllers
    /// it had then: the event loop and a session shown again each ask for their own.
    feed_chart_download: Option<u64>,
    /// Last `PlaybackStatus` broadcast to the UI so identical paused/stopped ticks are skipped.
    last_emitted_status: Option<PlaybackStatus>,
    /// Last `(playback, buffering, sent_at)` sent to system media controls.
    last_controls_progress: Option<(MediaPlayback, bool, Instant)>,
}

fn should_skip_media_controls_progress(
    last: Option<&(MediaPlayback, bool, Instant)>,
    item_changed: bool,
    playback: &MediaPlayback,
    buffering: bool,
    now: Instant,
) -> bool {
    if item_changed {
        return false;
    }
    let Some((prev_playback, prev_buffering, prev_at)) = last else {
        return false;
    };
    if *prev_buffering != buffering {
        return false;
    }
    match (prev_playback, playback) {
        (
            MediaPlayback::Playing {
                progress: Some(prev_pos),
            },
            MediaPlayback::Playing {
                progress: Some(curr_pos),
            },
        ) => {
            let elapsed = now.saturating_duration_since(*prev_at);
            if elapsed >= Duration::from_secs(1) {
                return false;
            }
            let expected = prev_pos.0 + elapsed;
            let drift = curr_pos.0.abs_diff(expected);
            drift < Duration::from_secs(1)
        }
        (MediaPlayback::Playing { progress: None }, MediaPlayback::Playing { progress: None }) => {
            true
        }
        _ => prev_playback == playback,
    }
}

#[cfg(test)]
fn playback_status_eq(a: &PlaybackStatus, b: &PlaybackStatus) -> bool {
    a.session_id == b.session_id
        && a.state == b.state
        && a.progress_seconds == b.progress_seconds
        && a.progress_percentage == b.progress_percentage
        && a.artist == b.artist
        && a.album == b.album
        && a.title == b.title
        && a.duration == b.duration
        && a.index == b.index
        && a.item == b.item
        && a.item_request == b.item_request
        && a.playback_mode == b.playback_mode
        && a.ready == b.ready
        && a.buffering == b.buffering
        && a.cover_art_path == b.cover_art_path
        && a.lib_path == b.lib_path
}

fn emit_status_from_cache_if_changed(
    last_emitted: &mut Option<PlaybackStatus>,
    broadcaster: &dyn Broadcaster,
    status: &PlayerStatus,
    cached: &CachedStatusFields,
    session_id: &str,
    suppress_progress_broadcast: bool,
) -> bool {
    if let Some(prev) = last_emitted.as_mut() {
        let metadata_same = prev.session_id == session_id
            && prev.artist == cached.artist
            && prev.album == cached.album
            && prev.title == cached.title
            && prev.duration == cached.duration
            && prev.item == cached.item
            && prev.item_request == cached.item_request
            && prev.cover_art_path == cached.cover_art_path
            && prev.lib_path == cached.root;
        if metadata_same {
            let progress_seconds = status.position.as_secs_f32();
            let progress_percentage = if cached.duration > 0.0 {
                progress_seconds / cached.duration as f32
            } else {
                0.0
            };
            let next_state: crate::messages::PlaybackState = status.state.into();
            let next_index = status.index.map(|i| i as i32);
            let next_mode: crate::messages::PlaybackMode = status.playback_mode.into();
            let next_buffering = status.state == PlaybackState::Playing && status.buffering;
            let non_progress_changed = prev.state != next_state
                || prev.index != next_index
                || prev.playback_mode != next_mode
                || prev.ready != status.ready
                || prev.buffering != next_buffering;
            let progress_changed = prev.progress_seconds != progress_seconds
                || prev.progress_percentage != progress_percentage;
            if !non_progress_changed && !progress_changed {
                return false;
            }
            prev.state = next_state;
            prev.progress_seconds = progress_seconds;
            prev.progress_percentage = progress_percentage;
            prev.index = next_index;
            prev.playback_mode = next_mode;
            prev.ready = status.ready;
            prev.buffering = next_buffering;
            if suppress_progress_broadcast && !non_progress_changed {
                return false;
            }
            broadcaster.broadcast(prev);
            return true;
        }
    }
    let report = format_status_from_cache(status, cached, session_id);
    broadcaster.broadcast(&report);
    *last_emitted = Some(report);
    true
}

#[cfg(test)]
fn emit_status_if_changed(
    item_state: &mut ItemEventState,
    broadcaster: &dyn Broadcaster,
    report: PlaybackStatus,
) -> bool {
    if item_state
        .last_emitted_status
        .as_ref()
        .is_some_and(|prev| playback_status_eq(prev, &report))
    {
        return false;
    }
    broadcaster.broadcast(&report);
    item_state.last_emitted_status = Some(report);
    true
}

/// What one status report is, for the system's Now Playing.
#[derive(Clone, Copy, Debug)]
struct NowPlayingReport {
    item_changed: bool,
    metadata_found: bool,
    /// A platform host plays the track, and shows itself in the system's media controls.
    hosted: bool,
    playing: bool,
}

/// What one status report sends to the system's Now Playing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct NowPlayingUpdate {
    metadata: bool,
    progress: bool,
}

/// What `report` sends to the system's Now Playing, and whether the system still lacks the
/// current item's metadata afterwards; `behind` says whether it lacked it before.
///
/// A platform host that plays the track and shows itself in the system's media controls
/// publishes Now Playing itself, so nothing goes out meanwhile, and the item's metadata goes out
/// once the host lets go. The host lets go while its ending track still reports playing, just
/// before the next track starts or the player stops; that report sends nothing, so the system
/// never shows the ending track again. Metadata that was not found is never sent, and progress
/// waits for the metadata it goes with.
fn now_playing_update(behind: bool, report: NowPlayingReport) -> (bool, NowPlayingUpdate) {
    let behind = report.metadata_found && (behind || report.item_changed || report.hosted);
    if report.hosted {
        return (behind, NowPlayingUpdate::default());
    }
    // A paused hosted track that a paused load replaces is published once, as paused, first.
    let metadata = behind && (report.item_changed || !report.playing);
    let behind = behind && !metadata;
    (
        behind,
        NowPlayingUpdate {
            metadata,
            progress: !behind,
        },
    )
}

/// What a status report changes about who holds the system's Now Playing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NowPlayingHandOff {
    /// A platform host took over the track, and shows Now Playing for it itself: Rune's own
    /// commands and info give way, so that a command does not act twice and Rune's earlier
    /// track does not show over the host's.
    YieldToHost,
    /// The host let go: Rune's own commands come back before its metadata goes out again.
    Reclaim,
}

/// Whether Rune's Now Playing gives way to a host after a report of whether a host that shows
/// itself in the system's media controls plays the track, given whether it did before, and the
/// hand-off that the report makes: one at each change, and none while it stays.
fn now_playing_hand_off(yielded: bool, hosted: bool) -> (bool, Option<NowPlayingHandOff>) {
    match (yielded, hosted) {
        (false, true) => (true, Some(NowPlayingHandOff::YieldToHost)),
        (true, false) => (false, Some(NowPlayingHandOff::Reclaim)),
        _ => (yielded, None),
    }
}

/// Whether a cover or a name that arrives after its track started goes to the system's Now
/// Playing now, given whether Now Playing gave way to a host and whether it still lacks the
/// track's metadata, and whether it lacks the metadata afterwards.
///
/// While a host holds Now Playing, or the metadata waits for the host's ending track to leave,
/// nothing goes out: what arrived goes out with the metadata once that does.
fn late_metadata_update(yielded: bool, behind: bool) -> (bool, bool) {
    let behind = yielded || behind;
    (behind, !behind)
}

/// What a status report sends to the system's Now Playing, and the hand-off it makes, which
/// `item_state` records. A host holds Now Playing only if it shows itself in the system's media
/// controls, as it said when it started: the track of a host that does not goes out as Rune's
/// own tracks do, and Rune's commands stay. A host that says that it does not only while it
/// plays the track, as when the track was handed over before the host said so as it started,
/// leaves the track to Rune's own Now Playing from then on, which publishes it as a new item, as
/// nothing of it has gone out.
fn now_playing_step(
    item_state: &mut ItemEventState,
    status: &PlayerStatus,
    item_changed: bool,
) -> (NowPlayingUpdate, Option<NowPlayingHandOff>) {
    let hosted = status.hosted_by.is_some() && status.host_shows_in_media_controls;
    // Unlike a host that lets go of its ending track, this one still plays the track.
    let left_to_rune = item_state.controls_yielded && !hosted && status.hosted_by.is_some();
    let (behind, update) = now_playing_update(
        item_state.controls_behind,
        NowPlayingReport {
            item_changed: item_changed || left_to_rune,
            metadata_found: item_state.metadata_found,
            hosted,
            playing: status.state == PlaybackState::Playing,
        },
    );
    item_state.controls_behind = behind;
    let (yielded, hand_off) = now_playing_hand_off(item_state.controls_yielded, hosted);
    item_state.controls_yielded = yielded;
    (update, hand_off)
}

/// Whether the media controls are to hear that a platform host now plays the current track, or
/// no longer does, whatever the host shows: once at each change, and only from the session's
/// event loop, as a re-show reports an older snapshot.
fn hosted_audio_change(item_state: &mut ItemEventState, status: &PlayerStatus) -> Option<bool> {
    let hosted = status.hosted_by.is_some();
    if item_state.re_show || hosted == item_state.audio_hosted {
        return None;
    }
    item_state.audio_hosted = hosted;
    Some(hosted)
}

/// How long a status report waits for a service to name the track playing.
const STATUS_METADATA_WAIT: Duration = Duration::from_secs(3);

struct ResolvedLibrary {
    library_id: Uuid,
    /// The library's files, which a service library does not have on this node.
    fsio: Option<Arc<FsIo>>,
    media_root: String,
    implementation: Implementation,
}

/// The semantic prior of the audio file at `path` of the playing library and the key that names
/// what it depends on (see `database::actions::semantic_prior`): the pure signal analysis (no
/// prior, an empty key) for a streamed or hosted track, a service library, a file the catalog does
/// not know, or any failure.
///
/// Kept in `cache` for the file: it is resolved again only when `refresh` is set (the item
/// changed, a controller attached or detached), never on every status report.
async fn resolve_file_prior(
    node: &Arc<NodeContext>,
    library: Option<&ResolvedLibrary>,
    cache: &mut prior_cache::PriorCache,
    path: Option<&Path>,
    refresh: bool,
) -> prior_cache::ResolvedPrior {
    let (Some(library), Some(path)) = (library, path) else {
        return prior_cache::ResolvedPrior::default();
    };
    if library.fsio.is_none() || path.as_os_str().is_empty() {
        return prior_cache::ResolvedPrior::default();
    }
    if let Some(kept) = cache.get(library.library_id, path, refresh, std::time::Instant::now()) {
        return kept.clone();
    }
    let (resolved, settled) = resolve_file_prior_uncached(node, library, path).await;
    // A failed query or a file the catalog does not know yet is a miss: the signal alone for a few
    // seconds, then looked up again, so a scan that ends meanwhile is found without an item change.
    if settled {
        cache.put(library.library_id, path, resolved.clone());
    } else {
        cache.put_miss(
            library.library_id,
            path,
            resolved.clone(),
            std::time::Instant::now(),
        );
    }
    resolved
}

/// The prior of the file and whether the catalog settled it: `false` for a failed query or a file
/// it does not have yet, which the cache keeps only for a short time.
async fn resolve_file_prior_uncached(
    node: &Arc<NodeContext>,
    library: &ResolvedLibrary,
    path: &Path,
) -> (prior_cache::ResolvedPrior, bool) {
    let none = prior_cache::ResolvedPrior::default;
    let Some(fsio) = &library.fsio else {
        return (none(), true);
    };
    use database::actions::file::get_file_by_path;
    use database::actions::semantic_prior::resolve_semantic_prior;
    use database::actions::semantic_tone::load_song_tone;
    let resolved = async {
        let pooled = node.library_pool.acquire(library.library_id).await?;
        let relative = path.strip_prefix(&library.media_root).unwrap_or(path);
        let Some(file) = get_file_by_path(&pooled.main_db, relative).await? else {
            return Ok::<_, anyhow::Error>(None);
        };
        let resolved = resolve_semantic_prior(&*pooled.main_db, fsio, &file, path).await?;
        // The prior read the row of the lab's tone already; only where it read none (no content
        // hash, the prior off) is there one more read, which a failure of leaves the prior as it
        // is.
        let (tone, tone_settled) = if resolved.tone_read {
            (resolved.song_tone.clone(), true)
        } else {
            match load_song_tone(&*pooled.main_db, file.id).await {
                Ok(tone) => (tone, true),
                // A failed read is no answer: the lookup comes again after the retry time.
                Err(error) => {
                    log::debug!("No Semantic Tone for {}: {error:#}", path.display());
                    (None, false)
                }
            }
        };
        Ok(Some((resolved, tone, tone_settled)))
    }
    .await;
    match resolved {
        Ok(Some((resolved, tone, tone_settled))) => {
            let settled = prior_cache::answer_settled(&resolved.prior_key, tone_settled);
            (
                prior_cache::ResolvedPrior {
                    prior: resolved.prior,
                    prior_key: resolved.prior_key,
                    tone: tone.map(Arc::new),
                },
                settled,
            )
        }
        Ok(None) => (none(), false),
        Err(error) => {
            log::debug!("No semantic prior for {}: {error:#}", path.display());
            (none(), false)
        }
    }
}

/// A playing track's cover that was not cached when the track started.
struct LateCover {
    item: PlayingItem,
    cover: String,
}

/// The library of a playing library track, and the track's metadata and cover. A service
/// library has no catalog library on this node, so its binding describes its tracks.
async fn playing_track_library(
    node: &Arc<NodeContext>,
    item: &PlayingItem,
    library_id: Uuid,
    track: &str,
    late_covers: Option<&mpsc::Sender<LateCover>>,
    late_names: Option<&Arc<Notify>>,
) -> Result<(
    ResolvedLibrary,
    Result<(PlayingItemMetadataSummary, Option<String>)>,
)> {
    let implementation = playback_implementation_for_item(node, library_id).await?;
    if let Implementation::Service(binding) = &implementation {
        let metadata = service_track_metadata(binding, item, track, late_covers, late_names).await;
        let library = ResolvedLibrary {
            library_id,
            fsio: None,
            media_root: String::new(),
            implementation,
        };
        return Ok((library, metadata));
    }
    let library = node.library_pool.acquire(library_id).await?;
    let metadata = implementation.item_metadata(item, true, &library).await;
    let library = ResolvedLibrary {
        library_id: library.library_id,
        fsio: Some(library.fsio.clone()),
        media_root: library.media_root.clone(),
        implementation,
    };
    Ok((library, metadata))
}

/// A service track's metadata, with its cover if the cover is already cached. Otherwise the
/// cover is fetched and sent to `late_covers` once it is cached.
///
/// A service that does not answer in time gives what its binding already holds, so a slow
/// service does not hold the status up. When the binding holds nothing, the track goes unnamed
/// for now, and `late_names` is told once the service has answered, so that the track is named
/// again from what the binding holds then.
async fn service_track_metadata(
    binding: &Arc<dyn ServiceBinding>,
    item: &PlayingItem,
    track: &str,
    late_covers: Option<&mpsc::Sender<LateCover>>,
    late_names: Option<&Arc<Notify>>,
) -> Result<(PlayingItemMetadataSummary, Option<String>)> {
    let mut lookup = {
        let binding = Arc::clone(binding);
        let track = track.to_owned();
        task::spawn(async move { binding.item_metadata(&track, true).await })
    };
    let (metadata, cover) = match timeout(STATUS_METADATA_WAIT, &mut lookup).await {
        Ok(answer) => answer.context("The lookup of the service track stopped")??,
        Err(_) => {
            if let Some(summary) = binding.cached_summary(track) {
                lookup.abort();
                (summary, None)
            } else {
                match late_names {
                    Some(late_names) => {
                        let binding = Arc::clone(binding);
                        let track = track.to_owned();
                        let late_names = Arc::clone(late_names);
                        task::spawn(async move {
                            // The track is named again only from what the binding holds by
                            // then, so a service that stays slow is not asked over and over.
                            if matches!(lookup.await, Ok(Ok(_)))
                                && binding.cached_summary(&track).is_some()
                            {
                                late_names.notify_one();
                            }
                        });
                    }
                    None => lookup.abort(),
                }
                anyhow::bail!("The service did not answer in time");
            }
        }
    };
    if cover.is_none()
        && let Some(late_covers) = late_covers
    {
        fetch_late_cover(binding, item, track, late_covers);
    }
    Ok((metadata, cover))
}

/// Fetches the cover of a service track whose status went out without it, and sends it to
/// `late_covers` once it is cached.
fn fetch_late_cover(
    binding: &Arc<dyn ServiceBinding>,
    item: &PlayingItem,
    track: &str,
    late_covers: &mpsc::Sender<LateCover>,
) {
    let binding = Arc::clone(binding);
    let item = item.clone();
    let track = track.to_owned();
    let late_covers = late_covers.clone();
    tokio::spawn(async move {
        match binding.cover_when_cached(&track).await {
            Ok(Some(cover)) => {
                let _ = late_covers.try_send(LateCover { item, cover });
            }
            Ok(None) => {}
            Err(error) => log::warn!("Could not fetch the playing service cover: {error:#}"),
        }
    });
}

/// Shows a cover that arrived after its track started, if that track is still the one playing
/// and has no cover yet. Returns whether it was shown, so that the status is reported again.
async fn show_late_cover(
    node: &Arc<NodeContext>,
    late: LateCover,
    item_state: &mut ItemEventState,
    controls: &Option<Arc<Mutex<MediaControlManager>>>,
) -> bool {
    if item_state.last_item.as_ref() != Some(&late.item) || item_state.cover.is_some() {
        return false;
    }
    item_state.cover = Some(late.cover);
    item_state.cached_fields = None;
    let (controls_behind, publish) =
        late_metadata_update(item_state.controls_yielded, item_state.controls_behind);
    item_state.controls_behind = controls_behind;
    if let Some(manager) = controls
        && publish
    {
        let _ = update_media_controls_metadata(
            manager.clone(),
            &item_state.metadata,
            item_state.cover.as_ref(),
        )
        .await;
    }
    playing_cover_changed(node, Some(&late.item), item_state.cover.as_deref());
    true
}

/// Names a library track that went out unnamed, now that its service has answered: from what the
/// binding that looked it up holds by now. The track keeps its place in playback, so it is not
/// started again, and its service is not asked again. A track whose library could not be had is
/// looked up again in full. `now_playing` says whether the caller reports what plays now.
/// Returns whether the track's status is to go out again, named or to be looked up.
async fn name_late_track(
    item_state: &mut ItemEventState,
    controls: &Option<Arc<Mutex<MediaControlManager>>>,
    now_playing: bool,
) -> bool {
    let Some(item) = item_state.last_item.clone() else {
        return false;
    };
    let PlayingItem::LibraryTrack { track, .. } = &item else {
        return false;
    };
    if item_state.metadata_found {
        return false;
    }
    let binding = match &item_state.library {
        Some(ResolvedLibrary {
            implementation: Implementation::Service(binding),
            ..
        }) => Arc::clone(binding),
        Some(_) => return false,
        None => {
            item_state.last_item = None;
            item_state.cached_fields = None;
            return true;
        }
    };
    let Some(metadata) = binding.cached_summary(track) else {
        return false;
    };
    item_state.metadata = metadata;
    item_state.metadata_found = true;
    item_state.cached_fields = None;
    item_state.now_playing_pending = now_playing && scrobbled_here(item_state.library.as_ref());
    if let Some(late_covers) = &item_state.late_covers {
        fetch_late_cover(&binding, &item, track, late_covers);
    }
    // While a host holds the system's Now Playing, the name goes out once it lets go.
    let (controls_behind, publish) =
        late_metadata_update(item_state.controls_yielded, item_state.controls_behind);
    item_state.controls_behind = controls_behind;
    if let Some(manager) = controls
        && publish
    {
        let _ = update_media_controls_metadata(
            manager.clone(),
            &item_state.metadata,
            item_state.cover.as_ref(),
        )
        .await;
    }
    true
}

/// Tells the node what this device's player plays now, before the report is made, so that the
/// visualizer and the volume control here do not wait for the metadata lookup when a platform
/// host takes over the track or lets go of it. Only the event loop does this: a re-show reports
/// an older snapshot, which must not land after a newer one.
fn note_local_track(node: &Arc<NodeContext>, status: &PlayerStatus) {
    if let Err(error) = node.note_local_track(
        status.path.as_deref(),
        status.path.is_some() || status.item.is_some(),
    ) {
        log::warn!("Could not publish what plays the track: {error:#}");
    }
}

/// Turns a player status into the GUI report. `now_playing` is `None` when only
/// re-showing the current state (e.g. after renderer control ends).
async fn handle_status_event(
    node: &Arc<NodeContext>,
    value: PlayerStatus,
    item_state: &mut ItemEventState,
    controls: &Option<Arc<Mutex<MediaControlManager>>>,
    now_playing: Option<(&StdMutex<Option<ScrobblingTrack>>, &Notify)>,
    broadcaster: &Arc<dyn Broadcaster>,
    session_id: &str,
) {
    // Ahead of the metadata lookup, which can take seconds: the host's player asks for what its
    // audio needs as it starts, such as the audio focus, which the media controls must not take
    // from it meanwhile.
    if let Some(hosted) = hosted_audio_change(item_state, &value)
        && let Some(manager) = controls
        && let Err(error) = manager.lock().await.set_hosted_audio(hosted)
    {
        log::warn!("Could not tell the media controls whether a host plays the track: {error:#}");
    }
    let item_changed = value.item != item_state.last_item;
    if item_changed {
        item_state.feed_prior_key = None;
        item_state.cached_fields = None;
        item_state.stream_audio = None;
        item_state.metadata = PlayingItemMetadataSummary::default();
        item_state.cover = None;
        item_state.library = None;
        item_state.now_playing_pending = false;
        item_state.track_started = false;
        item_state.metadata_found = false;
        if let Some(item) = &value.item {
            let result = match item {
                PlayingItem::LibraryTrack { library_id, track } => {
                    let late_covers = item_state.late_covers.as_ref();
                    let late_names = item_state.late_names.as_ref();
                    match playing_track_library(
                        node,
                        item,
                        *library_id,
                        track,
                        late_covers,
                        late_names,
                    )
                    .await
                    {
                        Ok((library, result)) => {
                            item_state.library = Some(library);
                            result
                        }
                        Err(error) => Err(error),
                    }
                }
                _ => item_metadata(node, item, true).await,
            };
            if let Ok((metadata, cover)) = result {
                item_state.metadata = metadata;
                item_state.cover = cover;
                item_state.metadata_found = true;
                item_state.now_playing_pending =
                    now_playing.is_some() && scrobbled_here(item_state.library.as_ref());
            }
        }
        playing_cover_changed(node, value.item.as_ref(), item_state.cover.as_deref());
        item_state.last_item = value.item.clone();
    }
    if value.state == PlaybackState::Playing
        && item_state.now_playing_pending
        && let Some(now_playing) = now_playing
    {
        item_state.now_playing_pending = false;
        let (slot, notify) = now_playing;
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(
            metadata_summary_to_scrobbling_track(&item_state.metadata, Some(SystemTime::now())),
        );
        notify.notify_one();
    }
    let (system_now_playing, hand_off) = now_playing_step(item_state, &value, item_changed);
    if let (Some(manager), Some(hand_off)) = (controls, hand_off)
        && !item_state.re_show
    {
        let mut manager = manager.lock().await;
        let handed = match hand_off {
            NowPlayingHandOff::YieldToHost => manager.yield_commands(),
            NowPlayingHandOff::Reclaim => manager.reclaim_commands(),
        };
        if let Err(error) = handed {
            log::warn!("Could not hand Now Playing over ({hand_off:?}): {error:#}");
        }
    }
    if let Some(manager) = controls
        && system_now_playing.metadata
    {
        let _ = update_media_controls_metadata(
            manager.clone(),
            &item_state.metadata,
            item_state.cover.as_ref(),
        )
        .await;
    }
    if value.state == PlaybackState::Playing && !item_state.track_started {
        let recording_allowed = node
            .session()
            .ok()
            .map_or(RecordingPolicy::Normal, |session| {
                session.recording_policy()
            })
            == RecordingPolicy::Normal;
        if recording_allowed {
            let start_time = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|time| u64::try_from(time.as_millis()).ok());
            if let (Some(start_time), Some(item), Some(library)) =
                (start_time, value.item.as_ref(), item_state.library.as_ref())
            {
                item_state.track_started = true;
                library.implementation.track_started(item, start_time).await;
            }
        }
    }
    let playing = value.state == PlaybackState::Playing;
    // The attached controllers are read once for this report: the local playback's prior, the
    // controller feed below and the stored count all decide from the same reading, so a
    // controller that attaches meanwhile is seen by the next report and never swallowed.
    let attached_controllers = node
        .session()
        .map_or(0, |session| session.attached_controller_count());
    let snapshot = prior_cache::ControllerSnapshot::new(
        attached_controllers,
        item_state.feed_controller_count,
        item_changed,
    );
    let controller_set_changed = snapshot.controller_set_changed;
    item_state.feed_controller_count = snapshot.attached;
    // A track a platform host plays has no file here, and its audio never reaches the player.
    let file_path = value.path.as_deref().filter(|path| !is_hosted_path(path));
    // A track the player streams has no file either: the player's download of it is analysed.
    let stream = playing_stream(item_state, &value, file_path);
    // This device is the source: its player gives the spectrum and the chart is analysed here,
    // whether or not an item is loaded.
    // The prior this report resolved for the file, which the controller feed below reuses.
    let mut file_resolved: Option<prior_cache::ResolvedPrior> = None;
    match &stream {
        Some((id, _)) => {
            let taken = node.visualizer().set_stream_playback(
                id.clone(),
                item_state.stream_audio.clone(),
                value.position,
                playing,
            );
            item_state.feed_prior_key = None;
            // A stream has no Semantic Tone row here; what a local song left must not stay. A
            // remote source owns the visualizer: the song it names is not cleared by this one.
            if taken {
                node.node_visualizer().set_song_info(None);
            }
        }
        None => {
            // Resolved once for the file; again for a new item or when the controllers change,
            // not on every progress report.
            let refresh = snapshot.refresh;
            if item_changed {
                // Whatever a feed analysis of the item before was doing is stale now.
                item_state.feed_generation.next();
            }
            let resolved = resolve_file_prior(
                node,
                item_state.library.as_ref(),
                &mut item_state.prior_cache,
                file_path,
                refresh,
            )
            .await;
            // What the lab shows of the song: after the playback names the song, so that a
            // reader that sees the new version finds the song it is of.
            let song_info = file_path.map(|path| crate::visualizer::LabSongInfo {
                song: path.display().to_string(),
                tone: resolved.tone.clone(),
                prior: crate::visualizer::LabPriorState::of(resolved.prior.as_ref()),
            });
            let taken = node.visualizer().set_playback_with_prior(
                file_path,
                value.position,
                playing,
                item_state
                    .library
                    .as_ref()
                    .and_then(|library| library.fsio.clone()),
                resolved.prior.clone(),
                resolved.prior_key.clone(),
            );
            file_resolved = Some(resolved);
            // A remote source owns the visualizer: the song it names is not this one.
            if taken {
                node.node_visualizer().set_song_info(song_info);
            }
        }
    }
    let refresh_ui_library =
        item_changed || !item_state.ui_library_resolved || item_state.cached_fields.is_none();
    let ui_library_id = if refresh_ui_library {
        let id = current_ui_library_id(node).await;
        item_state.ui_library_resolved = true;
        id
    } else {
        item_state.request_ui_library
    };
    if item_changed || ui_library_id != item_state.request_ui_library {
        item_state.request_ui_library = ui_library_id;
        item_state.cached_fields = None;
        item_state.request = match &value.item {
            Some(item) => playing_item_requests(from_ref(item), &node.library_pool, ui_library_id)
                .await
                .pop(),
            None => None,
        };
        // The UI hears what the item supports before the status that names it, so that it
        // never offers for a moment what the item cannot do.
        item_capabilities::send(node, item_state, broadcaster.as_ref());
    } else {
        item_capabilities::send_if_untold(node, item_state, broadcaster.as_ref());
    }
    let cached = item_state.cached_fields.get_or_insert_with(|| {
        let root = item_state
            .library
            .as_ref()
            .map(|library| library.media_root.clone())
            .unwrap_or_default();
        Box::new(CachedStatusFields {
            artist: Some(item_state.metadata.artist.clone()),
            album: Some(item_state.metadata.album.clone()),
            title: Some(item_state.metadata.title.clone()),
            duration: item_state.metadata.duration,
            item: value.item.as_ref().map(|item| item.to_string()),
            item_request: item_state.request.clone(),
            cover_art_path: item_state.cover.clone(),
            root,
        })
    });
    if let Some(manager) = controls
        && system_now_playing.progress
    {
        let (playback, buffering) = now_playing_playback(&value, item_state.metadata_found);
        let now = Instant::now();
        let skip_redundant = should_skip_media_controls_progress(
            item_state.last_controls_progress.as_ref(),
            item_changed,
            &playback,
            buffering,
            now,
        );
        if !skip_redundant {
            item_state.last_controls_progress = Some((playback.clone(), buffering, now));
            let _ = update_media_controls_progress(manager.clone(), playback, buffering).await;
        }
    }
    let suppress_progress_broadcast =
        !item_state.re_show && !node.is_ui_visible() && attached_controllers == 0;
    emit_status_from_cache_if_changed(
        &mut item_state.last_emitted_status,
        broadcaster.as_ref(),
        &value,
        cached,
        session_id,
        suppress_progress_broadcast,
    );

    if attached_controllers == 0 {
        item_state.feed_item = None;
        item_state.feed_prior_key = None;
    }
    // Only the chart of the download playing goes to controllers, and only while there are any:
    // the analysis of another stops, and so does its own when they go, though a chart analysed
    // stays for them to come back. The event loop alone decides that: a session shown again may
    // show an older report.
    let playing_download = stream
        .as_ref()
        .and_then(|(_, audio)| audio.as_ref())
        .map(WeakStreamAudio::id);
    follow_feed_download(
        &item_state.stream_feed_chart,
        item_state.re_show,
        &mut item_state.feed_chart_download,
        playing_download,
        attached_controllers > 0,
    );
    let feed_item = if attached_controllers > 0 {
        value.item.as_ref().and_then(playing_item_ref)
    } else {
        None
    };
    let feed_item_changed = feed_item
        .as_ref()
        .is_some_and(|item| item_state.feed_item.as_ref() != Some(item));
    // A prior that resolved to another key since the chart went out (a lookup that failed and
    // came right) makes that chart stale: it goes out again, and the analyses in flight for the
    // old prior stop.
    let prior_key_changed = file_resolved.as_ref().is_some_and(|resolved| {
        prior_cache::prior_key_changed(item_state.feed_prior_key.as_deref(), resolved)
    });
    // The chart of a streamed track goes to the controllers once the player's download of it is
    // whole, and again for another download of it (the track loaded again) or other controllers.
    if attached_controllers > 0
        && let Some(item) = &feed_item
        && let Some((id, Some(audio))) = &stream
        && let Some(step) = ask_feed_chart(
            &item_state.stream_feed_chart,
            item_state.re_show,
            &mut item_state.feed_chart_download,
            audio.id(),
            controller_set_changed,
            || kept_stream_chart(node, id),
            Arc::clone(broadcaster),
        )
    {
        send_stream_feed_chart(
            node,
            broadcaster,
            &item_state.stream_feed_chart,
            step,
            item.clone(),
            id.clone(),
            audio.clone(),
        );
    }
    if attached_controllers > 0
        && (item_changed || controller_set_changed || feed_item_changed || prior_key_changed)
        && let Some(item) = feed_item
        && let Some(path) = file_path
        && let Some(library) = &item_state.library
        && let Some(library_fsio) = &library.fsio
    {
        item_state.feed_item = Some(item.clone());
        if let Some(resolved) = &file_resolved {
            item_state.feed_prior_key = Some(resolved.prior_key.clone());
        }
        // A streamed track's path is empty: its chart goes to the controllers from the
        // player's download (above).
        if !path.as_os_str().is_empty() {
            // The playback above resolved it for this report: the same answer goes to the
            // controllers.
            let resolved = match file_resolved {
                Some(resolved) => resolved,
                None => {
                    resolve_file_prior(
                        node,
                        item_state.library.as_ref(),
                        &mut item_state.prior_cache,
                        Some(path),
                        false,
                    )
                    .await
                }
            };
            let prior = resolved.prior.clone();
            let source = visualizer::ChartSource::LocalFile {
                path: path.to_path_buf(),
                fsio: Some(Arc::clone(library_fsio)),
                prior: resolved.prior,
                prior_key: resolved.prior_key,
            };
            // This request makes the analyses still running (for an older prior) stale.
            let generation_now = item_state.feed_generation.next();
            let generation = item_state.feed_generation.clone();
            let chart = node.visualizer().cached_chart(&source).ok().flatten();
            if let Some(chart) = chart {
                generation.with_current(generation_now, || {
                    broadcaster.broadcast(&VisualizerFeedChart { item, chart })
                });
            } else {
                let fsio = Arc::clone(library_fsio);
                let path = path.to_path_buf();
                let item = item.clone();
                let broadcaster = Arc::clone(broadcaster);
                let weak_node = Arc::downgrade(node);
                tokio::spawn(async move {
                    let chart = task::spawn_blocking(move || {
                        visualizer::analyze_chart_file_with_prior(&fsio, &path, prior.as_ref())
                    })
                    .await;
                    let Ok(Ok(chart)) = chart else {
                        return;
                    };
                    // The generation check and the broadcast are one step: a newer request
                    // cannot slip in between and then be overwritten by this stale chart.
                    generation.with_current(generation_now, || {
                        if weak_node
                            .upgrade()
                            .and_then(|node| node.session().ok())
                            .is_some_and(|session| session.attached_controller_count() > 0)
                        {
                            broadcaster.broadcast(&VisualizerFeedChart { item, chart });
                        }
                    });
                });
            }
        }

        let current_path = item_state.cover.as_deref().map(PathBuf::from);
        let fsio = Arc::clone(library_fsio);
        let library_id = library.library_id;
        let node = Arc::clone(node);
        let item = value.item.as_ref().and_then(playing_item_ref);
        let broadcaster = Arc::clone(broadcaster);
        tokio::spawn(async move {
            let Some(item) = item else { return };
            let Ok(library) = node.library_pool.acquire(library_id).await else {
                return;
            };
            match feed_cover_bytes(
                fsio,
                Arc::clone(&library.main_db),
                Arc::clone(&library.recommend_db),
                current_path,
            )
            .await
            {
                Ok((playing, random))
                    if node
                        .session()
                        .is_ok_and(|session| session.attached_controller_count() > 0) =>
                {
                    broadcaster.broadcast(&VisualizerFeedCovers {
                        item,
                        playing,
                        random,
                    });
                }
                Ok(_) => {}
                Err(error) => {
                    log::warn!("Could not prepare visualizer covers for the feed: {error:#}")
                }
            }
        });
    }
}

/// The playback a status gives the system's Now Playing, which shows it against the metadata it
/// was last given. The state always goes, so that a pause or a stop shows at once, even when the
/// item's metadata is never found. The position of an item whose metadata was not found waits
/// until it is, as when a slow service names its track late: it would go out against the item
/// before. With it goes whether a platform host's track that plays does not move on yet, which
/// the media controls show as buffering where they show such a track.
fn now_playing_playback(status: &PlayerStatus, metadata_found: bool) -> (MediaPlayback, bool) {
    let progress = metadata_found.then_some(MediaPosition(status.position));
    let playback = match status.state {
        PlaybackState::Playing => MediaPlayback::Playing { progress },
        PlaybackState::Paused => MediaPlayback::Paused { progress },
        PlaybackState::Stopped => MediaPlayback::Stopped,
    };
    let buffering = status.state == PlaybackState::Playing && status.buffering;
    (playback, buffering)
}

#[cfg(target_os = "linux")]
fn mpris_duration(seconds: f64) -> Option<Duration> {
    // Souvlaki encodes mpris:length as signed microseconds.
    Duration::try_from_secs_f64(seconds)
        .ok()
        .filter(|duration| i64::try_from(duration.as_micros()).is_ok())
}

#[cfg(target_os = "linux")]
fn mpris_metadata(status: Option<&PlaybackStatus>) -> playback::MediaMetadata<'_> {
    use playback::{MediaMetadata, controller::get_default_cover_art_path};

    let Some(status) = status.filter(|status| status.item.is_some()) else {
        return MediaMetadata::default();
    };
    MediaMetadata {
        title: status.title.as_deref(),
        artist: status.artist.as_deref(),
        album: status.album.as_deref(),
        cover_url: status
            .cover_art_path
            .as_deref()
            .or_else(|| get_default_cover_art_path().to_str()),
        duration: mpris_duration(status.duration),
    }
}

#[cfg(target_os = "linux")]
async fn run_mpris(
    manager: Arc<Mutex<MediaControlManager>>,
    mut reports: watch::Receiver<Option<PlaybackStatus>>,
    cancel: CancellationToken,
) {
    use crate::messages::PlaybackState as ReportedState;

    let mut displayed = None;
    reports.mark_changed();
    let _ = cancel
        .run_until_cancelled(async {
            while reports.changed().await.is_ok() {
                let mut manager = manager.lock().await;
                let status = reports.borrow_and_update().clone();
                let metadata = mpris_metadata(status.as_ref());
                if metadata != mpris_metadata(displayed.as_ref())
                    && let Err(error) = manager.set_metadata(metadata)
                {
                    log::warn!("Failed to publish MPRIS metadata: {error:?}");
                    break;
                }
                let playback = status.as_ref().map_or(MediaPlayback::Stopped, |report| {
                    let progress = Duration::try_from_secs_f32(report.progress_seconds)
                        .ok()
                        .map(MediaPosition);
                    match report.state {
                        ReportedState::Playing => MediaPlayback::Playing { progress },
                        ReportedState::Paused => MediaPlayback::Paused { progress },
                        ReportedState::Stopped => MediaPlayback::Stopped,
                    }
                });
                if let Err(error) = manager.set_playback(playback, false) {
                    log::warn!("Failed to publish MPRIS playback: {error:?}");
                    break;
                }
                displayed = status;
            }
        })
        .await;
}

/// The streamed track the player reports, with its id for the visualizer and the player's
/// download of it, if the player has one: a track with an empty path is one the player streams.
/// Keeps the download in `item_state` as the visualizer is given it, one handle per download, and
/// clears it for anything else.
fn playing_stream(
    item_state: &mut ItemEventState,
    value: &PlayerStatus,
    file_path: Option<&Path>,
) -> Option<(String, Option<WeakStreamAudio>)> {
    let stream = streamed_item(value, file_path).and_then(|item| {
        let id = crate::visualizer::stream_id(item)?;
        let audio = item_state
            .stream_audios
            .as_ref()
            .and_then(|audios| audios.get(item));
        Some((id, audio))
    });
    let audio = stream.as_ref().and_then(|(_, audio)| audio.as_ref());
    item_state.stream_audio = match (audio, item_state.stream_audio.take()) {
        (Some(audio), Some(kept)) if kept.id() == audio.id() => Some(kept),
        (Some(audio), _) => Some(Arc::new(crate::visualizer::PlayerStreamAudio(
            audio.clone(),
        ))),
        (None, _) => None,
    };
    stream
}

/// Follows the download playing, `playing` (none: no download playing), whose chart goes to the
/// controllers while there are any (`controllers`), for a status state that `re_show`s or not and
/// has `asked` for the chart of a download. Only the event loop decides the download in hand: a
/// session shown again may show an older report. Without controllers its analysis stops, but a
/// chart already analysed is kept for controllers that come back to the same download. What the
/// state asked for is forgotten once another download plays or the controllers go.
fn follow_feed_download<W: FeedWaiter>(
    feed_chart: &StreamFeedChart<W>,
    re_show: bool,
    asked: &mut Option<u64>,
    playing: Option<u64>,
    controllers: bool,
) {
    if !re_show {
        feed_chart.keep_only(playing);
        if !controllers {
            feed_chart.cancel_analysis();
        }
    }
    if !controllers || *asked != playing {
        *asked = None;
    }
}

/// Asks for the chart of `download` to go to `waiter`, the broadcaster of a status state that
/// `re_show`s or not and has `asked` for the chart of a download: when it has not asked for this
/// download yet, or the controllers changed. Whether another state asked does not matter: the
/// chart goes to every broadcaster that asks, once analysed. `kept` is the chart the visualizer
/// kept of the track, looked up only for a download not yet in hand. Only the event loop takes
/// the chart from another download.
fn ask_feed_chart<W: FeedWaiter>(
    feed_chart: &StreamFeedChart<W>,
    re_show: bool,
    asked: &mut Option<u64>,
    download: u64,
    controller_set_changed: bool,
    kept: impl FnOnce() -> Option<Vec<u8>>,
    waiter: W,
) -> Option<FeedChartStep> {
    if !controller_set_changed && *asked == Some(download) {
        return None;
    }
    *asked = Some(download);
    let cached = if feed_chart.holds(download) {
        None
    } else {
        kept()
    };
    Some(feed_chart.step(download, cached, waiter, !re_show))
}

/// The chart the visualizer kept of the streamed track `id`, which it keeps when it stops.
fn kept_stream_chart(node: &NodeContext, id: &str) -> Option<Vec<u8>> {
    let source = visualizer::ChartSource::Stream {
        id: id.to_owned(),
        audio: None,
    };
    node.visualizer().cached_chart(&source).ok().flatten()
}

/// The item of `value` if the player streams it: its path is empty.
fn streamed_item<'a>(value: &'a PlayerStatus, file_path: Option<&Path>) -> Option<&'a PlayingItem> {
    let item = value.item.as_ref()?;
    file_path
        .is_some_and(|path| path.as_os_str().is_empty())
        .then_some(item)
}

/// Does what `step` says for the chart of the streamed track `item` (`id` to the visualizer) to go
/// to the controllers: send the chart it has to `broadcaster`, or analyse the player's download
/// `audio` once it is whole and send the chart to every broadcaster waiting for it then.
fn send_stream_feed_chart(
    node: &Arc<NodeContext>,
    broadcaster: &Arc<dyn Broadcaster>,
    feed_chart: &Arc<StreamFeedChart>,
    step: FeedChartStep,
    item: PlayingItemRef,
    id: String,
    audio: WeakStreamAudio,
) {
    let download = audio.id();
    let analysis = match step {
        FeedChartStep::Wait => return,
        FeedChartStep::Send(chart) => {
            broadcaster.broadcast(&VisualizerFeedChart { item, chart });
            return;
        }
        FeedChartStep::Analyse(analysis) => analysis,
    };
    let feed_chart = Arc::clone(feed_chart);
    let weak_node = Arc::downgrade(node);
    tokio::spawn(async move {
        let chart = crate::visualizer::analyze_stream_chart(audio, id, analysis.clone()).await;
        let waiting = feed_chart.finish(download, &analysis, chart.as_deref());
        let Some(chart) = chart else {
            return;
        };
        if waiting.is_empty()
            || !weak_node
                .upgrade()
                .and_then(|node| node.session().ok())
                .is_some_and(|session| session.attached_controller_count() > 0)
        {
            return;
        }
        for broadcaster in waiting {
            broadcaster.broadcast(&VisualizerFeedChart {
                item: item.clone(),
                chart: chart.clone(),
            });
        }
    });
}

fn playing_item_ref(item: &PlayingItem) -> Option<PlayingItemRef> {
    match item {
        PlayingItem::LibraryTrack { library_id, track } => Some(PlayingItemRef::LibraryTrack {
            library_id: library_id.to_string(),
            track: track.clone(),
        }),
        PlayingItem::IndependentFile(path) => {
            Some(PlayingItemRef::IndependentFile { path: path.clone() })
        }
        PlayingItem::Online(_, _) | PlayingItem::Unknown => None,
    }
}

async fn handle_playlist_event(
    node: &NodeContext,
    value: PlaylistStatus,
    broadcaster: &dyn Broadcaster,
    session_id: &str,
) {
    send_playlist(node, &value, broadcaster, session_id).await;
}

/// Whether Rune's own scrobblers hear of the track of `library`: not when the library's service
/// counts the plays of its tracks itself.
fn scrobbled_here(library: Option<&ResolvedLibrary>) -> bool {
    !matches!(
        library.map(|library| &library.implementation),
        Some(Implementation::Service(binding)) if binding.service().counts_its_own_plays()
    )
}

async fn handle_played_event(
    node: &NodeContext,
    played: PlayedThrough,
    item_state: &mut ItemEventState,
    scrobbler: &Arc<Mutex<dyn ScrobblingServiceManager>>,
    recording_policy: &Arc<AtomicU8>,
) {
    let PlayedThrough {
        item,
        listened,
        started_at,
    } = played;
    // Stats (media_file_stats.played_through) are dual-written atomically via
    // handle_track_ended_event -> database::actions::history::record_playback_event.
    // Gate scrobbling and remote service play reporting on RecordingPolicy::Normal so Incognito
    // skips all recording atomically.
    if decode_recording_policy(recording_policy.load(Ordering::Acquire)) == RecordingPolicy::Normal
    {
        if let Ok((metadata, _)) = item_metadata(node, &item, false).await {
            scrobbler.lock().await.scrobble_all(
                metadata_summary_to_scrobbling_track(&metadata, started_at),
                listened,
            );
        }
        let report = if item_state.last_item.as_ref() == Some(&item)
            && let Some(library) = item_state.library.as_ref()
        {
            library.implementation.track_played_through(&item).await;
            Ok(())
        } else {
            report_item_played_through(node, &item).await
        };
        if let Err(error) = report {
            log::warn!("Could not report library track completion: {error:#}");
        }
    }
    // The occurrence of the item ended, so the next one starts and reports anew: Repeat One
    // and adjacent entries of the same track report the item again without a change of item,
    // which the start flag and the pending now-playing report must not hold against it. The
    // completion above already consumed what the service stored for this start, so a status of
    // this occurrence still in flight after it cannot start again.
    item_state.track_started = false;
    item_state.now_playing_pending = true;
}

async fn resolve_history_target_library(
    node: &NodeContext,
    item: &PlayingItem,
) -> Option<(crate::library_pool::LibraryHandle, MediaSourceKind, String)> {
    match item {
        PlayingItem::LibraryTrack { library_id, track } => {
            let library = node.library_pool.acquire(*library_id).await.ok()?;
            if library.descriptor.protocol.service().is_some() {
                let track_key = canonical_track_key(
                    MediaSourceKind::Service,
                    &library_id.to_string(),
                    Some(track),
                );
                let target = first_open_local_library(node).await?;
                Some((target, MediaSourceKind::Service, track_key))
            } else {
                let track_key = canonical_track_key(MediaSourceKind::Local, track, None);
                Some((library, MediaSourceKind::Local, track_key))
            }
        }
        PlayingItem::IndependentFile(path) => {
            let target = first_open_local_library(node).await?;
            let track_key = canonical_track_key(MediaSourceKind::Independent, path, None);
            Some((target, MediaSourceKind::Independent, track_key))
        }
        PlayingItem::Online(url, _) => {
            let target = first_open_local_library(node).await?;
            let track_key = canonical_track_key(MediaSourceKind::Online, url, None);
            Some((target, MediaSourceKind::Online, track_key))
        }
        PlayingItem::Unknown => None,
    }
}

async fn first_open_local_library(
    node: &NodeContext,
) -> Option<crate::library_pool::LibraryHandle> {
    for id in node.library_pool.ui_library_ids().await {
        if let Ok(lib) = node.library_pool.acquire(id).await
            && lib.descriptor.protocol.service().is_none()
        {
            return Some(lib);
        }
    }
    None
}

async fn handle_track_ended_event(
    node: &NodeContext,
    ended: TrackEndedEvent,
    recording_policy: &Arc<AtomicU8>,
) {
    let policy = decode_recording_policy(recording_policy.load(Ordering::Acquire));
    if policy == RecordingPolicy::Incognito {
        return;
    }

    let Some((library, media_source_kind, track_key)) =
        resolve_history_target_library(node, &ended.item).await
    else {
        return;
    };

    let metadata = item_metadata(node, &ended.item, false)
        .await
        .map(|(meta, _)| meta)
        .unwrap_or_default();

    let listened_ms = i64::try_from(ended.listened.as_millis()).unwrap_or(i64::MAX);
    let track_duration_ms = if !ended.duration.is_zero() {
        i64::try_from(ended.duration.as_millis()).unwrap_or(i64::MAX)
    } else if metadata.duration.is_finite() && metadata.duration > 0.0 {
        (metadata.duration * 1000.0).round() as i64
    } else {
        0
    };

    let ended_at = Utc::now();
    let started_at = ended
        .started_at
        .map(DateTime::<Utc>::from)
        .unwrap_or_else(|| ended_at - chrono::Duration::milliseconds(listened_ms.max(0)));
    // A session can cross a daylight saving transition. History buckets
    // the play by its start, so the offset must describe the same instant.
    let local_tz_offset_min = started_at.with_timezone(&Local).offset().local_minus_utc() / 60;

    let origin = ended
        .origin
        .map(|o| HistoryPlaybackOrigin {
            context: PlaySourceContext::from_str_lossy(&o.context),
            entity_uuid: o.entity_uuid,
        })
        .unwrap_or_default();

    let store = library.library_sync.record_store();
    let device_id = store.author();
    let input = RecordPlayInput {
        event_uuid: None,
        media_source_kind,
        track_key,
        content_hash: None,
        device_id,
        started_at,
        ended_at,
        local_tz_offset_min,
        listened_ms,
        track_duration_ms,
        ended_naturally: ended.ended_naturally,
        origin,
        snap_title: metadata.title,
        snap_artist: metadata.artist,
        snap_album: metadata.album,
        ext_json: None,
        policy,
    };

    match record_playback_event(&library.main_db, &store, input).await {
        Ok(Some(_)) => notify_history_changed(node, &library),
        Ok(None) => {}
        Err(error) => log::warn!("Could not record playback history event: {error:#}"),
    }
}

/// A playback failure reaches the application log, and when no request answer already carried
/// it, also reaches the user as a typed request failure: nothing else reports a playback that
/// stops on its own. The first failure of a chain through broken tracks is reported, and its
/// continuations stay in the log, so a queue of broken tracks does not bury the user in reports.
async fn handle_log_event(node: &NodeContext, error: InternalLog, broadcaster: &dyn Broadcaster) {
    let detail = error.error.clone();
    if let Some(item) = &error.item {
        let _ = item_log(node, item, error.domain.clone(), detail.clone()).await;
    }
    if error.answered || error.chain_continuation {
        return;
    }
    let kind = match error.failure {
        Some(UnavailableReason::AccessRevoked | UnavailableReason::CredentialsRejected) => {
            RequestErrorKind::PermissionDenied
        }
        Some(UnavailableReason::TrackGone) => RequestErrorKind::NotFound,
        _ => RequestErrorKind::Unavailable,
    };
    broadcaster.broadcast(&RequestFailedResponse {
        request: "Playback".into(),
        call_id: None,
        kind,
        detail,
        cause: None,
    });
}

async fn handle_scrobbler_error(node: Option<Arc<NodeContext>>, error: ScrobblingError) {
    let detail = format_scrobbler_error(&error);
    log::warn!("{detail}");
    if let (Some(node), Some(library_id)) = (node, error.library_id.clone()) {
        if let Ok(library_id) = library_id.parse() {
            let domain = format!("scrobbler::{:?}::{:?}", error.action, error.service);
            let _ = library_log(&node, library_id, domain, detail).await;
        } else {
            log::warn!("Scrobbler error with invalid library context");
        }
    } else {
        log::warn!("Scrobbler error without catalog context");
    }
}

fn format_scrobbler_error(error: &ScrobblingError) -> String {
    format!(
        "Scrobbler {:?} for {} failed: {:#}",
        error.action, error.service, error.error
    )
}

fn handle_login_event(value: Vec<LoginStatus>, broadcaster: &dyn Broadcaster) {
    broadcaster.broadcast(&ScrobbleServiceStatusUpdated {
        services: value
            .into_iter()
            .map(|status| ScrobbleServiceStatus {
                service_id: status.service.to_string(),
                is_available: status.is_available,
                error: status.error_message,
            })
            .collect(),
    });
}

async fn item_metadata(
    node: &NodeContext,
    item: &PlayingItem,
    with_cover: bool,
) -> Result<(PlayingItemMetadataSummary, Option<String>)> {
    if matches!(item, PlayingItem::LibraryTrack { .. }) {
        return library_item_metadata(node, item, with_cover).await;
    }
    #[cfg(not(target_os = "android"))]
    let fsio = FsIo::new();
    #[cfg(target_os = "android")]
    let fsio = FsIo::new(Path::new(".rune/.android-fs.db"), "")?;
    dispatched_item_metadata(item, with_cover, &fsio, "", &MainDbConnection::default()).await
}

async fn item_log(
    node: &NodeContext,
    item: &PlayingItem,
    domain: String,
    detail: String,
) -> Result<()> {
    if let PlayingItem::LibraryTrack { library_id, .. } = item {
        library_log(node, *library_id, domain, detail).await?;
    }
    Ok(())
}

async fn library_log(
    node: &NodeContext,
    library_id: Uuid,
    domain: String,
    detail: String,
) -> Result<()> {
    let library = node.library_pool.acquire(library_id).await?;
    let tx = library.main_db.begin().await?;
    insert_log(&tx, LogLevel::Error, domain, detail).await?;
    tx.commit().await?;
    Ok(())
}

async fn send_playlist(
    node: &NodeContext,
    playlist: &PlaylistStatus,
    broadcaster: &dyn Broadcaster,
    session_id: &str,
) {
    let revision = playlist.revision;
    let mut independent_items = Vec::new();
    for entry in &playlist.items {
        let item = &entry.item;
        match item {
            PlayingItem::LibraryTrack { .. } => {}
            _ => independent_items.push(item.clone()),
        }
    }

    let dispatcher = PlayingItemActionDispatcher::new();
    let mut metadata = HashMap::<PlayingItem, PlayingItemMetadataSummary>::new();
    let mut uncached_library_items = Vec::new();
    for entry in &playlist.items {
        let PlayingItem::LibraryTrack { library_id, track } = &entry.item else {
            continue;
        };
        // A service library whose binding this device keeps names its rows from what the
        // binding holds, without a request each.
        if let Some(binding) = node.services.held(LibraryRecordId(*library_id)) {
            if let Some(summary) = binding.cached_summary(track) {
                metadata.insert(entry.item.clone(), summary);
            }
            continue;
        }
        uncached_library_items.push(entry.item.clone());
    }
    if !uncached_library_items.is_empty() {
        for (item, (summary, _)) in
            library_items_metadata(node, &uncached_library_items, false).await
        {
            metadata.insert(item, summary);
        }
    }

    if !independent_items.is_empty() {
        #[cfg(not(target_os = "android"))]
        let fsio_result = Ok::<_, anyhow::Error>(FsIo::new());
        #[cfg(target_os = "android")]
        let fsio_result = FsIo::new(Path::new(".rune/.android-fs.db"), "");
        let db = MainDbConnection::default();
        if let Ok(fsio) = fsio_result
            && let Ok(summaries) = dispatcher
                .get_metadata_summary(&fsio, &db, &independent_items)
                .await
        {
            metadata.extend(
                summaries
                    .into_iter()
                    .map(|summary| (summary.item.clone(), summary)),
            );
        }
    }

    let ui_library_id = current_ui_library_id(node).await;
    let queue_items = playlist
        .items
        .iter()
        .map(|entry| entry.item.clone())
        .collect::<Vec<_>>();
    let item_requests =
        playing_item_requests(&queue_items, &node.library_pool, ui_library_id).await;
    let items = playlist
        .items
        .iter()
        .zip(item_requests)
        .map(|(entry, item_request)| {
            let item = &entry.item;
            let summary = metadata.get(item);
            let unavailable = playlist
                .unavailable
                .get(item)
                .copied()
                .or_else(|| summary.is_none().then_some(UnavailableReason::Unreadable))
                .map(PlaylistUnavailableReason::from);
            let metadata = summary.cloned().unwrap_or_default();
            PlaylistItem {
                item: item_request,
                artist: metadata.artist,
                album: metadata.album,
                title: metadata.title,
                duration: metadata.duration,
                unavailable,
            }
        })
        .collect();
    broadcaster.broadcast(&PlaylistUpdate {
        items,
        session_id: session_id.to_string(),
        revision,
    });
}

fn format_status_from_cache(
    status: &PlayerStatus,
    cached: &CachedStatusFields,
    session_id: &str,
) -> PlaybackStatus {
    PlaybackStatus {
        session_id: session_id.to_string(),
        state: status.state.into(),
        progress_seconds: status.position.as_secs_f32(),
        progress_percentage: if cached.duration > 0.0 {
            status.position.as_secs_f32() / cached.duration as f32
        } else {
            0.0
        },
        artist: cached.artist.clone(),
        album: cached.album.clone(),
        title: cached.title.clone(),
        duration: cached.duration,
        index: status.index.map(|i| i as i32),
        item: cached.item.clone(),
        item_request: cached.item_request.clone(),
        playback_mode: status.playback_mode.into(),
        ready: status.ready,
        buffering: status.state == PlaybackState::Playing && status.buffering,
        cover_art_path: cached.cover_art_path.clone(),
        lib_path: cached.root.clone(),
    }
}

async fn current_ui_library_id(node: &NodeContext) -> Option<Uuid> {
    let params = node.current_ui().await.ok()?;
    params
        .ui_library
        .lock()
        .await
        .as_ref()
        .map(|library| library.library_id)
}

impl Drop for PlayerSession {
    fn drop(&mut self) {
        self.cancel.cancel();
        for task in self.tasks.get_mut().drain(..) {
            task.abort();
        }
    }
}

#[cfg(test)]
mod system_now_playing_tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;

    use playback::PlaybackMode;
    use playback::player::{PlaybackState, PlayerStatus, PlayingItem};

    #[cfg(target_os = "linux")]
    use super::mpris_duration;
    use super::{
        ItemEventState, NowPlayingHandOff, NowPlayingReport, NowPlayingUpdate, hosted_audio_change,
        late_metadata_update, now_playing_hand_off, now_playing_step, now_playing_update,
    };

    #[cfg(target_os = "linux")]
    #[test]
    fn mpris_duration_requires_signed_microseconds() {
        let too_long = Duration::from_secs(u64::MAX / 2).as_secs_f64();
        assert!(Duration::try_from_secs_f64(too_long).is_ok());
        assert_eq!(mpris_duration(too_long), None);
        assert_eq!(mpris_duration(3.5), Some(Duration::from_millis(3500)));
        assert_eq!(mpris_duration(-1.0), None);
        assert_eq!(mpris_duration(f64::NAN), None);
    }

    const METADATA_AND_PROGRESS: NowPlayingUpdate = NowPlayingUpdate {
        metadata: true,
        progress: true,
    };
    const PROGRESS: NowPlayingUpdate = NowPlayingUpdate {
        metadata: false,
        progress: true,
    };
    const NOTHING: NowPlayingUpdate = NowPlayingUpdate {
        metadata: false,
        progress: false,
    };

    fn report(
        item_changed: bool,
        metadata_found: bool,
        hosted: bool,
        playing: bool,
    ) -> NowPlayingReport {
        NowPlayingReport {
            item_changed,
            metadata_found,
            hosted,
            playing,
        }
    }

    /// The updates a run of reports sends, starting from a system that shows nothing of ours.
    fn updates(reports: &[NowPlayingReport]) -> Vec<NowPlayingUpdate> {
        let mut behind = false;
        reports
            .iter()
            .map(|report| {
                let (now_behind, update) = now_playing_update(behind, *report);
                behind = now_behind;
                update
            })
            .collect()
    }

    #[test]
    fn a_local_track_publishes_its_metadata_once_and_then_its_progress() {
        assert_eq!(
            updates(&[
                report(true, true, false, true),
                report(false, true, false, true)
            ]),
            [METADATA_AND_PROGRESS, PROGRESS]
        );
    }

    #[test]
    fn nothing_goes_out_while_hosted_and_the_ending_track_is_not_published_again() {
        assert_eq!(
            updates(&[
                // A local track plays, then the host takes over a hosted track.
                report(true, true, false, true),
                report(false, true, true, true),
                report(true, true, true, true),
                report(false, true, true, false),
                // The host lets go while its track still reports playing, then a local track
                // starts.
                report(false, true, false, true),
                report(true, true, false, true),
                report(false, true, false, true),
            ]),
            [
                METADATA_AND_PROGRESS,
                NOTHING,
                NOTHING,
                NOTHING,
                NOTHING,
                METADATA_AND_PROGRESS,
                PROGRESS,
            ]
        );
    }

    #[test]
    fn a_host_that_lets_go_of_a_paused_track_has_it_published_once() {
        assert_eq!(
            updates(&[
                report(true, true, true, true),
                report(false, true, false, false),
                report(false, true, false, false),
            ]),
            [NOTHING, METADATA_AND_PROGRESS, PROGRESS]
        );
    }

    /// The hand-offs that a run of reports of whether a host plays the track makes, starting
    /// from Rune holding Now Playing.
    fn hand_offs(hosted: &[bool]) -> Vec<Option<NowPlayingHandOff>> {
        let mut yielded = false;
        hosted
            .iter()
            .map(|hosted| {
                let (now_yielded, hand_off) = now_playing_hand_off(yielded, *hosted);
                yielded = now_yielded;
                hand_off
            })
            .collect()
    }

    #[test]
    fn rune_gives_now_playing_to_a_host_once_and_takes_it_back_once() {
        use NowPlayingHandOff::{Reclaim, YieldToHost};
        assert_eq!(
            hand_offs(&[false, true, true, true, false, false, true, false]),
            [
                None,
                Some(YieldToHost),
                None,
                None,
                Some(Reclaim),
                None,
                Some(YieldToHost),
                Some(Reclaim),
            ]
        );
    }

    #[test]
    fn a_late_cover_or_name_waits_while_a_host_holds_now_playing() {
        // Rune holds Now Playing and showed the track, so the cover goes out at once.
        assert_eq!(late_metadata_update(false, false), (false, true));
        // A host holds Now Playing: nothing goes out over what the host shows.
        assert_eq!(late_metadata_update(true, true), (true, false));
        assert_eq!(late_metadata_update(true, false), (true, false));
        // The host let go while its track still plays, which is not published again.
        assert_eq!(late_metadata_update(false, true), (true, false));

        // The cover then goes out with the metadata, once the host lets go of a paused track.
        let (behind, _) = late_metadata_update(true, true);
        let (_, update) = now_playing_update(behind, report(false, true, false, false));
        assert_eq!(update, METADATA_AND_PROGRESS);
    }

    #[test]
    fn metadata_that_was_not_found_is_never_published() {
        assert_eq!(
            updates(&[
                report(true, false, true, true),
                report(false, false, false, false),
                report(true, false, false, true),
            ]),
            [NOTHING, PROGRESS, PROGRESS]
        );
        // Nor later, when the next item has none either.
        assert_eq!(
            updates(&[
                report(true, true, true, true),
                report(true, false, false, true)
            ]),
            [NOTHING, PROGRESS]
        );
    }

    /// A status of `track`, which `host` plays if given, and of whether that host said it shows
    /// itself in the system's media controls.
    fn status(track: &str, host: Option<(&str, bool)>, state: PlaybackState) -> PlayerStatus {
        let item = PlayingItem::IndependentFile(track.to_owned());
        PlayerStatus {
            item: Some(item.clone()),
            index: Some(0),
            path: None,
            position: Duration::from_secs(1),
            state,
            playlist: Arc::from([item.into()]),
            unavailable: Arc::from([]),
            unavailable_reasons: Arc::new(HashMap::new()),
            playback_mode: PlaybackMode::Sequential,
            ready: true,
            volume: 1.0,
            hosted_by: host.map(|(host, _)| host.to_owned()),
            host_shows_in_media_controls: host.is_some_and(|(_, shows)| shows),
            buffering: false,
        }
    }

    /// What a run of statuses sends to the system's Now Playing and the hand-offs they make,
    /// each with whether its item is new, for items whose metadata was found.
    fn steps(
        item_state: &mut ItemEventState,
        statuses: &[(PlayerStatus, bool)],
    ) -> Vec<(NowPlayingUpdate, Option<NowPlayingHandOff>)> {
        item_state.metadata_found = true;
        statuses
            .iter()
            .map(|(status, item_changed)| now_playing_step(item_state, status, *item_changed))
            .collect()
    }

    #[test]
    fn a_host_that_does_not_show_itself_has_its_tracks_published_as_runes_own() {
        use PlaybackState::{Paused, Playing};
        let unshown = Some(("host", false));
        let mut item_state = ItemEventState::default();
        assert_eq!(
            steps(
                &mut item_state,
                &[
                    (status("local", None, Playing), true),
                    // The host takes over before its track is current, and then plays it.
                    (status("local", unshown, Playing), false),
                    (status("first", unshown, Playing), true),
                    (status("first", unshown, Playing), false),
                    // It moves on by itself, and pauses.
                    (status("second", unshown, Playing), true),
                    (status("second", unshown, Paused), false),
                    // A track of Rune's own follows.
                    (status("local", None, Playing), true),
                ]
            ),
            [
                (METADATA_AND_PROGRESS, None),
                (PROGRESS, None),
                (METADATA_AND_PROGRESS, None),
                (PROGRESS, None),
                (METADATA_AND_PROGRESS, None),
                (PROGRESS, None),
                (METADATA_AND_PROGRESS, None),
            ]
        );

        // A cover or a name that arrives late while the host plays goes out at once.
        steps(
            &mut item_state,
            &[(status("third", unshown, Playing), true)],
        );
        assert_eq!(
            late_metadata_update(item_state.controls_yielded, item_state.controls_behind),
            (false, true)
        );
    }

    #[test]
    fn a_host_that_shows_itself_holds_now_playing_while_it_plays() {
        use NowPlayingHandOff::{Reclaim, YieldToHost};
        use PlaybackState::Playing;
        let shown = Some(("host", true));
        let mut item_state = ItemEventState::default();
        assert_eq!(
            steps(
                &mut item_state,
                &[
                    (status("local", None, Playing), true),
                    (status("local", shown, Playing), false),
                    (status("first", shown, Playing), true),
                ]
            ),
            [
                (METADATA_AND_PROGRESS, None),
                (NOTHING, Some(YieldToHost)),
                (NOTHING, None),
            ]
        );
        assert_eq!(
            late_metadata_update(item_state.controls_yielded, item_state.controls_behind),
            (true, false)
        );
        assert_eq!(
            steps(&mut item_state, &[(status("local", None, Playing), true)]),
            [(METADATA_AND_PROGRESS, Some(Reclaim))]
        );
    }

    #[test]
    fn a_host_that_stops_showing_itself_mid_track_has_the_track_published_at_once() {
        use NowPlayingHandOff::{Reclaim, YieldToHost};
        use PlaybackState::Playing;
        // The track was handed over before the host started, so the host counts as showing
        // itself, until it says that it does not.
        let (shown, unshown) = (Some(("host", true)), Some(("host", false)));
        let mut item_state = ItemEventState::default();
        assert_eq!(
            steps(
                &mut item_state,
                &[
                    (status("first", shown, Playing), true),
                    (status("first", unshown, Playing), false),
                    (status("first", unshown, Playing), false),
                ]
            ),
            [
                (NOTHING, Some(YieldToHost)),
                (METADATA_AND_PROGRESS, Some(Reclaim)),
                (PROGRESS, None),
            ]
        );
        assert_eq!(
            late_metadata_update(item_state.controls_yielded, item_state.controls_behind),
            (false, true)
        );

        // A host that lets go of its ending track still has that track not published again.
        let mut item_state = ItemEventState::default();
        assert_eq!(
            steps(
                &mut item_state,
                &[
                    (status("first", shown, Playing), true),
                    (status("first", None, Playing), false),
                    (status("local", None, Playing), true),
                ]
            ),
            [
                (NOTHING, Some(YieldToHost)),
                (NOTHING, Some(Reclaim)),
                (METADATA_AND_PROGRESS, None),
            ]
        );
    }

    #[test]
    fn the_media_controls_hear_whenever_a_host_takes_the_track_or_lets_go() {
        use PlaybackState::Playing;
        let mut item_state = ItemEventState::default();
        let changes: Vec<_> = [
            None,
            Some(("host", false)),
            Some(("host", false)),
            None,
            Some(("host", true)),
            None,
            None,
        ]
        .into_iter()
        .map(|host| hosted_audio_change(&mut item_state, &status("track", host, Playing)))
        .collect();
        assert_eq!(
            changes,
            [
                None,
                Some(true),
                None,
                Some(false),
                Some(true),
                Some(false),
                None
            ]
        );

        // A re-show tells them nothing.
        let mut re_show = ItemEventState {
            re_show: true,
            ..ItemEventState::default()
        };
        assert_eq!(
            hosted_audio_change(
                &mut re_show,
                &status("track", Some(("host", false)), Playing)
            ),
            None
        );
    }
}

#[cfg(test)]
mod scrobbled_here_tests {
    use std::sync::Arc;

    use database::library_registry::ServiceKind;
    use database::playing_item::PlayingItemMetadataSummary;
    use playback::player::ServiceTarget;
    use uuid::Uuid;

    use super::{ResolvedLibrary, scrobbled_here};
    use crate::macros::{RequestSlots, RequestTranslator};
    use crate::request_owner::Implementation;
    use crate::service::{ServiceBinding, ServiceFuture};

    /// A binding of a library of the service that answers nothing.
    struct Bound(ServiceKind);

    impl RequestTranslator for Bound {}

    impl ServiceBinding for Bound {
        fn library_id(&self) -> Uuid {
            Uuid::nil()
        }

        fn slots(&self) -> RequestSlots {
            RequestSlots::unimplemented()
        }

        fn service(&self) -> ServiceKind {
            self.0
        }

        fn item_metadata<'a>(
            &'a self,
            _track: &'a str,
            _with_cover: bool,
        ) -> ServiceFuture<'a, (PlayingItemMetadataSummary, Option<String>)> {
            Box::pin(async { anyhow::bail!("no metadata") })
        }

        fn visualizer_covers<'a>(
            &'a self,
            _track: &'a str,
        ) -> ServiceFuture<'a, (Option<String>, Vec<String>)> {
            Box::pin(async { anyhow::bail!("no covers") })
        }

        fn playback_source<'a>(&'a self, _track: &'a str) -> ServiceFuture<'a, ServiceTarget> {
            Box::pin(async { anyhow::bail!("no playback") })
        }
    }

    fn resolved(implementation: Implementation) -> ResolvedLibrary {
        ResolvedLibrary {
            library_id: Uuid::nil(),
            fsio: None,
            media_root: String::new(),
            implementation,
        }
    }

    #[test]
    fn rune_scrobblers_leave_the_tracks_of_a_service_that_counts_its_plays_to_it() {
        let service = |kind| resolved(Implementation::Service(Arc::new(Bound(kind))));
        assert!(!scrobbled_here(Some(&service(ServiceKind::AppleMusic))));
        // A Subsonic track goes to Rune's scrobblers as before, and so does a local one.
        assert!(scrobbled_here(Some(&service(ServiceKind::Subsonic))));
        assert!(scrobbled_here(Some(&resolved(Implementation::Local))));
        assert!(scrobbled_here(None));
    }
}

#[cfg(test)]
mod scrobbler_error_tests {
    use anyhow::anyhow;
    use scrobbling::manager::{ActionType, ScrobblingError, ScrobblingService};

    use super::format_scrobbler_error;

    #[test]
    fn scrobbler_error_log_keeps_context_and_sanitized_cause() {
        let error = ScrobblingError {
            library_id: None,
            service: ScrobblingService::ListenBrainz,
            action: ActionType::Authenticate,
            error: anyhow!("token rejected: <redacted>; status=401"),
        };

        let detail = format_scrobbler_error(&error);

        assert!(detail.contains("Authenticate"));
        assert!(detail.contains("ListenBrainz"));
        assert!(detail.contains("token rejected"));
        assert!(detail.contains("status=401"));
        assert!(!detail.contains("secret-token-value"));
    }
}

#[cfg(test)]
mod test_access {
    use super::*;

    impl PlayerSession {
        pub(crate) fn persistence_write_count(&self) -> usize {
            self.persistence_writes.load(Ordering::Acquire)
        }

        pub(crate) async fn playback_owner_for_test(&self) -> Option<StoredPlaybackOwner> {
            self.state.lock().await.playback_owner.clone()
        }
    }
}

#[cfg(test)]
mod now_playing_tests;

#[cfg(test)]
mod stream_tests;

#[cfg(test)]
mod status_dedup_tests {
    use super::*;
    use crate::RinfRustSignal;
    use std::sync::atomic::AtomicUsize;

    struct CountingBroadcaster {
        count: AtomicUsize,
    }

    impl Broadcaster for CountingBroadcaster {
        fn broadcast(&self, _message: &dyn RinfRustSignal) {
            self.count.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn sample_status(
        state: crate::messages::PlaybackState,
        progress_seconds: f32,
    ) -> PlaybackStatus {
        PlaybackStatus {
            session_id: "session-1".into(),
            state,
            progress_seconds,
            progress_percentage: progress_seconds / 100.0,
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            title: Some("Title".into()),
            duration: 100.0,
            index: Some(0),
            item: Some("track-1".into()),
            item_request: None,
            playback_mode: crate::messages::PlaybackMode::Sequential,
            ready: true,
            buffering: false,
            cover_art_path: None,
            lib_path: String::new(),
        }
    }

    #[test]
    fn duplicate_paused_playback_status_is_suppressed() {
        let mut item_state = ItemEventState::default();
        let broadcaster = CountingBroadcaster {
            count: AtomicUsize::new(0),
        };

        assert!(emit_status_if_changed(
            &mut item_state,
            &broadcaster,
            sample_status(crate::messages::PlaybackState::Paused, 12.0),
        ));
        assert!(!emit_status_if_changed(
            &mut item_state,
            &broadcaster,
            sample_status(crate::messages::PlaybackState::Paused, 12.0),
        ));
        assert_eq!(broadcaster.count.load(Ordering::SeqCst), 1);

        // Changing position (e.g. seek while paused) or state emits again.
        assert!(emit_status_if_changed(
            &mut item_state,
            &broadcaster,
            sample_status(crate::messages::PlaybackState::Paused, 24.0),
        ));
        assert!(emit_status_if_changed(
            &mut item_state,
            &broadcaster,
            sample_status(crate::messages::PlaybackState::Playing, 24.0),
        ));
        assert_eq!(broadcaster.count.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn realtime_fft_watch_coalesces_pending_frames_to_latest() {
        let (fft_watch_tx, mut fft_watch_rx) = watch::channel::<Option<Vec<f32>>>(None);
        let _ = fft_watch_tx.send(Some(vec![0.1, 0.2]));
        let _ = fft_watch_tx.send(Some(vec![0.3, 0.4]));
        let _ = fft_watch_tx.send(Some(vec![0.9, 1.0]));

        fft_watch_rx.changed().await.unwrap();
        let latest = fft_watch_rx.borrow_and_update().clone().unwrap();
        assert_eq!(latest, vec![0.9, 1.0]);
        assert!(!fft_watch_rx.has_changed().unwrap());
    }

    #[test]
    fn cached_status_fields_preserve_metadata_and_update_progress() {
        let cached = CachedStatusFields {
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            title: Some("Title".into()),
            duration: 200.0,
            item: Some("item-1".into()),
            item_request: None,
            cover_art_path: Some("cover.png".into()),
            root: "/music".into(),
        };
        let status = PlayerStatus {
            item: Some(PlayingItem::IndependentFile("/music/song.flac".into())),
            index: Some(0),
            path: None,
            position: Duration::from_secs(50),
            state: PlaybackState::Playing,
            playlist: Arc::from(Vec::new()),
            unavailable: Arc::from(Vec::new()),
            unavailable_reasons: Arc::default(),
            playback_mode: PlaybackMode::Sequential,
            ready: true,
            volume: 1.0,
            hosted_by: None,
            host_shows_in_media_controls: false,
            buffering: false,
        };
        let formatted = format_status_from_cache(&status, &cached, "sess-1");
        assert_eq!(formatted.artist.as_deref(), Some("Artist"));
        assert_eq!(formatted.album.as_deref(), Some("Album"));
        assert_eq!(formatted.title.as_deref(), Some("Title"));
        assert_eq!(formatted.cover_art_path.as_deref(), Some("cover.png"));
        assert_eq!(formatted.lib_path, "/music");
        assert!((formatted.progress_seconds - 50.0).abs() < 1e-5);
        assert!((formatted.progress_percentage - 0.25).abs() < 1e-5);
    }

    #[test]
    fn background_visibility_gates_progress_ticks_but_passes_state_and_metadata_changes() {
        let broadcaster = CountingBroadcaster {
            count: AtomicUsize::new(0),
        };
        let mut cached = CachedStatusFields {
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            title: Some("Title".into()),
            duration: 100.0,
            item: Some("item-1".into()),
            item_request: None,
            cover_art_path: Some("cover.png".into()),
            root: "/music".into(),
        };
        let mut status = PlayerStatus {
            item: Some(PlayingItem::IndependentFile("/music/song.flac".into())),
            index: Some(0),
            path: None,
            position: Duration::from_secs(10),
            state: PlaybackState::Playing,
            playlist: Arc::from(Vec::new()),
            unavailable: Arc::from(Vec::new()),
            unavailable_reasons: Arc::default(),
            playback_mode: PlaybackMode::Sequential,
            ready: true,
            volume: 1.0,
            hosted_by: None,
            host_shows_in_media_controls: false,
            buffering: false,
        };
        let mut last_emitted = None;

        // First status always emits even if UI is hidden.
        assert!(emit_status_from_cache_if_changed(
            &mut last_emitted,
            &broadcaster,
            &status,
            &cached,
            "sess-1",
            true,
        ));
        assert_eq!(broadcaster.count.load(Ordering::SeqCst), 1);

        // Pure progress tick while hidden is suppressed, but cache still advances.
        status.position = Duration::from_secs(25);
        assert!(!emit_status_from_cache_if_changed(
            &mut last_emitted,
            &broadcaster,
            &status,
            &cached,
            "sess-1",
            true,
        ));
        assert_eq!(broadcaster.count.load(Ordering::SeqCst), 1);
        let prev = last_emitted.as_ref().unwrap();
        assert!((prev.progress_seconds - 25.0).abs() < 1e-5);
        assert!((prev.progress_percentage - 0.25).abs() < 1e-5);

        // Same progress tick with visible UI (or attached controller) emits.
        status.position = Duration::from_secs(30);
        assert!(emit_status_from_cache_if_changed(
            &mut last_emitted,
            &broadcaster,
            &status,
            &cached,
            "sess-1",
            false,
        ));
        assert_eq!(broadcaster.count.load(Ordering::SeqCst), 2);

        // State change while hidden always emits immediately.
        status.state = PlaybackState::Paused;
        status.position = Duration::from_secs(31);
        assert!(emit_status_from_cache_if_changed(
            &mut last_emitted,
            &broadcaster,
            &status,
            &cached,
            "sess-1",
            true,
        ));
        assert_eq!(broadcaster.count.load(Ordering::SeqCst), 3);

        // Metadata change while hidden always emits immediately.
        cached.title = Some("Title 2".into());
        assert!(emit_status_from_cache_if_changed(
            &mut last_emitted,
            &broadcaster,
            &status,
            &cached,
            "sess-1",
            true,
        ));
        assert_eq!(broadcaster.count.load(Ordering::SeqCst), 4);

        // Buffering flip while Playing wakes hidden UI immediately, and clears when Paused.
        status.state = PlaybackState::Playing;
        status.buffering = false;
        assert!(emit_status_from_cache_if_changed(
            &mut last_emitted,
            &broadcaster,
            &status,
            &cached,
            "sess-1",
            true,
        ));
        assert_eq!(broadcaster.count.load(Ordering::SeqCst), 5);
        assert!(!last_emitted.as_ref().unwrap().buffering);

        status.buffering = true;
        assert!(emit_status_from_cache_if_changed(
            &mut last_emitted,
            &broadcaster,
            &status,
            &cached,
            "sess-1",
            true,
        ));
        assert_eq!(broadcaster.count.load(Ordering::SeqCst), 6);
        assert!(last_emitted.as_ref().unwrap().buffering);

        // Repeated identical buffering status while hidden is suppressed.
        assert!(!emit_status_from_cache_if_changed(
            &mut last_emitted,
            &broadcaster,
            &status,
            &cached,
            "sess-1",
            true,
        ));
        assert_eq!(broadcaster.count.load(Ordering::SeqCst), 6);

        // playback_status_eq treats buffering difference as non-equal.
        let mut flipped = last_emitted.as_ref().unwrap().clone();
        flipped.buffering = false;
        assert!(!playback_status_eq(
            last_emitted.as_ref().unwrap(),
            &flipped
        ));

        // Transitioning to Paused gates reported buffering to false.
        status.state = PlaybackState::Paused;
        assert!(emit_status_from_cache_if_changed(
            &mut last_emitted,
            &broadcaster,
            &status,
            &cached,
            "sess-1",
            true,
        ));
        assert!(!last_emitted.as_ref().unwrap().buffering);
    }
}

#[cfg(test)]
mod lazy_fft_tests {
    use super::*;
    use crate::RinfRustSignal;
    use simple_channel::{SimpleChannel, SimpleReceiver};

    struct CapturingBroadcaster {
        frames: StdMutex<Vec<Vec<f32>>>,
        notified: Arc<Notify>,
    }

    impl Broadcaster for CapturingBroadcaster {
        fn broadcast(&self, message: &dyn RinfRustSignal) {
            if let Some(fft) = message.as_any().downcast_ref::<RealtimeFFT>() {
                self.frames
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(fft.value.clone());
                self.notified.notify_one();
            }
        }
    }

    #[tokio::test]
    async fn fft_subscription_is_lazy_idempotent_and_lossless() -> Result<()> {
        let (fft_tx, _): (simple_channel::SimpleSender<Vec<f32>>, _) = SimpleChannel::channel(16);
        let subscribe_calls = Arc::new(AtomicUsize::new(0));
        let (req_tx, mut req_rx) = mpsc::channel::<FftSubscriptionRequest>(16);
        let cancel = CancellationToken::new();
        let notified = Arc::new(Notify::new());
        let broadcaster = Arc::new(CapturingBroadcaster {
            frames: StdMutex::new(Vec::new()),
            notified: Arc::clone(&notified),
        });

        let task_tx = fft_tx.clone();
        let task_calls = Arc::clone(&subscribe_calls);
        let task_cancel = cancel.clone();
        let task_broadcaster: Arc<dyn Broadcaster> = broadcaster.clone();
        let loop_task = tokio::spawn(async move {
            let mut fft_rx: Option<SimpleReceiver<Vec<f32>>> = None;
            let mut fft_forwarder: Option<FftForwarder> = None;
            loop {
                tokio::select! {
                    biased;
                    _ = task_cancel.cancelled() => {
                        drop(fft_rx);
                        if let Some(forwarder) = fft_forwarder.take() {
                            forwarder.shutdown().await;
                        }
                        return;
                    }
                    Some(request) = req_rx.recv() => {
                        if request.enabled {
                            if fft_rx.is_none() {
                                task_calls.fetch_add(1, Ordering::SeqCst);
                                fft_rx = Some(task_tx.subscribe());
                                fft_forwarder = Some(FftForwarder::spawn(
                                    Arc::clone(&task_broadcaster),
                                    &task_cancel,
                                ));
                            }
                        } else {
                            fft_rx = None;
                            if let Some(forwarder) = fft_forwarder.take() {
                                forwarder.shutdown().await;
                            }
                        }
                        let _ = request.ack.send(());
                    }
                    res = async {
                        match fft_rx.as_ref() {
                            Some(receiver) => receiver.recv().await,
                            None => pending().await,
                        }
                    }, if fft_rx.is_some() => {
                        if let Ok(value) = res
                            && !value.is_empty()
                            && let Some(forwarder) = fft_forwarder.as_ref()
                        {
                            *forwarder.slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                Some(value);
                            forwarder.notify.notify_one();
                        }
                    }
                }
            }
        });

        let send_toggle = |enabled: bool| {
            let req_tx = req_tx.clone();
            async move {
                let (ack_tx, ack_rx) = oneshot::channel();
                req_tx
                    .send(FftSubscriptionRequest {
                        enabled,
                        ack: ack_tx,
                    })
                    .await
                    .context("send toggle failed")?;
                ack_rx.await.context("ack failed")?;
                Ok::<(), anyhow::Error>(())
            }
        };

        // Initially unsubscribed: zero receivers and zero subscribe calls.
        assert_eq!(subscribe_calls.load(Ordering::SeqCst), 0);
        assert!(!fft_tx.has_receivers());

        // Sending while unsubscribed does not deliver any frame.
        fft_tx.send(vec![0.1, 0.2]);
        tokio::task::yield_now().await;
        assert!(
            broadcaster
                .frames
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        );

        // Enable subscribes once; repeated enable is idempotent.
        send_toggle(true).await?;
        send_toggle(true).await?;
        assert_eq!(subscribe_calls.load(Ordering::SeqCst), 1);
        assert!(fft_tx.has_receivers());

        let expected_a = vec![0.25_f32, 0.5, 0.75, 1.0];
        fft_tx.send(expected_a.clone());
        timeout(Duration::from_secs(2), notified.notified()).await?;
        assert_eq!(
            broadcaster
                .frames
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_slice(),
            std::slice::from_ref(&expected_a)
        );

        // Disable immediately drops receiver so player subscriber check returns false.
        send_toggle(false).await?;
        send_toggle(false).await?;
        assert!(!fft_tx.has_receivers());
        fft_tx.send(vec![9.0, 9.0]);
        tokio::task::yield_now().await;
        assert_eq!(
            broadcaster
                .frames
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len(),
            1
        );

        // Re-enable re-subscribes and forwards exact frames again.
        send_toggle(true).await?;
        assert_eq!(subscribe_calls.load(Ordering::SeqCst), 2);
        assert!(fft_tx.has_receivers());

        let expected_b = vec![0.0_f32, 0.33, 0.66];
        fft_tx.send(expected_b.clone());
        timeout(Duration::from_secs(2), notified.notified()).await?;
        assert_eq!(
            broadcaster
                .frames
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_slice(),
            &[expected_a, expected_b]
        );

        // Session cancel cleans up active receiver and forwarder task.
        cancel.cancel();
        loop_task.await.context("loop task failed")?;
        assert!(!fft_tx.has_receivers());
        Ok(())
    }
}
