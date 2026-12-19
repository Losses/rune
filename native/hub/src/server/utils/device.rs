use std::path::Path;

use anyhow::Result;

use discovery::{
    capabilities::Capabilities,
    endpoint::DEFAULT_DEVICE_PORT,
    protocol_version::{PROTOCOL_VERSION, ProtocolVersion},
    utils::{DeviceInfo, DeviceType},
};
use serde::{Deserialize, Serialize};

use crate::server::{generate_or_load_certificates, get_or_generate_alias};

/// The version of the app, as the app's own manifest states it.
pub const APP_VERSION: &str = env!("RUNE_APP_VERSION");

/// How this process runs, which decides what kind of device it announces itself as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunMode {
    /// The app, on whatever platform it was built for.
    App,
    /// The headless server binary.
    Server,
}

impl RunMode {
    pub fn device_type(self) -> DeviceType {
        match self {
            Self::Server => DeviceType::Server,
            Self::App
                if cfg!(any(
                    target_os = "android",
                    target_os = "ios",
                    target_os = "tvos"
                )) =>
            {
                DeviceType::Mobile
            }
            Self::App => DeviceType::Desktop,
        }
    }
}

/// The model this build announces to other devices and registers with servers.
///
/// An Apple TV shares the `Mobile` device type with phones and tablets, so the model is what tells
/// a peer that it is a TV.
pub fn local_device_model() -> &'static str {
    if cfg!(target_os = "tvos") {
        "Apple TV"
    } else {
        "RuneAudio"
    }
}

/// The one place that describes this device to other devices, for announcements and for the
/// device information a peer fetches.
pub fn local_device_info(alias: String, fingerprint: String, mode: RunMode) -> DeviceInfo {
    DeviceInfo {
        alias,
        device_model: Some(local_device_model().to_owned()),
        version: APP_VERSION.to_owned(),
        device_type: Some(mode.device_type()),
        fingerprint,
        api_port: DEFAULT_DEVICE_PORT,
        protocol_version: Some(PROTOCOL_VERSION),
        capabilities: None,
    }
}

pub async fn load_device_info(config_path: &Path, mode: RunMode) -> Result<DeviceInfo> {
    let certificate_id = get_or_generate_alias(config_path).await?;
    let (fingerprint, _, _) = generate_or_load_certificates(config_path, &certificate_id).await?;

    Ok(local_device_info(certificate_id, fingerprint, mode))
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SanitizedDeviceInfo {
    pub alias: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_model: Option<String>,
    pub device_type: DeviceType,
    pub protocol_version: Option<ProtocolVersion>,
    pub capabilities: Option<Capabilities>,
}

#[cfg(test)]
mod tests {
    use super::{RunMode, local_device_info, local_device_model};

    #[test]
    fn announced_model_is_the_local_device_model() {
        for mode in [RunMode::App, RunMode::Server] {
            let info = local_device_info("alias".to_owned(), "fingerprint".to_owned(), mode);
            assert_eq!(info.device_model.as_deref(), Some(local_device_model()));
        }
    }
}
