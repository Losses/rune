use std::collections::HashSet;

use anyhow::Result;
use database::test_fixtures::{
    causal_library::{self, local_file},
    fixtures,
};
use database::{
    actions::mixes::{
        QueryOperator, QueryParseError, add_item_to_mix, create_mix, executable_mix_queries,
        query_mix_media_files, query_mix_media_files_with_seed, replace_mix_queries,
    },
    connection::RecommendationDbConnection,
    entities::{media_files, mixes},
    error::ExpectedError,
    mix_operator::{MixOperator, UnknownOperator},
};
use sea_orm::{ActiveModelTrait, ActiveValue, Database, DatabaseConnection, EntityTrait};
use std::collections::BTreeSet;
use uuid::Uuid;

/// A parameter each operator accepts.
fn sample_parameter(operator: MixOperator) -> &'static str {
    use database::mix_operator::ParameterKind;
    match operator.parameter_kind() {
        ParameterKind::Flag => "true",
        ParameterKind::Number | ParameterKind::Limit => "7",
        ParameterKind::Float => "0.5",
        ParameterKind::Station => "night",
        ParameterKind::Reference(_) => "3",
        ParameterKind::Directory => "/music",
        ParameterKind::Text => "Example",
        ParameterKind::Uuid => "4eb9390a-9065-44e6-bcd0-972f2446f462",
        ParameterKind::ArtistSection => "3:appears_on",
    }
}

#[test]
fn every_operator_round_trips_through_the_syntax() {
    for operator in MixOperator::ALL {
        let parameter = sample_parameter(operator);
        let parsed = QueryOperator::parse(operator.syntax(), parameter).unwrap();
        assert_eq!(parsed.operator(), operator);
        assert_eq!(
            parsed.syntax(),
            (operator.syntax(), parameter.to_owned()),
            "{}",
            operator.syntax()
        );
    }
}

#[test]
fn unknown_operators_and_bad_parameters_are_typed_errors() {
    assert_eq!(
        QueryOperator::parse("lib::nothing", "1"),
        Err(QueryParseError::UnknownOperator(UnknownOperator(
            "lib::nothing".into()
        )))
    );
    assert_eq!(
        QueryOperator::parse("lib::artist", "not a number"),
        Err(QueryParseError::InvalidParameter {
            operator: MixOperator::LibArtist,
            parameter: "not a number".into(),
        })
    );
    assert_eq!(
        QueryOperator::parse("pipe::limit", "-1"),
        Err(QueryParseError::InvalidParameter {
            operator: MixOperator::PipeLimit,
            parameter: "-1".into(),
        })
    );
}

#[tokio::test]
async fn clauses_come_back_from_storage_as_written_and_unknown_ones_are_refused() -> Result<()> {
    let db = Database::connect("sqlite::memory:").await?;
    let actor = Uuid::new_v4();
    fixtures::migrate(&db, actor).await?;
    let library = fixtures::open_library(db.clone(), actor, Some(Uuid::new_v4())).await?;
    let store = library.record_store();

    // Every operator that points at no stored row is written and read back unchanged.
    let clauses: Vec<(String, String)> = MixOperator::ALL
        .into_iter()
        .filter(|operator| operator.target_collection().is_none())
        .map(|operator| {
            (
                operator.syntax().to_owned(),
                sample_parameter(operator).to_owned(),
            )
        })
        .collect();
    let mix = create_mix(
        &db,
        &store,
        "operators".into(),
        "m".into(),
        None,
        false,
        clauses.clone(),
    )
    .await?;
    assert_eq!(executable_mix_queries(&db, mix.id).await?, clauses);
    // No mix is a scriptlet; the synced flag is stored as false.
    let stored = mixes::Entity::find_by_id(mix.id).one(&db).await?.unwrap();
    assert!(!stored.scriptlet_mode);

    // Text that is no operator, or an operator with a parameter it cannot read, is refused
    // before anything is stored.
    let error = replace_mix_queries(
        &db,
        &store,
        mix.id,
        &mix.source_uuid,
        vec![("lib::nothing".into(), "1".into())],
        None,
    )
    .await
    .unwrap_err();
    assert!(
        error
            .downcast_ref::<ExpectedError>()
            .is_some_and(|error| matches!(error, ExpectedError::InvalidInput { .. })),
        "{error:#}"
    );
    assert!(
        replace_mix_queries(
            &db,
            &store,
            mix.id,
            &mix.source_uuid,
            vec![("lib::all".into(), "maybe".into())],
            None,
        )
        .await
        .is_err()
    );
    assert_eq!(executable_mix_queries(&db, mix.id).await?, clauses);
    let error = add_item_to_mix(&db, &store, mix.id, "lib::nothing".into(), "1".into())
        .await
        .unwrap_err();
    assert!(
        error
            .downcast_ref::<ExpectedError>()
            .is_some_and(|error| matches!(error, ExpectedError::InvalidInput { .. }))
    );

    // A query with an operator nobody knows fails instead of being skipped.
    let error = query_mix_media_files(
        &db,
        &RecommendationDbConnection::new(),
        vec![("lib::nothing".into(), "1".into())],
        0,
        10,
        &[],
    )
    .await
    .unwrap_err();
    assert!(
        error
            .downcast_ref::<ExpectedError>()
            .is_some_and(|error| matches!(error, ExpectedError::InvalidInput { .. }))
    );
    Ok(())
}

/// The file names a single directory clause selects.
async fn directory_selection(
    db: &DatabaseConnection,
    operator: &str,
    directory: &str,
) -> Result<BTreeSet<String>> {
    let files = query_mix_media_files(
        db,
        &RecommendationDbConnection::new(),
        vec![(operator.into(), directory.into())],
        0,
        100,
        &[],
    )
    .await?;
    Ok(files.into_iter().map(|file| file.file_name).collect())
}

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[tokio::test]
async fn directory_names_are_matched_literally() -> Result<()> {
    let db = Database::connect("sqlite::memory:").await?;
    fixtures::migrate(&db, Uuid::new_v4()).await?;
    // Each file is named after its directory, so a result set reads as the directories selected.
    let directories = [
        "A%_ space",
        "A%_ space/Live",
        "Axx space",
        "Axx space/Live",
        "Rock_1",
        "Rock_1/Live",
        "RockA1/Live",
        "Esc\\%",
        "Esc\\%/Live",
        "Esc\\x/Live",
        "Music/Rock",
        "Music/Rock/Live",
        "Music/Rockabilly",
    ];
    for (id, directory) in (1..).zip(directories) {
        let file = causal_library::local_file(&db, id, Uuid::new_v4(), directory).await?;
        let mut update: media_files::ActiveModel = file.into();
        update.directory = ActiveValue::Set(directory.into());
        update.update(&db).await?;
    }

    let deep = "lib::directory.deep";
    assert_eq!(
        directory_selection(&db, deep, "/A%_ space").await?,
        names(&["A%_ space", "A%_ space/Live"])
    );
    assert_eq!(
        directory_selection(&db, deep, "/Rock_1").await?,
        names(&["Rock_1", "Rock_1/Live"])
    );
    assert_eq!(
        directory_selection(&db, deep, "/Esc\\%").await?,
        names(&["Esc\\%", "Esc\\%/Live"])
    );
    assert_eq!(
        directory_selection(&db, deep, "/Music/Rock").await?,
        names(&["Music/Rock", "Music/Rock/Live"])
    );
    assert_eq!(
        directory_selection(&db, "lib::directory.shallow", "/A%_ space").await?,
        names(&["A%_ space"])
    );
    Ok(())
}

#[tokio::test]
async fn root_directory_mix_includes_descendants_and_keeps_home_filters() -> Result<()> {
    let db = Database::connect("sqlite::memory:").await?;
    let device = Uuid::new_v4();
    fixtures::migrate(&db, device).await?;
    for (id, name, directory, plays) in [
        (1, "top", "", 1),
        (2, "middle", "child", 2),
        (3, "bottom", "child/grandchild", 3),
    ] {
        let file = local_file(&db, id, Uuid::new_v4(), name).await?;
        let mut update: media_files::ActiveModel = file.into();
        update.directory = ActiveValue::Set(directory.into());
        update.update(&db).await?;
        causal_library::fixture_statistics(&db, id, device, 0, plays, "now").await?;
    }
    causal_library::fixture_like(&db, 3, true, "now").await?;

    let deep = "lib::directory.deep";
    assert_eq!(
        directory_selection(&db, deep, "/").await?,
        names(&["top", "middle", "bottom"])
    );
    assert_eq!(
        directory_selection(&db, deep, "/child").await?,
        names(&["middle", "bottom"])
    );
    let recommendations = RecommendationDbConnection::new();
    for (clause, value, expected) in [
        ("filter::liked", "true", vec![3]),
        ("sort::playedthrough", "false", vec![3, 2, 1]),
        ("lib::track", "1", vec![1, 2, 3]),
    ] {
        let rows = query_mix_media_files(
            &db,
            &recommendations,
            vec![(deep.into(), "/".into()), (clause.into(), value.into())],
            0,
            10,
            &[],
        )
        .await?;
        let mut ids: Vec<_> = rows.iter().map(|file| file.id).collect();
        if clause == "lib::track" {
            ids.sort_unstable();
        }
        assert_eq!(ids, expected, "{clause}");
    }
    Ok(())
}

#[tokio::test]
async fn explicit_track_order_is_global_across_pages() -> Result<()> {
    let db = Database::connect("sqlite::memory:").await?;
    let actor = Uuid::new_v4();
    fixtures::migrate(&db, actor).await?;
    let recommend_db = RecommendationDbConnection::new();

    for id in 1..=101 {
        local_file(&db, id, Uuid::new_v4(), &format!("track-{id:04}")).await?;
    }

    let expected: Vec<i32> = (1..=101).rev().collect();
    let queries: Vec<(String, String)> = expected
        .iter()
        .map(|id| ("lib::track".to_owned(), id.to_string()))
        .collect();

    let mut actual = Vec::new();
    let mut cursor = 0;
    loop {
        let page =
            query_mix_media_files(&db, &recommend_db, queries.clone(), cursor, 100, &[]).await?;
        let len = page.len();
        actual.extend(page.into_iter().map(|file| file.id));
        if len < 100 {
            break;
        }
        cursor += len;
    }

    assert_eq!(actual, expected);
    Ok(())
}

#[tokio::test]
async fn seeded_random_mix_pages_without_duplicates_or_drops() -> Result<()> {
    let db = Database::connect("sqlite::memory:").await?;
    let actor = Uuid::new_v4();
    fixtures::migrate(&db, actor).await?;
    let recommend_db = RecommendationDbConnection::new();

    for id in 1..=250 {
        local_file(&db, id, Uuid::new_v4(), &format!("random-{id:04}")).await?;
    }

    let queries = vec![("lib::random".to_owned(), "150".to_owned())];
    let seed = Some(0x5eed_1234_u64);

    let single_shot: Vec<i32> =
        query_mix_media_files_with_seed(&db, &recommend_db, queries.clone(), 0, 500, &[], seed)
            .await?
            .into_iter()
            .map(|file| file.id)
            .collect();
    assert_eq!(single_shot.len(), 150);

    let mut paged = Vec::new();
    let mut cursor = 0;
    loop {
        let page = query_mix_media_files_with_seed(
            &db,
            &recommend_db,
            queries.clone(),
            cursor,
            100,
            &[],
            seed,
        )
        .await?;
        let len = page.len();
        paged.extend(page.into_iter().map(|file| file.id));
        if len < 100 {
            break;
        }
        cursor += len;
    }

    assert_eq!(paged.len(), 150);
    assert_eq!(paged.iter().copied().collect::<HashSet<_>>().len(), 150);
    assert_eq!(paged, single_shot);
    Ok(())
}

#[test]
fn artist_page_operators_read_their_parameters_whole() {
    use database::mix_operator::ArtistSection;
    assert_eq!(
        QueryOperator::parse("lib::artist_section", "12:eps").unwrap(),
        QueryOperator::LibArtistSection(12, ArtistSection::Eps)
    );
    assert_eq!(
        QueryOperator::parse("lib::artist_tracks", "12").unwrap(),
        QueryOperator::LibArtistTracks(12)
    );
    for parameter in ["12", "12:", "x:eps", "12:Eps", "12:appears-on"] {
        assert_eq!(
            QueryOperator::parse("lib::artist_section", parameter),
            Err(QueryParseError::InvalidParameter {
                operator: MixOperator::LibArtistSection,
                parameter: parameter.into(),
            }),
            "{parameter}"
        );
    }
}

#[tokio::test]
async fn semantic_mix_errors_when_library_has_tracks_but_no_local_semantic_analysis() -> Result<()>
{
    let db = Database::connect("sqlite::memory:").await?;
    let actor = Uuid::new_v4();
    fixtures::migrate(&db, actor).await?;
    let _track = local_file(&db, 1, actor, "/music").await?;

    let res = query_mix_media_files(
        &db,
        &RecommendationDbConnection::new(),
        vec![("pipe::station".into(), "night".into())],
        0,
        10,
        &[],
    )
    .await;
    assert!(
        res.is_err(),
        "Semantic mix must return Err when tracks exist but 0 local semantic tone rows exist"
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn insert_semantic_tone_row(
    db: &DatabaseConnection,
    file: &media_files::Model,
    bpm: f64,
    bpm_confidence: f64,
    feel_hz: f64,
    tones_json: &str,
    channels_json: &str,
    tags_json: &str,
) -> Result<()> {
    use sea_orm::{ConnectionTrait, Statement};
    let hash = format!("hash-{}", file.id);
    let size = 4096_i64;
    let mut update: media_files::ActiveModel = file.clone().into();
    update.content_hash = ActiveValue::Set(Some(hash.clone()));
    update.content_size = ActiveValue::Set(Some(size));
    update.update(db).await?;

    let emb_blob = semantic_tone::pack_f32_blob(&[0.5, 0.5, 0.5, 0.5]).unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO media_analysis_semantic_tone (
            file_id, analysis_version, source_hash, source_size, source_uuid,
            model_sha256, bpm, bpm_confidence, feel_hz, key_id,
            tones_json, channels_json, tags_json,
            embedding_dim, embedding_blob, updated_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        [
            file.id.into(),
            semantic_tone::CURRENT_ANALYSIS_VERSION.into(),
            hash.into(),
            size.into(),
            file.source_uuid.clone().into(),
            "test-model-sha256".to_owned().into(),
            bpm.into(),
            bpm_confidence.into(),
            feel_hz.into(),
            0i32.into(),
            tones_json.to_owned().into(),
            channels_json.to_owned().into(),
            tags_json.to_owned().into(),
            4i32.into(),
            emb_blob.into(),
            "2026-12-09T00:00:00Z".to_owned().into(),
        ],
    ))
    .await?;
    Ok(())
}

#[test]
fn flat_semantic_operators_parse_and_reject_invalid_inputs() {
    use database::mix_operator::{TagKind, ToneAxis, ToneMode};

    assert_eq!(
        QueryOperator::parse("pipe::station", "midnight").unwrap(),
        QueryOperator::PipeStation("midnight".into())
    );
    assert!(QueryOperator::parse("pipe::station", "invalid_channel").is_err());
    assert!(QueryOperator::parse("pipe::semantic_dsl", "CHANNEL(\"night\")").is_err());
    assert!(QueryOperator::parse("pipe::semantic_tone", "night").is_err());

    assert_eq!(
        QueryOperator::parse("filter::tag.mood.not", "melancholic").unwrap(),
        QueryOperator::FilterTag {
            kind: Some(TagKind::Mood),
            negated: true,
            term: "melancholic".into(),
        }
    );
    assert_eq!(
        QueryOperator::parse("filter::tag.instrument", "piano").unwrap(),
        QueryOperator::FilterTag {
            kind: Some(TagKind::Instrument),
            negated: false,
            term: "piano".into(),
        }
    );
    assert_eq!(
        QueryOperator::parse("filter::tone.bpm.min", "120").unwrap(),
        QueryOperator::FilterTone {
            axis: ToneAxis::Bpm,
            mode: ToneMode::Min,
            value: 120.0,
        }
    );
    assert_eq!(
        QueryOperator::parse("filter::tone.valence.target", "0.4").unwrap(),
        QueryOperator::FilterTone {
            axis: ToneAxis::Valence,
            mode: ToneMode::Target,
            value: 0.4,
        }
    );

    for bad_float in ["NaN", "inf", "-inf", "abc"] {
        assert!(
            QueryOperator::parse("filter::tone.energy.min", bad_float).is_err(),
            "expected error for {bad_float}"
        );
    }
    for bad_sigma in ["0", "-0.5", "NaN"] {
        assert!(
            QueryOperator::parse("filter::tone.energy.sigma", bad_sigma).is_err(),
            "expected error for sigma={bad_sigma}"
        );
    }
}

#[tokio::test]
async fn flat_semantic_operators_evaluate_stations_tags_not_bounds_and_gaussian() -> Result<()> {
    let db = Database::connect("sqlite::memory:").await?;
    let actor = Uuid::new_v4();
    fixtures::migrate(&db, actor).await?;
    let recommend_db = RecommendationDbConnection::new();

    let t1 = local_file(&db, 1, Uuid::new_v4(), "chill-night").await?;
    let t2 = local_file(&db, 2, Uuid::new_v4(), "dance-peak").await?;
    let t3 = local_file(&db, 3, Uuid::new_v4(), "acoustic-morning").await?;
    // Unanalyzed 4th track verifies mixed-library exclusion whenever semantic clauses are present.
    let _t4 = local_file(&db, 4, Uuid::new_v4(), "unanalyzed-track").await?;

    insert_semantic_tone_row(
        &db,
        &t1,
        92.0,
        0.85,
        1.5,
        r#"{"valence":0.35,"arousal":0.25,"energy":0.30,"danceability":0.40,"acousticness":0.70,"instrumentalness":0.80}"#,
        r#"{"night":0.92,"morning":0.20,"dance":0.15}"#,
        r#"{"mood:melancholic":0.85,"genre:lo_fi":0.90,"instrument:piano":0.75}"#,
    )
    .await?;
    insert_semantic_tone_row(
        &db,
        &t2,
        126.0,
        0.95,
        2.1,
        r#"{"valence":0.80,"arousal":0.90,"energy":0.88,"danceability":0.94,"acousticness":0.10,"instrumentalness":0.20}"#,
        r#"{"night":0.40,"morning":0.50,"dance":0.95}"#,
        r#"{"mood:melancholic":0.05,"genre:electronic":0.95,"instrument:synth":0.90}"#,
    )
    .await?;
    insert_semantic_tone_row(
        &db,
        &t3,
        108.0,
        0.88,
        1.8,
        r#"{"valence":0.72,"arousal":0.45,"energy":0.52,"danceability":0.55,"acousticness":0.85,"instrumentalness":0.40}"#,
        r#"{"night":0.30,"morning":0.88,"dance":0.35}"#,
        r#"{"mood:melancholic":0.30,"genre:lo_fi":0.45,"instrument:piano":0.92}"#,
    )
    .await?;

    // Station gating & ranking: night canonical threshold is 0.52 -> only t1 (0.92) passes;
    // t2 (0.40) and t3 (0.30) are gated out by PipeStation default Some(spec.threshold).
    let night: Vec<i32> = query_mix_media_files(
        &db,
        &recommend_db,
        vec![("pipe::station".into(), "night".into())],
        0,
        10,
        &[],
    )
    .await?
    .into_iter()
    .map(|f| f.id)
    .collect();
    assert_eq!(night, vec![1]);

    // Multi-track ranking above threshold & multi-station membership (no Softmax):
    // Add t5 with night=0.75 and dance=0.80 so both t1 (0.92) & t5 (0.75) pass night,
    // and t2 (0.95) & t5 (0.80) pass dance (t5 belongs to multiple stations simultaneously).
    let t5 = local_file(&db, 5, Uuid::new_v4(), "night-dance-crossover").await?;
    insert_semantic_tone_row(
        &db,
        &t5,
        122.0,
        0.90,
        2.0,
        r#"{"valence":0.65,"arousal":0.75,"energy":0.80,"danceability":0.85,"acousticness":0.20,"instrumentalness":0.30}"#,
        r#"{"night":0.75,"morning":0.25,"dance":0.80,"energetic":0.78}"#,
        r#"{"mood:film":0.88,"genre:ambient":0.72,"genre:game":0.91,"genre:hip_hop":0.67,"mood:dramatic":0.90}"#,
    )
    .await?;

    let night_ranked: Vec<i32> = query_mix_media_files(
        &db,
        &recommend_db,
        vec![("pipe::station".into(), "night".into())],
        0,
        10,
        &[],
    )
    .await?
    .into_iter()
    .map(|f| f.id)
    .collect();
    assert_eq!(night_ranked, vec![1, 5]);

    let dance_ranked: Vec<i32> = query_mix_media_files(
        &db,
        &recommend_db,
        vec![("pipe::station".into(), "dance".into())],
        0,
        10,
        &[],
    )
    .await?
    .into_iter()
    .map(|f| f.id)
    .collect();
    assert_eq!(dance_ranked, vec![2, 5]);

    let energetic_ranked: Vec<i32> = query_mix_media_files(
        &db,
        &recommend_db,
        vec![("pipe::station".into(), "energetic".into())],
        0,
        10,
        &[],
    )
    .await?
    .into_iter()
    .map(|f| f.id)
    .collect();
    assert_eq!(energetic_ranked, vec![5]);

    // LEGACY_V1_TAG_ALIASES deterministic resolution in Mix Studio queries:
    // mood:movie -> mood:film, mood:ambiental -> genre:ambient, mood:game -> genre:game,
    // genre:hip-hop -> genre:hip_hop; drama does NOT alias to dramatic; deleted stock tags return empty.
    for (op, param, expected) in [
        ("filter::tag.mood", "movie", vec![5]),
        ("filter::tag", "movie", vec![5]),
        ("filter::tag.mood", "ambiental", vec![5]),
        ("filter::tag.mood", "game", vec![5]),
        ("filter::tag.genre", "hip-hop", vec![5]),
        ("filter::tag.mood", "drama", vec![]),
        ("filter::tag.mood", "corporate", vec![]),
    ] {
        let ids: Vec<i32> = query_mix_media_files(
            &db,
            &recommend_db,
            vec![(op.into(), param.into())],
            0,
            10,
            &[],
        )
        .await?
        .into_iter()
        .map(|f| f.id)
        .collect();
        assert_eq!(ids, expected, "alias check failed for {op}={param}");
    }

    // Tag inclusion & .not exclusion (1.0 - score):
    // mood:melancholic.not -> t5 (1.0), t2 (0.95), t3 (0.70), t1 (0.15)
    let not_melancholic: Vec<i32> = query_mix_media_files(
        &db,
        &recommend_db,
        vec![("filter::tag.mood.not".into(), "melancholic".into())],
        0,
        10,
        &[],
    )
    .await?
    .into_iter()
    .map(|f| f.id)
    .collect();
    assert_eq!(not_melancholic, vec![5, 2, 3, 1]);

    // Unqualified tag resolves across mood/genre/instrument: piano -> t3 (0.92), t1 (0.75)
    let piano: Vec<i32> = query_mix_media_files(
        &db,
        &recommend_db,
        vec![("filter::tag".into(), "piano".into())],
        0,
        10,
        &[],
    )
    .await?
    .into_iter()
    .map(|f| f.id)
    .collect();
    assert_eq!(piano, vec![3, 1]);

    // Hard min/max tone bounds on BPM (100..=120 -> only t3 at 108 BPM)
    let bpm_band: Vec<i32> = query_mix_media_files(
        &db,
        &recommend_db,
        vec![
            ("filter::tone.bpm.min".into(), "100".into()),
            ("filter::tone.bpm.max".into(), "120".into()),
        ],
        0,
        10,
        &[],
    )
    .await?
    .into_iter()
    .map(|f| f.id)
    .collect();
    assert_eq!(bpm_band, vec![3]);

    // Min > Max is rejected with InvalidInput
    let bad_bounds = query_mix_media_files(
        &db,
        &recommend_db,
        vec![
            ("filter::tone.bpm.min".into(), "140".into()),
            ("filter::tone.bpm.max".into(), "100".into()),
        ],
        0,
        10,
        &[],
    )
    .await
    .unwrap_err();
    assert!(
        bad_bounds
            .downcast_ref::<ExpectedError>()
            .is_some_and(|e| matches!(e, ExpectedError::InvalidInput { .. }))
    );

    // Internal Gaussian target with default sigma (15.0 for BPM): target=110 -> t3 (108), t5 (122), t2 (126), t1 (92)
    let bpm_gauss: Vec<i32> = query_mix_media_files(
        &db,
        &recommend_db,
        vec![("filter::tone.bpm.target".into(), "110".into())],
        0,
        10,
        &[],
    )
    .await?
    .into_iter()
    .map(|f| f.id)
    .collect();
    assert_eq!(bpm_gauss, vec![3, 5, 2, 1]);

    // Internal Gaussian target with explicit sigma: energy target=0.50, sigma=0.10 -> t3 (0.52), t1 (0.30), t5 (0.80), t2 (0.88)
    let energy_gauss: Vec<i32> = query_mix_media_files(
        &db,
        &recommend_db,
        vec![
            ("filter::tone.energy.target".into(), "0.5".into()),
            ("filter::tone.energy.sigma".into(), "0.1".into()),
        ],
        0,
        10,
        &[],
    )
    .await?
    .into_iter()
    .map(|f| f.id)
    .collect();
    assert_eq!(energy_gauss, vec![3, 1, 5, 2]);

    // Orphaned sigma without target is rejected
    let orphan_sigma = query_mix_media_files(
        &db,
        &recommend_db,
        vec![("filter::tone.energy.sigma".into(), "0.1".into())],
        0,
        10,
        &[],
    )
    .await
    .unwrap_err();
    assert!(
        orphan_sigma
            .downcast_ref::<ExpectedError>()
            .is_some_and(|e| matches!(e, ExpectedError::InvalidInput { .. }))
    );

    // pipe::semantic_dsl is completely removed and rejected
    let dsl_err = query_mix_media_files(
        &db,
        &recommend_db,
        vec![("pipe::semantic_dsl".into(), "CHANNEL(\"night\")".into())],
        0,
        10,
        &[],
    )
    .await
    .unwrap_err();
    assert!(
        dsl_err
            .downcast_ref::<ExpectedError>()
            .is_some_and(|e| matches!(e, ExpectedError::InvalidInput { .. }))
    );

    // Mutual exclusion between pipe::recommend and pipe::station / semantic filters
    for semantic_clause in [
        ("pipe::station", "night"),
        ("filter::tag.mood", "melancholic"),
        ("filter::tone.bpm.min", "100"),
    ] {
        let query = vec![
            ("pipe::recommend".into(), "0".into()),
            (semantic_clause.0.into(), semantic_clause.1.into()),
        ];
        assert!(
            query_mix_media_files(&db, &recommend_db, query.clone(), 0, 10, &[])
                .await
                .is_err(),
            "expected mutual exclusion for {}",
            semantic_clause.0
        );
        use database::actions::downloads::validate_queries;
        assert!(
            validate_queries(&query).is_err(),
            "expected downloads::validate_queries mutual exclusion for {}",
            semantic_clause.0
        );
    }

    // Legacy PR #1062 operators are no longer accepted and must fail as UnknownOperator / InvalidInput.
    for (operator, parameter) in [
        ("pipe::semantic_tone", "night"),
        ("pipe::semantic_tone", "night,0.2"),
        ("filter::tone", "bpm:80..115"),
    ] {
        assert_eq!(
            QueryOperator::parse(operator, parameter),
            Err(QueryParseError::UnknownOperator(UnknownOperator(
                operator.into()
            )))
        );
        let error = query_mix_media_files(
            &db,
            &recommend_db,
            vec![(operator.into(), parameter.into())],
            0,
            10,
            &[],
        )
        .await
        .unwrap_err();
        let expected_detail = UnknownOperator(operator.into()).to_string();
        assert!(
            error.downcast_ref::<ExpectedError>().is_some_and(|err| {
                matches!(err, ExpectedError::InvalidInput { detail } if detail == &expected_detail)
            }),
            "expected ExpectedError::InvalidInput({expected_detail:?}) for ({operator}, {parameter}), got {error:#}"
        );
    }

    Ok(())
}

#[tokio::test]
async fn builtin_liked_and_mix_1_to_9_remain_intact() -> Result<()> {
    use database::actions::mixes::initialize_mix_queries_before_replication;
    let db = Database::connect("sqlite::memory:").await?;
    fixtures::migrate(&db, Uuid::new_v4()).await?;

    // Migration seeds Liked and Mix 1..9; calling initialize_mix_queries_before_replication
    // ensures they retain their exact legacy acoustic queries.
    initialize_mix_queries_before_replication(&db).await?;

    let all_mixes = mixes::Entity::find().all(&db).await?;
    let liked = all_mixes
        .iter()
        .find(|m| m.name == "\u{200B}Liked")
        .expect("Liked mix must exist");
    assert_eq!(
        executable_mix_queries(&db, liked.id).await?,
        vec![
            ("lib::all".into(), "true".into()),
            ("filter::liked".into(), "true".into()),
        ]
    );

    for n in 1..=9 {
        let name = format!("\u{200B}Mix {n}");
        let mix = all_mixes
            .iter()
            .find(|m| m.name == name)
            .unwrap_or_else(|| panic!("{name} must exist"));
        assert_eq!(
            executable_mix_queries(&db, mix.id).await?,
            vec![
                ("lib::all".into(), "true".into()),
                ("pipe::limit".into(), "50".into()),
                ("pipe::recommend".into(), n.to_string()),
            ]
        );
    }
    Ok(())
}
