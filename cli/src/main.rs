use database::sync::LibrarySyncStore;
use database::{
    actions::{
        cover_art::scan_cover_arts,
        metadata::{
            MissingHostFilePolicy, ScanOptions, empty_progress_callback,
            get_metadata_summary_by_file_ids, scan_audio_library,
        },
        readings::refresh_readings,
        search::search_for,
        semantic_tone::{
            analyze_library_semantic_tone, query_semantic_tone_dsl, recommend_semantic_tone_knn,
        },
    },
    connection::{check_storage_mode, connect_main_db, connect_recommendation_db},
    library_registry::{LibraryRegistry, resolve_library},
};
use reqwest::header::HeaderMap;
use reqwest::header::HeaderValue;
use semantic_tone::{BatchTopKSae, SaeConceptCatalog, SemanticToneClapProjector, sha256_hex};
use std::time::{Duration, Instant};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use directories::ProjectDirs;
use dunce::canonicalize;
use log::{error, info};
use prettytable::{Table, row};
use tracing_subscriber::filter::EnvFilter;

use fsio::FsIo;
use rune::sync::sync_library;

use reqwest::Certificate;
use reqwest::Client;
use reqwest::header;
use rune::{
    analysis::*,
    index::index_audio_library,
    mix::{RecommendMixOptions, mixes},
    playback::*,
    recommend::*,
};
use std::env;
use std::error as std_error;
use std::process as std_process;
use uuid::Uuid;

#[derive(Parser)]
#[command(name = "Media Manager")]
#[command(about = "A CLI tool for managing media libraries", long_about = None)]
struct Cli {
    /// The root path of the media library
    #[arg()]
    library: Option<PathBuf>,

    /// The subcommand to run
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Synchronize a library with a paired server
    Sync {
        #[arg(long)]
        server: String,
        /// PEM certificate for the paired server
        #[arg(long)]
        ca: Option<PathBuf>,
        /// File containing a bearer token; RUNE_SYNC_TOKEN also supported
        #[arg(long)]
        token_file: Option<PathBuf>,
    },
    /// Scan the audio library
    Scan,

    /// Index the audio files in the library
    Index,

    /// Analyze the audio files in the library
    Analyze,

    /// Show information of the track in the library
    Info {
        /// A list of file IDs to retrieve information for
        #[arg(short, long, num_args = 1..)]
        file_ids: Vec<i32>,
    },

    /// Play audio files in the library
    Play {
        /// The mode to play audio files
        #[arg()]
        mode: Option<String>,

        /// The ID of the file to play (used with playById mode)
        #[arg(short, long)]
        id: Option<i32>,
    },

    /// Recommend music
    Recommend {
        /// The ID of the item to get recommendations for
        #[arg(short, long, group = "recommend_group")]
        item_id: Option<i32>,

        /// The file path of the music to get recommendations for
        #[arg(short = 'p', long, group = "recommend_group")]
        file_path: Option<PathBuf>,

        /// The number of recommendations to retrieve
        #[arg(short, long, default_value_t = 10)]
        num: usize,

        /// The format of the output (json or m3u8)
        #[arg(short, long)]
        format: Option<String>,

        /// The output file path (required if format is specified)
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Recommend mixes
    Mix {
        /// The mix parameters to get recommendations for
        #[arg(short, long)]
        mix_parameters: String,

        /// The number of recommendations to retrieve
        #[arg(short, long, default_value_t = 10)]
        num: usize,

        /// The format of the output (json or m3u8)
        #[arg(short, long)]
        format: Option<String>,

        /// The output file path (required if format is specified)
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Search the audio library
    Search {
        /// The search query string
        #[arg(short, long)]
        query: String,

        /// The number of results to retrieve per collection type
        #[arg(short, long, default_value_t = 10)]
        num: usize,
    },

    /// Semantic Tone native-Rust analysis, Tone+Operator DSL querying, and calibrated k-NN
    SemanticTone {
        #[command(subcommand)]
        action: SemanticToneCommands,
    },
}

#[derive(Subcommand)]
#[allow(clippy::enum_variant_names)]
enum SemanticToneCommands {
    /// Analyze verified library tracks into local-only `media_analysis_semantic_tone`, skipping
    /// tracks that already have a current row from this model for their content (changed files
    /// are redone)
    Analyze {
        /// Path to trained `RNST0001` Semantic Tone student binary (`.bin` with sibling `.meta.json`)
        #[arg(long)]
        model: PathBuf,
    },
    /// Query library tracks using a Semantic Tone Tone+Operator DSL expression
    Query {
        /// Semantic Tone DSL expression, e.g. `AND(CHANNEL("night"), RANGE(bpm, 65, 115))`
        #[arg(long)]
        dsl: String,
        /// Minimum DSL score threshold
        #[arg(long, default_value_t = 0.0)]
        min_score: f64,
        /// Maximum number of results
        #[arg(short, long, default_value_t = 10)]
        num: usize,
    },
    /// Recommend similar tracks via calibrated 64-D L2-normalized embedding k-NN
    Recommend {
        /// Seed `media_files.id`
        #[arg(short, long)]
        item_id: i32,
        /// Number of recommendations
        #[arg(short, long, default_value_t = 10)]
        num: usize,
    },
    /// Inspect top-k active BatchTopK SAE concepts and run native Rust steering
    SaeSteer {
        /// Path to BatchTopK SAE `.safetensors` file (FP16 or FP32)
        #[arg(long)]
        sae: PathBuf,
        /// Optional path to `RNPJ0001` CLAP projector (`.bin` with sibling `.meta.json`);
        /// when supplied, `--embedding-f32` is treated as raw DSP features and projected into CLAP space
        #[arg(long)]
        projector: Option<PathBuf>,
        /// Optional path to raw little-endian `f32` embedding (or DSP features when `--projector` is set)
        #[arg(long)]
        embedding_f32: Option<PathBuf>,
        /// Optional comma-separated concept slider edits `atom_idx:delta` (e.g. `123:0.5,456:-0.2`)
        #[arg(long, default_value = "")]
        steer: String,
        /// Repeatable calibrated semantic concept edit `slug:delta` or `namespace:slug:delta`
        /// (e.g. `--concept genre:game:1.5 --concept piano:0.8`)
        #[arg(long = "concept")]
        concepts: Vec<String>,
        /// Optional path to `semantic_tone_sae_concepts.json` (defaults to bundled catalog)
        #[arg(long = "concepts")]
        concepts_path: Option<PathBuf>,
        /// Optional `TopK` sparsity (defaults to safetensors metadata `top_k`)
        #[arg(long)]
        top_k: Option<usize>,
        /// Use `JumpReLU` threshold mode instead of `TopK`
        #[arg(long, default_value_t = false)]
        jumprelu: bool,
        /// Include full `512-D` `x_hat` and `steered_embedding` arrays in JSON output
        #[arg(long, default_value_t = false)]
        emit_vector: bool,
    },
}

async fn resolve_library_id(fsio: &FsIo, config_path: &Path, lib_path: &str) -> Result<Uuid> {
    let mode = check_storage_mode(fsio, lib_path)?;
    let mut registry = LibraryRegistry::load(config_path)?;
    resolve_library(fsio, &mut registry, lib_path, "", mode)
        .await?
        .catalog_library_id()
        .context("Resolved endpoint has no catalog")
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    let filter = EnvFilter::new(
        "symphonia_format_ogg=off,symphonia_core=off,symphonia_bundle_mp3::demuxer=off,tantivy::directory=off,tantivy::indexer=off,sea_orm_migration::migrator=off,info",
    );

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_test_writer()
        .init();
    // Determine the path from either the option or the positional argument
    let path = cli.library.context("Path is required")?;

    let proj_dirs = ProjectDirs::from("ci", "not", "rune")
        .context("Could not determine Rune configuration directory")?;

    let config_dir = proj_dirs.config_dir();
    let config_path = config_dir.to_path_buf();

    if config_path.exists() {
        if config_path.is_file() {
            anyhow::bail!("Config directory path is a file: {config_path:?}");
        }
    } else {
        fs::create_dir_all(&config_path)
            .with_context(|| format!("Failed to create config directory {config_path:?}"))?;
    }

    let canonicalized_path = match canonicalize(&path) {
        Ok(path) => path,
        Err(e) => {
            error!("Failed to canonicalize path: {e}");
            std_process::exit(1);
        }
    };

    let lib_path = match canonicalized_path.to_str() {
        Some(path) => path,
        _ => {
            error!("Invalid path, could not convert to string");
            std_process::exit(1);
        }
    };
    let fsio = Arc::new(FsIo::new());

    let nid_path = config_path.join("nid");

    fsio.ensure_file(&nid_path)
        .await
        .with_context(|| format!("Failed to ensure nid file at {nid_path:?}"))?;
    info!("Checking nid file at: {nid_path:?}");

    let content = fsio.read_to_string(&nid_path);
    let node_id = match content {
        Ok(content) => {
            let trimmed = content.trim();
            match Uuid::parse_str(trimmed) {
                Ok(uuid) => {
                    info!("Found valid UUID: {uuid}");
                    uuid
                }
                Err(_) => {
                    info!("Invalid UUID in nid file, generating new one");
                    let new_uuid = Uuid::new_v4();
                    fsio.write_string(&nid_path, &new_uuid.to_string())
                        .await
                        .with_context(|| format!("Failed to write nid file at {nid_path:?}"))?;
                    new_uuid
                }
            }
        }
        Err(_) => {
            info!("nid file not found, creating new one");
            let new_uuid = Uuid::new_v4();
            fsio.write_string(&nid_path, &new_uuid.to_string())
                .await
                .with_context(|| format!("Failed to write nid file at {nid_path:?}"))?;
            new_uuid
        }
    }
    .to_string();

    let main_db = match connect_main_db(&fsio, lib_path, None, &node_id).await {
        Ok(db) => db,
        Err(e) => {
            error!("Failed to connect to main database: {e}");
            std_process::exit(1);
        }
    };

    // Each library syncs under its own id from this device's library registry.
    let library_id = match resolve_library_id(&fsio, &config_path, lib_path).await {
        Ok(id) => id,
        Err(e) => {
            error!("Failed to resolve library identity: {e:#}");
            std_process::exit(1);
        }
    };

    if let Commands::Sync {
        server,
        ca,
        token_file,
    } = &cli.command
    {
        let result: Result<(), Box<dyn std_error::Error>> = async {
            let mut builder = Client::builder()
                .connect_timeout(Duration::from_secs(30))
                .read_timeout(Duration::from_secs(30));
            if let Some(path) = ca {
                builder = builder.add_root_certificate(Certificate::from_pem(&fs::read(path)?)?);
            }
            let token = match token_file {
                Some(path) => Some(fs::read_to_string(path)?),
                None => env::var("RUNE_SYNC_TOKEN").ok(),
            };
            if let Some(token) = token {
                if !server.starts_with("https://") {
                    return Err("credentials require an HTTPS server".into());
                }
                let mut headers = HeaderMap::new();
                let mut value = HeaderValue::from_str(&format!("Bearer {}", token.trim()))?;
                value.set_sensitive(true);
                headers.insert(header::AUTHORIZATION, value);
                builder = builder.default_headers(headers);
            }
            let library = LibrarySyncStore::open(
                main_db.clone(),
                Uuid::parse_str(&node_id)?,
                Some(library_id),
            )
            .await?;
            library.import_existing(Uuid::parse_str(&node_id)?).await?;
            let report = sync_library(
                main_db.clone(),
                Uuid::parse_str(&node_id)?,
                server,
                builder.build()?,
            )
            .await?;
            if let Err(error) = refresh_readings(&main_db).await {
                error!("Could not work out how names are read: {error:#}");
            }
            if !report.artwork_complete {
                log::warn!("Artwork scan incomplete; some artwork was not checked");
            }
            info!(
                "Metadata sync complete: received through {}, sent through {}",
                report.pulled.sequence, report.pushed.sequence
            );
            Ok(())
        }
        .await;
        if let Err(error) = result {
            error!("Sync failed: {error:#}");
            std_process::exit(1);
        }
        return Ok(());
    }

    let analysis_db = match connect_recommendation_db(&fsio, lib_path, None, &main_db).await {
        Ok(db) => db,
        Err(e) => {
            error!("Failed to connect to analysis database: {e}");
            return Err(e);
        }
    };

    match &cli.command {
        Commands::Sync { .. } => unreachable!(),
        Commands::Scan => {
            let library = match LibrarySyncStore::open(
                main_db.clone(),
                Uuid::parse_str(&node_id).context("Invalid device UUID")?,
                Some(library_id),
            )
            .await
            {
                Ok(library) => library,
                Err(error) => {
                    error!("Failed to open metadata replica: {error:#}");
                    std_process::exit(1);
                }
            };
            if let Err(error) = scan_audio_library(
                &fsio,
                &main_db,
                &node_id,
                &path,
                ScanOptions {
                    cleanup: true,
                    force: false,
                    missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
                    cancel_token: None,
                },
                empty_progress_callback,
                &library.record_store(),
            )
            .await
            {
                if let Err(refresh_error) = refresh_readings(&main_db).await {
                    error!("Could not work out how names are read: {refresh_error:#}");
                }
                error!("Library scan failed: {error:#}");
                std_process::exit(1);
            }
            if let Err(error) = refresh_readings(&main_db).await {
                error!("Could not work out how names are read: {error:#}");
            }
            if let Err(error) = scan_cover_arts(
                fsio,
                &main_db,
                &path,
                10,
                |_now, _total| {},
                None,
                &library.record_store(),
            )
            .await
            {
                error!("Artwork scan failed: {error:#}");
                std_process::exit(1);
            }
            info!("Library scanned successfully.");
        }
        Commands::Index => {
            let result = async {
                let library = LibrarySyncStore::open(
                    main_db.clone(),
                    Uuid::parse_str(&node_id)?,
                    Some(library_id),
                )
                .await?;
                index_audio_library(&main_db, &node_id, &library.record_store()).await
            }
            .await;
            if let Err(error) = result {
                error!("Audio indexing failed: {error:#}");
                std_process::exit(1);
            }
        }
        Commands::Analyze => {
            analyze_audio_library(fsio, &main_db, &analysis_db, &path).await;
        }
        Commands::Info { file_ids } => {
            match get_metadata_summary_by_file_ids(&main_db, file_ids.to_vec()).await {
                Ok(summaries) => {
                    let mut table = Table::new();
                    table.add_row(row![
                        "ID",
                        "Artist",
                        "Album",
                        "Title",
                        "Track Number",
                        "Duration",
                        "Cover Art ID"
                    ]);

                    for summary in summaries {
                        table.add_row(row![
                            summary.id,
                            summary.artist,
                            summary.album,
                            summary.title,
                            summary
                                .track_number
                                .map_or_else(String::new, |number| number.to_string()),
                            summary.duration,
                            summary.cover_art_id.unwrap_or_default()
                        ]);
                    }

                    table.printstd();
                }
                Err(e) => {
                    error!("Failed to retrieve metadata summary: {e}");
                }
            }
        }
        // In the main function, update the match statement for Commands::Play
        Commands::Play { mode, id } => match mode.as_deref() {
            Some("random") => {
                play_random(&main_db, &canonicalized_path, &library_id.to_string()).await;
            }
            Some("id") => {
                if let Some(file_id) = id {
                    play_by_id(
                        &main_db,
                        &canonicalized_path,
                        *file_id,
                        &library_id.to_string(),
                    )
                    .await;
                } else {
                    error!("File ID is required for playById mode.");
                }
            }
            _ => {
                info!("Mode not implemented!");
            }
        },
        Commands::Recommend {
            item_id,
            file_path,
            num,
            format,
            output,
        } => {
            if let Err(error) = recommend_music(
                &main_db,
                &analysis_db,
                RecommendMusicOptions {
                    canonicalized_path: &canonicalized_path,
                    path: &path,
                    item_id: *item_id,
                    file_path: file_path.as_ref(),
                    num: *num,
                    format: format.as_ref().map(|x| x.as_str()),
                    output: output.as_ref(),
                },
            )
            .await
            {
                error!("Recommendation failed: {error:#}");
                std_process::exit(1);
            }
        }
        Commands::Mix {
            mix_parameters,
            num,
            format,
            output,
        } => {
            if let Err(error) = mixes(
                &main_db,
                &analysis_db,
                RecommendMixOptions {
                    library: &canonicalized_path,
                    mix_parameters,
                    num: *num,
                    format: format.as_ref().map(|x| x.as_str()),
                    output: output.as_ref(),
                },
            )
            .await
            {
                error!("Mix failed: {error:#}");
                std_process::exit(1);
            }
        }
        Commands::Search { query, num } => match search_for(&main_db, query, None, *num).await {
            Ok(results) => {
                for (collection_type, ids) in results {
                    info!("{collection_type:?}: {ids:?}");
                }
            }
            Err(e) => {
                error!("Search failed: {e}");
            }
        },
        Commands::SemanticTone { action } => match action {
            SemanticToneCommands::Analyze { model } => {
                match analyze_library_semantic_tone(&fsio, &main_db, &canonicalized_path, model)
                    .await
                {
                    Ok(summary) => {
                        println!(
                            "{{\"analyzed\":{},\"skipped\":{},\"failed\":{},\"input_dim\":{},\"model_sha256\":\"{}\"}}",
                            summary.analyzed,
                            summary.skipped,
                            summary.failed,
                            summary.input_dim,
                            summary.model_sha256
                        );
                    }
                    Err(e) => {
                        error!("Semantic Tone analysis failed: {e:#}");
                        std_process::exit(1);
                    }
                }
            }
            SemanticToneCommands::Query {
                dsl,
                min_score,
                num,
            } => match query_semantic_tone_dsl(&main_db, dsl, *min_score, *num).await {
                Ok(hits) => {
                    let items: Vec<String> = hits
                        .into_iter()
                        .map(|(id, score)| format!("{{\"file_id\":{id},\"score\":{score:.6}}}"))
                        .collect();
                    println!("[{}]", items.join(","));
                }
                Err(e) => {
                    error!("Semantic Tone DSL query failed: {e:#}");
                    std_process::exit(1);
                }
            },
            SemanticToneCommands::Recommend { item_id, num } => {
                match recommend_semantic_tone_knn(&main_db, *item_id, *num, true).await {
                    Ok(hits) => {
                        let items: Vec<String> = hits
                            .into_iter()
                            .map(|(id, dist)| {
                                format!("{{\"file_id\":{id},\"distance\":{dist:.6}}}")
                            })
                            .collect();
                        println!("[{}]", items.join(","));
                    }
                    Err(e) => {
                        error!("Semantic Tone recommendation failed: {e:#}");
                        std_process::exit(1);
                    }
                }
            }
            SemanticToneCommands::SaeSteer {
                sae,
                projector,
                embedding_f32,
                steer,
                concepts,
                concepts_path,
                top_k,
                jumprelu,
                emit_vector,
            } => {
                match run_sae_steer(
                    sae,
                    projector.as_deref(),
                    embedding_f32.as_deref(),
                    steer,
                    concepts,
                    concepts_path.as_deref(),
                    *top_k,
                    *jumprelu,
                    *emit_vector,
                ) {
                    Ok(payload) => println!("{payload}"),
                    Err(e) => {
                        error!("{e:#}");
                        std_process::exit(1);
                    }
                }
            }
        },
    }
    Ok(())
}

fn read_f32_vector(path: &Path, expected_dim: usize) -> Result<Vec<f32>> {
    let bytes =
        fs::read(path).with_context(|| format!("Failed to read f32 file {}", path.display()))?;
    if bytes.len() != expected_dim * 4 {
        anyhow::bail!(
            "Expected {} bytes ({} f32s), got {} bytes",
            expected_dim * 4,
            expected_dim,
            bytes.len()
        );
    }
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| f32::from_le_bytes(c))
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn run_sae_steer(
    sae_path: &Path,
    projector_path: Option<&Path>,
    embedding_f32: Option<&Path>,
    steer: &str,
    concept_specs: &[String],
    concepts_path: Option<&Path>,
    top_k: Option<usize>,
    jumprelu: bool,
    emit_vector: bool,
) -> Result<serde_json::Value> {
    let sae_bytes = fs::read(sae_path)
        .with_context(|| format!("Failed to read SAE file {}", sae_path.display()))?;
    let sae_sha256 = sha256_hex(&sae_bytes);
    let model = BatchTopKSae::from_safetensors_bytes(&sae_bytes)
        .map_err(|e| anyhow::anyhow!("Failed to load BatchTopK SAE: {e}"))?;

    let (x_raw, projector_meta): (Vec<f32>, Option<(String, usize)>) =
        if let Some(proj_path) = projector_path {
            let proj = SemanticToneClapProjector::load_from_file(proj_path, true)
                .map_err(|e| anyhow::anyhow!("Failed to load RNPJ0001 projector: {e}"))?;
            // Enforce paired_sae_sha256 whenever the projector's sibling .meta.json declares it,
            // while allowing standalone/custom projectors without a paired_sae_sha256 field.
            SemanticToneClapProjector::verify_optional_paired_sae_bytes(proj_path, &sae_bytes)
            .map_err(|e| {
                anyhow::anyhow!(
                    "Projector '{}' paired_sae_sha256 verification failed against SAE '{}': {e}",
                    proj_path.display(),
                    sae_path.display()
                )
            })?;
            if proj.output_dim() != model.act_size() {
                anyhow::bail!(
                    "Projector output_dim {} does not match SAE act_size {}",
                    proj.output_dim(),
                    model.act_size()
                );
            }
            let dsp_vec = if let Some(emb_path) = embedding_f32 {
                read_f32_vector(emb_path, proj.input_dim())?
            } else {
                (0..proj.input_dim())
                    .map(|i| ((i as f32) * 0.13).sin())
                    .collect()
            };
            let projected = proj
                .project(&dsp_vec)
                .map_err(|e| anyhow::anyhow!("Projector forward failed: {e}"))?;
            let proj_in_dim = proj.input_dim();
            (projected, Some((proj.sha256, proj_in_dim)))
        } else {
            let vec = if let Some(emb_path) = embedding_f32 {
                read_f32_vector(emb_path, model.act_size())?
            } else {
                (0..model.act_size())
                    .map(|i| ((i as f32) * 0.13).sin())
                    .collect()
            };
            (vec, None)
        };

    let t_enc = Instant::now();
    let fwd = if jumprelu {
        model.forward_jumprelu(&x_raw, None)
    } else {
        model.forward_topk(&x_raw, top_k)
    }
    .map_err(|e| anyhow::anyhow!("SAE forward failed: {e}"))?;
    let enc_us = t_enc.elapsed().as_secs_f64() * 1e6;

    let recon_cos: f32 = fwd
        .x_hat
        .iter()
        .zip(fwd.x_norm.iter())
        .map(|(a, b)| a * b)
        .sum();

    let mut edits: Vec<(usize, f32)> = Vec::new();
    for part in steer.split(',').filter(|s| !s.trim().is_empty()) {
        let Some((idx_s, delta_s)) = part.split_once(':') else {
            anyhow::bail!("Invalid --steer item '{part}', expected atom_idx:delta");
        };
        let idx = idx_s
            .trim()
            .parse::<usize>()
            .with_context(|| format!("Invalid atom index '{idx_s}'"))?;
        let delta = delta_s
            .trim()
            .parse::<f32>()
            .with_context(|| format!("Invalid delta '{delta_s}'"))?;
        edits.push((idx, delta));
    }

    let concept_edits: Vec<(usize, f32)> = if !concept_specs.is_empty() || concepts_path.is_some() {
        let catalog = match concepts_path {
            Some(path) => SaeConceptCatalog::load_from_file(path)
                .map_err(|e| anyhow::anyhow!("Failed to load SAE concept catalog: {e}"))?,
            None => SaeConceptCatalog::bundled()
                .map_err(|e| anyhow::anyhow!("Failed to load bundled SAE concept catalog: {e}"))?,
        };
        catalog
            .validate_against_sae(&model, Some(&sae_sha256))
            .map_err(|e| anyhow::anyhow!("SAE concept catalog validation failed: {e}"))?;
        let expanded = catalog
            .resolve_concept_specs(concept_specs)
            .map_err(|e| anyhow::anyhow!("Failed to resolve --concept edit: {e}"))?;
        edits.extend_from_slice(&expanded);
        expanded
    } else {
        Vec::new()
    };

    let t_steer = Instant::now();
    let steered = if jumprelu {
        model.steer_sparse_concepts_jumprelu(&x_raw, &edits, None)
    } else {
        model.steer_sparse_concepts(&x_raw, &edits, top_k)
    }
    .map_err(|e| anyhow::anyhow!("SAE steering failed: {e}"))?;
    let steer_us = t_steer.elapsed().as_secs_f64() * 1e6;

    let mut payload = serde_json::json!({
        "run_id": model.run_id,
        "encoder_name": model.encoder_name,
        "act_size": model.act_size(),
        "dict_size": model.dict_size(),
        "mode": if jumprelu { "jumprelu" } else { "topk" },
        "recon_cos": recon_cos,
        "encode_us": enc_us,
        "steer_us": steer_us,
        "active_atoms": fwd.active_atoms,
        "steered_atoms": steered.active_atoms,
    });
    if let Some((proj_sha, proj_in_dim)) = projector_meta {
        payload["projector_sha256"] = serde_json::json!(proj_sha);
        payload["projector_input_dim"] = serde_json::json!(proj_in_dim);
    }
    if !concept_edits.is_empty() {
        payload["concept_edits"] = serde_json::json!(concept_edits);
    }
    if emit_vector {
        payload["x_hat"] = serde_json::json!(fwd.x_hat);
        payload["steered_embedding"] = serde_json::json!(steered.steered_embedding);
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use semantic_tone::{PROJECTOR_MAGIC, PROJECTOR_SCHEMA_VERSION, sha256_hex};

    fn write_synthetic_sae_safetensors(path: &Path, act: usize, dict: usize, threshold: f32) {
        let mut w_enc = vec![0.0f32; act * dict];
        let mut w_dec = vec![0.0f32; dict * act];
        for d in 0..dict {
            w_enc[(d % act) * dict + d] = 1.0 + (d as f32) * 0.25;
            w_dec[d * act + (d % act)] = 1.0;
        }
        let b_enc = vec![0.0f32; dict];
        let b_dec = vec![0.0f32; act];

        let mut data = Vec::new();
        let mut append_f32 = |vals: &[f32]| -> (usize, usize) {
            let start = data.len();
            for &v in vals {
                data.extend_from_slice(&v.to_le_bytes());
            }
            (start, data.len())
        };
        let (we0, we1) = append_f32(&w_enc);
        let (be0, be1) = append_f32(&b_enc);
        let (wd0, wd1) = append_f32(&w_dec);
        let (bd0, bd1) = append_f32(&b_dec);
        let (rt0, rt1) = append_f32(&[threshold]);

        let header = serde_json::json!({
            "__metadata__": {
                "run_id": "test-run",
                "encoder_name": "laion/clap-htsat-unfused",
                "top_k": "1",
                "running_threshold": format!("{threshold}")
            },
            "W_enc": { "dtype": "F32", "shape": [act, dict], "data_offsets": [we0, we1] },
            "b_enc": { "dtype": "F32", "shape": [dict], "data_offsets": [be0, be1] },
            "W_dec": { "dtype": "F32", "shape": [dict, act], "data_offsets": [wd0, wd1] },
            "b_dec": { "dtype": "F32", "shape": [act], "data_offsets": [bd0, bd1] },
            "running_threshold": { "dtype": "F32", "shape": [1], "data_offsets": [rt0, rt1] }
        });
        let header_bytes = serde_json::to_vec(&header).unwrap();
        let mut out = Vec::new();
        out.extend_from_slice(&(header_bytes.len() as u64).to_le_bytes());
        out.extend_from_slice(&header_bytes);
        out.extend_from_slice(&data);
        fs::write(path, out).unwrap();
    }

    fn write_synthetic_projector(bin_path: &Path, input_dim: usize, output_dim: usize) {
        write_synthetic_projector_with_paired_sae(bin_path, input_dim, output_dim, None);
    }

    fn write_synthetic_projector_with_paired_sae(
        bin_path: &Path,
        input_dim: usize,
        output_dim: usize,
        paired_sae_sha256: Option<&str>,
    ) {
        let mut buf = Vec::new();
        buf.extend_from_slice(PROJECTOR_MAGIC);
        buf.extend_from_slice(&PROJECTOR_SCHEMA_VERSION.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes());

        let write_tensor = |buf: &mut Vec<u8>, name: &str, shape: &[u32], vals: &[f32]| {
            let nb = name.as_bytes();
            buf.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            buf.extend_from_slice(nb);
            buf.push(shape.len() as u8);
            for &d in shape {
                buf.extend_from_slice(&d.to_le_bytes());
            }
            buf.push(0u8); // F32
            buf.extend_from_slice(&((vals.len() * 4) as u32).to_le_bytes());
            for &v in vals {
                buf.extend_from_slice(&v.to_le_bytes());
            }
        };

        let mean = vec![0.0f32; input_dim];
        let std = vec![1.0f32; input_dim];
        let mut proj_w = vec![0.0f32; output_dim * input_dim];
        for o in 0..output_dim {
            proj_w[o * input_dim + (o % input_dim)] = 1.0;
        }
        let proj_b = vec![0.0f32; output_dim];

        write_tensor(&mut buf, "input_mean", &[input_dim as u32], &mean);
        write_tensor(&mut buf, "input_std", &[input_dim as u32], &std);
        write_tensor(
            &mut buf,
            "proj.weight",
            &[output_dim as u32, input_dim as u32],
            &proj_w,
        );
        write_tensor(&mut buf, "proj.bias", &[output_dim as u32], &proj_b);

        let sha = sha256_hex(&buf);
        fs::write(bin_path, &buf).unwrap();
        let meta_path = bin_path.with_extension("meta.json");
        let meta_json = match paired_sae_sha256 {
            Some(paired) => format!(r#"{{"sha256":"{sha}","paired_sae_sha256":"{paired}"}}"#),
            None => format!(r#"{{"sha256":"{sha}"}}"#),
        };
        fs::write(&meta_path, meta_json).unwrap();
    }

    #[test]
    fn sae_steer_jumprelu_uses_jumprelu_base_atoms_and_applies_edits() {
        let dir = tempfile::tempdir().unwrap();
        let sae_path = dir.path().join("test.safetensors");
        // top_k = 1 in metadata, but running_threshold = 0.05 allows multiple positive atoms.
        write_synthetic_sae_safetensors(&sae_path, 4, 6, 0.05);

        let emb_path = dir.path().join("emb.f32");
        let emb = [0.9f32, 0.6, -0.5, -1.0];
        let emb_bytes: Vec<u8> = emb.iter().flat_map(|v| v.to_le_bytes()).collect();
        fs::write(&emb_path, emb_bytes).unwrap();

        let topk_out = run_sae_steer(
            &sae_path,
            None,
            Some(&emb_path),
            "3:0.5",
            &[],
            None,
            None,
            false,
            false,
        )
        .unwrap();
        let jr_out = run_sae_steer(
            &sae_path,
            None,
            Some(&emb_path),
            "3:0.5",
            &[],
            None,
            None,
            true,
            false,
        )
        .unwrap();

        assert_eq!(topk_out["mode"], "topk");
        assert_eq!(jr_out["mode"], "jumprelu");

        // In top_k=1 mode, base has 1 active atom + edited atom 3 = 2 steered atoms.
        // In JumpReLU mode (threshold 0.05), multiple base atoms are active before edit 3:0.5.
        let topk_base = topk_out["active_atoms"].as_array().unwrap().len();
        let jr_base = jr_out["active_atoms"].as_array().unwrap().len();
        assert_eq!(topk_base, 1);
        assert!(
            jr_base > topk_base,
            "JumpReLU should activate more than top_k=1 atoms"
        );
        let jr_steered = jr_out["steered_atoms"].as_array().unwrap();
        assert!(
            jr_steered.len() >= jr_base,
            "JumpReLU steering must preserve JumpReLU base atoms rather than falling back to TopK"
        );
        assert!(jr_steered.iter().any(|pair| pair[0] == 3));
    }

    #[test]
    fn sae_steer_with_optional_projector_projects_dsp_features() {
        let dir = tempfile::tempdir().unwrap();
        let sae_path = dir.path().join("test.safetensors");
        let proj_path = dir.path().join("proj.bin");
        write_synthetic_sae_safetensors(&sae_path, 4, 6, 0.05);
        write_synthetic_projector(&proj_path, 8, 4);

        let dsp_path = dir.path().join("dsp.f32");
        let dsp = [1.0f32, 0.5, -0.4, -0.8, 0.2, 0.1, -0.3, 0.7];
        let dsp_bytes: Vec<u8> = dsp.iter().flat_map(|v| v.to_le_bytes()).collect();
        fs::write(&dsp_path, dsp_bytes).unwrap();

        let out = run_sae_steer(
            &sae_path,
            Some(&proj_path),
            Some(&dsp_path),
            "2:0.4",
            &[],
            None,
            None,
            true,
            true,
        )
        .unwrap();

        assert_eq!(out["mode"], "jumprelu");
        assert_eq!(out["projector_input_dim"], 8);
        assert!(out["projector_sha256"].as_str().is_some());
        assert_eq!(out["steered_embedding"].as_array().unwrap().len(), 4);
    }

    fn write_synthetic_concepts_json(path: &Path, sae_sha256: &str, total_atoms: usize) {
        let vocab_sha = "e".repeat(64);
        let payload = serde_json::json!({
            "schema_version": "rune_sae_concepts_v1",
            "sae_sha256": sae_sha256,
            "sae_run_id": "test-run",
            "encoder": "laion/clap-htsat-unfused",
            "vocab_sha256": vocab_sha,
            "total_atoms": total_atoms,
            "dead_atom_count": 2,
            "active_atom_count": total_atoms - 2,
            "active_calibrated_atom_count": 2,
            "exposed_concept_count": 2,
            "exposed_unique_atom_count": 2,
            "concepts": {
                "game": {
                    "namespace": "genre",
                    "primary_atom": 3,
                    "recommended_delta": 0.5,
                    "atoms": [
                        {
                            "atom_id": 3,
                            "polarity": 1,
                            "weight": 1.0,
                            "act_count": 120,
                            "mean_act": 0.25,
                            "support": 90,
                            "precision": 0.85,
                            "lift": 25.0
                        }
                    ]
                },
                "piano": {
                    "namespace": "instrument",
                    "primary_atom": 2,
                    "recommended_delta": 0.5,
                    "atoms": [
                        {
                            "atom_id": 2,
                            "polarity": 1,
                            "weight": 0.75,
                            "act_count": 200,
                            "mean_act": 0.30,
                            "support": 150,
                            "precision": 0.78,
                            "lift": 18.0
                        }
                    ]
                }
            }
        });
        fs::write(path, serde_json::to_string(&payload).unwrap()).unwrap();
    }

    #[test]
    fn sae_steer_concept_expands_and_works_with_jumprelu_and_projector() {
        let dir = tempfile::tempdir().unwrap();
        let sae_path = dir.path().join("test.safetensors");
        let proj_path = dir.path().join("proj.bin");
        let concepts_path = dir.path().join("concepts.json");
        write_synthetic_sae_safetensors(&sae_path, 4, 6, 0.05);
        write_synthetic_projector(&proj_path, 8, 4);
        let sae_sha = sha256_hex(&fs::read(&sae_path).unwrap());
        write_synthetic_concepts_json(&concepts_path, &sae_sha, 6);

        let dsp_path = dir.path().join("dsp.f32");
        let dsp = [1.0f32, 0.5, -0.4, -0.8, 0.2, 0.1, -0.3, 0.7];
        let dsp_bytes: Vec<u8> = dsp.iter().flat_map(|v| v.to_le_bytes()).collect();
        fs::write(&dsp_path, dsp_bytes).unwrap();

        let concept_specs = vec!["genre:game:1.5".to_owned(), "piano:0.8".to_owned()];
        let out = run_sae_steer(
            &sae_path,
            Some(&proj_path),
            Some(&dsp_path),
            "",
            &concept_specs,
            Some(&concepts_path),
            None,
            true,
            false,
        )
        .unwrap();

        assert_eq!(out["mode"], "jumprelu");
        assert!(out["projector_sha256"].is_string());
        let edits = out["concept_edits"].as_array().unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0][0], 3);
        assert!((edits[0][1].as_f64().unwrap() - 1.5).abs() < 1e-5);
        assert_eq!(edits[1][0], 2);
        assert!((edits[1][1].as_f64().unwrap() - 0.6).abs() < 1e-5);
        let steered = out["steered_atoms"].as_array().unwrap();
        assert!(steered.iter().any(|pair| pair[0] == 3));
        assert!(steered.iter().any(|pair| pair[0] == 2));
    }

    #[test]
    fn sae_steer_rejects_unknown_or_dead_concept_slug() {
        let dir = tempfile::tempdir().unwrap();
        let sae_path = dir.path().join("test.safetensors");
        let concepts_path = dir.path().join("concepts.json");
        write_synthetic_sae_safetensors(&sae_path, 4, 6, 0.05);
        let sae_sha = sha256_hex(&fs::read(&sae_path).unwrap());
        write_synthetic_concepts_json(&concepts_path, &sae_sha, 6);

        let err_unknown = run_sae_steer(
            &sae_path,
            None,
            None,
            "",
            &["dead_fabricated_concept:1.0".to_owned()],
            Some(&concepts_path),
            None,
            false,
            false,
        )
        .expect_err("unknown/dead concept slug must return an error");
        assert!(err_unknown.to_string().contains("dead_fabricated_concept"));

        let err_ns = run_sae_steer(
            &sae_path,
            None,
            None,
            "",
            &["mood:game:1.0".to_owned()],
            Some(&concepts_path),
            None,
            false,
            false,
        )
        .expect_err("mismatched namespace must return an error");
        assert!(err_ns.to_string().contains("mood:game"));
    }

    #[test]
    fn sae_steer_rejects_mismatched_paired_sae_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let sae_a_path = dir.path().join("sae_a.safetensors");
        let sae_b_path = dir.path().join("sae_b.safetensors");
        let proj_path = dir.path().join("proj.bin");
        // Both SAEs are valid 512-D models with matching output_dim, but distinct bytes/digests.
        write_synthetic_sae_safetensors(&sae_a_path, 512, 8, 0.05);
        write_synthetic_sae_safetensors(&sae_b_path, 512, 8, 0.15);
        let sae_a_sha = sha256_hex(&fs::read(&sae_a_path).unwrap());
        write_synthetic_projector_with_paired_sae(&proj_path, 8, 512, Some(&sae_a_sha));

        let err = run_sae_steer(
            &sae_b_path,
            Some(&proj_path),
            None,
            "2:0.4",
            &[],
            None,
            None,
            true,
            false,
        )
        .expect_err("projector paired_sae_sha256 must reject a mismatched valid 512-D SAE");
        let msg = err.to_string();
        assert!(
            msg.contains("paired_sae_sha256"),
            "error should mention paired_sae_sha256, got: {msg}"
        );
    }

    #[test]
    fn sae_steer_accepts_matching_paired_sae_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let sae_path = dir.path().join("sae_a.safetensors");
        let proj_path = dir.path().join("proj.bin");
        write_synthetic_sae_safetensors(&sae_path, 512, 8, 0.05);
        let sae_sha = sha256_hex(&fs::read(&sae_path).unwrap());
        write_synthetic_projector_with_paired_sae(&proj_path, 8, 512, Some(&sae_sha));

        let out = run_sae_steer(
            &sae_path,
            Some(&proj_path),
            None,
            "2:0.4",
            &[],
            None,
            None,
            true,
            false,
        )
        .expect("projector with matching paired_sae_sha256 should succeed");
        assert_eq!(out["act_size"], 512);
        assert_eq!(out["projector_input_dim"], 8);
        assert!(out["projector_sha256"].is_string());
    }
}
