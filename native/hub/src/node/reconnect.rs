use std::{
    iter::repeat,
    sync::{Arc, Weak},
    time::Duration,
};

use tokio::{
    task::JoinHandle,
    time::{Instant, sleep, sleep_until},
};
use tokio_util::sync::CancellationToken;

use super::{LibraryBinding, NodeContext, UiLibrary};
use crate::{
    backends::remote::{RemoteConnectError, RendererLink, RendererLinkUse},
    messages::{
        RefreshSessionRequest, RemoteConnectionLost, RemoteLibraryReconnected, RemoteLossKind,
        RendererAttachmentChanged,
    },
};

fn jitter_backoff(delay: Duration) -> Duration {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    let factor_permille = 800 + (hasher.finish() % 401);
    let nanos = (delay.as_nanos() * u128::from(factor_permille)) / 1000;
    Duration::from_nanos(nanos.min(u128::from(u64::MAX)) as u64)
}

#[derive(Clone)]
pub(crate) struct ReconnectConfig {
    pub delays: [Duration; 4],
    pub interval: Duration,
    pub deadline: Duration,
}

impl Default for ReconnectConfig {
    fn default() -> Self {
        Self {
            delays: [1, 2, 4, 8].map(Duration::from_secs),
            interval: Duration::from_secs(10),
            deadline: Duration::from_secs(120),
        }
    }
}

pub(super) struct ReconnectTask {
    pub alias: String,
    cancel: CancellationToken,
    handle: Option<JoinHandle<()>>,
}

impl ReconnectTask {
    pub(super) fn start(
        node: Weak<NodeContext>,
        fingerprint: String,
        alias: String,
        cancel: CancellationToken,
        config: ReconnectConfig,
        loss: (RemoteLossKind, String),
    ) -> Self {
        let task_cancel = cancel.clone();
        let handle = tokio::spawn(async move {
            let deadline = Instant::now() + config.deadline;
            let (connected, permanent_loss) = tokio::select! {
                biased;
                _ = task_cancel.cancelled() => return,
                _ = sleep_until(deadline) => (None, None),
                connected = async {
                    for delay in config.delays.into_iter().chain(repeat(config.interval)) {
                        sleep(jitter_backoff(delay)).await;
                        let Some(node) = node.upgrade() else { return (None, None); };
                        if !node.begin_reconnect_attempt(&fingerprint, &task_cancel) { return (None, None); }
                        match RendererLink::connect(node.clone(), &fingerprint, RendererLinkUse::Control).await {
                            Ok((link, _, alias)) => {
                                if !link.is_closed() { return (Some((link, alias)), None); }
                            }
                            Err(error @ RemoteConnectError::PeerNeedsUpdate { .. }) => {
                                return (None, Some(error.to_string()));
                            }
                            Err(error) => log::debug!("Remote library reconnect failed: {error}"),
                        }
                    }
                    (None, None)
                } => connected,
            };
            let loss = permanent_loss.map_or(loss, |detail| {
                (RemoteLossKind::ProtocolIncompatible, detail)
            });
            let restored = if let Some(node) = node.upgrade() {
                node.finish_reconnect(&fingerprint, connected, loss, &task_cancel)
                    .await
            } else {
                None
            };
            if let Some(link) = restored {
                if let Err(error) = link.call(&RefreshSessionRequest { call_id: None }).await {
                    log::warn!("Could not refresh reconnected session: {error:#}");
                }
                if let Some(node) = node.upgrade() {
                    crate::visualizer::resend_remote_spectrum(&node, &link).await;
                }
            }
        });
        Self {
            alias,
            cancel,
            handle: Some(handle),
        }
    }
}

impl Drop for ReconnectTask {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

impl NodeContext {
    fn begin_reconnect_attempt(&self, fingerprint: &str, cancel: &CancellationToken) -> bool {
        self.ui_library.lock().is_ok_and(|ui| {
            !cancel.is_cancelled()
                && matches!(
                    &*ui,
                    UiLibrary::Open(open)
                        if matches!(
                            &open.catalog,
                            LibraryBinding::RemotePeer {
                                fingerprint: current,
                                reconnect: Some(_),
                            } if current == fingerprint
                        )
                )
        })
    }

    async fn finish_reconnect(
        &self,
        fingerprint: &str,
        connected: Option<(RendererLink, String)>,
        loss: (RemoteLossKind, String),
        cancel: &CancellationToken,
    ) -> Option<Arc<RendererLink>> {
        let previous_player = self.current_player_snapshot().ok()?;
        let restored = {
            let Ok(mut ui) = self.ui_library.lock() else {
                return None;
            };
            let UiLibrary::Open(open) = &mut *ui else {
                return None;
            };
            let LibraryBinding::RemotePeer {
                fingerprint: current,
                reconnect,
            } = &mut open.catalog
            else {
                return None;
            };
            if current != fingerprint || cancel.is_cancelled() {
                return None;
            }
            let mut task = reconnect.take()?;
            // This task is completing itself; dropping its handle must not abort it.
            task.handle.take();
            if let Some((link, alias)) = connected {
                if let Err(error) = self.install_renderer_link(link, alias.clone()) {
                    log::warn!("Could not reinstall remote library: {error:#}");
                    None
                } else {
                    self.renderer_link()
                        .ok()
                        .flatten()
                        .map(|link| (link, alias))
                }
            } else {
                None
            }
        };
        let current_player = match self.current_player() {
            Ok(player) => player,
            Err(error) => {
                log::warn!("Could not resolve the player after renderer reconnect: {error:#}");
                return None;
            }
        };
        if let Err(error) = self
            .transition_current_player(previous_player, current_player)
            .await
        {
            log::warn!("Could not update current player after renderer reconnect: {error:#}");
        }
        if let Some((link, alias)) = restored {
            self.gui_broadcaster.broadcast(&RemoteLibraryReconnected {
                fingerprint: fingerprint.to_owned(),
                alias,
            });
            return Some(link);
        }
        self.gui_broadcaster.broadcast(&RemoteConnectionLost {
            kind: loss.0,
            detail: loss.1,
        });
        self.gui_broadcaster
            .broadcast(&RendererAttachmentChanged { renderer: None });
        None
    }
}
