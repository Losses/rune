# `compat_v1` oracle

Golden numbers recorded from `origin/master` `2527a29d3` (`golden.json`, `golden.bin`, the front end and
tempo that `compat_v1` freezes) and from `origin/master` `5390f6e64` (`golden285_v4.json`, the 285-D
vector of the Semantic Tone model that is deployed since upstream PR #1072), before any of the code that this change adds existed. They pin `chart_analyzer::compat_v1` and the vector `database` makes of it.

| File | What |
|---|---|
| `golden.json`, `golden.bin` | Per clip: the legacy `Front` curves, the full-length onset strength, per-row energy and an FNV-1a hash of the padded coarse spectrum, and the rounded bpm, pulse and feel. `golden.bin` is little-endian `f64`; `golden.json` holds `[offset, length]` (in values) of each curve. |
| `golden285_v4.json` | The 285-D vector the V4 path of `origin/master` `5390f6e64` makes (`ChartFeatureInputsV2Streaming`, `StreamingV2Accumulator`, `back::tempo_and_onset`, the HPSS `harm_*` sums) from the same clips and `fixtures::rune_61()`. |
| `gen_oracle.rs.txt` | The generator of `golden.json` and `golden.bin`. It calls the legacy API and runs only on a clean `2527a29d3` tree. |
| `gen_oracle_285_v4.rs.txt` | The generator of `golden285_v4.json`. It runs only on a clean `5390f6e64` tree. |

The clips are made by `tests/support/compat_v1_fixtures.rs` and must not change: (a) a 15 s drum
and harmony clip at 120 bpm, (b) a 20 s soft piano at 60 bpm whose modern slow grid (C3) halves the
tempo the legacy path reads, (c) the same clip as (a) cut to 800 and 801 fine frames (`tempo_window()`
is 801), and (d) pushes of awkward sizes (`CHUNKS`).

## Record again (only for a new model)

```sh
git worktree add --detach ../wt-oracle 2527a29d3
cp chart-analyzer/tests/support/compat_v1_fixtures.rs ../wt-oracle/chart-analyzer/tests/support/
cp chart-analyzer/tests/data/compat_v1/gen_oracle.rs.txt ../wt-oracle/chart-analyzer/examples/gen_oracle.rs
cd ../wt-oracle
cargo run --release -p chart_analyzer --example gen_oracle -- <out dir>
```

`golden285_v4.json` was recorded on a clean `5390f6e64` tree (`origin/master` of 2026-12-17):

```sh
git worktree add --detach ../wt-oracle-v4 5390f6e64
mkdir -p ../wt-oracle-v4/chart-analyzer/tests/support
cp chart-analyzer/tests/support/compat_v1_fixtures.rs ../wt-oracle-v4/chart-analyzer/tests/support/
cp chart-analyzer/tests/data/compat_v1/gen_oracle_285_v4.rs.txt ../wt-oracle-v4/database/examples/gen_oracle_285_v4.rs
cd ../wt-oracle-v4
cargo run --release -p database --example gen_oracle_285_v4 -- <out dir>/golden285_v4.json
```

## Platforms

The numbers were recorded on aarch64 macOS in a release build. `compat_v1_parity` is strict (`STRICT`)
on that machine and profile only: every `f64` matches to `1e-12`, the tempo as well, each row of the
coarse spectrum to `1e-9` relative energy, and the whole coarse spectrum bit for bit
(`cargo test --release` on aarch64). On other CPUs (x86_64 rounds the FFT and `libm` differently) and
in debug builds the last bits of an `f32` may differ, so there the `f32`-derived curves are held to
`1e-5` relative or `1e-6` absolute, the rounded tempo to `0.01`, and each coarse row to `1e-6` relative
energy. The oracle holds no per-bin data, so a row whose energy is right and whose bins are swapped
is caught by `rows_keep_their_bins` (in every mode): it compares every bin of every row with a fresh
`Stft` of the same samples (to `1e-5` of the row's peak), and pins the energy of three frequency
regions (below 300 Hz, 300 Hz to 3 kHz, above) of each clip to the run that made the oracle. That
check runs against the same code, so it finds a bin swap or shift in the path from the `Stft` to
`coarse_mag`; it does not find a change made in `Stft` itself that keeps the energy of each row and region
(a swap of bins inside one region); the 285-D test (`database/tests/compat_v1_285_parity.rs`)
holds the vector the model reads (against `golden285_v4.json`) to a relative L2 error of `1e-6` (and `1e-5` absolute) on all
platforms.
