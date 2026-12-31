use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

/// A command for the platform host on this device, as the JSON of a `HostCommand`. Never sent to
/// other devices.
#[derive(Clone, Deserialize, Serialize, RustSignal)]
pub struct HostedPlayerCommand {
    pub payload: String,
}

/// What the platform host on this device reports, as the JSON of a `HostEvent`.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct HostedPlayerEvent {
    pub payload: String,
}

/// Whether the current track of this device's own player is played by a platform host, for the UI
/// here: the volume control stands for the system volume then, unless the host has a volume of
/// its own. It says how this device plays, so it goes to the UI of this device only. It is not
/// part of `PlayingItemCapabilities`, which tells every reader what may be done with the item. It
/// is `false` as soon as another player is current, as with a renderer or a service's own player,
/// whatever this device's player holds, and while this device's player has no track.
#[derive(Clone, Deserialize, Serialize, RustSignal)]
pub struct PlayerHostChanged {
    pub hosted: bool,
    /// Whether that host has a volume of its own, which the player's volume sets, as its
    /// `hostReady` said. The volume control stays Rune's own volume then. Never `true` without
    /// `hosted`.
    pub own_volume: bool,
}

crate::implement_rinf_rust_signal_trait!(PlayerHostChanged);

/// Whether the visuals follow the tracks that Apple Music plays on this device. It is about this
/// device only, so it is no request that another device could make.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct SetAppleMusicVisuals {
    pub enabled: bool,
    /// Whether the user just turned it on, so that the system asks for its permission now. What
    /// was saved must not bring up a question when Rune starts.
    pub ask_permission: bool,
}

/// How the visuals follow what Apple Music plays on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub enum AppleMusicVisualsState {
    /// The setting is off, or this device cannot do it.
    Off,
    /// No track of Apple Music plays, or its sound has not arrived yet.
    Waiting,
    Following,
    /// Nothing but silence came. The user may have denied the permission, which the system does
    /// not tell.
    NoSound,
    /// Apple Music plays, but not on this device.
    PlaysElsewhere,
    /// Another app plays Apple Music too, and nothing tells which sound is Rune's.
    AnotherAppPlays,
    /// The system refused. The log says why.
    Failed,
}

/// What became of [`SetAppleMusicVisuals`], for the settings here. Sent when it changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, RustSignal)]
pub struct AppleMusicVisualsChanged {
    /// Whether the setting has a use here: this system can do it, and Apple Music can play.
    pub available: bool,
    pub state: AppleMusicVisualsState,
}

crate::implement_rinf_rust_signal_trait!(AppleMusicVisualsChanged);
