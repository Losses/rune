//! Period-scoped details for artist, album and track flyouts.

use super::*;

/// Pre-resolve candidate `track_key`s for an entity flyout using indexed catalog tables
/// so `Artist` and `Album` flyouts do not scan and resolve every track in history.
async fn resolve_entity_candidate_track_keys(
    db: &impl ConnectionTrait,
    entity: &HistoryEntityRef,
    range: Option<&DateRange>,
) -> Result<Option<Vec<String>>> {
    match entity.kind {
        HistoryEntityKind::Track => Ok(Some(vec![entity.key.clone()])),
        HistoryEntityKind::Artist => {
            if let Some(snap_name) = entity.key.strip_prefix("snap_artist:") {
                let snap_values: Vec<&str> = if snap_name == "Unknown Artist" {
                    vec!["Unknown Artist", ""]
                } else {
                    vec![snap_name]
                };
                let mut keys: BTreeSet<String> = history_monthly_track_rollups::Entity::find()
                    .select_only()
                    .column(history_monthly_track_rollups::Column::TrackKey)
                    .distinct()
                    .filter(
                        history_monthly_track_rollups::Column::SnapArtist
                            .is_in(snap_values.iter().copied()),
                    )
                    .into_tuple::<String>()
                    .all(db)
                    .await?
                    .into_iter()
                    .collect();
                if let Some(r) = range {
                    let HybridRangeParts { boundaries, .. } = split_hybrid_range(r)?;
                    for b in boundaries {
                        let ev_keys: Vec<String> = playback_history_events::Entity::find()
                            .select_only()
                            .column(playback_history_events::Column::TrackKey)
                            .distinct()
                            .filter(playback_history_events::Column::LocalDate.gte(&b.start_date))
                            .filter(playback_history_events::Column::LocalDate.lte(&b.end_date))
                            .filter(
                                playback_history_events::Column::SnapArtist
                                    .is_in(snap_values.iter().copied()),
                            )
                            .into_tuple()
                            .all(db)
                            .await?;
                        keys.extend(ev_keys);
                    }
                }
                return Ok(Some(keys.into_iter().collect()));
            }

            let mut track_uuids: Vec<String> = audio_artists::Entity::find()
                .select_only()
                .column(audio_artists::Column::TrackUuid)
                .filter(audio_artists::Column::ArtistUuid.eq(&entity.key))
                .into_tuple()
                .all(db)
                .await?;
            if track_uuids.is_empty() {
                let artist_uuids: Vec<String> = portable_artists::Entity::find()
                    .select_only()
                    .column(portable_artists::Column::SourceUuid)
                    .filter(portable_artists::Column::Name.eq(&entity.key))
                    .into_tuple()
                    .all(db)
                    .await?;
                if !artist_uuids.is_empty() {
                    track_uuids = audio_artists::Entity::find()
                        .select_only()
                        .column(audio_artists::Column::TrackUuid)
                        .filter(audio_artists::Column::ArtistUuid.is_in(artist_uuids))
                        .into_tuple()
                        .all(db)
                        .await?;
                }
            }
            if track_uuids.is_empty() {
                Ok(None)
            } else {
                track_uuids.sort_unstable();
                track_uuids.dedup();
                Ok(Some(track_uuids))
            }
        }
        HistoryEntityKind::Album => {
            if let Some(snap_name) = entity.key.strip_prefix("snap_album:") {
                let mut keys: BTreeSet<String> = history_monthly_track_rollups::Entity::find()
                    .select_only()
                    .column(history_monthly_track_rollups::Column::TrackKey)
                    .distinct()
                    .filter(history_monthly_track_rollups::Column::SnapAlbum.eq(snap_name))
                    .into_tuple::<String>()
                    .all(db)
                    .await?
                    .into_iter()
                    .collect();
                if let Some(r) = range {
                    let HybridRangeParts { boundaries, .. } = split_hybrid_range(r)?;
                    for b in boundaries {
                        let ev_keys: Vec<String> = playback_history_events::Entity::find()
                            .select_only()
                            .column(playback_history_events::Column::TrackKey)
                            .distinct()
                            .filter(playback_history_events::Column::LocalDate.gte(&b.start_date))
                            .filter(playback_history_events::Column::LocalDate.lte(&b.end_date))
                            .filter(playback_history_events::Column::SnapAlbum.eq(snap_name))
                            .into_tuple()
                            .all(db)
                            .await?;
                        keys.extend(ev_keys);
                    }
                }
                return Ok(Some(keys.into_iter().collect()));
            }

            let mut track_uuids: Vec<String> = track_album_sources::Entity::find()
                .select_only()
                .column(track_album_sources::Column::TrackUuid)
                .filter(track_album_sources::Column::AlbumUuid.eq(&entity.key))
                .into_tuple()
                .all(db)
                .await?;
            if track_uuids.is_empty() {
                let album_uuids: Vec<String> = portable_albums::Entity::find()
                    .select_only()
                    .column(portable_albums::Column::SourceUuid)
                    .filter(portable_albums::Column::Name.eq(&entity.key))
                    .into_tuple()
                    .all(db)
                    .await?;
                if !album_uuids.is_empty() {
                    track_uuids = track_album_sources::Entity::find()
                        .select_only()
                        .column(track_album_sources::Column::TrackUuid)
                        .filter(track_album_sources::Column::AlbumUuid.is_in(album_uuids))
                        .into_tuple()
                        .all(db)
                        .await?;
                }
            }
            if track_uuids.is_empty() {
                Ok(None)
            } else {
                track_uuids.sort_unstable();
                track_uuids.dedup();
                Ok(Some(track_uuids))
            }
        }
    }
}

/// Preserve the recorded wall clock across timezone changes and sync.
/// The stored local date and hour are authoritative, even for legacy rows.
fn minute_at(started_at: &str, offset_minutes: i32) -> Option<i32> {
    recorded_timestamp(started_at.to_owned(), offset_minutes)
        .get(14..16)?
        .parse()
        .ok()
}

fn combine(target: &mut PlayStripBin, source: &PlayStripBin) {
    target.plays = target.plays.saturating_add(source.plays);
    target.listened_ms = target.listened_ms.saturating_add(source.listened_ms);
    target.completed_plays = target
        .completed_plays
        .saturating_add(source.completed_plays);
    target.skipped_plays = target.skipped_plays.saturating_add(source.skipped_plays);
}

/// A recorded artist highlight is event-scoped. Chart and catalog keys
/// continue to use their track-level identity, including full-month rollups.
async fn recorded_artist_tracks(
    db: &impl ConnectionTrait,
    range: Option<&DateRange>,
    name: &str,
) -> Result<HashMap<String, TrackAgg>> {
    let rows = event_track_totals(range)
        .filter(playback_history_events::Column::SnapArtist.eq(name))
        .into_model::<TrackTotalsRow>()
        .all(db)
        .await?;
    let mut tracks = HashMap::new();
    merge_track_totals(&mut tracks, rows);
    Ok(tracks)
}

fn matching_events(
    keys: &[String],
    range: Option<&DateRange>,
    recorded_artist: Option<&str>,
) -> sea_orm::Select<playback_history_events::Entity> {
    use playback_history_events::Column as E;
    let mut query = playback_history_events::Entity::find()
        .select_only()
        .filter(E::TrackKey.is_in(keys.iter().map(String::as_str)));
    if let Some(r) = range {
        query = query.filter(E::LocalDate.between(&r.start_date, &r.end_date));
    }
    if let Some(name) = recorded_artist {
        query = query.filter(E::SnapArtist.eq(name));
    }
    query
}

/// One SQL row per active day and outcome. The full strip and the calendar
/// then share the same counts with no per-event fetch for long histories.
async fn play_bins(
    db: &impl ConnectionTrait,
    keys: &[String],
    range: &DateRange,
    recorded_artist: Option<&str>,
) -> Result<(Vec<PlayStripBin>, Vec<PlayStripBin>)> {
    use playback_history_events::Column as E;
    let (start, end) = range.parse_bounds()?;
    let total_days = (end - start).num_days().max(0) + 1;
    let bins = total_days.min(120);
    let mut strip = Vec::with_capacity(bins as usize);
    for b in 0..bins {
        let offset = |i| (i * total_days + bins - 1) / bins;
        strip.push(PlayStripBin {
            bin_index: b as u32,
            start_date: format_ymd(start + Duration::days(offset(b))),
            end_date: format_ymd(start + Duration::days(offset(b + 1) - 1)),
            plays: 0,
            listened_ms: 0,
            completed_plays: 0,
            skipped_plays: 0,
        });
    }
    let mut days = BTreeMap::new();
    for chunk in keys.chunks(SQLITE_IN_CHUNK) {
        let rows = matching_events(chunk, Some(range), recorded_artist)
            .columns([E::LocalDate, E::Outcome])
            .expr_as(Func::count(Expr::col(E::Id)), "plays")
            .expr_as(Func::sum(Expr::col(E::ListenedMs)), "ms")
            .group_by(E::LocalDate)
            .group_by(E::Outcome)
            .into_tuple::<(String, String, i64, i64)>()
            .all(db)
            .await?;
        for (date, outcome, n, ms) in rows {
            let day = days.entry(date.clone()).or_insert_with(|| PlayStripBin {
                bin_index: 0,
                start_date: date.clone(),
                end_date: date,
                plays: 0,
                listened_ms: 0,
                completed_plays: 0,
                skipped_plays: 0,
            });
            let count = n.clamp(0, u32::MAX as i64) as u32;
            day.plays = day.plays.saturating_add(count);
            day.listened_ms = day.listened_ms.saturating_add(ms);
            match PlayOutcome::from_str_lossy(&outcome) {
                PlayOutcome::PlayedThrough => {
                    day.completed_plays = day.completed_plays.saturating_add(count)
                }
                PlayOutcome::Skipped => day.skipped_plays = day.skipped_plays.saturating_add(count),
                PlayOutcome::Partial => (),
            }
        }
    }
    for day in days.values_mut() {
        let offset = (parse_ymd(&day.start_date)? - start).num_days();
        day.bin_index = offset as u32;
        combine(&mut strip[(offset * bins / total_days) as usize], day);
    }
    Ok((strip, days.into_values().collect()))
}

async fn overall_stats(
    db: &impl ConnectionTrait,
    range: Option<&DateRange>,
) -> Result<(i64, Option<i32>)> {
    use history_daily_rollups::Column as D;
    let mut query = history_daily_rollups::Entity::find()
        .select_only()
        .columns([D::Plays, D::HourlyPlaysBlob]);
    if let Some(r) = range {
        query = query.filter(D::LocalDate.between(&r.start_date, &r.end_date));
    }
    let mut hourly = [0; 24];
    let mut plays = 0;
    for (n, blob) in query.into_tuple::<(i32, Vec<u8>)>().all(db).await? {
        add_hourly_plays(&mut hourly, &blob);
        plays += i64::from(n);
    }
    Ok((plays, busiest_hour(&hourly).map(i32::from)))
}

async fn leading_world(db: &impl ConnectionTrait, track_key: &str) -> Result<Option<String>> {
    use media_semantic_map_coords::Column as C;
    Ok(media_semantic_map_coords::Entity::find()
        .select_only()
        .column(C::SectorId)
        .filter(C::TrackUuid.eq(track_key))
        .filter(current_world_condition())
        .order_by_desc(C::UpdatedAt)
        .into_tuple::<String>()
        .one(db)
        .await?)
}

#[derive(Default)]
struct EntityEvents {
    skip_median_ms: Option<i64>,
    max_skip_ms: Option<i64>,
    first: Option<String>,
    max_date: Option<String>,
    hourly: [u32; 24],
    sources: [(i64, i64); 7],
    individual: Vec<EntityPlay>,
}

impl EntityEvents {
    fn add(&mut self, hour: i32, source: &str, outcome: PlayOutcome, count: i64) {
        if let Some(total) = self.hourly.get_mut(hour as usize) {
            *total = total.saturating_add(count.clamp(0, u32::MAX as i64) as u32);
        }
        let stat = &mut self.sources[PlaySourceContext::from_str_lossy(source).index()];
        stat.0 += count;
        if outcome == PlayOutcome::PlayedThrough {
            stat.1 += count;
        }
    }

    fn dates(&mut self, first: &str, last: &str) {
        if self.first.as_deref().is_none_or(|value| first < value) {
            self.first = Some(first.to_owned());
        }
        if self.max_date.as_deref().is_none_or(|value| last > value) {
            self.max_date = Some(last.to_owned());
        }
    }
}

/// Keep a short strip at per-play precision. For a large collection aggregate
/// by recorded local hour, source and outcome in the same indexed queries that
/// collect the first and last dates, independent of the number of plays.
async fn entity_events(
    db: &impl ConnectionTrait,
    keys: &[String],
    range: Option<&DateRange>,
    plays: i64,
    skipped_plays: i64,
    recorded_artist: Option<&str>,
) -> Result<EntityEvents> {
    use playback_history_events::Column as E;
    // The widest drawer has 496 usable pixels. Each mark takes three
    // pixels plus two between adjacent marks. Compact widths regroup sooner.
    const INDIVIDUAL_LIMIT: u64 = (496 + 2) / 5;
    let mut skip_samples = Vec::new();
    let mut events = EntityEvents::default();
    for chunk in keys.chunks(SQLITE_IN_CHUNK) {
        let query = matching_events(chunk, range, recorded_artist);
        if plays <= INDIVIDUAL_LIMIT as i64 {
            let rows = query
                .columns([
                    E::LocalDate,
                    E::LocalHour,
                    E::SnapTitle,
                    E::ListenedMs,
                    E::TrackDurationMs,
                    E::Outcome,
                    E::SourceContext,
                    E::StartedAt,
                    E::LocalTzOffsetMin,
                ])
                .order_by_asc(play_order())
                .limit(INDIVIDUAL_LIMIT)
                .into_tuple::<(String, i32, String, i64, i64, String, String, String, i32)>()
                .all(db)
                .await?;
            for (
                local_date,
                local_hour,
                title,
                listened_ms,
                duration_ms,
                raw_outcome,
                source,
                started_at,
                offset,
            ) in rows
            {
                let outcome = PlayOutcome::from_str_lossy(&raw_outcome);
                events.dates(&local_date, &local_date);
                events.add(local_hour, &source, outcome, 1);
                let local_minute = minute_at(&started_at, offset);
                if outcome == PlayOutcome::Skipped {
                    skip_samples.push(listened_ms);
                }
                events.individual.push(EntityPlay {
                    local_minute,
                    local_date,
                    local_hour,
                    title,
                    listened_ms,
                    duration_ms,
                    outcome,
                });
            }
        } else {
            if skipped_plays > 0 {
                let skips = query
                    .clone()
                    .column(E::ListenedMs)
                    .filter(E::Outcome.eq("skipped"));
                // For a single SQL chunk the exact upper median and maximum
                // can be selected without transferring the entire sample.
                if keys.len() <= SQLITE_IN_CHUNK {
                    let sorted = skips.order_by_desc(E::ListenedMs);
                    events.max_skip_ms = sorted.clone().into_tuple::<i64>().one(db).await?;
                    events.skip_median_ms = sorted
                        .offset(((skipped_plays - 1) / 2) as u64)
                        .into_tuple::<i64>()
                        .one(db)
                        .await?;
                } else {
                    skip_samples.extend(skips.into_tuple::<i64>().all(db).await?);
                }
            }
            let rows = query
                .columns([E::LocalHour, E::SourceContext, E::Outcome])
                .expr_as(Func::min(Expr::col(E::LocalDate)), "min_d")
                .expr_as(Func::max(Expr::col(E::LocalDate)), "max_d")
                .expr_as(Func::count(Expr::col(E::Id)), "n")
                .group_by(E::LocalHour)
                .group_by(E::SourceContext)
                .group_by(E::Outcome)
                .into_tuple::<(i32, String, String, String, String, i64)>()
                .all(db)
                .await?;
            for (hour, source, outcome, first, last, count) in rows {
                events.dates(&first, &last);
                events.add(hour, &source, PlayOutcome::from_str_lossy(&outcome), count);
            }
        }
    }
    if !skip_samples.is_empty() {
        events.max_skip_ms = skip_samples.iter().max().copied();
        events.skip_median_ms = Some(compute_median_i64(&mut skip_samples));
    }
    Ok(events)
}

fn related_entities(
    tracks: &[(String, TrackAgg, ResolvedTrackMeta)],
    kind: HistoryEntityKind,
) -> Vec<RelatedEntityItem> {
    let mut result: HashMap<String, RelatedEntityItem> = HashMap::new();
    for (_, agg, meta) in tracks {
        let mut add = |key: &String, name: &String| {
            let item = result
                .entry(key.clone())
                .or_insert_with(|| RelatedEntityItem {
                    key: key.clone(),
                    name: name.clone(),
                    plays: 0,
                    listened_ms: 0,
                    completed_plays: Some(0),
                });
            *item.completed_plays.get_or_insert(0) += agg.completed_plays;
            item.plays += agg.plays;
            item.listened_ms += agg.listened_ms;
        };
        match kind {
            HistoryEntityKind::Artist => {
                for (key, name) in &meta.artist_entries {
                    add(key, name);
                }
            }
            HistoryEntityKind::Album => {
                if let (Some(key), Some(name)) = (&meta.album_key, &meta.album_title) {
                    add(key, name);
                }
            }
            HistoryEntityKind::Track => unreachable!("tracks are already ranked separately"),
        }
    }
    let mut ranked: Vec<_> = result.into_values().collect();
    partial_top_k(&mut ranked, 8, |a, b| {
        b.plays
            .cmp(&a.plays)
            .then_with(|| b.listened_ms.cmp(&a.listened_ms))
            .then_with(|| a.key.cmp(&b.key))
    });
    ranked
}

/// Q12: Entity Flyout (`Artist`, `Album`, or `Track`) within `PeriodScope`.
/// Uses hybrid interior months and exact boundary days. Only short histories
/// cross the bridge as individual playback events.
pub async fn query_entity_flyout(
    db: &DatabaseConnection,
    entity: &HistoryEntityRef,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
) -> Result<EntityFlyoutResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    let (start, end) = comparable_bounds(&resolved);
    let tx = begin_rollup_read(db, start, end).await?;

    let recorded_artist = match entity.kind {
        HistoryEntityKind::Artist => entity.key.strip_prefix(RECORDED_ARTIST_PREFIX),
        _ => None,
    };
    let (all_tracks, previous_tracks) = if let Some(name) = recorded_artist {
        let current = recorded_artist_tracks(&tx, resolved.current.as_ref(), name).await?;
        let previous = match resolved.previous.as_ref() {
            Some(r) => recorded_artist_tracks(&tx, Some(r), name).await?,
            None => HashMap::new(),
        };
        (current, previous)
    } else {
        let candidate_keys =
            resolve_entity_candidate_track_keys(&tx, entity, resolved.current.as_ref()).await?;
        let all_tracks = aggregate_tracks_hybrid_for_keys(
            &tx,
            resolved.current.as_ref(),
            candidate_keys.as_deref(),
        )
        .await?;
        let previous_tracks = if let Some(previous) = resolved.previous.as_ref() {
            // A snapshot name can belong to a different set of tracks in a
            // previous partial month. Live UUIDs use the same catalog candidates.
            let previous_keys = if entity.key.starts_with("snap_") {
                resolve_entity_candidate_track_keys(&tx, entity, Some(previous)).await?
            } else {
                candidate_keys
            };
            aggregate_tracks_hybrid_for_keys(&tx, Some(previous), previous_keys.as_deref()).await?
        } else {
            HashMap::new()
        };
        (all_tracks, previous_tracks)
    };
    // A matching snapshot on a live artist's track belongs to its catalog
    // UUID, not to the recorded fallback credit.
    let fallback = recorded_artist.map(|name| HistoryEntityRef {
        kind: HistoryEntityKind::Artist,
        key: format!("snap_artist:{name}"),
    });
    let chart_entity = fallback.as_ref().unwrap_or(entity);
    let artist_matches = |key: &str, name: &str| {
        key == chart_entity.key || (recorded_artist.is_none() && name == chart_entity.key)
    };
    let (meta, prev_meta) = resolve_track_metadata_pair(
        &tx,
        &all_tracks,
        (!previous_tracks.is_empty()).then_some(&previous_tracks),
    )
    .await?;
    let matches = |tk: &str, m: &ResolvedTrackMeta| match entity.kind {
        HistoryEntityKind::Track => tk == entity.key,
        HistoryEntityKind::Artist => m
            .artist_entries
            .iter()
            .any(|(key, name)| artist_matches(key, name)),
        HistoryEntityKind::Album => {
            m.album_key.as_deref() == Some(entity.key.as_str())
                || m.album_title.as_deref() == Some(entity.key.as_str())
        }
    };
    let previous_plays = resolved.previous.as_ref().map(|_| {
        previous_tracks
            .iter()
            .filter(|(key, _)| prev_meta.get(*key).is_some_and(|m| matches(key, m)))
            .map(|(_, agg)| agg.plays)
            .sum()
    });
    let (period_plays, overall_peak_hour) = overall_stats(&tx, resolved.current.as_ref()).await?;

    let mut matched_tracks: Vec<(String, TrackAgg, ResolvedTrackMeta)> = Vec::new();
    let mut display_name = recorded_artist.unwrap_or(&entity.key).to_owned();

    for (tk, agg) in all_tracks {
        let Some(m) = meta.get(&tk) else { continue };
        if matches(&tk, m) {
            match entity.kind {
                HistoryEntityKind::Track => display_name = m.title.clone(),
                HistoryEntityKind::Artist => {
                    if let Some((_, name)) = m
                        .artist_entries
                        .iter()
                        .find(|(key, name)| artist_matches(key, name))
                    {
                        display_name = name.clone();
                    }
                }
                HistoryEntityKind::Album => {
                    if let Some(title) = &m.album_title {
                        display_name = title.clone();
                    }
                }
            }
            matched_tracks.push((tk, agg, m.clone()));
        }
    }

    let plays: i64 = matched_tracks.iter().map(|(_, a, _)| a.plays).sum();
    let listened_ms: i64 = matched_tracks.iter().map(|(_, a, _)| a.listened_ms).sum();
    let completed_plays: i64 = matched_tracks
        .iter()
        .map(|(_, a, _)| a.completed_plays)
        .sum();
    let skipped_plays: i64 = matched_tracks.iter().map(|(_, a, _)| a.skipped_plays).sum();

    let matched_keys: Vec<String> = matched_tracks.iter().map(|(tk, _, _)| tk.clone()).collect();

    let events = entity_events(
        &tx,
        &matched_keys,
        resolved.current.as_ref(),
        plays,
        skipped_plays,
        recorded_artist,
    )
    .await?;
    let rank = credits::rank(
        &tx,
        chart_entity,
        resolved.current.as_ref(),
        plays,
        listened_ms,
    )
    .await?;
    let album_count = matched_tracks
        .iter()
        .filter_map(|(_, _, meta)| meta.album_key.as_deref())
        .collect::<BTreeSet<_>>()
        .len() as i32;
    let track_count = matched_tracks.len() as i32;
    let mut sources = source_stats(&events.sources);
    sources.retain(|s| s.plays > 0);
    sources.sort_by_key(|s| std::cmp::Reverse(s.plays));
    let first_played_date = events.first;
    // Track totals already selected the latest instant, with the event ID
    // breaking ties. A long history needs just one primary-key lookup, even
    // when its tracks span several SQL chunks.
    let last = if let Some(play) = events.individual.last() {
        Some((play.local_date.clone(), play.local_hour, play.local_minute))
    } else if let Some((_, track, _)) = matched_tracks
        .iter()
        .max_by_key(|(_, agg, _)| &agg.last_play_order)
    {
        use playback_history_events::Column as E;
        playback_history_events::Entity::find_by_id(track.last_event_id()?)
            .select_only()
            .columns([
                E::LocalDate,
                E::LocalHour,
                E::StartedAt,
                E::LocalTzOffsetMin,
            ])
            .into_tuple::<(String, i32, String, i32)>()
            .one(&tx)
            .await?
            .map(|(date, hour, stamp, offset)| (date, hour, minute_at(&stamp, offset)))
    } else {
        None
    };
    let last_played_date = last.as_ref().map(|(date, _, _)| date.clone());
    let last_played_time =
        last.and_then(|(_, hour, minute)| minute.map(|m| format!("{hour:02}:{m:02}")));
    let artists = if entity.kind != HistoryEntityKind::Artist {
        related_entities(&matched_tracks, HistoryEntityKind::Artist)
    } else {
        Vec::new()
    };
    let albums = if entity.kind != HistoryEntityKind::Album {
        related_entities(&matched_tracks, HistoryEntityKind::Album)
    } else {
        Vec::new()
    };

    let strip_range = resolved.current.clone().or_else(|| {
        first_played_date
            .clone()
            .zip(events.max_date.clone())
            .map(|(s, e)| DateRange {
                start_date: s,
                end_date: e,
            })
    });

    let (play_strip, daily_plays) = match strip_range {
        Some(sr) if !matched_keys.is_empty() => {
            play_bins(&tx, &matched_keys, &sr, recorded_artist).await?
        }
        _ => (vec![], vec![]),
    };

    partial_top_k(&mut matched_tracks, 12, |a, b| {
        b.1.plays
            .cmp(&a.1.plays)
            .then_with(|| b.1.listened_ms.cmp(&a.1.listened_ms))
            .then_with(|| a.0.cmp(&b.0))
    });
    let sound_world = if let Some((key, _, _)) = matched_tracks.first() {
        leading_world(&tx, key).await?
    } else {
        None
    };
    tx.commit().await?;
    let top_tracks = matched_tracks
        .into_iter()
        .map(|(tk, agg, m)| RelatedEntityItem {
            key: tk,
            name: m.title,
            completed_plays: Some(agg.completed_plays),
            plays: agg.plays,
            listened_ms: agg.listened_ms,
        })
        .collect();

    Ok(EntityFlyoutResponse {
        entity: entity.clone(),
        rank,
        overall_peak_hour,
        daily_plays,
        track_count,
        album_count,
        sound_world,
        last_played_time,
        max_skip_ms: events.max_skip_ms,
        skip_median_ms: events.skip_median_ms,
        display_name,
        plays,
        listened_ms,
        completed_plays,
        skipped_plays,
        first_played_date,
        last_played_date,
        play_strip,
        top_tracks,
        period_plays,
        previous_plays,
        hourly_plays: events.hourly,
        sources,
        artists,
        albums,
        individual_plays: events.individual,
    })
}
