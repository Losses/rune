use rinf::{DartSignal, RustSignal};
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

/// Queries capability and sign-in status of the resident desktop Apple Music host.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct DesktopAppleMusicStatusRequest {
    pub request_id: u64,
}

/// Capability and sign-in status returned by the resident desktop Apple Music host.
#[derive(Clone, Serialize, Deserialize, RustSignal)]
pub struct DesktopAppleMusicStatusResponse {
    pub request_id: u64,
    pub available: bool,
    pub can_authorize: bool,
    pub can_play: bool,
    pub authorized: bool,
    pub online: bool,
    pub failure_reason: Option<String>,
}

/// Requests silent (`interactive: false`) or interactive sign-in on the desktop host.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct DesktopAppleMusicAuthorizeRequest {
    pub request_id: u64,
    pub interactive: bool,
}

/// Outcome of a desktop Apple Music sign-in attempt.
#[derive(Clone, Serialize, Deserialize, RustSignal)]
pub struct DesktopAppleMusicAuthorizeResponse {
    pub request_id: u64,
    pub authorized: bool,
    pub user_token: Option<String>,
    pub developer_token: Option<String>,
    pub failure: Option<String>,
}

/// Reports that the hub rejected an Apple Music credential so the host checks/refreshes the
/// developer token before clearing the user token.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct DesktopAppleMusicCredentialRejectedRequest {
    pub request_id: u64,
    pub record_id: String,
}

/// Outcome of handling a rejected Apple Music credential on the desktop host.
#[derive(Clone, Serialize, Deserialize, RustSignal)]
pub struct DesktopAppleMusicCredentialRejectedResponse {
    pub request_id: u64,
    pub developer_token_refreshed: bool,
    pub user_token_cleared: bool,
}

/// Device-local notification emitted whenever desktop Apple Music auth, playback capability,
/// or reachability changes.
#[derive(Clone, Serialize, Deserialize, RustSignal)]
pub struct DesktopAppleMusicHostChanged {
    pub authorized: bool,
    pub can_play: bool,
    pub online: bool,
    pub access_lost: bool,
    pub network_back: bool,
}

crate::implement_rinf_rust_signal_trait!(DesktopAppleMusicHostChanged);
