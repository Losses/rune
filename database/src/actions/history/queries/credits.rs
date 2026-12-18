//! Lightweight chart credits shared by the overview caption and entity rank.
//! A rank must include entries below the displayed top k, but needs neither
//! artwork nor track metadata, previous periods or first-listen statistics.
use super::*;
use crate::actions::resolved_metadata::query_models;
use sea_orm::{
    ExprTrait, QueryTrait,
    sea_query::{Query, UnionType},
};

#[derive(FromQueryResult)]
struct Credit {
    live_key: Option<String>,
    credit_name: String,
    plays: i64,
    listened_ms: i64,
}

impl Credit {
    fn key(&self, kind: HistoryEntityKind) -> std::borrow::Cow<'_, str> {
        if let Some(key) = &self.live_key {
            return key.as_str().into();
        }
        if kind == HistoryEntityKind::Artist {
            let name = if self.credit_name.is_empty() {
                "Unknown Artist"
            } else {
                &self.credit_name
            };
            format!("snap_artist:{name}").into()
        } else {
            format!("snap_album:{}", self.credit_name).into()
        }
    }
}

/// Reduce the monthly and at most two boundary scans to one row per track
/// *before* joining a many-to-many credit. SQLite's single MAX() selects
/// the snapshot from the most recent row, just as in the main chart query.
async fn credits(
    db: &impl ConnectionTrait,
    range: Option<&DateRange>,
    kind: HistoryEntityKind,
    hour: Option<u8>,
) -> Result<Vec<Credit>> {
    use history_monthly_track_rollups::{Column as M, Entity as Monthly};
    use playback_history_events::{Column as E, Entity as Events};
    let artist = kind == HistoryEntityKind::Artist;
    let parts = range.map(split_hybrid_range).transpose()?;
    let interior = parts.as_ref().and_then(|p| p.interior.as_ref());
    let mut segments = Vec::with_capacity(3);
    if hour.is_none() && (range.is_none() || interior.is_some()) {
        let mut query = Monthly::find()
            .select_only()
            .column(M::TrackKey)
            .column_as(
                if artist { M::SnapArtist } else { M::SnapAlbum },
                "snapshot",
            )
            .expr_as(Func::max(Expr::col(M::LastPlayOrder)), "last_at")
            .expr_as(Func::sum(Expr::col(M::Plays)), "n")
            .expr_as(Func::sum(Expr::col(M::ListenedMs)), "ms")
            .group_by(M::TrackKey);
        if let Some((start, end)) = interior {
            query = query.filter(M::YearMonth.between(start, end));
        }
        segments.push(query.into_query());
    }
    // Hourly rollups contain no credits. This path uses the covering
    // prefix of idx_phe_hour_date_track to restrict events before the join.
    let events = || {
        Events::find()
            .select_only()
            .column(E::TrackKey)
            .column_as(
                if artist { E::SnapArtist } else { E::SnapAlbum },
                "snapshot",
            )
            .expr_as(Func::max(play_order()), "last_at")
            .expr_as(Func::count(Expr::col(E::Id)), "n")
            .expr_as(Func::sum(Expr::col(E::ListenedMs)), "ms")
            .group_by(E::TrackKey)
    };
    if let Some(hour) = hour {
        let mut q = events().filter(E::LocalHour.eq(i32::from(hour)));
        if let Some(r) = range {
            q = q.filter(E::LocalDate.between(&r.start_date, &r.end_date));
        }
        segments.push(q.into_query());
    } else if let Some(parts) = parts {
        for b in parts.boundaries {
            segments.push(
                events()
                    .filter(E::LocalDate.between(b.start_date, b.end_date))
                    .into_query(),
            );
        }
    }
    let Some(mut by_track) = segments.pop() else {
        return Ok(Vec::new());
    };
    if !segments.is_empty() {
        for query in segments {
            by_track.union(UnionType::All, query);
        }
        let field = |k: &str| Expr::col((Alias::new("parts"), Alias::new(k)));
        by_track = Query::select()
            .expr(field("track_key"))
            .expr(field("snapshot"))
            .expr_as(Func::max(field("last_at")), "last_at")
            .expr_as(Func::sum(field("n")), "n")
            .expr_as(Func::sum(field("ms")), "ms")
            .from_subquery(by_track, "parts")
            .group_by_col(Alias::new("track_key"))
            .to_owned();
    }
    let field = |k: &str| Expr::col((Alias::new("tracks"), Alias::new(k)));
    let mut q = Query::select();
    q.from_subquery(by_track, "tracks");
    let (key, name) = if artist {
        use audio_artists::{Column as L, Entity as Links};
        use portable_artists::{Column as A, Entity as Artists};
        q.left_join(
            Links,
            Expr::col((Links, L::TrackUuid)).eq(field("track_key")),
        )
        .left_join(
            Artists,
            Expr::col((Artists, A::SourceUuid)).equals((Links, L::ArtistUuid)),
        );
        (
            Expr::col((Artists, A::SourceUuid)),
            Expr::col((Artists, A::Name)),
        )
    } else {
        use portable_albums::{Column as A, Entity as Albums};
        use track_album_sources::{Column as L, Entity as Links};
        q.left_join(
            Links,
            Expr::col((Links, L::TrackUuid)).eq(field("track_key")),
        )
        .left_join(
            Albums,
            Expr::col((Albums, A::SourceUuid)).equals((Links, L::AlbumUuid)),
        );
        (
            Expr::col((Albums, A::SourceUuid)),
            Expr::col((Albums, A::Name)),
        )
    };
    q.expr_as(key, "live_key")
        .expr_as(Func::coalesce([name, field("snapshot")]), "credit_name")
        .expr_as(Func::sum(field("n")), "plays")
        .expr_as(Func::sum(field("ms")), "listened_ms")
        .group_by_columns(["live_key", "credit_name"].map(Alias::new));
    query_models(db, &q).await
}

pub(super) async fn rank(
    db: &impl ConnectionTrait,
    entity: &HistoryEntityRef,
    range: Option<&DateRange>,
    plays: i64,
    listened_ms: i64,
) -> Result<Option<i32>> {
    if plays == 0 {
        return Ok(None);
    }
    let beats = |n: i64, ms: i64, k: &str| (n, ms, entity.key.as_str()) > (plays, listened_ms, k);
    let ahead = if entity.kind == HistoryEntityKind::Track {
        aggregate_track_plays_hybrid(db, range)
            .await?
            .iter()
            .filter(|(k, t)| beats(t.plays, t.listened_ms, k))
            .count()
    } else {
        let raw_rows = credits(db, range, entity.kind, None).await?;
        let mut merged: HashMap<String, Credit> = HashMap::with_capacity(raw_rows.len());
        for mut r in raw_rows {
            if entity.kind == HistoryEntityKind::Artist
                && r.live_key.is_none()
                && r.credit_name.is_empty()
            {
                r.credit_name = "Unknown Artist".to_owned();
            }
            let key = r.key(entity.kind).into_owned();
            merged
                .entry(key)
                .and_modify(|existing| {
                    existing.plays += r.plays;
                    existing.listened_ms += r.listened_ms;
                })
                .or_insert(r);
        }
        let rows: Vec<Credit> = merged.into_values().collect();
        let target = rows
            .iter()
            .find(|r| r.key(entity.kind) == entity.key)
            .or_else(|| rows.iter().find(|r| r.credit_name == entity.key));
        let Some(target) = target else {
            return Ok(None);
        };
        // A historical highlight may include only some of the plays that
        // the chart assigns to the track's latest credit. Do not invent a
        // chart rank for a different total.
        if (target.plays, target.listened_ms) != (plays, listened_ms) {
            return Ok(None);
        }
        let target_key = target.key(entity.kind);
        rows.iter()
            .filter(|r| entity.kind == HistoryEntityKind::Artist || !r.credit_name.is_empty())
            .filter(|r| {
                (r.plays, r.listened_ms, target_key.as_ref())
                    > (plays, listened_ms, r.key(entity.kind).as_ref())
            })
            .count()
    };
    Ok(i32::try_from(ahead + 1).ok())
}

/// Monthly calendars highlight duration. Year, week and all-time bars
/// highlight volume. Resolve ties in chronological order, as in the chart.
pub(super) async fn busiest_artist(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    days: &[CalendarDayCell],
) -> Result<Option<String>> {
    let length = match scope {
        PeriodScope::All => 4,
        PeriodScope::Year { .. } => 7,
        _ => 10,
    };
    let mut groups = BTreeMap::new();
    for day in days {
        let key = day.local_date.get(..length).unwrap_or(&day.local_date);
        let group = groups
            .entry(key)
            .or_insert((0_i64, &day.local_date, &day.local_date));
        group.0 += if matches!(scope, PeriodScope::Month { .. }) {
            day.listened_ms
        } else {
            i64::from(day.plays)
        };
        group.1 = std::cmp::min(group.1, &day.local_date);
        group.2 = std::cmp::max(group.2, &day.local_date);
    }
    let Some((_, start, end)) = groups.into_values().rev().max_by_key(|g| g.0) else {
        return Ok(None);
    };
    let range = DateRange {
        start_date: start.clone(),
        end_date: end.clone(),
    };
    leading_artist(db, Some(&range), None).await
}

pub(super) async fn leading_artist(
    db: &DatabaseConnection,
    range: Option<&DateRange>,
    hour: Option<u8>,
) -> Result<Option<String>> {
    let artist = HistoryEntityKind::Artist;
    Ok(credits(db, range, artist, hour)
        .await?
        .into_iter()
        .filter(|r| !r.credit_name.is_empty())
        .max_by(|a, b| {
            (a.plays, a.listened_ms, b.key(artist)).cmp(&(b.plays, b.listened_ms, a.key(artist)))
        })
        .map(|r| r.credit_name))
}
