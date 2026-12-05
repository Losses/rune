use anyhow::{Context, Result};

use ::database::actions::maintenance::run_database_maintenance;

use crate::{Session, Signal, messages::*};
use crate::{
    library_pool::LibraryHandle,
    utils::{GlobalParams, ParamsExtractor, require_library},
};

impl ParamsExtractor for CompactLibraryDatabaseRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for CompactLibraryDatabaseRequest {
    type Params = Option<LibraryHandle>;
    type Response = CompactLibraryDatabaseResponse;
    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        let report =
            run_database_maintenance(&library.main_db, &library.library_sync.record_store())
                .await
                .context("Failed to run database maintenance")?;
        Ok(Some(CompactLibraryDatabaseResponse {
            call_id: None,
            covers_normalized: report.covers_normalized,
            provenance_slimmed: report.provenance_slimmed,
            bytes_before: report.bytes_before,
            bytes_after: report.bytes_after,
            vacuumed: report.vacuumed,
        }))
    }
}
