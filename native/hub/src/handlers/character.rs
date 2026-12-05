use anyhow::Result;

use crate::character::{self, Action};
use crate::messages::*;
use crate::utils::{GlobalParams, ParamsExtractor};
use crate::{Session, Signal};

impl ParamsExtractor for CharacterCommandRequest {
    type Params = ();

    fn extract_params(&self, _all_params: &GlobalParams) -> Self::Params {}
}

impl Signal for CharacterCommandRequest {
    type Params = ();
    type Response = CharacterCommandResponse;

    async fn handle(
        &self,
        _: Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let action = Action::from(self.command.clone());
        let request_id = character::command(&self.character, action).await?;
        Ok(Some(CharacterCommandResponse {
            character: self.character.clone(),
            request_id,
            call_id: None,
        }))
    }
}

impl ParamsExtractor for CharacterStatusRequest {
    type Params = ();

    fn extract_params(&self, _all_params: &GlobalParams) -> Self::Params {}
}

impl Signal for CharacterStatusRequest {
    type Params = ();
    type Response = CharacterStatusResponse;

    async fn handle(
        &self,
        _: Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        Ok(Some(character::status(&self.character).await?))
    }
}
