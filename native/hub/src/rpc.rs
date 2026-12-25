use std::future::Future;
use std::pin::Pin;

use anyhow::Result;
use rinf::DartSignal;
use serde::{Serialize, de::DeserializeOwned};
use thiserror::Error;

pub use crate::macros::RequestScope;
use crate::macros::{BodyLibraries, RequestAccess, RequestSlots, RequestTranslator};
use crate::request_error::ExpectedRequestError;
use crate::utils::{GlobalParams, ParamsExtractor};
use crate::{Signal, TypedRequest};

/// Why an implementation cannot execute a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum UnsupportedReason {
    #[error("not implemented")]
    NotImplemented,
    #[error("only available on the owning device")]
    OwnerOnly,
    #[error("peer needs a newer protocol version")]
    PeerTooOld,
    #[error("account role is missing")]
    AccountRoleMissing,
}

/// Execution assigned to one catalogue request on an implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Native,
    Forward,
    Translate,
    Unsupported { reason: UnsupportedReason },
}

/// Scope and typed slot access generated from the request catalogue.
pub trait TargetRequest: TypedRequest {
    const SCOPE: RequestScope;
    const ACCESS: RequestAccess;
    const BODY_LIBRARIES: BodyLibraries;
    const INTRODUCED_MINOR: u32;
    /// Whether this device answers the request by the library of the item it names, whichever
    /// library the UI has open.
    const ROUTED_BY_ITEM: bool = false;

    fn slot(slots: &RequestSlots) -> Slot;

    fn set_slot(_slots: &mut RequestSlots, _slot: Slot) {}

    /// Visits the libraries the request names, for a request another device may be sent: one
    /// that devices serve to each other, which names them as [`NamedLibraries`] says. A
    /// request only this device serves names none here.
    fn visit_forwarded_libraries<'a>(&'a self, _visit: &mut dyn FnMut(&'a str)) {}

    /// Whether the request, for one another device may be sent, lists items of a library
    /// `kept` names, as [`NamedLibraries::lists_kept`] says.
    fn forwarded_lists_kept(&self, _kept: &dyn Fn(&str) -> bool) -> bool {
        false
    }

    /// Leaves out of the request, for one another device may be sent, the items
    /// [`Self::forwarded_lists_kept`] finds.
    fn leave_kept_out_of_forwarded(&mut self, _kept: &dyn Fn(&str) -> bool) {}

    fn translate<'a>(
        &'a self,
        _translator: &'a dyn RequestTranslator,
    ) -> RequestTranslationFuture<'a, Self::Response> {
        Box::pin(async {
            Err(ExpectedRequestError::Unsupported {
                request: Self::wire_name(),
                reason: UnsupportedReason::NotImplemented,
            }
            .into())
        })
    }
}

pub(crate) type RequestTranslationFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<Option<T>>> + Send + 'a>>;

/// The libraries a message names, found from its type. Messages derive it with
/// `requests::NamedLibraries`; only a type that holds a library id implements it by hand.
pub trait NamedLibraries {
    /// Whether any value of this type can name a library.
    const NAMES_LIBRARY: bool;

    /// Visit the id of every library this value names, as it appears on the wire.
    fn visit_libraries<'a>(&'a self, visit: &mut dyn FnMut(&'a str));

    /// Whether the value lists items of a library `kept` names: items it names only to skip
    /// or select them, without reading their libraries, so it does not name those libraries.
    fn lists_kept(&self, _kept: &dyn Fn(&str) -> bool) -> bool {
        false
    }

    /// Leaves out the items [`Self::lists_kept`] finds.
    fn leave_out_kept(&mut self, _kept: &dyn Fn(&str) -> bool) {}
}

macro_rules! names_no_library {
    ($($type:ty),*) => {
        $(
            impl NamedLibraries for $type {
                const NAMES_LIBRARY: bool = false;

                fn visit_libraries<'a>(&'a self, _visit: &mut dyn FnMut(&'a str)) {}
            }
        )*
    };
}

names_no_library!(bool, i8, u8, i32, u32, u64, f32, f64, String);

impl<T: NamedLibraries> NamedLibraries for Option<T> {
    const NAMES_LIBRARY: bool = T::NAMES_LIBRARY;

    fn visit_libraries<'a>(&'a self, visit: &mut dyn FnMut(&'a str)) {
        if let Some(value) = self {
            value.visit_libraries(visit);
        }
    }

    fn lists_kept(&self, kept: &dyn Fn(&str) -> bool) -> bool {
        self.as_ref().is_some_and(|value| value.lists_kept(kept))
    }

    fn leave_out_kept(&mut self, kept: &dyn Fn(&str) -> bool) {
        if let Some(value) = self {
            value.leave_out_kept(kept);
        }
    }
}

impl<T: NamedLibraries> NamedLibraries for Vec<T> {
    const NAMES_LIBRARY: bool = T::NAMES_LIBRARY;

    fn visit_libraries<'a>(&'a self, visit: &mut dyn FnMut(&'a str)) {
        for value in self {
            value.visit_libraries(visit);
        }
    }

    fn lists_kept(&self, kept: &dyn Fn(&str) -> bool) -> bool {
        self.iter().any(|value| value.lists_kept(kept))
    }

    fn leave_out_kept(&mut self, kept: &dyn Fn(&str) -> bool) {
        for value in self {
            value.leave_out_kept(kept);
        }
    }
}

pub(crate) async fn dispatch_gui_request<R>(
    params: &GlobalParams,
    request: &R,
) -> Result<Option<<R as TypedRequest>::Response>>
where
    R: TargetRequest
        + Signal<Response = <R as TypedRequest>::Response, Params = <R as ParamsExtractor>::Params>
        + ParamsExtractor
        + DartSignal
        + Serialize
        + Clone,
    <R as TypedRequest>::Response: DeserializeOwned,
{
    // A player change chooses the new player before it ends the local player's tenure, so
    // taking the tenure first means a request routed to the local player holds the tenure
    // that the next change ends.
    let local_tenure = params.node.local_player_tenure()?;
    let implementation = params.node.implementation_for_scope::<R>()?;
    if R::SCOPE != RequestScope::Session || !implementation.is_local() {
        return Box::pin(implementation.run(params, request)).await;
    }
    // Once another player is current, a local request still resolving stops without editing or
    // starting the local player. One that already sent a command did so before the change's
    // pause, because the change waits for the request to stop before it pauses.
    let running = local_tenure.enter().await?;
    let response = tokio::select! {
        biased;
        () = local_tenure.ended() => Err(ExpectedRequestError::PlayerChanged.into()),
        response = Box::pin(implementation.run(params, request)) => response,
    };
    drop(running);
    response
}

/// A request introduced in a protocol minor newer than the peer's cannot run there;
/// a slot that is already unsupported keeps its own reason.
pub(crate) fn narrow_slot(slot: Slot, introduced_minor: u32, peer_minor: u32) -> Slot {
    match slot {
        Slot::Unsupported { .. } => slot,
        _ if introduced_minor > peer_minor => Slot::Unsupported {
            reason: UnsupportedReason::PeerTooOld,
        },
        _ => slot,
    }
}

#[cfg(test)]
mod tests {
    use super::{RequestSlots, Slot, TargetRequest, UnsupportedReason};
    use crate::messages::{
        FetchAllPlaylistsRequest, FetchArtistPageRequest, FetchArtistSectionAlbumsRequest,
        FetchCollectionByIdsRequest, FetchMediaFileByIdsRequest, GetLikedRequest, PlayRequest,
        SearchForRequest, SetLikedRequest, SetPlaybackModeRequest,
    };
    use subsonic::{SubsonicProbe, SubsonicRoles};

    #[test]
    fn subsonic_slots_whitelist_search_and_result_fetches() {
        let slots = RequestSlots::subsonic(
            &SubsonicProbe {
                api_version: "1.16.1".into(),
                open_subsonic: false,
                server_type: None,
                server_version: None,
                extensions: Vec::new(),
                roles: SubsonicRoles::default(),
                roles_known: true,
            },
            true,
        );
        assert_eq!(SearchForRequest::slot(&slots), Slot::Translate);
        assert_eq!(FetchMediaFileByIdsRequest::slot(&slots), Slot::Translate);
        assert_eq!(FetchCollectionByIdsRequest::slot(&slots), Slot::Translate);
        assert_eq!(SetLikedRequest::slot(&slots), Slot::Native);
        assert_eq!(GetLikedRequest::slot(&slots), Slot::Native);
        assert_eq!(
            PlayRequest::slot(&slots),
            Slot::Unsupported {
                reason: UnsupportedReason::AccountRoleMissing
            }
        );
        assert_eq!(FetchAllPlaylistsRequest::slot(&slots), Slot::Translate);

        let jukebox = RequestSlots::subsonic(
            &SubsonicProbe {
                api_version: "1.16.1".into(),
                open_subsonic: false,
                server_type: None,
                server_version: None,
                extensions: Vec::new(),
                roles: SubsonicRoles {
                    jukebox_role: true,
                    ..Default::default()
                },
                roles_known: true,
            },
            false,
        );
        assert_eq!(PlayRequest::slot(&jukebox), Slot::Translate);
        assert_eq!(SetPlaybackModeRequest::slot(&jukebox), Slot::Translate);
    }

    #[test]
    fn each_library_declares_the_artist_page_in_its_own_table() {
        let unsupported = Slot::Unsupported {
            reason: UnsupportedReason::NotImplemented,
        };
        // The open local library answers it itself and Subsonic never did, and a Rune peer
        // forwards it as it does the other library requests.
        assert_eq!(
            FetchArtistPageRequest::slot(&RequestSlots::local()),
            Slot::Native
        );
        let subsonic = RequestSlots::subsonic(
            &SubsonicProbe {
                api_version: "1.16.1".into(),
                open_subsonic: false,
                server_type: None,
                server_version: None,
                extensions: Vec::new(),
                roles: SubsonicRoles::default(),
                roles_known: true,
            },
            true,
        );
        assert_eq!(FetchArtistPageRequest::slot(&subsonic), unsupported);
        assert_eq!(
            FetchArtistPageRequest::slot(&RequestSlots::rune()),
            Slot::Forward
        );
        // Its albums go the same way.
        assert_eq!(
            FetchArtistSectionAlbumsRequest::slot(&RequestSlots::local()),
            Slot::Native
        );
        assert_eq!(
            FetchArtistSectionAlbumsRequest::slot(&subsonic),
            unsupported
        );
        assert_eq!(
            FetchArtistSectionAlbumsRequest::slot(&RequestSlots::rune()),
            Slot::Forward
        );
    }
}

#[cfg(test)]
mod narrow_tests {
    use super::{Slot, UnsupportedReason, narrow_slot};

    #[test]
    fn requests_newer_than_the_peer_minor_are_unsupported() {
        let too_old = Slot::Unsupported {
            reason: UnsupportedReason::PeerTooOld,
        };
        assert_eq!(narrow_slot(Slot::Forward, 1, 0), too_old);
        assert_eq!(narrow_slot(Slot::Forward, 1, 1), Slot::Forward);
        assert_eq!(narrow_slot(Slot::Forward, 0, 3), Slot::Forward);
        let owner_only = Slot::Unsupported {
            reason: UnsupportedReason::OwnerOnly,
        };
        assert_eq!(narrow_slot(owner_only, 2, 0), owner_only);
    }

    #[test]
    fn artist_requests_are_not_forwarded_to_a_peer_of_minor_zero() {
        use super::TargetRequest;
        use crate::macros::RequestSlots;
        use crate::messages::{FetchArtistPageRequest, FetchArtistSectionAlbumsRequest};
        let too_old = Slot::Unsupported {
            reason: UnsupportedReason::PeerTooOld,
        };
        let mut old_peer = RequestSlots::rune();
        old_peer.narrow_to_minor(0);
        assert_eq!(FetchArtistPageRequest::slot(&old_peer), too_old);
        assert_eq!(FetchArtistSectionAlbumsRequest::slot(&old_peer), too_old);
        let mut new_peer = RequestSlots::rune();
        new_peer.narrow_to_minor(1);
        assert_eq!(FetchArtistPageRequest::slot(&new_peer), Slot::Forward);
        assert_eq!(
            FetchArtistSectionAlbumsRequest::slot(&new_peer),
            Slot::Forward
        );
    }
}
