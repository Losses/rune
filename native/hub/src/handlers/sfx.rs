use std::sync::Arc;

use anyhow::Result;
use rinf::RustSignal;
use tokio::sync::{Mutex, broadcast::error::RecvError};

use ::playback::sfx_player::{SfxClockState as PlaybackSfxClockState, SfxPlayer};

use crate::{
    Session, Signal,
    messages::*,
    utils::{GlobalParams, ParamsExtractor},
};

impl From<PlaybackSfxClockState> for SfxClockState {
    fn from(value: PlaybackSfxClockState) -> Self {
        match value {
            PlaybackSfxClockState::Started => Self::Started,
            PlaybackSfxClockState::Tick => Self::Tick,
            PlaybackSfxClockState::Completed => Self::Completed,
            PlaybackSfxClockState::Error => Self::Error,
        }
    }
}

impl ParamsExtractor for SfxPlayRequest {
    type Params = (Arc<Mutex<SfxPlayer>>,);

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        (Arc::clone(&all_params.sfx_player),)
    }
}

impl Signal for SfxPlayRequest {
    type Params = (Arc<Mutex<SfxPlayer>>,);
    type Response = ();

    async fn handle(
        &self,
        (sfx_player,): Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let clock_rx = {
            let player = sfx_player.lock().await;
            let rx = dart_signal.seq_id.map(|_| player.subscribe_clock());
            player.load_with_seq_id(dart_signal.path.clone().into(), dart_signal.seq_id);
            rx
        };
        if let (Some(seq_id), Some(mut clock_rx)) = (dart_signal.seq_id, clock_rx) {
            tokio::spawn(async move {
                loop {
                    match clock_rx.recv().await {
                        Ok(event) if event.seq_id == seq_id => {
                            let is_terminal = matches!(
                                event.state,
                                PlaybackSfxClockState::Completed | PlaybackSfxClockState::Error
                            );
                            SfxPlaybackClock {
                                seq_id: event.seq_id,
                                state: event.state.into(),
                                position_ms: event.position_ms,
                            }
                            .send_signal_to_dart();
                            if is_terminal {
                                break;
                            }
                        }
                        Ok(_) => continue,
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => break,
                    }
                }
            });
        }
        Ok(Some(()))
    }
}
