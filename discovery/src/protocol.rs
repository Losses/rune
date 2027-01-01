//! A multicast-based device discovery service implementation.
//!
//! This module provides functionality for discovering devices on a local network using
//! IPv4 multicast. Devices can announce their presence and listen for announcements from
//! other devices. The service handles network interface management, socket configuration,
//! retry logic, and event broadcasting for device discovery and presence tracking.
//!
//! ## Features
//!
//! - **Multicast Discovery:** Utilizes IPv4 multicast for efficient device discovery within a local network.
//! - **Device Announcement:** Allows devices to broadcast their presence and information on the network.
//! - **Device Listening:** Enables services to listen for announcements from other devices on the network.
//! - **Interface Management:** Automatically selects and manages suitable network interfaces for multicast communication.
//! - **Socket Configuration:** Configures UDP sockets with necessary options for multicast, including reuse and loopback.
//! - **Retry Mechanism:** Implements a configurable retry policy with exponential backoff for robust socket initialization.
//! - **Device Tracking:** Maintains a registry of discovered devices, updating their status and last seen time.
//! - **Persistence (Optional):** Supports optional persistence of discovered device information across service restarts.
//! - **Graceful Shutdown:** Provides mechanisms for graceful shutdown of announcement and listening services.

use std::{
    borrow::Cow,
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4},
    path::Path,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use log::{debug, error, info};
use netdev::Interface;
use serde::{Deserialize, Serialize};
use serde_json::json;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::{net::UdpSocket, sync::Mutex, task::JoinHandle};
use tokio_util::sync::CancellationToken;

use crate::{
    persistent::PersistentDataManager,
    utils::{DeviceInfo, DeviceType},
};
use std::future;
use tokio::task;
use tokio::time as tokio_time;
use tokio::time::Instant;

/// Represents a discovered device on the network.
///
/// This struct encapsulates information about a device discovered through multicast announcements,
/// including its alias, model, type, unique fingerprint, last seen timestamp, and IP addresses.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredDevice {
    /// Human-readable name of the device, often user-configured.
    pub alias: String,
    /// Manufacturer's device model identifier, indicating the specific model.
    pub device_model: String,
    /// Type classification of the device, categorizing its functionality (e.g., Light, Sensor).
    pub device_type: DeviceType,
    /// Unique identifier for the device, typically a cryptographic hash for device identification.
    pub fingerprint: String,
    /// Last time the device was detected and its announcement was received (UTC timestamp).
    #[serde(with = "chrono::serde::ts_seconds")]
    pub last_seen: DateTime<Utc>,
    /// List of IP addresses from which the device's announcements have been observed.
    pub ips: Vec<IpAddr>,
    /// Advertised application port, absent in older saved observations.
    #[serde(default)]
    pub api_port: Option<u16>,
}

/// Multicast group address for device discovery.
///
/// Devices send announcements to this IPv4 multicast group address.
const MULTICAST_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);
/// Port number used for multicast communication in device discovery.
pub const MULTICAST_PORT: u16 = 57863;
/// Pre-built multicast socket address for sending announcements without formatting per tick.
const MULTICAST_ADDR: SocketAddr =
    SocketAddr::V4(SocketAddrV4::new(MULTICAST_GROUP, MULTICAST_PORT));
/// Receive buffer size for incoming discovery announcements (~200 B JSON, 4 KiB gives 20x headroom).
const MULTICAST_RECV_BUF_SIZE: usize = 4096;
/// Minimum interval between disk writes for unchanged device `last_seen` refreshes.
const LAST_SEEN_PERSIST_INTERVAL: Duration = Duration::from_secs(3600);

#[derive(Clone)]
struct MulticastSockets {
    listen: Vec<Arc<UdpSocket>>,
    send: Vec<Arc<UdpSocket>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DeviceList {
    devices: Vec<DiscoveredDevice>,
}

/// Manages the device discovery service, handling network communication and device tracking.
///
/// The `DiscoveryService` is responsible for initializing multicast sockets, sending device announcements,
/// listening for announcements from other devices, and maintaining a registry of discovered devices.
pub struct DiscoveryService {
    /// Lazily initialized multicast sockets, wrapped in a Mutex for thread-safe access.
    /// Only a successful initialization is cached; a failure is returned to the caller so a
    /// later attempt can try the available interfaces again.
    sockets_init: Mutex<Option<MulticastSockets>>,
    /// Optional persistence layer for storing and retrieving discovered device information.
    store: Option<Arc<PersistentDataManager<DeviceList>>>,
    /// List of active listener tasks, managed to allow for graceful shutdown.
    listeners: Mutex<Vec<JoinHandle<()>>>,
    /// Policy defining retry behavior for network operations like socket initialization.
    retry_policy: RetryPolicy,
    /// A map storing detailed information about all discovered devices, indexed by fingerprint.
    device_states: Arc<DashMap<String, DiscoveredDevice>>,
    /// Monotonic timestamp of the last disk persistence per device fingerprint.
    last_persisted: Arc<DashMap<String, Instant>>,

    announcements: Mutex<Option<AnnouncementTask>>,
    /// Cancellation token for controlling the lifecycle of device listening tasks.
    listening_cancel_token: Mutex<Option<CancellationToken>>,
    /// Whether IPv4 multicast loopback is enabled on discovery sockets.
    /// Defaults to `false` in production so a node does not wake itself on its own
    /// announcements; tests that require local loopback can opt in via `with_multicast_loop`.
    multicast_loop: bool,
}

struct AnnouncementTask {
    cancel: CancellationToken,
    handle: JoinHandle<()>,
    deadline: Option<tokio_time::Instant>,
    announcement: Arc<tokio::sync::RwLock<Arc<[u8]>>>,
}

impl AnnouncementTask {
    fn is_active(&self) -> bool {
        !self.handle.is_finished()
            && self
                .deadline
                .is_none_or(|deadline| deadline > Instant::now())
    }

    async fn stop(self) {
        self.cancel.cancel();
        if let Err(error) = self.handle.await {
            error!("Announcement task failed: {error}");
        }
    }
}

/// An announcement operation is already active.
#[derive(Debug, thiserror::Error)]
#[error("Announcements already running")]
pub struct AnnouncementsAlreadyRunning {
    /// Whether the existing task has no expiration deadline.
    pub indefinite: bool,
}

/// No multicast-capable IPv4 interface was available for socket initialization.
#[derive(Debug, thiserror::Error)]
#[error("No valid multicast interfaces found")]
pub struct NoMulticastInterfacesError;

/// Returns `true` when `error` indicates no valid multicast interface is available
/// (for example, when the device is offline or has no multicast-capable IPv4 interface).
pub fn is_no_multicast_interface_error(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.is::<NoMulticastInterfacesError>())
}

/// Resolves the list of `(interface_name, ipv4_addr)` pairs to join multicast on.
/// When discovery returns no interfaces and `allow_unspecified_fallback` is `true`
/// (used on Android where SELinux restricts `NETLINK_ROUTE` interface enumeration),
/// falls back to `Ipv4Addr::UNSPECIFIED` so the kernel selects the default interface.
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn resolve_multicast_interfaces(
    discovered: Vec<(String, Ipv4Addr)>,
    allow_unspecified_fallback: bool,
) -> Vec<(String, Ipv4Addr)> {
    if discovered.is_empty() && allow_unspecified_fallback {
        vec![("unspecified".to_owned(), Ipv4Addr::UNSPECIFIED)]
    } else {
        discovered
    }
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
#[derive(Debug, thiserror::Error)]
#[error("{error}: {cause}")]
struct NoMulticastInterfacesWithCause {
    #[source]
    error: NoMulticastInterfacesError,
    cause: anyhow::Error,
}

/// Preserves [`NoMulticastInterfacesError`] in the error chain when the Android
/// unspecified-interface fallback fails so callers can classify it as offline while
/// retaining the underlying OS error for diagnostics.
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn wrap_multicast_init_failure(
    used_unspecified_fallback: bool,
    last_error: Option<anyhow::Error>,
) -> anyhow::Error {
    match last_error {
        Some(cause) if used_unspecified_fallback => {
            anyhow::Error::new(NoMulticastInterfacesWithCause {
                error: NoMulticastInterfacesError,
                cause,
            })
        }
        Some(error) => error,
        None => anyhow::Error::new(NoMulticastInterfacesError),
    }
}

/// Configuration for defining the retry behavior of network operations.
///
/// The `RetryPolicy` allows customization of the maximum number of retry attempts and the initial backoff duration
/// for operations like socket initialization, providing resilience to transient network issues.
#[derive(Clone)]
pub struct RetryPolicy {
    /// Maximum number of retry attempts before giving up on an operation.
    max_retries: usize,
    /// Initial delay between retry attempts, used as the base for exponential backoff.
    initial_backoff: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            // Default maximum retry attempts is set to 3.
            max_retries: 3,
            // Default initial backoff duration is 1 second.
            initial_backoff: Duration::from_secs(1),
        }
    }
}

/// Returns `true` for common virtual/container bridge interface names that should be
/// skipped for LAN multicast discovery when physical/overlay interfaces are available.
fn is_virtual_bridge_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("docker")
        || lower.starts_with("veth")
        || lower.starts_with("br-")
        || lower.starts_with("virbr")
}

/// Retrieves a list of network interfaces that are suitable for multicast communication.
///
/// This function filters all available network interfaces to those that are up and multicast-enabled,
/// preferring non-loopback, non-virtual-bridge interfaces and falling back if filtering would leave
/// no IPv4-capable interfaces.
fn get_multicast_interfaces() -> Vec<Interface> {
    let all: Vec<Interface> = netdev::get_interfaces()
        .into_iter()
        .filter(|iface| iface.is_up() && iface.is_multicast())
        .collect();
    let has_preferred = all.iter().any(|iface| {
        !iface.is_loopback() && !is_virtual_bridge_interface(&iface.name) && !iface.ipv4.is_empty()
    });
    if has_preferred {
        all.into_iter()
            .filter(|iface| !iface.is_loopback() && !is_virtual_bridge_interface(&iface.name))
            .collect()
    } else {
        all
    }
}

/// The announcement a device multicasts to describe itself to its neighbours.
pub fn announcement_message(device_info: &DeviceInfo) -> serde_json::Value {
    json!({
        "alias": device_info.alias,
        "version": device_info.version,
        "deviceModel": device_info.device_model,
        "deviceType": device_info.device_type,
        "fingerprint": device_info.fingerprint,
        "api_port": device_info.api_port,
        "announce": true
    })
}

impl DiscoveryService {
    /// Creates a new `DiscoveryService` instance, with persistence enabled.
    ///
    /// This constructor initializes the discovery service, setting up internal state and optionally loading
    /// previously discovered devices from persistent storage.
    ///
    /// # Arguments
    /// * `path` -  Path to the directory where device discovery data will be persisted.
    ///   If persistence is not required, use [`DiscoveryService::new_without_store`].
    ///
    /// # Returns
    /// `Result<Self>` - A `Result` containing the new `DiscoveryService` instance, or an error if initialization fails.
    pub async fn with_store<P: AsRef<Path>>(path: P) -> Result<Self> {
        let storage_path = path.as_ref().join(".discovered");

        let store = Some(Arc::new(PersistentDataManager::new(storage_path)?));
        let result = Self {
            sockets_init: Mutex::new(None),
            store,
            listeners: Mutex::new(Vec::new()),
            retry_policy: RetryPolicy::default(),
            device_states: Arc::new(DashMap::new()),
            last_persisted: Arc::new(DashMap::new()),

            announcements: Mutex::new(None),
            listening_cancel_token: Mutex::new(None),
            multicast_loop: false,
        };

        match result.initialize().await {
            Ok(_) => info!("Discovery service initialized"),
            Err(e) => error!("Failed to initialize discovery service: {e}"),
        };

        Ok(result)
    }

    /// Creates a new `DiscoveryService` instance without persistent storage.
    ///
    /// This constructor creates a `DiscoveryService` that operates in memory, without saving or loading
    /// discovered device information to disk. This is suitable for ephemeral discovery scenarios.
    ///
    /// # Returns
    /// `Self` - A new `DiscoveryService` instance without persistence.
    pub fn without_store() -> Self {
        let result = Self {
            sockets_init: Mutex::new(None),
            store: None,
            listeners: Mutex::new(Vec::new()),
            retry_policy: RetryPolicy::default(),
            device_states: Arc::new(DashMap::new()),
            last_persisted: Arc::new(DashMap::new()),

            announcements: Mutex::new(None),
            listening_cancel_token: Mutex::new(None),
            multicast_loop: false,
        };
        info!("Discovery service initialized without store");
        result
    }

    /// Configures whether IPv4 multicast loopback is enabled when sockets are initialized.
    pub fn with_multicast_loop(mut self, enabled: bool) -> Self {
        self.multicast_loop = enabled;
        self
    }

    /// Returns whether IPv4 multicast loopback is enabled for this service.
    pub fn multicast_loop(&self) -> bool {
        self.multicast_loop
    }

    /// Initializes the discovery service by loading device states from persistent storage, if enabled.
    ///
    /// If a persistent store is configured, this method attempts to read previously discovered devices from storage
    /// and populate the internal device state map. This ensures that known devices are tracked across service restarts.
    async fn initialize(&self) -> Result<()> {
        if let Some(store) = &self.store {
            let devices = store.read().await.clone().devices.into_iter();
            for device in devices {
                self.device_states
                    .insert(device.fingerprint.clone(), device);
            }
        }

        Ok(())
    }

    /// Configures the retry policy for network operations performed by the discovery service.
    ///
    /// This method allows setting a custom retry policy, which dictates the number of retries and the backoff strategy
    /// for operations such as socket initialization. This can be useful to adjust the service's resilience to network issues.
    ///
    /// # Arguments
    /// * `policy` - The `RetryPolicy` configuration to apply to the discovery service.
    ///
    /// # Returns
    /// `Self` - Returns the `DiscoveryService` instance with the updated retry policy, allowing for method chaining.
    pub fn with_retry_policy(mut self, policy: RetryPolicy) -> Self {
        self.retry_policy = policy;
        self
    }

    /// Retrieves multicast sockets, initializing them if necessary with retry logic.
    ///
    /// This method ensures that multicast sockets are initialized and available for communication. It uses a retry mechanism
    /// defined by the service's `retry_policy` to handle potential socket initialization failures. A successful initialization
    /// is reused for subsequent calls. A failed initialization is not cached, so a later call tries the available interfaces
    /// again instead of returning the previous error.
    ///
    /// # Returns
    /// `Result<Arc<Vec<Arc<UdpSocket>>>>` - A `Result` containing a vector of `Arc<UdpSocket>` representing the initialized multicast sockets,
    ///                                     or an error if socket initialization fails after all retry attempts.
    async fn get_sockets_with_retry(&self) -> Result<MulticastSockets> {
        let mut lock = self.sockets_init.lock().await;

        if let Some(sockets) = &*lock {
            return Ok(sockets.clone());
        }

        let mut retries = self.retry_policy.max_retries;
        let mut backoff = self.retry_policy.initial_backoff;
        let mut last_error = None;

        // Retry loop with exponential backoff
        while retries > 0 {
            match Self::try_init_sockets(self.multicast_loop).await {
                Ok(sockets) => {
                    *lock = Some(sockets.clone());
                    return Ok(sockets);
                }
                Err(e) => {
                    last_error = Some(e);
                    retries -= 1;
                    if retries > 0 {
                        tokio_time::sleep(backoff).await;
                        backoff *= 2;
                    }
                }
            }
        }

        Err(last_error.unwrap_or_else(|| anyhow!("Socket initialization failed")))
    }

    /// Attempts to initialize multicast sockets on all suitable network interfaces.
    ///
    /// On non-Windows platforms, inbound listening is consolidated onto a single UDP socket
    /// bound to `0.0.0.0:MULTICAST_PORT` that joins the multicast group on every eligible
    /// interface, while outbound announcements use dedicated ephemeral-port sockets per interface.
    /// On Windows, per-interface sockets are preserved for compatibility with Windows multicast binding.
    #[cfg(not(target_os = "windows"))]
    async fn try_init_sockets(multicast_loop: bool) -> Result<MulticastSockets> {
        let discovered: Vec<(String, Ipv4Addr)> = get_multicast_interfaces()
            .into_iter()
            .flat_map(|iface| {
                let name = iface.name;
                iface
                    .ipv4
                    .into_iter()
                    .map(move |ipv4_net| (name.clone(), ipv4_net.addr()))
            })
            .collect();
        let used_unspecified_fallback = discovered.is_empty() && cfg!(target_os = "android");
        let interfaces = resolve_multicast_interfaces(discovered, cfg!(target_os = "android"));

        if interfaces.is_empty() {
            return Err(anyhow::Error::new(NoMulticastInterfacesError));
        }

        let init_result = task::spawn_blocking(move || {
            let listen_socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
            listen_socket.set_nonblocking(true)?;

            let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), MULTICAST_PORT);
            listen_socket.set_reuse_address(true)?;
            listen_socket.set_reuse_port(true)?;
            listen_socket.bind(&bind_addr.into())?;
            listen_socket.set_multicast_loop_v4(multicast_loop)?;

            let mut send_sockets = Vec::new();
            let mut last_error = None;

            for (iface_name, interface_ip) in interfaces {
                if let Err(error) = listen_socket.join_multicast_v4(&MULTICAST_GROUP, &interface_ip)
                {
                    debug!("Skipping multicast interface {iface_name} ({interface_ip}): {error}");
                    last_error = Some(anyhow::Error::from(error));
                    continue;
                }

                let send_socket = (|| -> Result<Socket> {
                    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
                    socket.set_nonblocking(true)?;
                    let ephemeral = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
                    socket.bind(&ephemeral.into())?;
                    socket.set_multicast_ttl_v4(255)?;
                    socket.set_multicast_loop_v4(multicast_loop)?;
                    socket.set_multicast_if_v4(&interface_ip)?;
                    Ok(socket)
                })();

                match send_socket {
                    Ok(socket) => send_sockets.push(socket),
                    Err(error) => {
                        debug!(
                            "Skipping multicast send socket for {iface_name} ({interface_ip}): {error}"
                        );
                        last_error = Some(error);
                    }
                }
            }

            if send_sockets.is_empty() {
                return Err(wrap_multicast_init_failure(
                    used_unspecified_fallback,
                    last_error,
                ));
            }

            Ok((listen_socket, send_sockets))
        })
        .await??;

        let (listen_socket, send_sockets) = init_result;
        let tokio_listen = UdpSocket::from_std(listen_socket.into())
            .context("Failed to convert listener socket to tokio socket")?;

        let mut send = Vec::with_capacity(send_sockets.len());
        for socket in send_sockets {
            let tokio_socket = UdpSocket::from_std(socket.into())
                .context("Failed to convert send socket to tokio socket")?;
            send.push(Arc::new(tokio_socket));
        }

        Ok(MulticastSockets {
            listen: vec![Arc::new(tokio_listen)],
            send,
        })
    }

    #[cfg(target_os = "windows")]
    async fn try_init_sockets(multicast_loop: bool) -> Result<MulticastSockets> {
        let mut sockets = Vec::new();
        let mut last_error = None;

        // Create socket for each multicast-capable interface
        for iface in get_multicast_interfaces() {
            for ipv4_net in iface.ipv4 {
                let interface_ip = ipv4_net.addr();

                // Use blocking task for socket configuration as socket2 is blocking
                let socket_result = task::spawn_blocking(move || {
                    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
                    socket.set_nonblocking(true)?;

                    let bind_addr =
                        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), MULTICAST_PORT);

                    // Configure socket options for multicast
                    socket.set_reuse_address(true)?; // Allow reuse of the socket address
                    socket.bind(&bind_addr.into())?; // Bind to the multicast port

                    // Configure multicast specific options
                    socket.set_multicast_ttl_v4(255)?; // Set TTL to maximum for local network scope
                    socket.set_multicast_loop_v4(multicast_loop)?;
                    socket.set_multicast_if_v4(&interface_ip)?; // Specify the interface for multicast
                    socket.join_multicast_v4(&MULTICAST_GROUP, &interface_ip)?; // Join the multicast group on the interface

                    Ok::<_, anyhow::Error>(socket)
                })
                .await?;

                let socket = match socket_result {
                    Ok(socket) => socket,
                    Err(error) => {
                        debug!(
                            "Skipping multicast interface {} ({interface_ip}): {error}",
                            iface.name
                        );
                        last_error = Some(error);
                        continue;
                    }
                };

                // Convert the standard socket to a Tokio UdpSocket for async operations
                let std_socket = socket.into();
                let tokio_socket =
                    UdpSocket::from_std(std_socket).context("Failed to convert to tokio socket")?;

                sockets.push(Arc::new(tokio_socket));
            }
        }

        if sockets.is_empty() {
            return Err(
                last_error.unwrap_or_else(|| anyhow::Error::new(NoMulticastInterfacesError))
            );
        }

        Ok(MulticastSockets {
            listen: sockets.clone(),
            send: sockets,
        })
    }

    /// Broadcasts a pre-serialized device announcement payload to the multicast group.
    async fn send_announcement(sockets: &[Arc<UdpSocket>], payload: &[u8]) -> Result<()> {
        for socket in sockets.iter() {
            match socket.send_to(payload, MULTICAST_ADDR).await {
                Ok(bytes_sent) => debug!("[{}] Sent {} bytes", socket.local_addr()?, bytes_sent),
                Err(e) => error!("Send error on {}: {}", socket.local_addr()?, e),
            }
        }

        Ok(())
    }

    /// Starts the device announcement service, periodically broadcasting device information.
    ///
    /// This method spawns a background task that sends out device announcements at a specified interval.
    /// It uses the provided `DeviceInfo` to construct the announcement messages and broadcasts them to the multicast group.
    ///
    /// # Arguments
    /// * `device_info` - Information about the local device to be announced.
    /// * `interval` - The interval at which device announcements should be broadcasted.
    /// * `duration_limit` - An optional duration limit for how long announcements should be sent. If `Some`, announcements will stop after this duration.
    ///
    /// # Errors
    /// Returns an error if socket initialization fails or if announcements are already running.
    pub async fn start_announcements(
        &self,
        device_info: DeviceInfo,
        interval: Duration,
        duration_limit: Option<Duration>,
    ) -> Result<()> {
        self.start_adaptive_announcements(
            device_info,
            interval,
            Duration::ZERO,
            interval,
            duration_limit,
        )
        .await
    }

    /// Starts the device announcement service with an initial fast burst interval for
    /// `burst_duration`, then relaxes to `steady_interval`.
    pub async fn start_adaptive_announcements(
        &self,
        device_info: DeviceInfo,
        burst_interval: Duration,
        burst_duration: Duration,
        steady_interval: Duration,
        duration_limit: Option<Duration>,
    ) -> Result<()> {
        let mut announcements = self.announcements.lock().await;
        if let Some(task) = announcements.as_ref().filter(|task| task.is_active()) {
            return Err(AnnouncementsAlreadyRunning {
                indefinite: task.deadline.is_none(),
            }
            .into());
        }
        if let Some(task) = announcements.take() {
            task.stop().await;
        }

        let send_sockets = self.get_sockets_with_retry().await?.send;
        let started_at = Instant::now();
        let deadline = duration_limit.map(|limit| started_at + limit);
        let burst_until = (!burst_duration.is_zero()).then_some(started_at + burst_duration);
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();

        info!("Starting device announcements");
        info!("The device fingerprint is: {}", device_info.fingerprint);

        let initial_bytes: Arc<[u8]> =
            serde_json::to_vec(&announcement_message(&device_info))?.into();
        let announcement = Arc::new(tokio::sync::RwLock::new(initial_bytes));
        let task_announcement = Arc::clone(&announcement);

        let handle = tokio::spawn(async move {
            let expire = async {
                match deadline {
                    Some(deadline) => tokio_time::sleep_until(deadline).await,
                    None => future::pending().await,
                }
            };
            let announce = async {
                let mut first = true;
                loop {
                    if !first {
                        let wait = match burst_until {
                            Some(until) if Instant::now() < until => burst_interval,
                            _ => steady_interval,
                        };
                        tokio_time::sleep(wait).await;
                    }
                    first = false;
                    let payload = Arc::clone(&*task_announcement.read().await);
                    if let Err(error) = Self::send_announcement(&send_sockets, &payload).await {
                        error!("Announcement failed: {error}");
                    }
                }
            };
            tokio::select! {
                biased;
                _ = task_cancel.cancelled() => {}
                _ = expire => info!("Announcement duration limit reached"),
                _ = announce => {}
            }
        });
        *announcements = Some(AnnouncementTask {
            cancel,
            handle,
            deadline,
            announcement,
        });

        Ok(())
    }

    /// Updates the payload sent by an active announcement task.
    ///
    /// Does nothing if announcements are not currently running.
    pub async fn update_announcement_device_info(&self, device_info: &DeviceInfo) {
        let announcements = self.announcements.lock().await;
        if let Some(task) = announcements.as_ref().filter(|task| task.is_active()) {
            match serde_json::to_vec(&announcement_message(device_info)) {
                Ok(bytes) => {
                    *task.announcement.write().await = bytes.into();
                }
                Err(error) => {
                    error!("Failed to serialize updated announcement payload: {error}");
                }
            }
        }
    }

    /// Stops the device announcement service.
    ///
    /// Cancels the task and waits for it to finish before allowing another start.
    pub async fn stop_announcements(&self) {
        let mut announcements = self.announcements.lock().await;
        if let Some(task) = announcements.take() {
            task.stop().await;
        }
    }

    /// Starts listening for device announcements from the network.
    ///
    /// This method initializes listeners on all available multicast sockets to receive device announcements.
    /// It spawns a background task for each socket that listens for incoming UDP datagrams and processes them to discover devices.
    ///
    /// # Arguments
    /// * `self_fingerprint` - An optional fingerprint of the local device. If provided, announcements from this device will be ignored.
    ///
    /// # Returns
    /// `Result<()>` - Returns `Ok(())` if listeners are successfully started, or an error if socket initialization fails or listeners are already running.
    ///
    /// # Remarks
    /// This method returns immediately after starting the listeners in the background. Use [`shutdown`] to stop the listeners and the discovery service gracefully.
    pub async fn start_listening(&self, self_fingerprint: Option<String>) -> Result<()> {
        let sockets = self.get_sockets_with_retry().await?.listen;
        info!("Starting to listen on {} socket(s)", sockets.len());

        let mut token_guard = self.listening_cancel_token.lock().await;
        if token_guard.is_some() {
            return Err(anyhow!("Listener already running"));
        }
        let cancel_token = CancellationToken::new();
        *token_guard = Some(cancel_token.clone());
        drop(token_guard);

        let devices = self.device_states.clone();
        let last_persisted = self.last_persisted.clone();
        let store = self.store.clone();

        let mut handles = Vec::with_capacity(sockets.len());
        for socket in sockets.iter() {
            let socket = Arc::clone(socket);
            let self_fingerprint = self_fingerprint.clone();
            let store = store.clone();
            let cancel_token = cancel_token.clone();
            let devices = devices.clone();
            let last_persisted = last_persisted.clone();

            // Spawn a listener task for each socket to handle incoming datagrams
            let handle = tokio::spawn(async move {
                let mut buf = vec![0u8; MULTICAST_RECV_BUF_SIZE];
                loop {
                    tokio::select! {
                        _ = cancel_token.cancelled() => {
                            match socket.local_addr() {
                                Ok(addr) => info!("Listener exiting on {addr}"),
                                Err(_) => info!("Listener exiting"),
                            }
                            break; // Exit loop if listening is cancelled
                        }
                        result = socket.recv_from(&mut buf) => {
                            match result {
                                Ok((len, addr)) => {
                                    // Process the received datagram
                                    if let Err(e) = Self::handle_datagram( // Using Self:: to call associated function
                                        &self_fingerprint,
                                        &buf[..len], // Slice buffer to received length
                                        addr,
                                        &store,
                                        &devices,
                                        &last_persisted,
                                    ).await {
                                        if e.to_string().contains("channel closed") {
                                            match socket.local_addr() {
                                                Ok(addr) => debug!("Channel closed, stopping listener on {addr}"),
                                                Err(_) => debug!("Channel closed, stopping listener"),
                                            }
                                            break; // Exit loop if channel is closed (likely during shutdown)
                                        }

                                        error!("Error handling datagram: {e}");
                                    }
                                }
                                Err(e) => error!("Receive error: {e}"), // Log socket receive errors
                            }
                        }
                    }
                }
            });
            handles.push(handle); // Store the handle to manage listener tasks
        }

        self.listeners.lock().await.extend(handles); // Add new handles to the list of listeners
        Ok(())
    }

    /// Handles an incoming device announcement datagram.
    ///
    /// This function is responsible for parsing the received datagram, extracting device information, and updating the device registry.
    /// It deserializes the JSON announcement, checks if it's from the local device (if `self_fingerprint` is provided),
    /// updates the `device_states` map with new or updated device information, and persists the changes if a store is configured.
    ///
    /// # Arguments
    /// * `self_fingerprint` - An optional fingerprint of the local device to ignore self-announcements.
    /// * `data` - A slice of bytes representing the received datagram data.
    /// * `addr` - The `SocketAddr` of the sender.
    /// * `store` - An optional `Arc<PersistentDataManager>` for persisting device information.
    /// * `devices` - An `Arc<DashMap>` storing the current device states.
    ///
    /// # Returns
    /// `Result<()>` - Returns `Ok(())` if the datagram is processed successfully, or an error if parsing or processing fails.
    async fn handle_datagram(
        self_fingerprint: &Option<String>,
        data: &[u8],
        addr: SocketAddr,
        store: &Option<Arc<PersistentDataManager<DeviceList>>>,
        devices: &Arc<DashMap<String, DiscoveredDevice>>,
        last_persisted: &Arc<DashMap<String, Instant>>,
    ) -> Result<()> {
        #[derive(Deserialize)]
        struct AnnouncementPayload<'a> {
            #[serde(borrow, default)]
            fingerprint: Option<Cow<'a, str>>,
            #[serde(borrow, default)]
            alias: Option<Cow<'a, str>>,
            #[serde(borrow, default, rename = "deviceModel")]
            device_model: Option<Cow<'a, str>>,
            #[serde(default, rename = "deviceType")]
            device_type: Option<DeviceType>,
            #[serde(default)]
            api_port: Option<u64>,
        }

        let announcement: AnnouncementPayload<'_> = serde_json::from_slice(data)?;

        // Ignore announcements without fingerprint.
        let Some(fingerprint_ref) = announcement.fingerprint else {
            return Ok(());
        };

        // Ignore self-announcements before allocating owned device fields.
        if self_fingerprint.as_deref() == Some(fingerprint_ref.as_ref()) {
            return Ok(());
        }

        let device_type = announcement
            .device_type
            .ok_or_else(|| anyhow!("missing deviceType in announcement"))?;
        let fingerprint = fingerprint_ref.into_owned();

        // Construct DiscoveredDevice from announcement data
        let device = DiscoveredDevice {
            fingerprint: fingerprint.clone(),
            alias: announcement
                .alias
                .map(Cow::into_owned)
                .unwrap_or_else(|| "Unknown".to_owned()),
            device_model: announcement
                .device_model
                .map(Cow::into_owned)
                .unwrap_or_else(|| "Unknown".to_owned()),
            device_type,
            ips: vec![addr.ip()],  // Record sender IP address
            last_seen: Utc::now(), // Update last seen timestamp to now
            api_port: announcement
                .api_port
                .and_then(|port| u16::try_from(port).ok())
                .filter(|port| *port != 0),
        };

        // Update device state or insert new device if not already known
        let metadata_changed = if let Some(mut existing) = devices.get_mut(&fingerprint) {
            let mut changed = false;
            if existing.alias != device.alias {
                existing.alias = device.alias;
                changed = true;
            }
            if existing.device_model != device.device_model {
                existing.device_model = device.device_model;
                changed = true;
            }
            if existing.device_type != device.device_type {
                existing.device_type = device.device_type;
                changed = true;
            }
            if !existing.ips.contains(&addr.ip()) {
                existing.ips.push(addr.ip()); // Add new IP if not already listed
                changed = true;
            }
            if device.api_port.is_some() && existing.api_port != device.api_port {
                existing.api_port = device.api_port;
                changed = true;
            }
            existing.last_seen = device.last_seen; // Always update last seen timestamp in memory
            changed
        } else {
            devices.insert(fingerprint.clone(), device); // Insert new device into device states
            true
        };

        // Persist device states only when metadata changed or last_seen has not been persisted recently
        if let Some(store) = store {
            let now = Instant::now();
            let last_seen_stale = last_persisted.get(&fingerprint).is_none_or(|persisted_at| {
                now.saturating_duration_since(*persisted_at) >= LAST_SEEN_PERSIST_INTERVAL
            });
            if metadata_changed || last_seen_stale {
                let persisted_fingerprints = store
                    .update(|_| async move {
                        let d = devices
                            .iter()
                            .map(|entry| entry.value().clone())
                            .collect::<Vec<_>>(); // Collect all device states to persist
                        let fps = d
                            .iter()
                            .map(|entry| entry.fingerprint.clone())
                            .collect::<Vec<_>>();

                        Ok::<_, anyhow::Error>((DeviceList { devices: d }, fps))
                    })
                    .await?;
                for fp in persisted_fingerprints {
                    last_persisted.insert(fp, now);
                }
            }
        }

        Ok(())
    }

    /// Process a received discovery announcement from a caller-owned listener.
    /// The announcement is advisory; callers must authenticate the peer separately.
    pub async fn observe_announcement(
        &self,
        data: &[u8],
        source: SocketAddr,
        self_fingerprint: Option<String>,
    ) -> Result<()> {
        Self::handle_datagram(
            &self_fingerprint,
            data,
            source,
            &self.store,
            &self.device_states,
            &self.last_persisted,
        )
        .await
    }

    /// Stops the device listening service.
    ///
    /// This method cancels all active listener tasks, causing them to stop processing incoming device announcements.
    /// It signals the listener tasks to terminate gracefully but does not immediately abort any currently processing datagrams.
    pub async fn stop_listening(&self) {
        let mut listeners = self.listeners.lock().await;
        for handle in listeners.drain(..) {
            handle.abort(); // Forcefully terminate listener tasks to ensure immediate shutdown
        }

        let mut listening_cancel_token_guard = self.listening_cancel_token.lock().await;
        if let Some(token) = &*listening_cancel_token_guard {
            info!("Stop listening for new devices");
            token.cancel();
            *listening_cancel_token_guard = None;
        } else {
            info!("Listener not running");
        }
    }

    /// Retrieves a list of all currently discovered devices.
    ///
    /// This method returns a snapshot of all devices currently tracked by the discovery service. The list is derived from the internal
    /// `device_states` map and provides a read-only view of the discovered devices at the time of calling.
    ///
    /// # Returns
    /// `Vec<DiscoveredDevice>` - A vector containing all currently discovered devices.
    pub fn get_all_devices(&self) -> Vec<DiscoveredDevice> {
        self.device_states
            .iter()
            .map(|entry| entry.value().clone())
            .collect()
    }

    /// Shuts down the entire device discovery service gracefully.
    ///
    /// This method stops all active listeners and announcers, cleans up resources, and persists the current device states if persistence is enabled.
    /// It ensures that all ongoing operations are either completed or gracefully terminated before the service is fully stopped.
    ///
    /// # Returns
    /// `Result<()>` - Returns `Ok(())` if shutdown is successful, or an error if saving the device state fails.
    pub async fn shutdown(&self) -> Result<()> {
        info!("Shutting down the whole UDP multicast service");

        self.stop_announcements().await; // Stop device announcements
        self.stop_listening().await; // Stop device listening

        // Ensure device states are saved before shutdown if persistence is enabled
        self.save().await?;

        Ok(())
    }

    /// Saves the current device states to persistent storage if a store is configured.
    ///
    /// This method triggers a save operation on the persistent data manager, writing the current list of discovered devices
    /// to storage. This is typically called during shutdown or at other points where persistence of the device list is desired.
    ///
    /// # Returns
    /// `Result<()>` - Returns `Ok(())` if save operation is successful or if no store is configured, or an error if saving fails.
    pub async fn save(&self) -> Result<()> {
        if let Some(store) = &self.store {
            return store
                .update(|_| async move {
                    let d = self
                        .device_states
                        .iter()
                        .map(|entry| entry.value().clone())
                        .collect::<Vec<_>>(); // Collect current device states for saving

                    Ok::<_, anyhow::Error>((DeviceList { devices: d }, ())) // Return devices for persistence update
                })
                .await;
        }

        Ok(()) // No store configured, save operation is a no-op
    }

    /// Checks if the discovery service is operational, meaning sockets are successfully initialized.
    ///
    /// This method checks the initialization status of the multicast sockets. If socket initialization was successful,
    /// the service is considered operational and ready for announcements and listening.
    ///
    /// # Returns
    /// `bool` - Returns `true` if the service is operational (sockets initialized successfully), `false` otherwise.
    pub async fn is_operational(&self) -> bool {
        self.sockets_init.lock().await.is_some()
    }

    /// Retrieves the current status of the discovery service, indicating if it's announcing.
    ///
    /// This method checks the internal state of the `DiscoveryService` to determine whether it is
    /// currently broadcasting device announcements.
    ///
    /// # Returns
    /// `bool` - A boolean flags indicating the announcement status.
    pub async fn is_announcing(&self) -> bool {
        self.announcements
            .lock()
            .await
            .as_ref()
            .is_some_and(AnnouncementTask::is_active)
    }

    /// Retrieves the current status of the discovery service, indicating if it's listening.
    ///
    /// This method checks the internal state of the `DiscoveryService` to determine whether it is
    /// currently listening for devices in local network.
    ///
    /// # Returns
    /// `bool` - A boolean flags indicating the listening status.
    pub async fn is_listening(&self) -> bool {
        self.listening_cancel_token.lock().await.is_some()
    }
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    #[test]
    fn old_saved_device_without_port_still_loads() {
        let json = r#"{"alias":"old","device_model":"x","device_type":"desktop","fingerprint":"fp","last_seen":0,"ips":["127.0.0.1"]}"#;
        let device: DiscoveredDevice = serde_json::from_str(json).unwrap();
        assert_eq!(device.api_port, None);
    }

    #[tokio::test]
    async fn announcements_record_and_refresh_advertised_port() {
        let devices = Arc::new(DashMap::new());
        let last_persisted = Arc::new(DashMap::new());
        let addr: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        for port in [4567, 7654] {
            let data = serde_json::json!({"fingerprint":"fp","alias":"peer","deviceModel":"x","deviceType":"desktop","api_port":port});
            DiscoveryService::handle_datagram(
                &None,
                &serde_json::to_vec(&data).unwrap(),
                addr,
                &None,
                &devices,
                &last_persisted,
            )
            .await
            .unwrap();
            assert_eq!(devices.get("fp").unwrap().api_port, Some(port));
        }
    }

    #[tokio::test]
    async fn handle_datagram_skips_self_missing_fingerprint_and_rejects_malformed() {
        let devices = Arc::new(DashMap::new());
        let last_persisted = Arc::new(DashMap::new());
        let addr: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        let self_fp = Some("self-fp".to_owned());

        // Self announcement is ignored before validating deviceType or inserting.
        DiscoveryService::handle_datagram(
            &self_fp,
            br#"{"fingerprint":"self-fp","alias":"self"}"#,
            addr,
            &None,
            &devices,
            &last_persisted,
        )
        .await
        .unwrap();
        assert!(devices.is_empty());

        // Missing fingerprint is ignored without error.
        DiscoveryService::handle_datagram(
            &self_fp,
            br#"{"alias":"anon","deviceType":"desktop"}"#,
            addr,
            &None,
            &devices,
            &last_persisted,
        )
        .await
        .unwrap();
        assert!(devices.is_empty());

        // Malformed JSON returns an error.
        assert!(
            DiscoveryService::handle_datagram(
                &self_fp,
                br#"{not-json"#,
                addr,
                &None,
                &devices,
                &last_persisted,
            )
            .await
            .is_err()
        );
    }

    /// Holds the multicast port so the first socket initialization fails, releases it, and
    /// starts again on the same service. The second attempt must succeed, proving the first
    /// bind error was not cached.
    ///
    /// The test needs an up, multicast, IPv4 interface and a free multicast port. On a host
    /// without either it reports why it is not applicable instead of asserting on an outcome
    /// that cannot distinguish a retry from a cached error.
    #[cfg(unix)]
    #[tokio::test]
    async fn failed_socket_initialization_is_retried_on_the_next_start() {
        if !get_multicast_interfaces()
            .iter()
            .any(|interface| !interface.ipv4.is_empty())
        {
            eprintln!(
                "skipping failed_socket_initialization_is_retried_on_the_next_start: \
                 no up, multicast, IPv4 interface on this host, so a successful retry cannot be proven"
            );
            return;
        }

        // A socket without SO_REUSEPORT keeps the discovery sockets from binding the port.
        // If another process already owns it, the test cannot create the bind failure itself.
        let port_holder = match std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, MULTICAST_PORT)) {
            Ok(socket) => socket,
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                eprintln!(
                    "skipping failed_socket_initialization_is_retried_on_the_next_start: \
                     multicast port {MULTICAST_PORT} is already in use; stop the other Rune instance and rerun"
                );
                return;
            }
            Err(error) => panic!("failed to bind the multicast port for the test: {error}"),
        };

        let device_info = DeviceInfo {
            alias: "retry-test".to_owned(),
            version: "0.0.0".to_owned(),
            device_model: None,
            device_type: None,
            fingerprint: "retry-test".to_owned(),
            api_port: 0,
            protocol_version: None,
            capabilities: None,
        };
        let service = DiscoveryService::without_store().with_retry_policy(RetryPolicy {
            max_retries: 1,
            initial_backoff: Duration::from_millis(1),
        });

        let first = service
            .start_announcements(device_info.clone(), Duration::from_secs(3), None)
            .await
            .expect_err("socket initialization should fail while the multicast port is taken");
        assert!(
            first.to_string().contains("Address already in use"),
            "the first start should fail on the occupied port: {first:#}"
        );
        assert!(!service.is_announcing().await);
        assert!(!service.is_operational().await);
        service.stop_announcements().await;

        drop(port_holder);

        service
            .start_announcements(device_info.clone(), Duration::from_secs(3), None)
            .await
            .expect("the next start should retry socket initialization and succeed");
        assert!(service.is_announcing().await);
        assert!(service.is_operational().await);

        let already_running = service
            .start_announcements(device_info.clone(), Duration::from_secs(3), None)
            .await
            .expect_err("a second start must not replace the running announcements");
        assert!(
            already_running
                .downcast_ref::<AnnouncementsAlreadyRunning>()
                .is_some_and(|error| error.indefinite)
        );

        service.stop_announcements().await;
        service
            .start_announcements(device_info.clone(), Duration::from_secs(3), None)
            .await
            .expect("announcements should start again after stopping");
        service.stop_announcements().await;

        let (left, right) = tokio::join!(
            service.start_announcements(device_info.clone(), Duration::from_secs(3), None),
            service.start_announcements(device_info, Duration::from_secs(3), None),
        );
        assert!(
            left.is_ok() ^ right.is_ok(),
            "exactly one of two concurrent starts should run announcements"
        );
        service.stop_announcements().await;
    }

    #[tokio::test]
    async fn update_announcement_device_info_refreshes_live_payload() {
        if !get_multicast_interfaces()
            .iter()
            .any(|interface| !interface.ipv4.is_empty())
        {
            eprintln!(
                "skipping update_announcement_device_info_refreshes_live_payload: \
                 no up, multicast, IPv4 interface on this host"
            );
            return;
        }
        let service = DiscoveryService::without_store();
        let mut device_info = DeviceInfo {
            alias: "Original Name".to_owned(),
            version: "1".to_owned(),
            device_model: Some("test-model".to_owned()),
            device_type: Some(DeviceType::Desktop),
            fingerprint: "update-alias-fp".to_owned(),
            api_port: 0,
            protocol_version: None,
            capabilities: None,
        };

        // Updating before announcements start is a safe no-op.
        service.update_announcement_device_info(&device_info).await;

        service
            .start_announcements(device_info.clone(), Duration::from_secs(3), None)
            .await
            .expect("announcements should start");

        device_info.alias = "Renamed Device".to_owned();
        service.update_announcement_device_info(&device_info).await;

        {
            let guard = service.announcements.lock().await;
            let task = guard.as_ref().expect("announcement task should be active");
            let payload = task.announcement.read().await;
            let parsed: serde_json::Value = serde_json::from_slice(&payload).unwrap();
            assert_eq!(parsed["alias"], "Renamed Device");
        }

        service.stop_announcements().await;
    }

    #[test]
    fn multicast_loopback_defaults_to_false_and_is_configurable() {
        let default_service = DiscoveryService::without_store();
        assert!(!default_service.multicast_loop());

        let loopback_service = DiscoveryService::without_store().with_multicast_loop(true);
        assert!(loopback_service.multicast_loop());
    }

    #[test]
    fn virtual_bridge_interface_filter_matches_container_bridges_only() {
        assert!(is_virtual_bridge_interface("docker0"));
        assert!(is_virtual_bridge_interface("veth1234abcd"));
        assert!(is_virtual_bridge_interface("br-9f8e7d6c"));
        assert!(is_virtual_bridge_interface("virbr0"));
        assert!(!is_virtual_bridge_interface("eth0"));
        assert!(!is_virtual_bridge_interface("wlan0"));
        assert!(!is_virtual_bridge_interface("enp4s0"));
        assert!(!is_virtual_bridge_interface("tailscale0"));
    }

    #[test]
    fn resolve_multicast_interfaces_falls_back_only_when_enabled() {
        let empty_no_fallback = resolve_multicast_interfaces(Vec::new(), false);
        assert!(empty_no_fallback.is_empty());

        let empty_with_fallback = resolve_multicast_interfaces(Vec::new(), true);
        assert_eq!(
            empty_with_fallback,
            vec![("unspecified".to_owned(), Ipv4Addr::UNSPECIFIED)]
        );

        let discovered = vec![("wlan0".to_owned(), Ipv4Addr::new(192, 168, 1, 10))];
        let preserved = resolve_multicast_interfaces(discovered.clone(), true);
        assert_eq!(preserved, discovered);
    }

    #[test]
    fn is_no_multicast_interface_error_matches_typed_and_wrapped_errors() {
        let direct = anyhow::Error::new(NoMulticastInterfacesError);
        assert!(is_no_multicast_interface_error(&direct));

        let wrapped = direct.context("while starting listener");
        assert!(is_no_multicast_interface_error(&wrapped));

        let other = anyhow!("Address already in use");
        assert!(!is_no_multicast_interface_error(&other));
    }

    #[test]
    fn wrap_multicast_init_failure_preserves_offline_classification_on_fallback() {
        let os_error = std::io::Error::from_raw_os_error(19);
        let fallback_error = wrap_multicast_init_failure(true, Some(anyhow::Error::from(os_error)));
        assert!(is_no_multicast_interface_error(&fallback_error));
        assert!(format!("{fallback_error:#}").contains("os error 19"));

        let os_error = std::io::Error::from_raw_os_error(19);
        let non_fallback_error =
            wrap_multicast_init_failure(false, Some(anyhow::Error::from(os_error)));
        assert!(!is_no_multicast_interface_error(&non_fallback_error));
        assert!(format!("{non_fallback_error:#}").contains("os error 19"));

        let missing_error = wrap_multicast_init_failure(false, None);
        assert!(is_no_multicast_interface_error(&missing_error));
    }
}
