use std::{
    collections::{HashMap, VecDeque},
    fmt,
    str::FromStr,
    sync::Arc,
    time::Duration,
};

use anyhow::Result;
use async_trait::async_trait;
use log::{error, info, warn};
use simple_channel::{SimpleChannel, SimpleReceiver, SimpleSender};
use tokio::{sync::Mutex, time::sleep};

use crate::{
    LastFmApiCredentialField, ScrobblingAuthFailure, ScrobblingClient, ScrobblingTrack,
    last_fm::LastFmClient, libre_fm::LibreFmClient, listen_brainz::ListenBrainzClient,
};
use anyhow::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrobblingService {
    LastFm,
    LibreFm,
    ListenBrainz,
}

impl fmt::Display for ScrobblingService {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let s = match self {
            ScrobblingService::LastFm => "LastFm",
            ScrobblingService::LibreFm => "LibreFm",
            ScrobblingService::ListenBrainz => "ListenBrainz",
        };
        write!(f, "{s}")
    }
}

impl FromStr for ScrobblingService {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "LastFm" => Ok(ScrobblingService::LastFm),
            "LibreFm" => Ok(ScrobblingService::LibreFm),
            "ListenBrainz" => Ok(ScrobblingService::ListenBrainz),
            _ => Err(()),
        }
    }
}

impl TryFrom<String> for ScrobblingService {
    type Error = ();

    fn try_from(s: String) -> Result<Self, Self::Error> {
        ScrobblingService::from_str(&s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionType {
    Authenticate,
    Scrobbling,
    UpdateNowPlaying,
}

#[derive(Debug)]
pub struct ScrobblingError {
    pub library_id: Option<String>,
    pub service: ScrobblingService,
    pub action: ActionType,
    pub error: anyhow::Error,
}

#[derive(Debug)]
pub struct LoginStatus {
    pub service: ScrobblingService,
    pub is_available: bool,
    pub error_message: Option<String>,
}

const MIN_LISTEN_DURATION: Duration = Duration::from_secs(4 * 60);
const LAST_FM_MIN_TRACK_DURATION_SECS: f64 = 30.0;

/// The listening a service requires before it accepts a final submission. A track that lasts
/// longer than four minutes still needs only four minutes of listening; an unknown duration
/// falls back to the same four minutes.
fn required_listen(track: &ScrobblingTrack) -> Duration {
    track
        .duration
        .filter(|seconds| *seconds > 0.0)
        .map(|seconds| Duration::from_secs_f64(seconds.min(f64::from(u32::MAX))) / 2)
        .unwrap_or(MIN_LISTEN_DURATION)
        .min(MIN_LISTEN_DURATION)
}

/// Whether `listened` qualifies as a play for `service`. Last.fm also refuses tracks of 30
/// seconds or less; ListenBrainz and Libre.fm have no track-length rule.
fn listen_qualifies(
    track: &ScrobblingTrack,
    listened: Duration,
    service: ScrobblingService,
) -> bool {
    let long_enough = match service {
        ScrobblingService::LastFm => track
            .duration
            .filter(|seconds| *seconds > 0.0)
            .is_none_or(|seconds| seconds > LAST_FM_MIN_TRACK_DURATION_SECS),
        ScrobblingService::LibreFm | ScrobblingService::ListenBrainz => true,
    };
    long_enough && listened >= required_listen(track)
}

/// Submits listening history to the services the user has authenticated.
#[async_trait]
pub trait ScrobblingServiceManager: Send + Sync {
    /// Sends the current login state to every subscriber.
    async fn send_login_status(&self);
    /// Authenticates `service` and keeps its session for later submissions.
    async fn authenticate(
        &mut self,
        service: &ScrobblingService,
        username: &str,
        password: &str,
        api_key: Option<String>,
        api_secret: Option<String>,
        enable_retry: bool,
    ) -> Result<()> {
        self.authenticate_staged(
            service,
            username,
            password,
            api_key,
            api_secret,
            enable_retry,
        )
        .await?;
        self.commit_staged_authentication().await;
        Ok(())
    }
    /// Authenticates `service` and stages the client without activating it.
    ///
    /// The current login stays active until [`Self::commit_staged_authentication`]
    /// is called. A failed staged authentication leaves the current login active.
    async fn authenticate_staged(
        &mut self,
        service: &ScrobblingService,
        username: &str,
        password: &str,
        api_key: Option<String>,
        api_secret: Option<String>,
        enable_retry: bool,
    ) -> Result<()>;
    /// Activates the staged client, flushes queued submissions to it, and
    /// publishes the new login state.
    async fn commit_staged_authentication(&mut self);
    /// The generation of `service`'s active login.
    ///
    /// Every activated login and every logout of `service` advances it, so a
    /// caller can tell whether the account changed since it read the epoch.
    fn login_epoch(&self, service: &ScrobblingService) -> u64;
    /// Authenticates `service` as part of restoring a saved account and keeps
    /// its session only if the login is still current.
    ///
    /// `epoch` is the generation [`Self::login_epoch`] reported when the
    /// restore was started. A login or logout committed since then supersedes
    /// the restore, so it is skipped or its result discarded instead of
    /// replacing the newer account or signing a logged-out user back in.
    async fn authenticate_restore(
        &mut self,
        credential: &ScrobblingCredential,
        enable_retry: bool,
        epoch: u64,
    ) -> Result<()> {
        let service = &credential.service;
        // A restore that is already superseded does not authenticate at all:
        // staging it would overwrite the newer login's error state and publish
        // its failure as a login error.
        if self.login_epoch(service) != epoch {
            info!("Skipping a superseded {service} restore: the login changed before it started");
            return Ok(());
        }
        self.authenticate_staged(
            service,
            &credential.username,
            &credential.password,
            credential.api_key.clone(),
            credential.api_secret.clone(),
            enable_retry,
        )
        .await?;
        // Committing is safe without re-checking the epoch: the caller holds
        // the manager lock across the restore, and a login or logout needs
        // that same lock to advance the epoch.
        self.commit_staged_authentication().await;
        Ok(())
    }
    /// Drops the staged client without activating it or sending it queued
    /// submissions. The current login stays active.
    ///
    /// This is synchronous so a dropped login future can call it from `Drop`.
    fn discard_staged_authentication(&mut self);
    /// Prepares a detached restore operation that can perform network I/O
    /// without holding the manager mutex. Returns `None` for mock/test
    /// implementations that handle restores via [`Self::authenticate_restore`].
    #[doc(hidden)]
    fn prepare_detached_restore(&self) -> Option<DetachedRestoreConfig> {
        None
    }
    /// Commits a detached restore result if `login_epoch` still matches `epoch`.
    #[doc(hidden)]
    async fn finish_detached_restore(
        &mut self,
        _service: ScrobblingService,
        _outcome: DetachedRestoreOutcome,
        _epoch: u64,
    ) -> Result<()> {
        Ok(())
    }
    /// Reports that `track` started playing on `service`.
    async fn update_now_playing(&mut self, service: &ScrobblingService, track: ScrobblingTrack);
    /// Restores a saved session key for `service`.
    fn restore_session(&mut self, service: &ScrobblingService, session_key: String) -> Result<()>;
    /// Reports that `track` started playing on every authenticated service.
    fn update_now_playing_all(&mut self, track: ScrobblingTrack);
    /// Submits one final listen to `service` when `listened` qualifies.
    async fn scrobble(
        &mut self,
        service: ScrobblingService,
        track: ScrobblingTrack,
        listened: Duration,
    );
    /// Submits one final listen to every authenticated service whose rule `listened` meets.
    fn scrobble_all(&mut self, track: ScrobblingTrack, listened: Duration);
    /// Forgets the session and credentials of `service`.
    async fn logout(&mut self, service: ScrobblingService);
    /// Receives submission and authentication errors.
    fn subscribe_error(&self) -> SimpleReceiver<ScrobblingError>;
    /// Receives the login state after it changes.
    fn subscribe_login_status(&self) -> SimpleReceiver<Vec<LoginStatus>>;
    /// Returns the sender that carries submission and authentication errors.
    fn error_sender(&self) -> Arc<SimpleSender<ScrobblingError>>;
}

/// Submits listens to the services the user has authenticated.
pub struct ScrobblingManager {
    lastfm: Option<LastFmClient>,
    librefm: Option<LibreFmClient>,
    listenbrainz: Option<ListenBrainzClient>,

    lastfm_error: Option<String>,
    librefm_error: Option<String>,
    listenbrainz_error: Option<String>,

    lastfm_epoch: u64,
    librefm_epoch: u64,
    listenbrainz_epoch: u64,

    max_retries: u32,
    retry_delay: Duration,
    error_sender: Arc<SimpleSender<ScrobblingError>>,
    login_status_sender: Arc<SimpleSender<Vec<LoginStatus>>>,

    is_authenticating: bool,
    staged: Option<StagedAuthentication>,
    now_playing_cache: VecDeque<ScrobblingTrack>,
    scrobble_cache: VecDeque<(ScrobblingTrack, Duration)>,
}

pub struct ScrobblingCredential {
    pub service: ScrobblingService,
    pub username: String,
    pub password: String,
    pub api_key: Option<String>,
    pub api_secret: Option<String>,
}

enum StagedAuthentication {
    LastFm(LastFmClient),
    LibreFm(LibreFmClient),
    ListenBrainz(ListenBrainzClient),
}

#[doc(hidden)]
pub struct DetachedRestoreConfig {
    max_retries: u32,
    retry_delay: Duration,
}

#[doc(hidden)]
pub struct DetachedRestoreOutcome {
    staged: std::result::Result<StagedAuthentication, ScrobblingAuthFailure>,
}

const MAX_RETRY_BACKOFF: Duration = Duration::from_secs(30);

fn retry_backoff(base: Duration, attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(16);
    let multiplier = 1u32 << shift;
    base.saturating_mul(multiplier).min(MAX_RETRY_BACKOFF)
}

fn is_permanent_http_status(status: u16) -> bool {
    (400..500).contains(&status) && status != 408 && status != 429
}

fn is_permanent_auth_failure(failure: &ScrobblingAuthFailure) -> bool {
    matches!(
        failure,
        ScrobblingAuthFailure::CredentialsRejected { .. }
            | ScrobblingAuthFailure::LastFmApiCredentialsMissing(_)
            | ScrobblingAuthFailure::LastFmApiCredentialsInvalid { .. }
    )
}

fn is_permanent_scrobbling_error(error: &anyhow::Error) -> bool {
    if let Some(failure) = error.downcast_ref::<ScrobblingAuthFailure>()
        && is_permanent_auth_failure(failure)
    {
        return true;
    }
    if let Some(status) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<reqwest::Error>())
        .and_then(|err| err.status())
        && is_permanent_http_status(status.as_u16())
    {
        return true;
    }
    let message = format!("{error:#}");
    if let Some(rest) = message.split("HTTP ").nth(1) {
        let code_str: String = rest.chars().take(3).collect();
        if code_str.len() == 3
            && let Ok(code) = code_str.parse::<u16>()
            && is_permanent_http_status(code)
        {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
async fn authenticate_client_with_retry(
    service: &ScrobblingService,
    username: &str,
    password: &str,
    api_key: Option<String>,
    api_secret: Option<String>,
    enable_retry: bool,
    max_retries: u32,
    retry_delay: Duration,
) -> std::result::Result<StagedAuthentication, ScrobblingAuthFailure> {
    let build_client = match service {
        ScrobblingService::LastFm => {
            match (
                api_key.clone().filter(|value| !value.trim().is_empty()),
                api_secret.clone().filter(|value| !value.trim().is_empty()),
            ) {
                (None, _) => Err(ScrobblingAuthFailure::LastFmApiCredentialsMissing(
                    LastFmApiCredentialField::ApiKey,
                )
                .into()),
                (_, None) => Err(ScrobblingAuthFailure::LastFmApiCredentialsMissing(
                    LastFmApiCredentialField::ApiSecret,
                )
                .into()),
                (Some(api_key), Some(api_secret)) => {
                    LastFmClient::new(api_key, api_secret).map(StagedAuthentication::LastFm)
                }
            }
        }
        ScrobblingService::LibreFm => LibreFmClient::new().map(StagedAuthentication::LibreFm),
        ScrobblingService::ListenBrainz => {
            ListenBrainzClient::new().map(StagedAuthentication::ListenBrainz)
        }
    };

    let mut client = match build_client {
        Ok(client) => client,
        Err(e) => {
            let failure = classify_authentication_error(
                e,
                password,
                api_key.as_deref(),
                api_secret.as_deref(),
            );
            error!("Failed to authenticate to {service}: {failure}");
            return Err(failure);
        }
    };

    let mut attempts = 0;
    loop {
        info!("Authenticating to {service} ({attempts})...");
        let result = match &mut client {
            StagedAuthentication::LastFm(c) => c.authenticate(username, password).await,
            StagedAuthentication::LibreFm(c) => c.authenticate(username, password).await,
            StagedAuthentication::ListenBrainz(c) => c.authenticate(username, password).await,
        };

        match result {
            Ok(_) => {
                info!("Authenticated to {}", { service });
                return Ok(client);
            }
            Err(e) => {
                attempts += 1;
                let permanent_raw = is_permanent_scrobbling_error(&e);
                let failure = classify_authentication_error(
                    e,
                    password,
                    api_key.as_deref(),
                    api_secret.as_deref(),
                );
                let permanent = permanent_raw || is_permanent_auth_failure(&failure);
                error!("Failed to authenticate to {service}: {failure}");

                if permanent || attempts >= max_retries || !enable_retry {
                    return Err(failure);
                }
                sleep(retry_backoff(retry_delay, attempts)).await;
            }
        }
    }
}

fn redact_authentication_secrets(
    mut message: String,
    password: &str,
    api_key: Option<&str>,
    api_secret: Option<&str>,
) -> String {
    for secret in [Some(password), api_key, api_secret].into_iter().flatten() {
        if !secret.is_empty() {
            message = message.replace(secret, "<redacted>");
        }
    }
    message
}

fn classify_authentication_error(
    error: anyhow::Error,
    password: &str,
    api_key: Option<&str>,
    api_secret: Option<&str>,
) -> ScrobblingAuthFailure {
    if let Some(failure) = error.downcast_ref::<ScrobblingAuthFailure>() {
        let redact = |detail: &str| {
            redact_authentication_secrets(detail.to_string(), password, api_key, api_secret)
        };
        return match failure {
            ScrobblingAuthFailure::CredentialsRejected { detail } => {
                ScrobblingAuthFailure::CredentialsRejected {
                    detail: redact(detail),
                }
            }
            ScrobblingAuthFailure::ServiceUnreachable { detail } => {
                ScrobblingAuthFailure::ServiceUnreachable {
                    detail: redact(detail),
                }
            }
            ScrobblingAuthFailure::LastFmApiCredentialsMissing(field) => {
                ScrobblingAuthFailure::LastFmApiCredentialsMissing(*field)
            }
            ScrobblingAuthFailure::LastFmApiCredentialsInvalid { detail } => {
                ScrobblingAuthFailure::LastFmApiCredentialsInvalid {
                    detail: redact(detail),
                }
            }
            ScrobblingAuthFailure::Other { detail } => ScrobblingAuthFailure::Other {
                detail: redact(detail),
            },
        };
    }

    if let Some(network_error) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<reqwest::Error>())
        && (network_error.is_timeout() || network_error.is_connect())
    {
        return ScrobblingAuthFailure::ServiceUnreachable {
            detail: redact_authentication_secrets(
                format!("Scrobbling service is unreachable: {error:#}"),
                password,
                api_key,
                api_secret,
            ),
        };
    }

    ScrobblingAuthFailure::Other {
        detail: redact_authentication_secrets(format!("{error:#}"), password, api_key, api_secret),
    }
}

impl ScrobblingManager {
    fn epoch(&self, service: &ScrobblingService) -> u64 {
        match service {
            ScrobblingService::LastFm => self.lastfm_epoch,
            ScrobblingService::LibreFm => self.librefm_epoch,
            ScrobblingService::ListenBrainz => self.listenbrainz_epoch,
        }
    }

    fn advance_epoch(&mut self, service: &ScrobblingService) {
        match service {
            ScrobblingService::LastFm => self.lastfm_epoch += 1,
            ScrobblingService::LibreFm => self.librefm_epoch += 1,
            ScrobblingService::ListenBrainz => self.listenbrainz_epoch += 1,
        }
    }

    /// Creates a manager that retries a failed submission `max_retries` times, waiting
    /// `retry_delay` between attempts.
    pub fn new(max_retries: u32, retry_delay: Duration) -> Self {
        let (error_sender, _) = SimpleChannel::channel(32);
        let (login_status_sender, _) = SimpleChannel::channel(32);

        Self {
            lastfm: None,
            librefm: None,
            listenbrainz: None,

            lastfm_error: None,
            librefm_error: None,
            listenbrainz_error: None,

            lastfm_epoch: 0,
            librefm_epoch: 0,
            listenbrainz_epoch: 0,

            max_retries,
            retry_delay,
            error_sender: Arc::new(error_sender),
            login_status_sender: Arc::new(login_status_sender),

            is_authenticating: false,
            staged: None,
            now_playing_cache: VecDeque::with_capacity(1),
            scrobble_cache: VecDeque::with_capacity(48),
        }
    }

    fn process_cache(&mut self) {
        if self.is_authenticating {
            return;
        }

        while let Some(track) = self.now_playing_cache.pop_front() {
            self.update_now_playing_all(track);
        }

        while let Some((track, listened)) = self.scrobble_cache.pop_front() {
            self.scrobble_all(track, listened);
        }
    }

    async fn retry_update_now_playing<T>(
        client: &mut T,
        track: &ScrobblingTrack,
        max_retries: u32,
        retry_delay: Duration,
    ) -> Result<()>
    where
        T: ScrobblingClient + ?Sized,
    {
        let mut attempts = 0;

        loop {
            match client.update_now_playing(track).await {
                Ok(()) => return Ok(()),
                Err(e) => {
                    attempts += 1;
                    if is_permanent_scrobbling_error(&e) || attempts >= max_retries {
                        return Err(e);
                    }
                    sleep(retry_backoff(retry_delay, attempts)).await;
                }
            }
        }
    }

    async fn retry_scrobble<T>(
        client: &mut T,
        track: &ScrobblingTrack,
        max_retries: u32,
        retry_delay: Duration,
    ) -> Result<()>
    where
        T: ScrobblingClient + ?Sized,
    {
        let mut attempts = 0;

        loop {
            match client.scrobble(track).await {
                Ok(()) => return Ok(()),
                Err(e) => {
                    attempts += 1;
                    if is_permanent_scrobbling_error(&e) || attempts >= max_retries {
                        return Err(e);
                    }
                    sleep(retry_backoff(retry_delay, attempts)).await;
                }
            }
        }
    }

    /// Reads the login generations of `services`, for [`Self::authenticate_all`]
    /// to compare its restores against.
    pub async fn restore_epochs(
        manager: &Mutex<dyn ScrobblingServiceManager>,
        services: &[ScrobblingService],
    ) -> HashMap<ScrobblingService, u64> {
        let manager = manager.lock().await;
        services
            .iter()
            .map(|service| (*service, manager.login_epoch(service)))
            .collect()
    }

    /// Restores each saved account, skipping the ones `epochs` shows as
    /// superseded. `epochs` comes from [`Self::restore_epochs`], called when
    /// the restore batch starts: a login or logout committed afterwards
    /// advances its generation, and the restore is skipped or discarded
    /// instead of replacing the newer account or signing a logged-out user
    /// back in.
    pub fn authenticate_all(
        manager: Arc<Mutex<dyn ScrobblingServiceManager>>,
        credentials_list: Vec<ScrobblingCredential>,
        epochs: HashMap<ScrobblingService, u64>,
    ) {
        tokio::spawn(async move {
            for credentials in credentials_list {
                let epoch = epochs
                    .get(&credentials.service)
                    .copied()
                    .unwrap_or_default();
                let detached = {
                    let guard = manager.lock().await;
                    if guard.login_epoch(&credentials.service) != epoch {
                        info!(
                            "Skipping a superseded {} restore: the login changed before it started",
                            credentials.service
                        );
                        continue;
                    }
                    guard.prepare_detached_restore()
                };

                if let Some(config) = detached {
                    let staged = authenticate_client_with_retry(
                        &credentials.service,
                        &credentials.username,
                        &credentials.password,
                        credentials.api_key.clone(),
                        credentials.api_secret.clone(),
                        true,
                        config.max_retries,
                        config.retry_delay,
                    )
                    .await;
                    let mut guard = manager.lock().await;
                    let result = guard
                        .finish_detached_restore(
                            credentials.service,
                            DetachedRestoreOutcome { staged },
                            epoch,
                        )
                        .await;
                    if let Err(e) = result {
                        guard.error_sender().send(ScrobblingError {
                            service: credentials.service,
                            action: ActionType::Authenticate,
                            library_id: None,
                            error: e,
                        });
                    }
                } else {
                    let mut guard = manager.lock().await;
                    let result = guard.authenticate_restore(&credentials, true, epoch).await;

                    if let Err(e) = result {
                        guard.error_sender().send(ScrobblingError {
                            service: credentials.service,
                            action: ActionType::Authenticate,
                            library_id: None,
                            error: e,
                        });
                    }
                }
            }
        });
    }
}

#[async_trait]
impl ScrobblingServiceManager for ScrobblingManager {
    fn login_epoch(&self, service: &ScrobblingService) -> u64 {
        self.epoch(service)
    }

    async fn send_login_status(&self) {
        let statuses = vec![
            LoginStatus {
                service: ScrobblingService::LastFm,
                is_available: self.lastfm.is_some(),
                error_message: self.lastfm_error.clone(),
            },
            LoginStatus {
                service: ScrobblingService::LibreFm,
                is_available: self.librefm.is_some(),
                error_message: self.librefm_error.clone(),
            },
            LoginStatus {
                service: ScrobblingService::ListenBrainz,
                is_available: self.listenbrainz.is_some(),
                error_message: self.listenbrainz_error.clone(),
            },
        ];

        self.login_status_sender.send(statuses);
    }

    async fn authenticate_staged(
        &mut self,
        service: &ScrobblingService,
        username: &str,
        password: &str,
        api_key: Option<String>,
        api_secret: Option<String>,
        enable_retry: bool,
    ) -> Result<()> {
        self.staged = None;
        self.is_authenticating = true;

        match authenticate_client_with_retry(
            service,
            username,
            password,
            api_key,
            api_secret,
            enable_retry,
            self.max_retries,
            self.retry_delay,
        )
        .await
        {
            Ok(client) => {
                self.staged = Some(client);
                Ok(())
            }
            Err(failure) => {
                let error_message = failure.to_string();
                match service {
                    ScrobblingService::LastFm => self.lastfm_error = Some(error_message),
                    ScrobblingService::LibreFm => self.librefm_error = Some(error_message),
                    ScrobblingService::ListenBrainz => {
                        self.listenbrainz_error = Some(error_message)
                    }
                }
                self.is_authenticating = false;
                self.send_login_status().await;
                Err(Error::new(failure))
            }
        }
    }

    fn prepare_detached_restore(&self) -> Option<DetachedRestoreConfig> {
        Some(DetachedRestoreConfig {
            max_retries: self.max_retries,
            retry_delay: self.retry_delay,
        })
    }

    async fn finish_detached_restore(
        &mut self,
        service: ScrobblingService,
        outcome: DetachedRestoreOutcome,
        epoch: u64,
    ) -> Result<()> {
        if self.epoch(&service) != epoch {
            info!(
                "Discarding a superseded {service} restore: the login changed while it was in flight"
            );
            return Ok(());
        }
        match outcome.staged {
            Ok(staged) => {
                match staged {
                    StagedAuthentication::LastFm(client) => {
                        self.lastfm = Some(client);
                        self.lastfm_error = None;
                    }
                    StagedAuthentication::LibreFm(client) => {
                        self.librefm = Some(client);
                        self.librefm_error = None;
                    }
                    StagedAuthentication::ListenBrainz(client) => {
                        self.listenbrainz = Some(client);
                        self.listenbrainz_error = None;
                    }
                }
                self.advance_epoch(&service);
                self.process_cache();
                self.send_login_status().await;
                Ok(())
            }
            Err(failure) => {
                let error_message = failure.to_string();
                match service {
                    ScrobblingService::LastFm => self.lastfm_error = Some(error_message),
                    ScrobblingService::LibreFm => self.librefm_error = Some(error_message),
                    ScrobblingService::ListenBrainz => {
                        self.listenbrainz_error = Some(error_message)
                    }
                }
                self.send_login_status().await;
                Err(Error::new(failure))
            }
        }
    }

    async fn commit_staged_authentication(&mut self) {
        let Some(staged) = self.staged.take() else {
            return;
        };
        match staged {
            StagedAuthentication::LastFm(client) => {
                self.lastfm = Some(client);
                self.lastfm_error = None;
                self.advance_epoch(&ScrobblingService::LastFm);
            }
            StagedAuthentication::LibreFm(client) => {
                self.librefm = Some(client);
                self.librefm_error = None;
                self.advance_epoch(&ScrobblingService::LibreFm);
            }
            StagedAuthentication::ListenBrainz(client) => {
                self.listenbrainz = Some(client);
                self.listenbrainz_error = None;
                self.advance_epoch(&ScrobblingService::ListenBrainz);
            }
        }
        self.is_authenticating = false;
        self.process_cache();
        self.send_login_status().await;
    }

    fn discard_staged_authentication(&mut self) {
        self.staged = None;
        self.is_authenticating = false;
        self.process_cache();
    }

    async fn update_now_playing(&mut self, service: &ScrobblingService, track: ScrobblingTrack) {
        if self.is_authenticating {
            self.now_playing_cache.push_back(track);
            if self.now_playing_cache.len() > 1 {
                self.now_playing_cache.pop_front();
            }

            info!("Caching now playing update for {}", { service });

            return;
        }

        info!("Updating now playing for {}", { service });

        let max_retries = self.max_retries;
        let retry_delay = self.retry_delay;

        let client: Option<&mut dyn ScrobblingClient> = match service {
            ScrobblingService::LastFm => {
                self.lastfm.as_mut().map(|c| c as &mut dyn ScrobblingClient)
            }
            ScrobblingService::LibreFm => self
                .librefm
                .as_mut()
                .map(|c| c as &mut dyn ScrobblingClient),
            ScrobblingService::ListenBrainz => self
                .listenbrainz
                .as_mut()
                .map(|c| c as &mut dyn ScrobblingClient),
        };

        if let Some(client) = client
            && client.session_key().is_some()
        {
            let result = ScrobblingManager::retry_update_now_playing(
                client,
                &track,
                max_retries,
                retry_delay,
            )
            .await;

            if let Err(e) = result {
                error!("Failed to update now playing for {service}");

                self.error_sender.send(ScrobblingError {
                    service: *service,
                    action: ActionType::UpdateNowPlaying,
                    library_id: track.library_id.clone(),
                    error: e,
                });
            }
        }
    }

    fn restore_session(&mut self, service: &ScrobblingService, session_key: String) -> Result<()> {
        match service {
            ScrobblingService::LastFm => {
                if let Some(client) = &mut self.lastfm {
                    client.session_key = Some(session_key);
                } else {
                    return Err(anyhow::anyhow!("Last.fm client not initialized"));
                }
            }
            ScrobblingService::LibreFm => {
                if let Some(client) = &mut self.librefm {
                    client.session_key = Some(session_key);
                } else {
                    return Err(anyhow::anyhow!("Libre.fm client not initialized"));
                }
            }
            ScrobblingService::ListenBrainz => {
                if let Some(client) = &mut self.listenbrainz {
                    client.session_key = Some(session_key);
                } else {
                    return Err(anyhow::anyhow!("ListenBrainz client not initialized"));
                }
            }
        }
        Ok(())
    }

    fn update_now_playing_all(&mut self, track: ScrobblingTrack) {
        if self.is_authenticating {
            self.now_playing_cache.push_back(track);
            if self.now_playing_cache.len() > 1 {
                self.now_playing_cache.pop_front();
            }

            info!("Caching now playing for all services");
            return;
        }

        info!("Updating now playing for all services");

        let lastfm = self.lastfm.clone();
        let librefm = self.librefm.clone();
        let listenbrainz = self.listenbrainz.clone();
        let error_sender = Arc::clone(&self.error_sender);

        tokio::spawn(async move {
            let lastfm_fut = async {
                if let Some(client) = lastfm
                    && client.session_key.is_some()
                    && let Err(e) = client.update_now_playing(&track).await
                {
                    error_sender.send(ScrobblingError {
                        service: ScrobblingService::LastFm,
                        action: ActionType::UpdateNowPlaying,
                        library_id: track.library_id.clone(),
                        error: e,
                    });
                }
            };

            let librefm_fut = async {
                if let Some(client) = librefm
                    && client.session_key.is_some()
                    && let Err(e) = client.update_now_playing(&track).await
                {
                    error_sender.send(ScrobblingError {
                        service: ScrobblingService::LibreFm,
                        action: ActionType::UpdateNowPlaying,
                        library_id: track.library_id.clone(),
                        error: e,
                    });
                }
            };

            let listenbrainz_fut = async {
                if let Some(client) = listenbrainz
                    && client.session_key.is_some()
                    && let Err(e) = client.update_now_playing(&track).await
                {
                    error_sender.send(ScrobblingError {
                        service: ScrobblingService::ListenBrainz,
                        action: ActionType::UpdateNowPlaying,
                        library_id: track.library_id.clone(),
                        error: e,
                    });
                }
            };

            tokio::join!(lastfm_fut, librefm_fut, listenbrainz_fut);
        });
    }

    async fn scrobble(
        &mut self,
        service: ScrobblingService,
        track: ScrobblingTrack,
        listened: Duration,
    ) {
        if self.is_authenticating {
            self.scrobble_cache.push_back((track, listened));
            if self.scrobble_cache.len() > 48 {
                self.scrobble_cache.pop_front();
            }

            info!("Caching scrobble for {}", { service });

            return;
        }

        if !listen_qualifies(&track, listened, service) {
            return;
        }

        let max_retries = self.max_retries;
        let retry_delay = self.retry_delay;

        let client: Option<&mut dyn ScrobblingClient> = match service {
            ScrobblingService::LastFm => {
                self.lastfm.as_mut().map(|c| c as &mut dyn ScrobblingClient)
            }
            ScrobblingService::LibreFm => self
                .librefm
                .as_mut()
                .map(|c| c as &mut dyn ScrobblingClient),
            ScrobblingService::ListenBrainz => self
                .listenbrainz
                .as_mut()
                .map(|c| c as &mut dyn ScrobblingClient),
        };

        if let Some(client) = client {
            if client.session_key().is_some() {
                let result =
                    ScrobblingManager::retry_scrobble(client, &track, max_retries, retry_delay)
                        .await;

                if let Err(e) = result {
                    error!("Failed to scrobble to {service}");

                    self.error_sender.send(ScrobblingError {
                        service,
                        action: ActionType::Scrobbling,
                        library_id: track.library_id.clone(),
                        error: e,
                    });
                } else {
                    info!("Scrobbled to {}", { service });
                }
            } else {
                warn!("Not authenticated to {}", { service });
            }
        }
    }

    fn scrobble_all(&mut self, track: ScrobblingTrack, listened: Duration) {
        if self.is_authenticating {
            self.scrobble_cache.push_back((track, listened));
            if self.scrobble_cache.len() > 48 {
                self.scrobble_cache.pop_front();
            }

            return;
        }

        let lastfm = if listen_qualifies(&track, listened, ScrobblingService::LastFm) {
            self.lastfm.clone()
        } else {
            None
        };
        let librefm = if listen_qualifies(&track, listened, ScrobblingService::LibreFm) {
            self.librefm.clone()
        } else {
            None
        };
        let listenbrainz = if listen_qualifies(&track, listened, ScrobblingService::ListenBrainz) {
            self.listenbrainz.clone()
        } else {
            None
        };
        let max_retries = self.max_retries;
        let retry_delay = self.retry_delay;
        let error_sender = Arc::clone(&self.error_sender);

        tokio::spawn(async move {
            let lastfm_fut = async {
                if let Some(mut client) = lastfm
                    && client.session_key.is_some()
                {
                    let result = ScrobblingManager::retry_scrobble(
                        &mut client,
                        &track,
                        max_retries,
                        retry_delay,
                    )
                    .await;

                    if let Err(e) = result {
                        error_sender.send(ScrobblingError {
                            service: ScrobblingService::LastFm,
                            action: ActionType::Scrobbling,
                            library_id: track.library_id.clone(),
                            error: e,
                        });
                    }
                }
            };

            let librefm_fut = async {
                if let Some(mut client) = librefm
                    && client.session_key.is_some()
                {
                    let result = ScrobblingManager::retry_scrobble(
                        &mut client,
                        &track,
                        max_retries,
                        retry_delay,
                    )
                    .await;

                    if let Err(e) = result {
                        error_sender.send(ScrobblingError {
                            service: ScrobblingService::LibreFm,
                            action: ActionType::Scrobbling,
                            library_id: track.library_id.clone(),
                            error: e,
                        });
                    }
                }
            };

            let listenbrainz_fut = async {
                if let Some(mut client) = listenbrainz
                    && client.session_key.is_some()
                {
                    let result = ScrobblingManager::retry_scrobble(
                        &mut client,
                        &track,
                        max_retries,
                        retry_delay,
                    )
                    .await;

                    if let Err(e) = result {
                        error_sender.send(ScrobblingError {
                            service: ScrobblingService::ListenBrainz,
                            action: ActionType::Scrobbling,
                            library_id: track.library_id.clone(),
                            error: e,
                        });
                    }
                }
            };

            tokio::join!(lastfm_fut, librefm_fut, listenbrainz_fut);
        });
    }

    async fn logout(&mut self, service: ScrobblingService) {
        match service {
            ScrobblingService::LastFm => {
                self.lastfm = None;
                self.lastfm_error = None;
            }
            ScrobblingService::LibreFm => {
                self.librefm = None;
                self.librefm_error = None;
            }
            ScrobblingService::ListenBrainz => {
                self.listenbrainz = None;
                self.listenbrainz_error = None;
            }
        }
        self.advance_epoch(&service);

        info!("Logged out from {}", { service });
        self.send_login_status().await;
    }

    fn subscribe_error(&self) -> SimpleReceiver<ScrobblingError> {
        self.error_sender.subscribe()
    }

    fn subscribe_login_status(&self) -> SimpleReceiver<Vec<LoginStatus>> {
        self.login_status_sender.subscribe()
    }

    fn error_sender(&self) -> Arc<SimpleSender<ScrobblingError>> {
        Arc::clone(&self.error_sender)
    }
}

/// A manager that accepts calls without sending anything.
pub struct MockScrobblingManager {
    error_sender: Arc<SimpleSender<ScrobblingError>>,
    login_status_sender: Arc<SimpleSender<Vec<LoginStatus>>>,
}

impl MockScrobblingManager {
    /// Creates a manager that accepts calls without sending anything.
    pub fn new() -> Self {
        Self::default()
    }
}

impl Default for MockScrobblingManager {
    fn default() -> Self {
        let (error_sender, _) = SimpleChannel::channel(32);
        let (login_status_sender, _) = SimpleChannel::channel(32);

        Self {
            error_sender: Arc::new(error_sender),
            login_status_sender: Arc::new(login_status_sender),
        }
    }
}

#[async_trait]
impl ScrobblingServiceManager for MockScrobblingManager {
    fn login_epoch(&self, _service: &ScrobblingService) -> u64 {
        0
    }

    async fn send_login_status(&self) {
        // Mock implementation: send empty login status list
        self.login_status_sender.send(Vec::new());
    }

    async fn authenticate_staged(
        &mut self,
        _service: &ScrobblingService,
        _username: &str,
        _password: &str,
        _api_key: Option<String>,
        _api_secret: Option<String>,
        _enable_retry: bool,
    ) -> Result<()> {
        // Mock implementation: always succeed
        Ok(())
    }

    async fn commit_staged_authentication(&mut self) {
        // Mock implementation: nothing to activate
    }

    fn discard_staged_authentication(&mut self) {
        // Mock implementation: nothing to discard
    }

    async fn update_now_playing(&mut self, _service: &ScrobblingService, _track: ScrobblingTrack) {
        // Mock implementation: do nothing
    }

    fn restore_session(
        &mut self,
        _service: &ScrobblingService,
        _session_key: String,
    ) -> Result<()> {
        // Mock implementation: always succeed
        Ok(())
    }

    fn update_now_playing_all(&mut self, _track: ScrobblingTrack) {
        // Mock implementation: do nothing
    }

    async fn scrobble(
        &mut self,
        _service: ScrobblingService,
        _track: ScrobblingTrack,
        _listened: Duration,
    ) {
        // Mock implementation: do nothing
    }

    fn scrobble_all(&mut self, _track: ScrobblingTrack, _listened: Duration) {
        // Mock implementation: do nothing
    }

    async fn logout(&mut self, _service: ScrobblingService) {
        // Mock implementation: do nothing
    }

    fn subscribe_error(&self) -> SimpleReceiver<ScrobblingError> {
        self.error_sender.subscribe()
    }

    fn subscribe_login_status(&self) -> SimpleReceiver<Vec<LoginStatus>> {
        self.login_status_sender.subscribe()
    }

    fn error_sender(&self) -> Arc<SimpleSender<ScrobblingError>> {
        Arc::clone(&self.error_sender)
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::atomic::Ordering, time::Duration};

    use anyhow::anyhow;
    use tokio::time::timeout;

    use super::{
        ActionType, ScrobblingManager, ScrobblingService, ScrobblingServiceManager,
        StagedAuthentication, classify_authentication_error, listen_qualifies,
        redact_authentication_secrets,
    };
    use crate::{
        ScrobblingAuthFailure, ScrobblingTrack,
        last_fm::LastFmClient,
        libre_fm::LibreFmClient,
        listen_brainz::ListenBrainzClient,
        test_support::{sample_track, spawn_persistent_server, spawn_sequence_server},
    };

    fn track_with_duration(seconds: f64) -> ScrobblingTrack {
        ScrobblingTrack {
            duration: Some(seconds),
            ..sample_track()
        }
    }

    fn lastfm_client(base_url: String, session_key: &str) -> LastFmClient {
        let mut client = LastFmClient::new("api-key".into(), "api-secret".into()).unwrap();
        client.base_url = base_url;
        client.session_key = Some(session_key.into());
        client
    }

    #[test]
    fn auth_error_redaction_preserves_non_secret_details() {
        let error = redact_authentication_secrets(
            "Authentication failed: invalid credentials for user, token-value".into(),
            "token-value",
            Some("api-key-value"),
            Some("api-secret-value"),
        );

        assert_eq!(
            error,
            "Authentication failed: invalid credentials for user, <redacted>"
        );
    }

    #[test]
    fn auth_failure_classifier_redacts_secrets_from_upstream_details() {
        let failure = classify_authentication_error(
            anyhow!("upstream response echoed password-value, api-key-value, api-secret-value"),
            "password-value",
            Some("api-key-value"),
            Some("api-secret-value"),
        );

        let ScrobblingAuthFailure::Other { detail } = failure else {
            panic!("unexpected auth failure kind");
        };
        assert_eq!(
            detail,
            "upstream response echoed <redacted>, <redacted>, <redacted>"
        );
    }

    #[tokio::test]
    async fn discard_staged_authentication_keeps_the_active_client() {
        let (old_url, old_count, old_server) = spawn_sequence_server(vec![(
            "200 OK",
            r#"{"scrobbles":{"@attr":{"accepted":1,"ignored":0}}}"#.to_string(),
        )])
        .await;
        let (new_url, new_count, new_server) = spawn_sequence_server(vec![(
            "200 OK",
            r#"{"scrobbles":{"@attr":{"accepted":1,"ignored":0}}}"#.to_string(),
        )])
        .await;

        let mut manager = ScrobblingManager::new(1, Duration::from_millis(1));
        manager.lastfm = Some(lastfm_client(old_url, "old-session"));
        manager.staged = Some(StagedAuthentication::LastFm(lastfm_client(
            new_url,
            "new-session",
        )));
        manager.is_authenticating = true;
        let status = manager.subscribe_login_status();
        manager.scrobble_all(sample_track(), Duration::from_secs(30));

        manager.discard_staged_authentication();

        timeout(Duration::from_secs(5), old_server)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(old_count.load(Ordering::SeqCst), 1);
        assert_eq!(new_count.load(Ordering::SeqCst), 0);
        assert!(
            timeout(Duration::from_millis(50), status.recv())
                .await
                .is_err(),
            "discarding a staged login must not publish a login change"
        );
        assert!(manager.staged.is_none());
        assert!(manager.lastfm.is_some());
        new_server.abort();
    }

    #[tokio::test]
    async fn commit_staged_authentication_activates_the_staged_client() {
        let (old_url, old_count, old_server) = spawn_sequence_server(vec![(
            "200 OK",
            r#"{"scrobbles":{"@attr":{"accepted":1,"ignored":0}}}"#.to_string(),
        )])
        .await;
        let (new_url, new_count, new_server) = spawn_sequence_server(vec![(
            "200 OK",
            r#"{"scrobbles":{"@attr":{"accepted":1,"ignored":0}}}"#.to_string(),
        )])
        .await;

        let mut manager = ScrobblingManager::new(1, Duration::from_millis(1));
        manager.lastfm = Some(lastfm_client(old_url, "old-session"));
        manager.staged = Some(StagedAuthentication::LastFm(lastfm_client(
            new_url,
            "new-session",
        )));
        manager.is_authenticating = true;
        let status = manager.subscribe_login_status();
        manager.scrobble_all(sample_track(), Duration::from_secs(30));

        manager.commit_staged_authentication().await;

        timeout(Duration::from_secs(5), new_server)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(new_count.load(Ordering::SeqCst), 1);
        assert_eq!(old_count.load(Ordering::SeqCst), 0);
        let statuses = timeout(Duration::from_secs(5), status.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            statuses.iter().any(|status| {
                status.service == ScrobblingService::LastFm && status.is_available
            })
        );
        assert!(manager.staged.is_none());
        assert!(manager.lastfm.is_some());
        old_server.abort();
    }

    #[tokio::test]
    async fn scrobble_all_retries_rejected_last_fm_report_until_success() {
        let (base_url, request_count, server) = spawn_sequence_server(vec![
            (
                "200 OK",
                r#"{"error":11,"message":"Service Offline"}"#.to_string(),
            ),
            (
                "200 OK",
                r#"{"scrobbles":{"@attr":{"accepted":1,"ignored":0}}}"#.to_string(),
            ),
        ])
        .await;

        let mut lastfm = LastFmClient::new("api-key".into(), "api-secret".into()).unwrap();
        lastfm.base_url = base_url;
        lastfm.session_key = Some("session-key".into());

        let mut manager = ScrobblingManager::new(2, Duration::from_millis(1));
        manager.lastfm = Some(lastfm);
        let error_rx = manager.subscribe_error();

        manager.scrobble_all(sample_track(), Duration::from_secs(30));
        timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();

        assert_eq!(request_count.load(Ordering::SeqCst), 2);
        assert!(
            timeout(Duration::from_millis(50), error_rx.recv())
                .await
                .is_err(),
            "retried scrobble that succeeded on second attempt must not emit an error"
        );
    }

    #[tokio::test]
    async fn scrobble_all_emits_error_after_retries_exhausted_for_rejected_libre_fm_report() {
        let (base_url, request_count, server) = spawn_sequence_server(vec![
            ("500 Internal Server Error", "upstream error".to_string()),
            (
                "200 OK",
                r#"{"error":9,"message":"Invalid session key"}"#.to_string(),
            ),
        ])
        .await;

        let mut librefm = LibreFmClient::new().unwrap();
        librefm.base_url = base_url;
        librefm.session_key = Some("session-key".into());

        let mut manager = ScrobblingManager::new(2, Duration::from_millis(1));
        manager.librefm = Some(librefm);
        let error_rx = manager.subscribe_error();

        manager.scrobble_all(sample_track(), Duration::from_secs(30));
        timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();

        let emitted = timeout(Duration::from_secs(5), error_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(request_count.load(Ordering::SeqCst), 2);
        assert_eq!(emitted.service, ScrobblingService::LibreFm);
        assert_eq!(emitted.action, ActionType::Scrobbling);
        assert_eq!(emitted.library_id.as_deref(), Some("lib-1"));
    }

    #[tokio::test]
    async fn update_now_playing_all_emits_errors_for_rejected_reports_without_retrying() {
        let (lastfm_url, lastfm_count, lastfm_server) = spawn_sequence_server(vec![(
            "200 OK",
            r#"{"error":9,"message":"Invalid session key"}"#.to_string(),
        )])
        .await;
        let (librefm_url, librefm_count, librefm_server) =
            spawn_sequence_server(vec![("500 Internal Server Error", "down".to_string())]).await;

        let mut lastfm = LastFmClient::new("api-key".into(), "api-secret".into()).unwrap();
        lastfm.base_url = lastfm_url;
        lastfm.session_key = Some("session-key".into());

        let mut librefm = LibreFmClient::new().unwrap();
        librefm.base_url = librefm_url;
        librefm.session_key = Some("session-key".into());

        let mut manager = ScrobblingManager::new(3, Duration::from_millis(1));
        manager.lastfm = Some(lastfm);
        manager.librefm = Some(librefm);
        let error_rx = manager.subscribe_error();

        manager.update_now_playing_all(sample_track());
        timeout(Duration::from_secs(5), lastfm_server)
            .await
            .unwrap()
            .unwrap();
        timeout(Duration::from_secs(5), librefm_server)
            .await
            .unwrap()
            .unwrap();

        let first = timeout(Duration::from_secs(5), error_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let second = timeout(Duration::from_secs(5), error_rx.recv())
            .await
            .unwrap()
            .unwrap();

        assert_eq!(lastfm_count.load(Ordering::SeqCst), 1);
        assert_eq!(librefm_count.load(Ordering::SeqCst), 1);
        assert_eq!(first.service, ScrobblingService::LastFm);
        assert_eq!(first.action, ActionType::UpdateNowPlaying);
        assert_eq!(first.library_id.as_deref(), Some("lib-1"));
        assert_eq!(second.service, ScrobblingService::LibreFm);
        assert_eq!(second.action, ActionType::UpdateNowPlaying);
        assert_eq!(second.library_id.as_deref(), Some("lib-1"));
    }

    #[test]
    fn listen_qualification_follows_each_services_rule() {
        let check =
            |duration: Option<f64>, listened: Duration, last_fm: bool, listen_brainz: bool| {
                let track = ScrobblingTrack {
                    duration,
                    ..sample_track()
                };
                assert_eq!(
                    listen_qualifies(&track, listened, ScrobblingService::LastFm),
                    last_fm,
                    "Last.fm eligibility for duration {duration:?} and {listened:?} listened"
                );
                for service in [ScrobblingService::LibreFm, ScrobblingService::ListenBrainz] {
                    assert_eq!(
                        listen_qualifies(&track, listened, service),
                        listen_brainz,
                        "{service} eligibility for duration {duration:?} and {listened:?} listened"
                    );
                }
            };

        check(Some(180.0), Duration::from_secs(4), false, false);
        check(Some(180.0), Duration::from_secs(89), false, false);
        check(Some(180.0), Duration::from_secs(90), true, true);
        check(Some(20.0), Duration::from_secs(20), false, true);
        check(Some(30.0), Duration::from_secs(30), false, true);
        check(Some(30.5), Duration::from_millis(15_249), false, false);
        check(Some(30.5), Duration::from_millis(15_250), true, true);
        check(Some(31.0), Duration::from_millis(15_000), false, false);
        check(Some(31.0), Duration::from_millis(15_500), true, true);
        check(Some(600.0), Duration::from_secs(239), false, false);
        check(Some(600.0), Duration::from_secs(240), true, true);
        check(None, Duration::from_secs(239), false, false);
        check(None, Duration::from_secs(240), true, true);
        check(Some(0.0), Duration::from_secs(240), true, true);
    }

    fn last_fm(base_url: String) -> LastFmClient {
        let mut client = LastFmClient::new("api-key".into(), "api-secret".into()).unwrap();
        client.base_url = base_url;
        client.session_key = Some("session-key".into());
        client
    }

    fn listen_brainz(base_url: String) -> ListenBrainzClient {
        let mut client =
            ListenBrainzClient::with_base_url(base_url.trim_end_matches('/').to_string());
        client.session_key = Some("session-key".into());
        client
    }

    #[tokio::test]
    async fn scrobble_all_submits_a_qualifying_listen_once_to_each_service() {
        let (lastfm_url, lastfm_count, mut lastfm_requests, lastfm_server) =
            spawn_persistent_server((
                "200 OK",
                r#"{"scrobbles":{"@attr":{"accepted":1,"ignored":0}}}"#.to_string(),
            ))
            .await;
        let (listenbrainz_url, listenbrainz_count, mut listenbrainz_requests, listenbrainz_server) =
            spawn_persistent_server(("200 OK", r#"{"status":"ok"}"#.to_string())).await;

        let mut manager = ScrobblingManager::new(2, Duration::from_millis(1));
        manager.lastfm = Some(last_fm(lastfm_url));
        manager.listenbrainz = Some(listen_brainz(listenbrainz_url));

        manager.scrobble_all(track_with_duration(180.0), Duration::from_secs(180));

        timeout(Duration::from_secs(5), lastfm_requests.recv())
            .await
            .unwrap()
            .unwrap();
        timeout(Duration::from_secs(5), listenbrainz_requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            timeout(Duration::from_millis(500), lastfm_requests.recv())
                .await
                .is_err(),
            "Last.fm received a duplicate submission"
        );
        assert!(
            timeout(Duration::from_millis(500), listenbrainz_requests.recv())
                .await
                .is_err(),
            "ListenBrainz received a duplicate submission"
        );
        assert_eq!(lastfm_count.load(Ordering::SeqCst), 1);
        assert_eq!(listenbrainz_count.load(Ordering::SeqCst), 1);

        lastfm_server.abort();
        listenbrainz_server.abort();
    }

    #[tokio::test]
    async fn scrobble_all_submits_a_short_track_only_to_listen_brainz() {
        let (lastfm_url, lastfm_count, mut lastfm_requests, lastfm_server) =
            spawn_persistent_server((
                "200 OK",
                r#"{"scrobbles":{"@attr":{"accepted":1,"ignored":0}}}"#.to_string(),
            ))
            .await;
        let (listenbrainz_url, listenbrainz_count, mut listenbrainz_requests, listenbrainz_server) =
            spawn_persistent_server(("200 OK", r#"{"status":"ok"}"#.to_string())).await;

        let mut manager = ScrobblingManager::new(2, Duration::from_millis(1));
        manager.lastfm = Some(last_fm(lastfm_url));
        manager.listenbrainz = Some(listen_brainz(listenbrainz_url));

        manager.scrobble_all(track_with_duration(20.0), Duration::from_secs(20));

        timeout(Duration::from_secs(5), listenbrainz_requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(listenbrainz_count.load(Ordering::SeqCst), 1);
        assert!(
            timeout(Duration::from_millis(500), lastfm_requests.recv())
                .await
                .is_err(),
            "Last.fm must not receive a track of 30 seconds or less"
        );
        assert_eq!(lastfm_count.load(Ordering::SeqCst), 0);

        lastfm_server.abort();
        listenbrainz_server.abort();
    }

    #[tokio::test]
    async fn scrobble_all_does_not_submit_an_unqualified_listen() {
        let (lastfm_url, lastfm_count, mut lastfm_requests, lastfm_server) =
            spawn_persistent_server((
                "200 OK",
                r#"{"scrobbles":{"@attr":{"accepted":1,"ignored":0}}}"#.to_string(),
            ))
            .await;
        let (listenbrainz_url, listenbrainz_count, mut listenbrainz_requests, listenbrainz_server) =
            spawn_persistent_server(("200 OK", r#"{"status":"ok"}"#.to_string())).await;

        let mut manager = ScrobblingManager::new(2, Duration::from_millis(1));
        manager.lastfm = Some(last_fm(lastfm_url));
        manager.listenbrainz = Some(listen_brainz(listenbrainz_url));

        manager.scrobble_all(track_with_duration(180.0), Duration::from_secs(4));

        assert!(
            timeout(Duration::from_millis(500), lastfm_requests.recv())
                .await
                .is_err(),
            "Last.fm must not receive an unqualified listen"
        );
        assert!(
            timeout(Duration::from_millis(500), listenbrainz_requests.recv())
                .await
                .is_err(),
            "ListenBrainz must not receive an unqualified listen"
        );
        assert_eq!(lastfm_count.load(Ordering::SeqCst), 0);
        assert_eq!(listenbrainz_count.load(Ordering::SeqCst), 0);

        lastfm_server.abort();
        listenbrainz_server.abort();
    }

    /// Committing a staged login advances only the login epoch of its own service.
    #[tokio::test]
    async fn committing_a_login_advances_only_its_own_epoch() {
        let mut manager = ScrobblingManager::new(1, Duration::from_millis(1));
        for service in [
            ScrobblingService::LastFm,
            ScrobblingService::LibreFm,
            ScrobblingService::ListenBrainz,
        ] {
            assert_eq!(manager.login_epoch(&service), 0);
        }

        manager.staged = Some(StagedAuthentication::LastFm(lastfm_client(
            "http://127.0.0.1/".into(),
            "session",
        )));
        manager.commit_staged_authentication().await;

        assert_eq!(manager.login_epoch(&ScrobblingService::LastFm), 1);
        assert_eq!(manager.login_epoch(&ScrobblingService::LibreFm), 0);
        assert_eq!(manager.login_epoch(&ScrobblingService::ListenBrainz), 0);

        manager.discard_staged_authentication();
        assert_eq!(
            manager.login_epoch(&ScrobblingService::LastFm),
            1,
            "discarding a staged login changes nothing and must not advance the epoch"
        );
    }

    /// Logging out advances the epoch even when no client is active, so a restore
    /// captured before the logout is recognized as superseded.
    #[tokio::test]
    async fn logout_advances_the_epoch_of_its_service() {
        let mut manager = ScrobblingManager::new(1, Duration::from_millis(1));

        manager.logout(ScrobblingService::ListenBrainz).await;

        assert_eq!(manager.login_epoch(&ScrobblingService::ListenBrainz), 1);
        assert_eq!(manager.login_epoch(&ScrobblingService::LastFm), 0);
    }

    use std::collections::HashMap;

    use async_trait::async_trait;
    use tokio::sync::{Mutex, Notify, mpsc};

    use super::{LoginStatus, MockScrobblingManager, ScrobblingCredential, ScrobblingError};
    use simple_channel::{SimpleReceiver, SimpleSender};
    use std::sync::Arc;

    /// A scrobbler whose authentication completions the test controls: a restore of
    /// "old-lastfm" stages only after the test releases its gate, and every staged,
    /// committed and discarded authentication is reported in order.
    struct RestoreScrobbler {
        inner: MockScrobblingManager,
        events: mpsc::UnboundedSender<String>,
        gate: Arc<Notify>,
        active: HashMap<ScrobblingService, String>,
        staged: Option<(ScrobblingService, String)>,
        epochs: HashMap<ScrobblingService, u64>,
    }

    #[async_trait]
    impl ScrobblingServiceManager for RestoreScrobbler {
        fn login_epoch(&self, service: &ScrobblingService) -> u64 {
            *self.epochs.get(service).unwrap_or(&0)
        }

        async fn send_login_status(&self) {
            self.inner.send_login_status().await;
        }

        async fn authenticate_staged(
            &mut self,
            service: &ScrobblingService,
            username: &str,
            _password: &str,
            _api_key: Option<String>,
            _api_secret: Option<String>,
            _enable_retry: bool,
        ) -> anyhow::Result<()> {
            self.events
                .send(format!("staged:start:{username}"))
                .unwrap();
            if username == "old-lastfm" {
                self.gate.notified().await;
            }
            self.staged = Some((*service, username.to_owned()));
            Ok(())
        }

        async fn commit_staged_authentication(&mut self) {
            if let Some((service, username)) = self.staged.take() {
                *self.epochs.entry(service).or_insert(0) += 1;
                self.active.insert(service, username.clone());
                self.events
                    .send(format!("committed:{service}:{username}"))
                    .unwrap();
            }
        }

        fn discard_staged_authentication(&mut self) {
            if let Some((service, username)) = self.staged.take() {
                self.events
                    .send(format!("discarded:{service}:{username}"))
                    .unwrap();
            }
        }

        async fn update_now_playing(
            &mut self,
            service: &ScrobblingService,
            track: ScrobblingTrack,
        ) {
            self.inner.update_now_playing(service, track).await;
        }

        fn restore_session(
            &mut self,
            service: &ScrobblingService,
            session_key: String,
        ) -> anyhow::Result<()> {
            self.inner.restore_session(service, session_key)
        }

        fn update_now_playing_all(&mut self, track: ScrobblingTrack) {
            self.inner.update_now_playing_all(track);
        }

        async fn scrobble(
            &mut self,
            service: ScrobblingService,
            track: ScrobblingTrack,
            listened: Duration,
        ) {
            let routed = self
                .active
                .get(&service)
                .cloned()
                .unwrap_or_else(|| "<logged out>".to_owned());
            self.events
                .send(format!("scrobbled:{service}:{routed}"))
                .unwrap();
            self.inner.scrobble(service, track, listened).await;
        }

        fn scrobble_all(&mut self, track: ScrobblingTrack, listened: Duration) {
            self.inner.scrobble_all(track, listened);
        }

        async fn logout(&mut self, service: ScrobblingService) {
            *self.epochs.entry(service).or_insert(0) += 1;
            self.active.remove(&service);
            self.events.send(format!("logout:{service}")).unwrap();
            self.inner.logout(service).await;
        }

        fn subscribe_error(&self) -> SimpleReceiver<ScrobblingError> {
            self.inner.subscribe_error()
        }

        fn subscribe_login_status(&self) -> SimpleReceiver<Vec<LoginStatus>> {
            self.inner.subscribe_login_status()
        }

        fn error_sender(&self) -> Arc<SimpleSender<ScrobblingError>> {
            self.inner.error_sender()
        }
    }

    type RestoreScrobblerFixture = (
        Arc<Mutex<RestoreScrobbler>>,
        Arc<Mutex<dyn ScrobblingServiceManager>>,
        mpsc::UnboundedReceiver<String>,
        Arc<Notify>,
    );

    fn restore_scrobbler() -> RestoreScrobblerFixture {
        let (events, receiver) = mpsc::unbounded_channel();
        let gate = Arc::new(Notify::new());
        let scrobbler = Arc::new(Mutex::new(RestoreScrobbler {
            inner: MockScrobblingManager::new(),
            events,
            gate: Arc::clone(&gate),
            active: HashMap::new(),
            staged: None,
            epochs: HashMap::new(),
        }));
        let shared: Arc<Mutex<dyn ScrobblingServiceManager>> = scrobbler.clone();
        (scrobbler, shared, receiver, gate)
    }

    fn saved(service: ScrobblingService, username: &str) -> ScrobblingCredential {
        ScrobblingCredential {
            service,
            username: username.to_owned(),
            password: "saved-password".into(),
            api_key: Some("saved-api-key".into()),
            api_secret: Some("saved-api-secret".into()),
        }
    }

    async fn next_event(receiver: &mut mpsc::UnboundedReceiver<String>) -> String {
        timeout(Duration::from_secs(5), receiver.recv())
            .await
            .expect("timed out waiting for a scrobbler event")
            .expect("scrobbler event channel closed")
    }

    /// Signs in `username` on ListenBrainz the way the interactive login handler does:
    /// stage, then commit, under one lock.
    async fn interactive_login(scrobbler: &Mutex<RestoreScrobbler>, username: &str) {
        let mut scrobbler = scrobbler.lock().await;
        scrobbler
            .authenticate_staged(
                &ScrobblingService::ListenBrainz,
                username,
                "new-password",
                None,
                None,
                false,
            )
            .await
            .unwrap();
        scrobbler.commit_staged_authentication().await;
    }

    /// The startup restore of the saved Last.fm and ListenBrainz accounts is delayed
    /// inside the first entry's authentication. While it is suspended, the user signs
    /// in to a new ListenBrainz account. The release then lets the older restores
    /// complete. The queued ListenBrainz restore started before the login, so it must
    /// not replace the account the user just selected, and a later submission must go
    /// to the new account.
    #[tokio::test(flavor = "current_thread")]
    async fn a_newer_login_survives_a_delayed_startup_restore() {
        let (scrobbler, shared, mut events, gate) = restore_scrobbler();
        let batch = vec![
            saved(ScrobblingService::LastFm, "old-lastfm"),
            saved(ScrobblingService::ListenBrainz, "old-listenbrainz"),
        ];
        let services: Vec<ScrobblingService> = batch.iter().map(|c| c.service).collect();
        let epochs = ScrobblingManager::restore_epochs(&*shared, &services).await;
        ScrobblingManager::authenticate_all(Arc::clone(&shared), batch, epochs);

        assert_eq!(next_event(&mut events).await, "staged:start:old-lastfm");

        let login_scrobbler = Arc::clone(&scrobbler);
        let login = tokio::spawn(async move {
            interactive_login(&login_scrobbler, "new-listenbrainz").await;
        });
        // The login task registers on the contended manager lock during the same run
        // that queued the restore gate release below, so it is next in line when the
        // first restore entry completes.
        gate.notify_one();
        login.await.unwrap();

        assert_eq!(
            next_event(&mut events).await,
            "committed:LastFm:old-lastfm",
            "the first restore entry completes first because it already held the lock"
        );
        assert_eq!(
            next_event(&mut events).await,
            "staged:start:new-listenbrainz",
            "the interactive login starts before the queued ListenBrainz restore"
        );
        assert_eq!(
            next_event(&mut events).await,
            "committed:ListenBrainz:new-listenbrainz",
            "the interactive login commits before the queued ListenBrainz restore"
        );
        scrobbler
            .lock()
            .await
            .scrobble(
                ScrobblingService::ListenBrainz,
                sample_track(),
                Duration::from_secs(30),
            )
            .await;
        assert_eq!(
            next_event(&mut events).await,
            "scrobbled:ListenBrainz:new-listenbrainz",
            "a later submission must use the newer login, not the restored account"
        );
        assert!(
            events.try_recv().is_err(),
            "the superseded restore must never be staged, committed, or scrobbled"
        );
    }

    /// Without an intervening login the same restores commit normally and a later
    /// submission uses the restored account.
    #[tokio::test(flavor = "current_thread")]
    async fn an_undisturbed_startup_restore_still_installs_the_saved_accounts() {
        let (scrobbler, shared, mut events, gate) = restore_scrobbler();
        let batch = vec![
            saved(ScrobblingService::LastFm, "old-lastfm"),
            saved(ScrobblingService::ListenBrainz, "old-listenbrainz"),
        ];
        let services: Vec<ScrobblingService> = batch.iter().map(|c| c.service).collect();
        let epochs = ScrobblingManager::restore_epochs(&*shared, &services).await;
        ScrobblingManager::authenticate_all(Arc::clone(&shared), batch, epochs);

        assert_eq!(next_event(&mut events).await, "staged:start:old-lastfm");
        gate.notify_one();

        assert_eq!(next_event(&mut events).await, "committed:LastFm:old-lastfm");
        assert_eq!(
            next_event(&mut events).await,
            "staged:start:old-listenbrainz"
        );
        assert_eq!(
            next_event(&mut events).await,
            "committed:ListenBrainz:old-listenbrainz"
        );

        scrobbler
            .lock()
            .await
            .scrobble(
                ScrobblingService::ListenBrainz,
                sample_track(),
                Duration::from_secs(30),
            )
            .await;
        assert_eq!(
            next_event(&mut events).await,
            "scrobbled:ListenBrainz:old-listenbrainz",
            "an unchanged saved account must restore and receive later submissions"
        );
    }

    /// A logout during the same startup window must not be undone by the delayed
    /// restore either: after the user signs out, the restore has nothing to install.
    #[tokio::test(flavor = "current_thread")]
    async fn a_delayed_startup_restore_does_not_sign_a_user_back_in_after_logout() {
        let (scrobbler, shared, mut events, gate) = restore_scrobbler();
        let batch = vec![
            saved(ScrobblingService::LastFm, "old-lastfm"),
            saved(ScrobblingService::ListenBrainz, "old-listenbrainz"),
        ];
        let services: Vec<ScrobblingService> = batch.iter().map(|c| c.service).collect();
        let epochs = ScrobblingManager::restore_epochs(&*shared, &services).await;
        ScrobblingManager::authenticate_all(Arc::clone(&shared), batch, epochs);

        assert_eq!(next_event(&mut events).await, "staged:start:old-lastfm");

        let logout_scrobbler = Arc::clone(&scrobbler);
        let logout = tokio::spawn(async move {
            logout_scrobbler
                .lock()
                .await
                .logout(ScrobblingService::ListenBrainz)
                .await;
        });
        gate.notify_one();
        logout.await.unwrap();

        assert_eq!(next_event(&mut events).await, "committed:LastFm:old-lastfm");
        assert_eq!(next_event(&mut events).await, "logout:ListenBrainz");
        scrobbler
            .lock()
            .await
            .scrobble(
                ScrobblingService::ListenBrainz,
                sample_track(),
                Duration::from_secs(30),
            )
            .await;
        assert_eq!(
            next_event(&mut events).await,
            "scrobbled:ListenBrainz:<logged out>",
            "after logout a later submission must not reach the restored account"
        );
        assert!(
            events.try_recv().is_err(),
            "the superseded restore must never be staged, committed, or scrobbled"
        );
    }

    #[test]
    fn service_try_from_string_rejects_unknown_service() {
        assert_eq!(
            ScrobblingService::try_from("LastFm".to_string()),
            Ok(ScrobblingService::LastFm)
        );
        assert_eq!(
            ScrobblingService::try_from("LibreFm".to_string()),
            Ok(ScrobblingService::LibreFm)
        );
        assert_eq!(
            ScrobblingService::try_from("ListenBrainz".to_string()),
            Ok(ScrobblingService::ListenBrainz)
        );
        assert!(ScrobblingService::try_from("Unknown".to_string()).is_err());
    }
}
