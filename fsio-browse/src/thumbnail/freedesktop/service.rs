//! The freedesktop thumbnail service, `org.freedesktop.thumbnails.Thumbnailer1`
//! on the session bus. Where a desktop runs one (tumbler on Xfce, for one),
//! it draws thumbnails into the shared cache on request.

use std::collections::HashSet;
use std::future::poll_fn;
use std::pin::Pin;
use std::time::{Duration, Instant};

use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::{Connection, Proxy};
use zbus::export::futures_core::Stream;
use zbus::names::OwnedBusName;

const NAME: &str = "org.freedesktop.thumbnails.Thumbnailer1";
const PATH: &str = "/org/freedesktop/thumbnails/Thumbnailer1";

pub(super) struct ThumbnailService {
    proxy: Proxy<'static>,
    /// Types it draws for `file` URIs.
    types: HashSet<String>,
    /// The cache size folders it fills.
    flavors: Vec<String>,
}

impl ThumbnailService {
    /// The session's thumbnail service, if it runs one or can start one.
    pub(super) fn connect() -> Option<Self> {
        let connection = Connection::session().ok()?;
        let bus = DBusProxy::new(&connection).ok()?;
        let offered = |names: Vec<OwnedBusName>| names.iter().any(|name| name.as_str() == NAME);
        if !bus.list_names().is_ok_and(offered) && !bus.list_activatable_names().is_ok_and(offered)
        {
            return None;
        }
        let proxy = Proxy::new_owned(connection, NAME, PATH, NAME).ok()?;
        let (schemes, mimes): (Vec<String>, Vec<String>) = proxy.call("GetSupported", &()).ok()?;
        let types = schemes
            .into_iter()
            .zip(mimes)
            .filter(|(scheme, _)| scheme == "file")
            .map(|(_, mime)| mime)
            .collect();
        let flavors = proxy
            .call("GetFlavors", &())
            .unwrap_or_else(|_| vec!["normal".to_owned(), "large".to_owned()]);
        Some(Self {
            proxy,
            types,
            flavors,
        })
    }

    pub(super) fn handles(&self, mime: &str) -> bool {
        self.types.contains(mime)
    }

    /// The cache folder the service fills that best holds `wanted`: that one
    /// if offered, else the largest offered.
    pub(super) fn flavor(&self, wanted: &str, order: &[&str]) -> Option<String> {
        if self.flavors.iter().any(|flavor| flavor == wanted) {
            return Some(wanted.to_owned());
        }
        order
            .iter()
            .rev()
            .find(|flavor| self.flavors.iter().any(|offered| offered == *flavor))
            .map(|flavor| (*flavor).to_owned())
    }

    /// Ask the service to render `uri` in the `flavor` cache folder and wait
    /// for its D-Bus completion signal (`Ready`, `Error`, or `Finished`) up to
    /// `deadline`.
    ///
    /// Returns `Some(true)` when `Ready` was emitted for `uri`, `Some(false)`
    /// when `Error` or `Finished` ended the job without `Ready`, and `None`
    /// on timeout or D-Bus errors.
    pub(super) fn render(
        &self,
        uri: &str,
        mime: &str,
        flavor: &str,
        deadline: Duration,
    ) -> Option<bool> {
        let end = Instant::now() + deadline;
        let future = async {
            // Subscribe before calling `Queue` so fast completions cannot be missed.
            let mut signals = self.proxy.inner().receive_all_signals().await.ok()?;
            let job: u32 = self
                .proxy
                .inner()
                .call(
                    "Queue",
                    &(vec![uri], vec![mime], flavor, "foreground", 0u32),
                )
                .await
                .ok()?;

            loop {
                let remaining = end.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return None;
                }
                let next = tokio::time::timeout(
                    remaining,
                    poll_fn(|cx| Pin::new(&mut signals).poll_next(cx)),
                )
                .await
                .ok()?;
                let msg = next?;
                let Some(member) = msg.member() else {
                    continue;
                };
                match member.as_str() {
                    "Ready" => {
                        if let Ok((handle, uris)) = msg.body::<(u32, Vec<String>)>()
                            && handle == job
                            && uris.iter().any(|ready_uri| ready_uri == uri)
                        {
                            return Some(true);
                        }
                    }
                    "Error" => {
                        if let Ok((handle, _uris, _code, _message)) =
                            msg.body::<(u32, Vec<String>, i32, String)>()
                            && handle == job
                        {
                            return Some(false);
                        }
                    }
                    "Finished" => {
                        if let Ok(handle) = msg.body::<u32>()
                            && handle == job
                        {
                            return Some(false);
                        }
                    }
                    _ => {}
                }
            }
        };

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread {
                tokio::task::block_in_place(|| handle.block_on(future))
            } else {
                std::thread::scope(|scope| {
                    scope
                        .spawn(move || {
                            let runtime = tokio::runtime::Builder::new_current_thread()
                                .enable_time()
                                .build()
                                .ok()?;
                            runtime.block_on(future)
                        })
                        .join()
                        .ok()
                        .flatten()
                })
            }
        } else {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .ok()?;
            runtime.block_on(future)
        }
    }
}
