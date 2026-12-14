//! CLI pipeline for fetching GFXBench/CompuBench + historical Wayback Geekbench GPU
//! charts, auditing cross-source entity matching, evaluating 5-fold cross-validation,
//! training a pure-Rust MIDAS2 model, and refreshing the shipped `gpu-catalog` database.

mod assets;
mod export;
mod features;
mod gbdt;
mod imputation;
mod matching;
mod sources;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand};
use reqwest::Client;

use crate::assets::{
    FrozenModelBundle, WaybackRefreshState, build_frozen_bundle, load_json,
    refresh_catalog_from_html_pages, save_json,
};
use crate::export::{export_catalog_tsv, export_imputed_outputs, export_report, write_catalog_tsv};
use crate::features::PciArchIndex;
use crate::imputation::{
    BenchmarkMatrix, ImputeHyperparams, TrainedImputation, build_benchmark_matrix, evaluate_cv,
    train_and_impute,
};
use crate::matching::{CanonicalGpuRecord, MatchAuditReport, build_match_audit, merge_sources};
use crate::sources::chromium::{ChromiumQuirksDb, fetch_chromium_lists};
use crate::sources::geekbench::{
    ACTIVE_GB7_CHARTS, GeekbenchRow, GeekbenchSnapshotStats, fetch_all_geekbench_snapshots,
    fetch_wayback_gb7_snapshots_by_timestamps, initial_gb7_timestamps, load_all_geekbench_rows,
    load_cached_gb7_snapshot, query_latest_wayback_gb7_timestamps,
};
use crate::sources::gfxbench::{GfxFileStats, fetch_all_gfxbench_csvs, load_all_gfxbench_rows};
use crate::sources::pci_ids::{export_pci_ids_tsv, fetch_pci_id_tables};

#[derive(Parser)]
#[command(name = "gpu-benchmark")]
#[command(about = "GFXBench + Geekbench GPU multiple imputation pipeline via pure-Rust MIDAS2")]
struct Cli {
    #[arg(long, default_value = "gpu-benchmark/data/raw")]
    raw_dir: PathBuf,
    #[arg(long, default_value = "gpu-benchmark/output")]
    out_dir: PathBuf,
    #[arg(long, default_value = "gpu-benchmark/assets/midas2_model.json")]
    model_path: PathBuf,
    #[arg(long, default_value = "gpu-benchmark/assets/wayback_state.json")]
    state_path: PathBuf,
    #[arg(long, default_value = "gpu-catalog/data/gpus.tsv")]
    catalog_tsv: PathBuf,
    #[arg(long, default_value = "gpu-catalog/data/pci_ids.tsv")]
    pci_tsv: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Download and cache all GFXBench/CompuBench CSVs and historical Wayback Geekbench charts.
    Fetch {
        #[arg(long, default_value_t = false)]
        discover_cdx: bool,
    },
    /// Audit canonical GPU entity normalization and cross-source overlap.
    MatchAudit,
    /// Rebuild `gpu-catalog/data/pci_ids.tsv` from cached PCI ID tables and `gpus.tsv`.
    BuildPci,
    /// Evaluate 5-fold cross-validation on overlapping Geekbench + GFXBench GPUs.
    Eval {
        #[arg(long, default_value_t = 200)]
        epochs: usize,
        #[arg(long, default_value_t = 20)]
        m: usize,
        #[arg(long, default_value_t = 0.25)]
        dropout: f32,
        #[arg(long, default_value_t = 0.001)]
        lr: f32,
        #[arg(long, default_value_t = 0.85)]
        corrupt_rate: f32,
    },
    /// Fit full MIDAS2 model, save frozen model/baseline assets, and export outputs + `gpus.tsv`.
    Train {
        #[arg(long, default_value_t = 200)]
        epochs: usize,
        #[arg(long, default_value_t = 20)]
        m: usize,
        #[arg(long, default_value_t = 0.25)]
        dropout: f32,
        #[arg(long, default_value_t = 0.001)]
        lr: f32,
        #[arg(long, default_value_t = 0.85)]
        corrupt_rate: f32,
    },
    /// Fast incremental refresh using the frozen MIDAS2 model + latest Wayback GB7 captures (or local HTML files).
    Refresh {
        #[arg(long, default_value_t = 20)]
        m: usize,
        #[arg(long, default_value_t = false)]
        force: bool,
        #[arg(long)]
        opencl_html: Option<PathBuf>,
        #[arg(long)]
        vulkan_html: Option<PathBuf>,
        #[arg(long)]
        metal_html: Option<PathBuf>,
    },
    /// Run full pipeline: fetch -> match-audit -> eval -> train -> export.
    RunAll {
        #[arg(long, default_value_t = false)]
        discover_cdx: bool,
        #[arg(long, default_value_t = 200)]
        epochs: usize,
        #[arg(long, default_value_t = 20)]
        m: usize,
        #[arg(long, default_value_t = 0.25)]
        dropout: f32,
        #[arg(long, default_value_t = 0.001)]
        lr: f32,
        #[arg(long, default_value_t = 0.85)]
        corrupt_rate: f32,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let hidden_layers = vec![256, 128, 64];

    match cli.command {
        Command::Fetch { discover_cdx } => {
            run_fetch(&cli.raw_dir, discover_cdx).await?;
        }
        Command::MatchAudit => {
            let (gfx_rows, gfx_stats) = load_all_gfxbench_rows(&cli.raw_dir)?;
            let (gb_rows, gb_stats) = load_all_geekbench_rows(&cli.raw_dir)?;
            let records = merge_sources(&gfx_rows, &gb_rows);
            let audit = build_match_audit(&records);
            print_source_and_audit(&gfx_stats, &gb_stats, &audit);
        }
        Command::BuildPci => {
            let raw_tsv = fs::read_to_string(&cli.catalog_tsv)?;
            let entries = gpu_catalog::parse_tsv(&raw_tsv)?;
            let catalog = gpu_catalog::GpuCatalog::from_entries(entries);
            let quirks_db = ChromiumQuirksDb::load(&cli.raw_dir);
            let count = export_pci_ids_tsv(&cli.raw_dir, &catalog, &quirks_db, &cli.pci_tsv)?;
            eprintln!(
                "[pci] exported {count} PCI ID records to {}",
                cli.pci_tsv.display()
            );
        }
        Command::Eval {
            epochs,
            m,
            dropout,
            lr,
            corrupt_rate,
        } => {
            let (gfx_rows, _) = load_all_gfxbench_rows(&cli.raw_dir)?;
            let (gb_rows, _) = load_all_geekbench_rows(&cli.raw_dir)?;
            let records = merge_sources(&gfx_rows, &gb_rows);
            let mat = build_benchmark_matrix(&records)?;
            eprintln!(
                "[eval] matrix: {} GPUs x {} numeric benchmark columns",
                mat.keys.len(),
                mat.numeric_cols.len()
            );
            let params = ImputeHyperparams {
                epochs,
                m_imputations: m,
                hidden_layers,
                dropout_prob: dropout,
                lr,
                corrupt_rate,
            };
            let pci_arch = PciArchIndex::load(&cli.raw_dir);
            let cv = evaluate_cv(&mat, &params, Some(&pci_arch))?;
            println!("{}", serde_json::to_string_pretty(&cv)?);
        }
        Command::Train {
            epochs,
            m,
            dropout,
            lr,
            corrupt_rate,
        } => {
            let (gfx_rows, gfx_stats) = load_all_gfxbench_rows(&cli.raw_dir)?;
            let (gb_rows, gb_stats) = load_all_geekbench_rows(&cli.raw_dir)?;
            let records = merge_sources(&gfx_rows, &gb_rows);
            let audit = build_match_audit(&records);
            let mat = build_benchmark_matrix(&records)?;
            let params = ImputeHyperparams {
                epochs,
                m_imputations: m,
                hidden_layers,
                dropout_prob: dropout,
                lr,
                corrupt_rate,
            };
            let pci_arch = PciArchIndex::load(&cli.raw_dir);
            let trained = train_and_impute(&records, &mat, &params, Some(&pci_arch))?;
            save_outputs_and_assets(&cli, &records, &mat, &gb_rows, &trained, &pci_arch, m)?;
            let report = export_report(
                &cli.out_dir,
                gfx_stats,
                gb_stats,
                audit,
                None,
                &trained.rows,
            )?;
            eprintln!(
                "[train] done: loss {:.4} -> {:.4}, exported {} GPUs to {} & {}",
                trained.losses.first().copied().unwrap_or(0.0),
                trained.losses.last().copied().unwrap_or(0.0),
                report.total_output_gpus,
                cli.out_dir.display(),
                cli.catalog_tsv.display()
            );
        }
        Command::Refresh {
            m,
            force,
            opencl_html,
            vulkan_html,
            metal_html,
        } => {
            let has_local_override =
                opencl_html.is_some() || vulkan_html.is_some() || metal_html.is_some();
            let mut state: WaybackRefreshState = if cli.state_path.exists() {
                load_json(&cli.state_path)?
            } else {
                WaybackRefreshState::default()
            };

            let (pages, updated_timestamps) = load_refresh_pages(
                &cli.raw_dir,
                &state,
                force,
                has_local_override,
                opencl_html.as_deref(),
                vulkan_html.as_deref(),
                metal_html.as_deref(),
            )
            .await?;

            if pages.is_empty() {
                eprintln!("[refresh] no new Wayback captures since last refresh; skipping.");
                return Ok(());
            }

            let bundle: FrozenModelBundle = load_json(&cli.model_path)?;
            let existing_entries = if cli.catalog_tsv.exists() {
                let raw_tsv = fs::read_to_string(&cli.catalog_tsv)?;
                gpu_catalog::parse_tsv(&raw_tsv)?
            } else {
                Vec::new()
            };

            let quirks_db = ChromiumQuirksDb::load(&cli.raw_dir);
            let pci_arch = PciArchIndex::load(&cli.raw_dir);
            let (entries, summary) = refresh_catalog_from_html_pages(
                &bundle,
                &existing_entries,
                &pages,
                &quirks_db,
                Some(&pci_arch),
                m,
            )?;
            write_catalog_tsv(&cli.catalog_tsv, &entries)?;
            let catalog = gpu_catalog::GpuCatalog::from_entries(entries);
            let pci_count = export_pci_ids_tsv(&cli.raw_dir, &catalog, &quirks_db, &cli.pci_tsv)?;
            if pci_count > 0 {
                eprintln!(
                    "[refresh] exported {pci_count} PCI ID records to {}",
                    cli.pci_tsv.display()
                );
            }

            if !updated_timestamps.is_empty() {
                for (col, ts) in updated_timestamps {
                    let should_update = state
                        .timestamps
                        .get(&col)
                        .is_none_or(|prev| ts.as_str() >= prev.as_str());
                    if should_update {
                        state.timestamps.insert(col, ts);
                    }
                }
                save_json(&cli.state_path, &state)?;
            }

            eprintln!(
                "[refresh] catalog={} entries (added={}, updated_imputed={}, preserved_observed={})",
                summary.total_entries,
                summary.added_gpus,
                summary.updated_imputed_gpus,
                summary.preserved_observed_gpus
            );
        }
        Command::RunAll {
            discover_cdx,
            epochs,
            m,
            dropout,
            lr,
            corrupt_rate,
        } => {
            run_fetch(&cli.raw_dir, discover_cdx).await?;
            let (gfx_rows, gfx_stats) = load_all_gfxbench_rows(&cli.raw_dir)?;
            let (gb_rows, gb_stats) = load_all_geekbench_rows(&cli.raw_dir)?;
            let records = merge_sources(&gfx_rows, &gb_rows);
            let audit = build_match_audit(&records);
            print_source_and_audit(&gfx_stats, &gb_stats, &audit);

            let mat = build_benchmark_matrix(&records)?;
            eprintln!(
                "[matrix] {} canonical GPUs x {} numeric benchmark columns",
                mat.keys.len(),
                mat.numeric_cols.len()
            );

            let params = ImputeHyperparams {
                epochs,
                m_imputations: m,
                hidden_layers,
                dropout_prob: dropout,
                lr,
                corrupt_rate,
            };
            let pci_arch = PciArchIndex::load(&cli.raw_dir);
            let cv = evaluate_cv(&mat, &params, Some(&pci_arch))?;
            println!(
                "\n=== 5-FOLD CROSS-VALIDATION ===\n{}",
                serde_json::to_string_pretty(&cv)?
            );

            let trained = train_and_impute(&records, &mat, &params, Some(&pci_arch))?;
            save_outputs_and_assets(&cli, &records, &mat, &gb_rows, &trained, &pci_arch, m)?;
            let report = export_report(
                &cli.out_dir,
                gfx_stats,
                gb_stats,
                audit,
                Some(cv),
                &trained.rows,
            )?;
            eprintln!(
                "\n[train] loss {:.4} -> {:.4}; exported {} GPUs ({} observed 544, {} imputed 544)",
                trained.losses.first().copied().unwrap_or(0.0),
                trained.losses.last().copied().unwrap_or(0.0),
                report.total_output_gpus,
                report.observed_544_gpus,
                report.imputed_gpus
            );
            println!(
                "\n=== LANDMARK GPU CHECKS ===\n{}",
                serde_json::to_string_pretty(&report.landmark_checks)?
            );
        }
    }

    Ok(())
}

fn save_outputs_and_assets(
    cli: &Cli,
    records: &BTreeMap<String, CanonicalGpuRecord>,
    mat: &BenchmarkMatrix,
    gb_rows: &[GeekbenchRow],
    trained: &TrainedImputation,
    pci_arch: &PciArchIndex,
    m_imputations: usize,
) -> Result<()> {
    let quirks_db = ChromiumQuirksDb::load(&cli.raw_dir);
    export_imputed_outputs(&cli.out_dir, &trained.rows, records)?;
    export_catalog_tsv(&cli.catalog_tsv, &trained.rows, &quirks_db)?;

    let mut gb_counts: BTreeMap<String, usize> = BTreeMap::new();
    for r in gb_rows {
        *gb_counts.entry(r.column.clone()).or_insert(0) += 1;
    }
    let bundle = build_frozen_bundle(
        mat,
        trained.model.clone(),
        trained.scalers.clone(),
        trained.frame_time_calibrator,
        trained.residual_calibrator.clone(),
        trained.geekbench_bridge.clone(),
        trained.gbdt_ensemble.clone(),
        trained.gbdt_weight,
        &gb_counts,
    );
    save_json(&cli.model_path, &bundle)?;

    // Preserve any newer cached Wayback GB7 refresh snapshots so `train` does not roll back
    // `wayback_state.json` or drop post-train GB7 GPUs from `gpus.tsv`.
    let mut final_timestamps = initial_gb7_timestamps();
    let mut cached_refresh_pages: Vec<(String, String)> = Vec::new();
    let mut preserved_timestamps: Vec<(String, String)> = Vec::new();

    if cli.state_path.exists()
        && let Ok(prev_state) = load_json::<WaybackRefreshState>(&cli.state_path)
    {
        for (col, prev_ts) in prev_state.timestamps {
            let is_newer = final_timestamps
                .get(&col)
                .is_none_or(|init_ts| prev_ts.as_str() > init_ts.as_str());
            if !is_newer {
                continue;
            }
            if let Some(html) = load_cached_gb7_snapshot(&cli.raw_dir, &col, &prev_ts)? {
                cached_refresh_pages.push((col.clone(), html));
                preserved_timestamps.push((col, prev_ts));
            } else {
                eprintln!(
                    "[train] note: cached snapshot for {col} ts={prev_ts} not found locally; \
                     run `gpu-benchmark refresh` to re-apply newer Wayback captures"
                );
            }
        }
    }

    if !cached_refresh_pages.is_empty() {
        let raw_tsv = fs::read_to_string(&cli.catalog_tsv)?;
        let existing_entries = gpu_catalog::parse_tsv(&raw_tsv)?;
        let (entries, summary) = refresh_catalog_from_html_pages(
            &bundle,
            &existing_entries,
            &cached_refresh_pages,
            &quirks_db,
            Some(pci_arch),
            m_imputations,
        )?;
        write_catalog_tsv(&cli.catalog_tsv, &entries)?;
        for (col, ts) in preserved_timestamps {
            final_timestamps.insert(col, ts);
        }
        eprintln!(
            "[train] re-applied cached post-train GB7 refresh: catalog={} entries \
             (added={}, updated_imputed={}, preserved_observed={})",
            summary.total_entries,
            summary.added_gpus,
            summary.updated_imputed_gpus,
            summary.preserved_observed_gpus
        );
    }

    if let Ok(raw_tsv) = fs::read_to_string(&cli.catalog_tsv)
        && let Ok(entries) = gpu_catalog::parse_tsv(&raw_tsv)
    {
        let catalog = gpu_catalog::GpuCatalog::from_entries(entries);
        let _ = export_pci_ids_tsv(&cli.raw_dir, &catalog, &quirks_db, &cli.pci_tsv);
    }

    save_json(
        &cli.state_path,
        &WaybackRefreshState {
            timestamps: final_timestamps,
        },
    )?;
    Ok(())
}

fn build_http_client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent("Mozilla/5.0 (compatible; RuneGpuBenchmarkResearch/0.1)")
        .timeout(Duration::from_secs(120))
        .build()?)
}

async fn load_refresh_pages(
    raw_dir: &Path,
    prev_state: &WaybackRefreshState,
    force: bool,
    has_local_override: bool,
    opencl_html: Option<&Path>,
    vulkan_html: Option<&Path>,
    metal_html: Option<&Path>,
) -> Result<(Vec<(String, String)>, BTreeMap<String, String>)> {
    let overrides: [(&str, Option<&Path>); 3] = [
        ("gb7_opencl", opencl_html),
        ("gb7_vulkan", vulkan_html),
        ("gb7_metal", metal_html),
    ];
    let needs_wayback = overrides.iter().any(|(_, path)| path.is_none());

    let mut fetched = Vec::new();
    let mut updated_timestamps = BTreeMap::new();
    if needs_wayback {
        let client = build_http_client()?;
        let latest_ts = query_latest_wayback_gb7_timestamps(&client).await?;
        if !has_local_override && !force && !prev_state.has_newer_capture(&latest_ts) {
            return Ok((Vec::new(), BTreeMap::new()));
        }
        let target_ts: BTreeMap<String, String> = ACTIVE_GB7_CHARTS
            .iter()
            .filter_map(|&(col, _)| {
                let has_override = overrides.iter().any(|(c, p)| *c == col && p.is_some());
                (!has_override)
                    .then(|| latest_ts.get(col).map(|ts| (col.to_owned(), ts.clone())))
                    .flatten()
            })
            .collect();
        fetched = fetch_wayback_gb7_snapshots_by_timestamps(&client, raw_dir, &target_ts).await?;
        updated_timestamps = target_ts;
    }

    let mut pages = Vec::new();
    for (col, override_path) in overrides {
        if let Some(path) = override_path {
            let html = fs::read_to_string(path)?;
            pages.push((col.to_owned(), html));
        } else if let Some((_, ts, html)) = fetched.iter().find(|(c, _, _)| c == col) {
            eprintln!("[refresh] using Wayback snapshot {col} ts={ts}");
            pages.push((col.to_owned(), html.clone()));
        }
    }
    Ok((pages, updated_timestamps))
}

async fn run_fetch(raw_dir: &Path, discover_cdx: bool) -> Result<()> {
    let client = build_http_client()?;
    fetch_all_gfxbench_csvs(&client, raw_dir).await?;
    fetch_all_geekbench_snapshots(&client, raw_dir, discover_cdx).await?;
    fetch_chromium_lists(&client, raw_dir).await?;
    fetch_pci_id_tables(&client, raw_dir).await?;
    Ok(())
}

fn print_source_and_audit(
    gfx_stats: &[GfxFileStats],
    gb_stats: &[GeekbenchSnapshotStats],
    audit: &MatchAuditReport,
) {
    println!("=== GFXBENCH / COMPUBENCH CSVs ===");
    for s in gfx_stats {
        println!(
            "  {:<36} raw={:<7} kept={}",
            s.file, s.raw_rows, s.kept_rows
        );
    }
    println!("\n=== GEEKBENCH WAYBACK SNAPSHOTS ===");
    for s in gb_stats {
        println!(
            "  {:<12} ({}) ts={} expected=GB{} detected={:?} rows={}",
            s.column, s.chart_slug, s.timestamp, s.expected_major, s.detected_major, s.parsed_rows
        );
    }
    println!(
        "\n=== ENTITY MATCHING AUDIT ===\n{}",
        serde_json::to_string_pretty(audit).unwrap_or_default()
    );
}
