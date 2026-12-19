use anyhow::Result;
use discovery::access_policy::PeerIdentity;
use std::sync::Arc;
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
use sysinfo::System;
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
use sysinfo::Users;

use crate::{
    Session, Signal,
    messages::*,
    node::NodeContext,
    utils::{GlobalParams, ParamsExtractor},
};

impl ParamsExtractor for GetOpenLibraryRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for GetOpenLibraryRequest {
    type Params = Arc<NodeContext>;
    type Response = GetOpenLibraryResponse;

    async fn handle(
        &self,
        node: Self::Params,
        session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let peer = session.map(|session| PeerIdentity {
            fingerprint: session.fingerprint,
            public_key: session.public_key,
        });
        Ok(Some(GetOpenLibraryResponse {
            library_id: node
                .current_ui()
                .await
                .ok()
                .and_then(|params| params.library_id)
                .filter(|library_id| {
                    peer.as_ref()
                        .is_none_or(|peer| node.access_policy.library_visible(peer, *library_id))
                })
                .map(|library_id| library_id.to_string()),
            call_id: request.call_id,
        }))
    }
}

impl ParamsExtractor for SystemInfoRequest {
    type Params = ();

    fn extract_params(&self, _: &GlobalParams) -> Self::Params {}
}

impl Signal for SystemInfoRequest {
    type Params = ();
    type Response = SystemInfoResponse;

    async fn handle(
        &self,
        _: Self::Params,
        _session: Option<Session>,
        _: &Self,
    ) -> Result<Option<Self::Response>> {
        // sysinfo does not build for iOS, so the system fields stay empty there; tvOS follows iOS
        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
        let (system_name, system_kernel_version, system_os_version, system_host_name, users) = (
            System::name().unwrap_or_default(),
            System::kernel_version().unwrap_or_default(),
            System::os_version().unwrap_or_default(),
            System::host_name().unwrap_or_default(),
            Users::new_with_refreshed_list()
                .into_iter()
                .map(|x| x.name().to_owned())
                .collect(),
        );
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        let (system_name, system_kernel_version, system_os_version, system_host_name, users) = (
            if cfg!(target_os = "tvos") {
                "tvOS"
            } else {
                "iOS"
            }
            .to_owned(),
            String::new(),
            String::new(),
            String::new(),
            Vec::new(),
        );

        Ok(Some(SystemInfoResponse {
            call_id: None,
            build_date: option_env!("VERGEN_BUILD_DATE")
                .unwrap_or_default()
                .to_owned(),
            build_sha: option_env!("VERGEN_GIT_SHA").unwrap_or_default().to_owned(),
            build_commit_timestamp: option_env!("VERGEN_GIT_COMMIT_TIMESTAMP")
                .unwrap_or_default()
                .to_owned(),
            build_rustc_semver: option_env!("VERGEN_RUSTC_SEMVER")
                .unwrap_or_default()
                .to_owned(),
            system_name,
            system_kernel_version,
            system_os_version,
            system_host_name,
            users,
        }))
    }
}
