use database::sync::LibrarySyncStore;
use database::{
    actions::{
        cover_art::scan_cover_arts,
        metadata::{
            MissingHostFilePolicy, ScanOptions, empty_progress_callback,
            get_metadata_summary_by_file_ids, scan_audio_library,
        },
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
use semantic_tone::BatchTopKSae;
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
        /// Optional path to raw little-endian `f32` `512-D` CLAP embedding (uses deterministic test vector if omitted)
        #[arg(long)]
        embedding_f32: Option<PathBuf>,
        /// Optional comma-separated concept slider edits `atom_idx:delta` (e.g. `123:0.5,456:-0.2`)
        #[arg(long, default_value = "")]
        steer: String,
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
async fn main() {
    let cli = Cli::parse();

    let filter = EnvFilter::new(
        "symphonia_format_ogg=off,symphonia_core=off,symphonia_bundle_mp3::demuxer=off,tantivy::directory=off,tantivy::indexer=off,sea_orm_migration::migrator=off,info",
    );

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_test_writer()
        .init();
    // Determine the path from either the option or the positional argument
    let path = cli.library.expect("Path is required");

    let proj_dirs = ProjectDirs::from("ci", "not", "rune").unwrap();

    let config_dir = proj_dirs.config_dir();
    let config_path = config_dir.to_path_buf();

    if config_path.exists() {
        if config_path.is_file() {
            panic!("Config directory path is a file: {config_path:?}");
        }
    } else {
        fs::create_dir_all(&config_path).unwrap();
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

    fsio.ensure_file(&nid_path).await.unwrap();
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
                        .unwrap();
                    new_uuid
                }
            }
        }
        Err(_) => {
            info!("nid file not found, creating new one");
            let new_uuid = Uuid::new_v4();
            fsio.write_string(&nid_path, &new_uuid.to_string())
                .await
                .unwrap();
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
        return;
    }

    let analysis_db = match connect_recommendation_db(&fsio, lib_path, None, &main_db).await {
        Ok(db) => db,
        Err(e) => {
            error!("Failed to connect to analysis database: {e}");
            return;
        }
    };

    match &cli.command {
        Commands::Sync { .. } => unreachable!(),
        Commands::Scan => {
            let library = match LibrarySyncStore::open(
                main_db.clone(),
                Uuid::parse_str(&node_id).expect("validated device UUID"),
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
                error!("Library scan failed: {error:#}");
                std_process::exit(1);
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
                embedding_f32,
                steer,
                top_k,
                jumprelu,
                emit_vector,
            } => {
                let model = match BatchTopKSae::load_from_safetensors(sae) {
                    Ok(m) => m,
                    Err(e) => {
                        error!("Failed to load BatchTopK SAE: {e}");
                        std_process::exit(1);
                    }
                };

                let x_raw: Vec<f32> = if let Some(emb_path) = embedding_f32 {
                    let bytes = match fs::read(emb_path) {
                        Ok(b) => b,
                        Err(e) => {
                            error!("Failed to read embedding file: {e}");
                            std_process::exit(1);
                        }
                    };
                    if bytes.len() != model.act_size() * 4 {
                        error!(
                            "Expected {} bytes ({} f32s), got {} bytes",
                            model.act_size() * 4,
                            model.act_size(),
                            bytes.len()
                        );
                        std_process::exit(1);
                    }
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|&c| f32::from_le_bytes(c))
                        .collect()
                } else {
                    (0..model.act_size())
                        .map(|i| ((i as f32) * 0.13).sin())
                        .collect()
                };

                let t_enc = Instant::now();
                let fwd = if *jumprelu {
                    model.forward_jumprelu(&x_raw, None)
                } else {
                    model.forward_topk(&x_raw, *top_k)
                };
                let enc_us = t_enc.elapsed().as_secs_f64() * 1e6;
                let fwd = match fwd {
                    Ok(v) => v,
                    Err(e) => {
                        error!("SAE forward failed: {e}");
                        std_process::exit(1);
                    }
                };
                let recon_cos: f32 = fwd
                    .x_hat
                    .iter()
                    .zip(fwd.x_norm.iter())
                    .map(|(a, b)| a * b)
                    .sum();

                let mut edits: Vec<(usize, f32)> = Vec::new();
                for part in steer.split(',').filter(|s| !s.trim().is_empty()) {
                    let Some((idx_s, delta_s)) = part.split_once(':') else {
                        error!("Invalid --steer item '{part}', expected atom_idx:delta");
                        std_process::exit(1);
                    };
                    let idx = match idx_s.trim().parse::<usize>() {
                        Ok(v) => v,
                        Err(e) => {
                            error!("Invalid atom index '{idx_s}': {e}");
                            std_process::exit(1);
                        }
                    };
                    let delta = match delta_s.trim().parse::<f32>() {
                        Ok(v) => v,
                        Err(e) => {
                            error!("Invalid delta '{delta_s}': {e}");
                            std_process::exit(1);
                        }
                    };
                    edits.push((idx, delta));
                }

                let t_steer = Instant::now();
                let steered = match model.steer_sparse_concepts(&x_raw, &edits, *top_k) {
                    Ok(v) => v,
                    Err(e) => {
                        error!("SAE steering failed: {e}");
                        std_process::exit(1);
                    }
                };
                let steer_us = t_steer.elapsed().as_secs_f64() * 1e6;

                let mut payload = serde_json::json!({
                    "run_id": model.run_id,
                    "encoder_name": model.encoder_name,
                    "act_size": model.act_size(),
                    "dict_size": model.dict_size(),
                    "mode": if *jumprelu { "jumprelu" } else { "topk" },
                    "recon_cos": recon_cos,
                    "encode_us": enc_us,
                    "steer_us": steer_us,
                    "active_atoms": fwd.active_atoms,
                    "steered_atoms": steered.active_atoms,
                });
                if *emit_vector {
                    payload["x_hat"] = serde_json::json!(fwd.x_hat);
                    payload["steered_embedding"] = serde_json::json!(steered.steered_embedding);
                }
                println!("{payload}");
            }
        },
    }
}
