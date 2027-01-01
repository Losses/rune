use rinf::{RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

use super::playback::PlayingItemRef;
use crate::rpc::{Slot, UnsupportedReason};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub enum RequestCapability {
    Available,
    Hidden,
    Disabled { reason: CapabilityReason },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub enum CapabilityReason {
    NotImplemented,
    /// Only this device itself can make the call.
    OwnerOnly,
    PeerTooOld,
    AccountRoleMissing,
    /// The grants this controller holds do not allow the call, though the owner could grant it.
    NotAllowed,
    /// The open library is kept on this device, so no other device can use it.
    DeviceOnly,
}

/// One field per request in the catalogue (`native/requests`), named after it.
/// rinf only reads structs written out in source, so this one is kept by hand;
/// `capability_snapshot` builds it from the catalogue, so a missing or extra
/// field fails to compile. Paired devices read it by position, so a request added later goes
/// at the end, never in the middle, and counts in `APPENDED_SINCE_2_0`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, RustSignal)]
pub struct RequestCapabilities {
    pub record_id: Option<String>,
    pub generation: u64,
    pub library_id: Option<String>,
    pub attach_renderer_request: RequestCapability,
    pub detach_renderer_request: RequestCapability,
    pub list_renderers_request: RequestCapability,
    pub handoff_request: RequestCapability,
    pub get_device_grants_request: RequestCapability,
    pub set_device_grants_request: RequestCapability,
    pub list_controllers_request: RequestCapability,
    pub detach_controller_request: RequestCapability,
    pub list_local_libraries_request: RequestCapability,
    pub list_library_records_request: RequestCapability,
    pub remove_library_record_request: RequestCapability,
    pub sync_share_library_request: RequestCapability,
    pub list_peer_libraries_request: RequestCapability,
    pub add_remote_library_request: RequestCapability,
    pub get_sync_settings_request: RequestCapability,
    pub set_sync_settings_request: RequestCapability,
    pub set_download_rule_request: RequestCapability,
    pub remove_download_rule_request: RequestCapability,
    pub test_library_initialized_request: RequestCapability,
    pub close_library_request: RequestCapability,
    pub cancel_task_request: RequestCapability,
    pub scan_audio_library_request: RequestCapability,
    pub analyze_audio_library_request: RequestCapability,
    pub deduplicate_audio_library_request: RequestCapability,
    pub volume_request: RequestCapability,
    pub load_request: RequestCapability,
    pub play_request: RequestCapability,
    pub pause_request: RequestCapability,
    pub next_request: RequestCapability,
    pub previous_request: RequestCapability,
    pub switch_request: RequestCapability,
    pub seek_request: RequestCapability,
    pub remove_request: RequestCapability,
    pub set_playback_mode_request: RequestCapability,
    pub move_playlist_item_request: RequestCapability,
    pub set_realtime_f_f_t_enabled_request: RequestCapability,
    pub set_adaptive_switching_enabled_request: RequestCapability,
    pub set_mix_with_others_request: RequestCapability,
    pub set_ui_visibility_request: RequestCapability,
    pub set_roaming_config_request: RequestCapability,
    pub set_mix_visibility_config_request: RequestCapability,
    pub start_visualizer_request: RequestCapability,
    pub stop_visualizer_request: RequestCapability,
    pub set_visualizer_accent_request: RequestCapability,
    pub set_visualizer_visible_request: RequestCapability,
    pub set_visualizer_viewport_request: RequestCapability,
    pub load_visualizer_preset_request: RequestCapability,
    pub next_visualizer_preset_request: RequestCapability,
    pub previous_visualizer_preset_request: RequestCapability,
    pub random_visualizer_preset_request: RequestCapability,
    pub set_visualizer_scenes_request: RequestCapability,
    pub set_visualizer_log_request: RequestCapability,
    pub set_visualizer_lab_request: RequestCapability,
    pub visualizer_lab_command_request: RequestCapability,
    pub visualizer_lab_request: RequestCapability,
    pub visualizer_plan_request: RequestCapability,
    pub visualizer_support_request: RequestCapability,
    pub visualizer_status_request: RequestCapability,
    pub list_visualizer_presets_request: RequestCapability,
    pub list_visualizer_credits_request: RequestCapability,
    pub sfx_play_request: RequestCapability,
    pub if_analyze_exists_request: RequestCapability,
    pub get_analyze_count_request: RequestCapability,
    pub fetch_media_files_request: RequestCapability,
    pub fetch_media_file_by_ids_request: RequestCapability,
    pub fetch_parsed_media_file_request: RequestCapability,
    pub search_media_file_summary_request: RequestCapability,
    pub get_media_files_count_request: RequestCapability,
    pub get_lyric_by_track_id_request: RequestCapability,
    pub fetch_collection_group_summary_request: RequestCapability,
    pub fetch_collection_groups_request: RequestCapability,
    pub fetch_collection_by_ids_request: RequestCapability,
    pub search_collection_summary_request: RequestCapability,
    pub get_cover_art_ids_by_mix_queries_request: RequestCapability,
    pub get_primary_color_by_track_id_request: RequestCapability,
    pub fetch_all_playlists_request: RequestCapability,
    pub create_playlist_request: RequestCapability,
    pub create_m3u8_playlist_request: RequestCapability,
    pub update_playlist_request: RequestCapability,
    pub remove_playlist_request: RequestCapability,
    pub add_item_to_playlist_request: RequestCapability,
    pub reorder_playlist_item_position_request: RequestCapability,
    pub fetch_playlist_occurrences_request: RequestCapability,
    pub get_playlist_by_id_request: RequestCapability,
    pub fetch_all_mixes_request: RequestCapability,
    pub create_mix_request: RequestCapability,
    pub update_mix_request: RequestCapability,
    pub remove_mix_request: RequestCapability,
    pub add_item_to_mix_request: RequestCapability,
    pub get_mix_by_id_request: RequestCapability,
    pub mix_query_request: RequestCapability,
    pub fetch_mix_queries_request: RequestCapability,
    pub list_semantic_tags_request: RequestCapability,
    pub resolve_mix_query_request: RequestCapability,
    pub load_resolved_items_request: RequestCapability,
    pub handoff_load_request: RequestCapability,
    pub take_back_handoff_block_request: RequestCapability,
    pub cast_resolved_items_request: RequestCapability,
    pub cast_preflight_request: RequestCapability,
    pub refresh_session_request: RequestCapability,
    pub session_snapshot_request: RequestCapability,
    pub playlist_revision_request: RequestCapability,
    pub remote_playlist_revision_request: RequestCapability,
    pub set_liked_request: RequestCapability,
    pub get_liked_request: RequestCapability,
    pub complex_query_request: RequestCapability,
    pub search_for_request: RequestCapability,
    pub fetch_directory_tree_request: RequestCapability,
    pub authenticate_single_service_request: RequestCapability,
    pub authenticate_multiple_service_request: RequestCapability,
    pub logout_single_service_request: RequestCapability,
    pub list_log_request: RequestCapability,
    pub clear_log_request: RequestCapability,
    pub remove_log_request: RequestCapability,
    pub system_info_request: RequestCapability,
    pub register_license_request: RequestCapability,
    pub validate_license_request: RequestCapability,
    pub start_listening_request: RequestCapability,
    pub stop_listening_request: RequestCapability,
    pub get_discovered_device_request: RequestCapability,
    pub list_clients_request: RequestCapability,
    pub list_paired_servers_request: RequestCapability,
    pub get_ssl_certificate_fingerprint_request: RequestCapability,
    pub get_device_alias_request: RequestCapability,
    pub set_device_alias_request: RequestCapability,
    pub get_open_library_request: RequestCapability,
    pub add_trusted_server_request: RequestCapability,
    pub remove_trusted_client_request: RequestCapability,
    pub update_client_status_request: RequestCapability,
    pub edit_hosts_request: RequestCapability,
    pub remove_trusted_server_request: RequestCapability,
    pub server_availability_test_request: RequestCapability,
    pub register_device_on_server_request: RequestCapability,
    pub check_device_on_server_request: RequestCapability,
    pub connect_request: RequestCapability,
    pub fetch_server_certificate_request: RequestCapability,
    pub fetch_remote_file_request: RequestCapability,
    pub remove_item_from_playlist_request: RequestCapability,
    pub register_local_library_request: RequestCapability,
    pub register_remote_control_request: RequestCapability,
    pub register_subsonic_library_request: RequestCapability,
    pub replace_subsonic_credential_request: RequestCapability,
    pub register_open_dal_library_request: RequestCapability,
    pub detect_open_dal_share_data_request: RequestCapability,
    pub open_library_request: RequestCapability,
    pub initialize_node_request: RequestCapability,
    pub run_fs_self_test_request: RequestCapability,
    pub list_file_dialog_places_request: RequestCapability,
    pub resolve_file_dialog_path_request: RequestCapability,
    pub list_file_dialog_folder_request: RequestCapability,
    pub fetch_file_dialog_thumbnail_request: RequestCapability,
    pub create_file_dialog_folder_request: RequestCapability,
    pub rename_file_dialog_entry_request: RequestCapability,
    pub fetch_artist_page_request: RequestCapability,
    pub fetch_artist_section_albums_request: RequestCapability,
    pub pause_reporting_request: RequestCapability,
    pub register_service_library_request: RequestCapability,
    pub sign_in_service_library_request: RequestCapability,
    pub sign_out_service_library_request: RequestCapability,
    pub set_online_lyrics_request: RequestCapability,
    pub prepare_handoff_request: RequestCapability,
    pub cancel_handoff_request: RequestCapability,
    pub empty_library_cleanup_request: RequestCapability,
    pub relayed_load_resolved_items_request: RequestCapability,
    pub relayed_playlist_revision_request: RequestCapability,
    pub get_online_lyrics_request: RequestCapability,
    pub build_collection_m3u8_request: RequestCapability,
    pub compact_library_database_request: RequestCapability,
    pub character_command_request: RequestCapability,
    pub character_status_request: RequestCapability,
    pub sync_apple_music_library_request: RequestCapability,
    pub set_apple_music_sync_mixes_request: RequestCapability,
    pub history_jump_list_request: RequestCapability,
    pub history_overview_core_request: RequestCapability,
    pub history_overview_lazy_request: RequestCapability,
    pub history_deep_page_request: RequestCapability,
    pub history_timeline_request: RequestCapability,
    pub history_entity_flyout_request: RequestCapability,
    pub cosmos_init_request: RequestCapability,
    pub cosmos_node_detail_request: RequestCapability,
    pub cosmos_steer_request: RequestCapability,
    pub history_delete_event_request: RequestCapability,
    pub history_diagnostics_request: RequestCapability,
    pub set_recording_policy_request: RequestCapability,
    pub history_artwork_request: RequestCapability,
    pub cosmos_monthly_journey_request: RequestCapability,
    pub load_with_origin_request: RequestCapability,
    pub cosmos_nearby_request: RequestCapability,
    pub set_visualizer_lyrics_request: RequestCapability,
    pub verify_open_dal_connection_request: RequestCapability,
    pub clear_online_lyrics_cache_request: RequestCapability,
}

impl RequestCapabilities {
    /// How many fields at the end of a snapshot a paired device of an older build may leave
    /// out: those appended since protocol 2.0, the two artist page requests of 2.1, the request
    /// that pauses and reports what it stopped, the three service library requests and the one
    /// that toggles online lyrics, the two local handoff controls, the local empty-folder cleanup
    /// request, the two relayed control requests, the request that reads the online lyrics
    /// setting, the collection export request, the local database maintenance request, the two
    /// desktop assistant requests, the requests that sync an Apple Music library and choose
    /// whether its sync takes Rune's mixes, the sixteen playback history and Cosmos requests,
    /// the request that gives the visualizer the lyrics, the OpenDAL connection verification
    /// request, and the request that clears the online lyrics cache.
    const APPENDED_SINCE_2_0: usize = 38;

    /// Reads a snapshot a paired device sent. A device of an older build ends it before the
    /// fields appended since, so those are read as refused for a device too old to answer them.
    /// An older device reads a newer snapshot, which is longer, as far as its own fields go.
    pub(crate) fn from_peer(payload: &[u8]) -> anyhow::Result<Self> {
        rinf::deserialize(payload).or_else(|error| {
            let too_old = rinf::serialize(&RequestCapability::Disabled {
                reason: CapabilityReason::PeerTooOld,
            })?;
            (1..=Self::APPENDED_SINCE_2_0)
                .find_map(|missing| {
                    rinf::deserialize(&[payload, &too_old.repeat(missing)].concat()).ok()
                })
                .ok_or_else(|| error.into())
        })
    }
}

impl From<Slot> for RequestCapability {
    fn from(slot: Slot) -> Self {
        match slot {
            Slot::Native | Slot::Forward | Slot::Translate => Self::Available,
            Slot::Unsupported {
                reason: UnsupportedReason::NotImplemented,
            } => Self::Hidden,
            Slot::Unsupported {
                reason: UnsupportedReason::OwnerOnly,
            } => Self::Disabled {
                reason: CapabilityReason::OwnerOnly,
            },
            Slot::Unsupported {
                reason: UnsupportedReason::PeerTooOld,
            } => Self::Disabled {
                reason: CapabilityReason::PeerTooOld,
            },
            Slot::Unsupported {
                reason: UnsupportedReason::AccountRoleMissing,
            } => Self::Disabled {
                reason: CapabilityReason::AccountRoleMissing,
            },
        }
    }
}

crate::implement_rinf_rust_signal_trait!(RequestCapabilities);

/// What the current item of this device's player supports of the requests a device answers by
/// the library of the item they name (`RequestRouting::Item` in the catalogue), one field per
/// request, named after it, as that library's implementation declares in its item slots. The
/// open library's [`RequestCapabilities`] cannot say this, as the queue may hold items of other
/// libraries. Sent before the status that first names `item`; Dart applies it only while `item`
/// plays. Kept by hand for rinf like [`RequestCapabilities`]; `item_capability_snapshot` builds
/// it from the catalogue, so a missing or extra field fails to compile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, RustSignal)]
pub struct PlayingItemCapabilities {
    pub item: Option<PlayingItemRef>,
    pub set_liked_request: RequestCapability,
    pub get_liked_request: RequestCapability,
    pub get_lyric_by_track_id_request: RequestCapability,
    pub get_primary_color_by_track_id_request: RequestCapability,
}

crate::implement_rinf_rust_signal_trait!(PlayingItemCapabilities);

#[cfg(test)]
mod tests {
    use anyhow::Result;

    use super::{CapabilityReason, RequestCapabilities, RequestCapability};

    const TOO_OLD: RequestCapability = RequestCapability::Disabled {
        reason: CapabilityReason::PeerTooOld,
    };

    /// A snapshot of this version, and how it is sent. One request of the fields protocol 2.0
    /// has is refused, so a field read from the wrong place shows.
    fn current() -> Result<(RequestCapabilities, Vec<u8>)> {
        // More fields than it has, the rest unread.
        let mut payload = rinf::serialize(&(Some("record".to_owned()), 3_u64, None::<String>))?;
        for _ in 0..1000 {
            payload.extend(rinf::serialize(&RequestCapability::Available)?);
        }
        let current = RequestCapabilities {
            next_request: RequestCapability::Disabled {
                reason: CapabilityReason::NotAllowed,
            },
            ..rinf::deserialize(&payload)?
        };
        let full = rinf::serialize(&current)?;
        Ok((current, full))
    }

    #[test]
    fn a_snapshot_from_a_device_of_protocol_2_0_reads_the_requests_added_since_as_too_old()
    -> Result<()> {
        let (current, full) = current()?;
        // A device of 2.0 sends the same snapshot without the fields appended since.
        let mut appended = rinf::serialize(&[
            current.fetch_artist_page_request,
            current.fetch_artist_section_albums_request,
            current.pause_reporting_request,
            current.register_service_library_request,
            current.sign_in_service_library_request,
            current.sign_out_service_library_request,
            current.set_online_lyrics_request,
            current.prepare_handoff_request,
            current.cancel_handoff_request,
            current.empty_library_cleanup_request,
            current.relayed_load_resolved_items_request,
            current.relayed_playlist_revision_request,
            current.get_online_lyrics_request,
            current.build_collection_m3u8_request,
            current.compact_library_database_request,
            current.character_command_request,
            current.character_status_request,
            current.sync_apple_music_library_request,
            current.set_apple_music_sync_mixes_request,
            current.history_jump_list_request,
            current.history_overview_core_request,
            current.history_overview_lazy_request,
            current.history_deep_page_request,
            current.history_timeline_request,
            current.history_entity_flyout_request,
            current.cosmos_init_request,
            current.cosmos_node_detail_request,
            current.cosmos_steer_request,
            current.history_delete_event_request,
            current.history_diagnostics_request,
            current.set_recording_policy_request,
        ])?;
        appended.extend(rinf::serialize(&[
            current.history_artwork_request,
            current.cosmos_monthly_journey_request,
            current.load_with_origin_request,
            current.cosmos_nearby_request,
            current.set_visualizer_lyrics_request,
            current.verify_open_dal_connection_request,
            current.clear_online_lyrics_cache_request,
        ])?);
        let old = &full[..full.len() - appended.len()];

        assert_eq!(
            RequestCapabilities::from_peer(old)?,
            RequestCapabilities {
                fetch_artist_page_request: TOO_OLD,
                fetch_artist_section_albums_request: TOO_OLD,
                pause_reporting_request: TOO_OLD,
                register_service_library_request: TOO_OLD,
                sign_in_service_library_request: TOO_OLD,
                sign_out_service_library_request: TOO_OLD,
                set_online_lyrics_request: TOO_OLD,
                prepare_handoff_request: TOO_OLD,
                cancel_handoff_request: TOO_OLD,
                empty_library_cleanup_request: TOO_OLD,
                relayed_load_resolved_items_request: TOO_OLD,
                relayed_playlist_revision_request: TOO_OLD,
                get_online_lyrics_request: TOO_OLD,
                build_collection_m3u8_request: TOO_OLD,
                compact_library_database_request: TOO_OLD,
                character_command_request: TOO_OLD,
                character_status_request: TOO_OLD,
                sync_apple_music_library_request: TOO_OLD,
                set_apple_music_sync_mixes_request: TOO_OLD,
                history_jump_list_request: TOO_OLD,
                history_overview_core_request: TOO_OLD,
                history_overview_lazy_request: TOO_OLD,
                history_deep_page_request: TOO_OLD,
                history_timeline_request: TOO_OLD,
                history_entity_flyout_request: TOO_OLD,
                cosmos_init_request: TOO_OLD,
                cosmos_node_detail_request: TOO_OLD,
                cosmos_steer_request: TOO_OLD,
                history_delete_event_request: TOO_OLD,
                history_diagnostics_request: TOO_OLD,
                set_recording_policy_request: TOO_OLD,
                history_artwork_request: TOO_OLD,
                cosmos_monthly_journey_request: TOO_OLD,
                load_with_origin_request: TOO_OLD,
                cosmos_nearby_request: TOO_OLD,
                set_visualizer_lyrics_request: TOO_OLD,
                verify_open_dal_connection_request: TOO_OLD,
                clear_online_lyrics_cache_request: TOO_OLD,
                ..current.clone()
            }
        );
        // A snapshot of this version reads as it is.
        assert_eq!(RequestCapabilities::from_peer(&full)?, current);
        // One that ends before more fields than were appended since 2.0 is not a snapshot.
        let field = rinf::serialize(&RequestCapability::Available)?.len();
        assert!(RequestCapabilities::from_peer(&old[..old.len() - field]).is_err());
        Ok(())
    }

    #[test]
    fn a_snapshot_from_a_device_of_protocol_2_1_reads_the_service_library_requests_as_too_old()
    -> Result<()> {
        let (current, full) = current()?;
        // A device of a 2.1 build before them sends the same snapshot without the service
        // library fields appended last.
        let mut appended = rinf::serialize(&[
            current.register_service_library_request,
            current.sign_in_service_library_request,
            current.sign_out_service_library_request,
            current.set_online_lyrics_request,
            current.prepare_handoff_request,
            current.cancel_handoff_request,
            current.empty_library_cleanup_request,
            current.relayed_load_resolved_items_request,
            current.relayed_playlist_revision_request,
            current.get_online_lyrics_request,
            current.build_collection_m3u8_request,
            current.compact_library_database_request,
            current.character_command_request,
            current.character_status_request,
            current.sync_apple_music_library_request,
            current.set_apple_music_sync_mixes_request,
            current.history_jump_list_request,
            current.history_overview_core_request,
            current.history_overview_lazy_request,
            current.history_deep_page_request,
            current.history_timeline_request,
            current.history_entity_flyout_request,
            current.cosmos_init_request,
            current.cosmos_node_detail_request,
            current.cosmos_steer_request,
            current.history_delete_event_request,
            current.history_diagnostics_request,
            current.set_recording_policy_request,
        ])?;
        appended.extend(rinf::serialize(&[
            current.history_artwork_request,
            current.cosmos_monthly_journey_request,
            current.load_with_origin_request,
            current.cosmos_nearby_request,
            current.set_visualizer_lyrics_request,
            current.verify_open_dal_connection_request,
            current.clear_online_lyrics_cache_request,
        ])?);
        let old = &full[..full.len() - appended.len()];

        assert_eq!(
            RequestCapabilities::from_peer(old)?,
            RequestCapabilities {
                register_service_library_request: TOO_OLD,
                sign_in_service_library_request: TOO_OLD,
                sign_out_service_library_request: TOO_OLD,
                set_online_lyrics_request: TOO_OLD,
                prepare_handoff_request: TOO_OLD,
                cancel_handoff_request: TOO_OLD,
                empty_library_cleanup_request: TOO_OLD,
                relayed_load_resolved_items_request: TOO_OLD,
                relayed_playlist_revision_request: TOO_OLD,
                get_online_lyrics_request: TOO_OLD,
                build_collection_m3u8_request: TOO_OLD,
                compact_library_database_request: TOO_OLD,
                character_command_request: TOO_OLD,
                character_status_request: TOO_OLD,
                sync_apple_music_library_request: TOO_OLD,
                set_apple_music_sync_mixes_request: TOO_OLD,
                history_jump_list_request: TOO_OLD,
                history_overview_core_request: TOO_OLD,
                history_overview_lazy_request: TOO_OLD,
                history_deep_page_request: TOO_OLD,
                history_timeline_request: TOO_OLD,
                history_entity_flyout_request: TOO_OLD,
                cosmos_init_request: TOO_OLD,
                cosmos_node_detail_request: TOO_OLD,
                cosmos_steer_request: TOO_OLD,
                history_delete_event_request: TOO_OLD,
                history_diagnostics_request: TOO_OLD,
                set_recording_policy_request: TOO_OLD,
                history_artwork_request: TOO_OLD,
                cosmos_monthly_journey_request: TOO_OLD,
                load_with_origin_request: TOO_OLD,
                cosmos_nearby_request: TOO_OLD,
                set_visualizer_lyrics_request: TOO_OLD,
                verify_open_dal_connection_request: TOO_OLD,
                clear_online_lyrics_cache_request: TOO_OLD,
                ..current.clone()
            }
        );
        Ok(())
    }

    #[test]
    fn a_peer_without_nearby_keeps_its_other_history_capabilities() -> Result<()> {
        let (current, full) = current()?;
        let since = rinf::serialize(&[
            current.cosmos_nearby_request,
            current.set_visualizer_lyrics_request,
            current.verify_open_dal_connection_request,
            current.clear_online_lyrics_cache_request,
        ])?;
        let previous = &full[..full.len() - since.len()];
        assert_eq!(
            RequestCapabilities::from_peer(previous)?,
            RequestCapabilities {
                cosmos_nearby_request: TOO_OLD,
                set_visualizer_lyrics_request: TOO_OLD,
                verify_open_dal_connection_request: TOO_OLD,
                clear_online_lyrics_cache_request: TOO_OLD,
                ..current
            }
        );
        Ok(())
    }

    #[test]
    fn a_peer_without_visualizer_lyrics_keeps_its_other_capabilities() -> Result<()> {
        let (current, full) = current()?;
        let field = rinf::serialize(&[
            current.set_visualizer_lyrics_request,
            current.verify_open_dal_connection_request,
            current.clear_online_lyrics_cache_request,
        ])?;
        let previous = &full[..full.len() - field.len()];
        assert_eq!(
            RequestCapabilities::from_peer(previous)?,
            RequestCapabilities {
                set_visualizer_lyrics_request: TOO_OLD,
                verify_open_dal_connection_request: TOO_OLD,
                clear_online_lyrics_cache_request: TOO_OLD,
                ..current
            }
        );
        Ok(())
    }

    #[test]
    fn a_peer_without_clear_online_lyrics_cache_keeps_its_other_capabilities() -> Result<()> {
        let (current, full) = current()?;
        let field = rinf::serialize(&[current.clear_online_lyrics_cache_request])?;
        let previous = &full[..full.len() - field.len()];
        assert_eq!(
            RequestCapabilities::from_peer(previous)?,
            RequestCapabilities {
                clear_online_lyrics_cache_request: TOO_OLD,
                ..current
            }
        );
        Ok(())
    }

    #[test]
    fn the_requests_added_since_protocol_2_0_are_the_last_of_a_snapshot() -> Result<()> {
        // Paired devices read a snapshot by position, so a request in the middle would move
        // every later one for a device of 2.0, in both directions.
        let (current, full) = current()?;
        let refused = RequestCapability::Disabled {
            reason: CapabilityReason::AccountRoleMissing,
        };
        let appended = [
            RequestCapabilities {
                fetch_artist_page_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                fetch_artist_section_albums_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                pause_reporting_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                register_service_library_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                sign_in_service_library_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                sign_out_service_library_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                set_online_lyrics_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                prepare_handoff_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                cancel_handoff_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                empty_library_cleanup_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                relayed_load_resolved_items_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                relayed_playlist_revision_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                get_online_lyrics_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                build_collection_m3u8_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                compact_library_database_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                character_command_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                character_status_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                sync_apple_music_library_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                set_apple_music_sync_mixes_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                history_jump_list_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                history_overview_core_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                history_overview_lazy_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                history_deep_page_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                history_timeline_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                history_entity_flyout_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                cosmos_init_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                cosmos_node_detail_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                cosmos_steer_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                history_delete_event_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                history_diagnostics_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                set_recording_policy_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                history_artwork_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                cosmos_monthly_journey_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                load_with_origin_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                cosmos_nearby_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                set_visualizer_lyrics_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                verify_open_dal_connection_request: refused,
                ..current.clone()
            },
            RequestCapabilities {
                clear_online_lyrics_cache_request: refused,
                ..current.clone()
            },
        ];
        assert_eq!(appended.len(), RequestCapabilities::APPENDED_SINCE_2_0);
        let one = rinf::serialize(&RequestCapability::Available)?.len();
        let of_2_0 = full.len() - appended.len() * one;
        for (place, snapshot) in appended.iter().enumerate() {
            let sent = rinf::serialize(snapshot)?;
            let differs = full.iter().zip(&sent).position(|(a, b)| a != b);
            assert_eq!(differs, Some(of_2_0 + place * one));
        }
        Ok(())
    }
}
