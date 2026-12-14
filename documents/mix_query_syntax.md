# Documentation for Mix Query Syntax

## Purpose

The mix query language enables structured querying of media files from the Rune database. Every query is a sequence of `operator(parameter)` clauses (separated by `;` in CLI usage) backed by the canonical 71-operator `MixOperator` registry in `database/src/mix_operator.rs`. It supports:

- Selecting media files by library attributes (artists, albums, releases, genres, playlists, tracks, directories, playback queue, random sampling, and artist pages).
- Sorting media files by track number, last modified date, duration, played-through count, and skipped count.
- Filtering media files by liked status, cover art presence, analysis status, Semantic Tone tags, and continuous Semantic Tone acoustic/musical axes.
- Piping results through limits, percentile-based recommendations, and canonical Semantic Tone stations.

Unrecognized operator names are rejected by `MixOperator::from_syntax` with a typed `UnknownOperator` error; there is no fallback `Unknown` operator.

## Operators and Parameters

All 71 canonical operators are grouped into four namespaces: `lib::*` (16), `sort::*` (5), `filter::*` (47), and `pipe::*` (3).

### Library Selection Operators (`lib::*`, 16 operators)

| Operator | Parameter | Description |
|---|---|---|
| `lib::all` | `bool` | Includes all media files in the library when `true`. |
| `lib::artist` | `i32` (Artist ID) | Filters media files by the given library artist ID. |
| `lib::artist_id` | `Uuid` (Artist UUID) | Filters media files by the given portable artist UUID. |
| `lib::album` | `i32` (Album ID) | Filters media files by the given library album ID. |
| `lib::release` | `Uuid` (Release UUID) | Filters media files by the given portable release UUID. |
| `lib::album_artist` | `String` (Non-empty text) | Filters media files by album artist name. |
| `lib::label` | `String` (Non-empty text) | Filters media files by record label name. |
| `lib::genre` | `i32` (Genre ID) | Filters media files by the given library genre ID. |
| `lib::playlist` | `i32` (Playlist ID) | Filters media files by the given library playlist ID. |
| `lib::track` | `i32` (Track ID) | Filters media files by the given library track ID. |
| `lib::random` | `i32` (Count) | Selects a random subset of media files of the given count. |
| `lib::queue` | `bool` | Filters media files to the current playback queue when `true`. |
| `lib::directory.deep` | `String` (Directory Path) | Filters media files by the given directory path, including all subdirectories. |
| `lib::directory.shallow` | `String` (Directory Path) | Filters media files by the given directory path, excluding subdirectories. |
| `lib::artist_section` | `String` (`<artist ID>:<section>`) | Filters media files to the songs of the releases one section of an artist's page holds, release by release. The section is `albums`, `singles`, `compilations`, `live`, `appears_on`, `latest_release`, or `essential_albums`; `eps` is read from old queries and lists nothing. Only libraries that build artist pages answer it (`latest_release` and `essential_albums` are streaming-service sections; a local library's page has none). A local library sorts the releases of its catalog newest release first, with the songs of each release in disc and track order. `compilations` are releases the catalog flags as compilations, `appears_on` those whose album artists are all someone else, and `live` those it flags as live. The others go by their release type: `singles` holds singles and EPs, `albums` albums and the other types. A release whose tags give no type is a single when it has 1 to 6 tracks under 30 minutes, and an album otherwise. A release without album artists counts as the artist's own. It can be combined only with `filter::with_cover_art(true)`, and neither mixes nor offline rules accept it. |
| `lib::artist_tracks` | `i32` (Artist ID) | Filters media files to the songs an artist's page lists as the artist's tracks, in the library's own order. A local library lists them most played through first, then liked ones first, then those skipped less, then the newest release first in disc and track order. It can be combined only with `filter::with_cover_art(true)`, and neither mixes nor offline rules accept it. Only libraries that build artist pages answer it. |

### Sorting Operators (`sort::*`, 5 operators)

| Operator | Parameter | Description |
|---|---|---|
| `sort::track_number` | `bool` (Ascending) | Sorts media files by disc and track number (`true` ascending, `false` descending). |
| `sort::last_modified` | `bool` (Ascending) | Sorts media files by last modified timestamp (`true` ascending, `false` descending). |
| `sort::duration` | `bool` (Ascending) | Sorts media files by duration (`true` ascending, `false` descending). |
| `sort::playedthrough` | `bool` (Ascending) | Sorts media files by played-through count (`true` ascending, `false` descending). |
| `sort::skipped` | `bool` (Ascending) | Sorts media files by skipped count (`true` ascending, `false` descending). |

### Filter Operators (`filter::*`, 47 operators)

#### General Filters (3 operators)

| Operator | Parameter | Description |
|---|---|---|
| `filter::liked` | `bool` | Filters media files by liked status (`true` for liked, `false` for not liked). |
| `filter::with_cover_art` | `bool` | Filters media files by cover art presence (`true` with cover art, `false` without cover art). |
| `filter::analyzed` | `bool` | Filters media files by audio analysis status (`true` for analyzed, `false` for unanalyzed). |

#### Semantic Tag Filters (8 operators)

| Operator | Parameter | Description |
|---|---|---|
| `filter::tag` | `String` (Non-empty text) | Scores tracks by a Semantic Tone tag across all tag categories (bare slug plus `mood:`, `genre:`, and `instrument:` qualified keys, taking the maximum). |
| `filter::tag.not` | `String` (Non-empty text) | Negated version of `filter::tag`, scoring `(1.0 - raw).clamp(0.0, 1.0)`. |
| `filter::tag.mood` | `String` (Non-empty text) | Scores tracks by a `mood:<slug>` Semantic Tone tag. |
| `filter::tag.mood.not` | `String` (Non-empty text) | Negated version of `filter::tag.mood`, scoring `(1.0 - raw).clamp(0.0, 1.0)`. |
| `filter::tag.genre` | `String` (Non-empty text) | Scores tracks by a `genre:<slug>` Semantic Tone tag. |
| `filter::tag.genre.not` | `String` (Non-empty text) | Negated version of `filter::tag.genre`, scoring `(1.0 - raw).clamp(0.0, 1.0)`. |
| `filter::tag.instrument` | `String` (Non-empty text) | Scores tracks by an `instrument:<slug>` Semantic Tone tag. |
| `filter::tag.instrument.not` | `String` (Non-empty text) | Negated version of `filter::tag.instrument`, scoring `(1.0 - raw).clamp(0.0, 1.0)`. |

**Tag slug normalization**: Before lookup, tag parameters are normalized via `semantic_tone::normalize_tag_slug`: leading and trailing whitespace is trimmed, characters are lowercased, consecutive runs of `-`, `_`, and whitespace are collapsed into a single `_`, and any trailing `_` is removed (for example, `"Lo-Fi Chill"` normalizes to `"lo_fi_chill"`).

#### Semantic Tone Axis Filters (36 operators)

Tone filters follow the canonical pattern `filter::tone.<axis>.<mode>` and accept a finite `f64` parameter. There are 9 axes and 4 modes (`9 * 4 = 36` operators):

- **Axes (9)**: `valence`, `arousal`, `energy`, `danceability`, `acousticness`, `instrumentalness`, `bpm`, `bpm_confidence`, `feel_hz`
- **Modes (4)**:
  - `min`: Inclusive lower bound (`value >= min`). Multiple `min` clauses tighten to the highest lower bound.
  - `max`: Inclusive upper bound (`value <= max`). Multiple `max` clauses tighten to the lowest upper bound. Validation fails if `min > max`.
  - `target`: **Internal-only** Gaussian scoring center (not exposed in the UI). Multiplies the track's semantic score by `exp(-0.5 * ((value - target) / sigma)^2)`.
  - `sigma`: **Internal-only** Gaussian standard deviation (not exposed in the UI). Must be strictly positive (`> 0.0`) and **requires** an accompanying `filter::tone.<axis>.target` clause on the same axis; otherwise validation fails. When `target` is given without `sigma`, the axis default is used (`15.0` for `bpm`, `1.0` for `feel_hz`, and `0.15` for all other axes).

| Axis | `min` | `max` | `target` (internal) | `sigma` (internal) | Default `sigma` |
|---|---|---|---|---|---|
| `valence` | `filter::tone.valence.min` | `filter::tone.valence.max` | `filter::tone.valence.target` | `filter::tone.valence.sigma` | `0.15` |
| `arousal` | `filter::tone.arousal.min` | `filter::tone.arousal.max` | `filter::tone.arousal.target` | `filter::tone.arousal.sigma` | `0.15` |
| `energy` | `filter::tone.energy.min` | `filter::tone.energy.max` | `filter::tone.energy.target` | `filter::tone.energy.sigma` | `0.15` |
| `danceability` | `filter::tone.danceability.min` | `filter::tone.danceability.max` | `filter::tone.danceability.target` | `filter::tone.danceability.sigma` | `0.15` |
| `acousticness` | `filter::tone.acousticness.min` | `filter::tone.acousticness.max` | `filter::tone.acousticness.target` | `filter::tone.acousticness.sigma` | `0.15` |
| `instrumentalness` | `filter::tone.instrumentalness.min` | `filter::tone.instrumentalness.max` | `filter::tone.instrumentalness.target` | `filter::tone.instrumentalness.sigma` | `0.15` |
| `bpm` | `filter::tone.bpm.min` | `filter::tone.bpm.max` | `filter::tone.bpm.target` | `filter::tone.bpm.sigma` | `15.0` |
| `bpm_confidence` | `filter::tone.bpm_confidence.min` | `filter::tone.bpm_confidence.max` | `filter::tone.bpm_confidence.target` | `filter::tone.bpm_confidence.sigma` | `0.15` |
| `feel_hz` | `filter::tone.feel_hz.min` | `filter::tone.feel_hz.max` | `filter::tone.feel_hz.target` | `filter::tone.feel_hz.sigma` | `1.0` |

### Pipe Operators (`pipe::*`, 3 operators)

| Operator | Parameter | Description |
|---|---|---|
| `pipe::limit` | `u64` (Limit) | Limits the maximum number of media files returned by the query. |
| `pipe::recommend` | `i32` (Recommendation Group) | Generates percentile-based recommendations from the given recommendation group. Cannot be combined with Semantic Tone clauses (`pipe::station`, `filter::tag*`, or `filter::tone.*`). |
| `pipe::station` | `String` (Station Slug) | Filters and scores tracks against one of the 13 canonical Semantic Tone stations with canonical default threshold gating. |

**Canonical station slugs (13)**:
- Time-of-day channels: `morning`, `daytime`, `evening`, `night`, `midnight`
- Mood/style channels: `energetic`, `relax`, `upbeat`, `mellow`, `lounge`, `emotional`, `dance`, `extreme`

**Station threshold gating**: Each `pipe::station(<slug>)` clause looks up its canonical default probability threshold from `SEMANTIC_TONE_CHANNELS` via `default_station_threshold`. Tracks whose channel score is below that threshold are excluded; qualifying tracks have their channel score multiplied into the combined `SemanticMixPlan` score.

**Mutual exclusion**: `pipe::recommend` cannot be combined with any Semantic Tone clause (`pipe::station`, `filter::tag*`, or `filter::tone.*`). Queries that mix both are rejected with an invalid input error (`pipe::recommend cannot be combined with Semantic Tone clauses`).

## Query Process

The query execution pipeline in `database/src/actions/mixes.rs` processes clauses in the following stages:

1. **Parsing and Validation**: Each `(operator, parameter)` pair is parsed through `QueryOperator::parse` (using `MixOperator::from_syntax`). Unknown operators return `UnknownOperator`, and malformed parameters return `InvalidParameter`. Artist page queries (`lib::artist_section`, `lib::artist_tracks`) are checked to stand alone (with optional `filter::with_cover_art(true)`). Mutual exclusion between `pipe::recommend` and `SemanticMixPlan` clauses is enforced, and `SemanticMixPlan::validate` verifies tone bounds (`min <= max`) and `sigma`-requires-`target` constraints.
2. **Library Selection**: `lib::*` clauses (artist, album, release, album artist, label, genre, playlist, track, directories, queue, random, all) build the candidate track set.
3. **Additional Metadata Filters**: `filter::liked`, `filter::with_cover_art`, and `filter::analyzed` narrow the candidate set, joining `media_file_stats` when stats filtering or sorting is requested.
4. **Semantic Tone Evaluation**: When `SemanticMixPlan` is non-empty, analyzed Semantic Tone records are scored multiplicatively across all `pipe::station` (threshold-gated), `filter::tag*` (slug-normalized, optional negation), and `filter::tone.*` (hard `min`/`max` bounds and internal Gaussian `target`/`sigma`) clauses. Tracks that fail any threshold/bound or produce a non-positive combined score are excluded.
5. **Recommendations**: When `pipe::recommend` is specified, percentile analysis computes the virtual target point for the recommendation group and retrieves similar tracks.
6. **Sorting, Limiting, and Pagination**: `sort::*` clauses order the results, and `pipe::limit` plus cursor pagination return the requested page of media files.

## CLI Tool Usage

Rune provides a command-line interface (`rune-cli`) for debugging and testing mix queries against a library database. Clauses use canonical `operator(parameter)` syntax separated by `;`.

### Examples

1. **Filter and Sort Media Files**

   Retrieve all media files with cover art and sort them by track number ascending:

   ```bash
   rune-cli ~/Music/ mix -m "lib::all(true);filter::with_cover_art(true);sort::track_number(true)"
   ```

2. **Generate Recommendations**

   Generate recommendations from recommendation group 8:

   ```bash
   rune-cli ~/Music/ mix -m "pipe::recommend(8)"
   ```

3. **Directory Filtering, Sorting, Recommendation, and Limiting**

   Retrieve media files from the `workout` directory tree, sort by duration descending, recommend from group 1, and limit to 5 tracks:

   ```bash
   rune-cli ~/Music/ mix -m "lib::directory.deep(workout);sort::duration(false);pipe::recommend(1);pipe::limit(5)"
   ```

4. **Semantic Tone Tag and BPM Filtering**

   Find motivational tracks at 100 BPM or faster and limit to 20 results:

   ```bash
   rune-cli ~/Music/ mix -m "lib::all(true);filter::tag.mood(motivational);filter::tone.bpm.min(100);pipe::limit(20)"
   ```

5. **Semantic Tone Station**

   Query the canonical `lounge` Semantic Tone station with cover art required:

   ```bash
   rune-cli ~/Music/ mix -m "lib::all(true);filter::with_cover_art(true);pipe::station(lounge);pipe::limit(25)"
   ```

### Usage Instructions

- **Path Parameter**: `~/Music/` specifies the root directory of the music library.
- **Query Syntax**: Pass `-m` with one or more `operator(parameter)` clauses separated by `;`.
- **Operator Combination**: Combine `lib::*`, `filter::*`, `sort::*`, and `pipe::*` operators as needed, respecting artist-page isolation and `pipe::recommend` vs. Semantic Tone mutual exclusion.

## Recommendation Group

The `recommendation_group` parameter in `pipe::recommend` generates recommendations based on percentile analysis of media file audio features:

1. **Retrieving Percentile Analysis**: `get_percentile_analysis_result` computes percentile values across audio features (such as RMS, ZCR, energy, and spectral centroid).
2. **Calculating the Virtual Point**: `get_percentile` derives the target attribute values for the requested percentile group.
3. **Generating Recommendations**: The database fetches tracks nearest to that virtual point, optionally capped by `pipe::limit`.
