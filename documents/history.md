# Listening history

Open **History** in the main navigation or press **Alt+H**. Choose a period in
the header. On a phone, Zune, Band or dock layout the same button is at the
start of the page. Open a section heading for its full report. **Timeline**
lets you browse the listening days in other years.

The overview scrolls across a wide window and down a narrow one. On a very
narrow upright display, the longest tiles turn sideways and you can still
scroll down. Hold the pointer or keyboard focus over a ranking tile to pause
its rotation. Reduced motion keeps the front of each tile visible. History
uses the same light or dark palette, accent and window material as the rest
of Rune. The sky is transparent. Only the side panels use the panel brush.

Open an artist, album or track to see its plays, rank, listening time and
hourly pattern. Follow a related item in the same panel. Back returns to
your place in the previous list. Clicking outside closes the whole panel.
**Play** starts the track named by the button. **Cosmos** locates it on the
map. The playback controls remain available while you browse.

## Exploring Cosmos

Use the three dots on the right to open **Explore**. The icons on the folded
strip open **Nearby**, **Routes** and **Journeys** directly. The panel covers
the map on phones. On the smallest screens use **Map controls** to reach
the same choices. The grip folds or restores your current view. Opening a
category directly starts at its first stop.

- **Nearby** shows up to seven similar tracks. Choose **Change**, then
  **More** or **Less** on a trait. Press the same choice again to clear it.
  **Done** shows the new results. **Clear all** restores the original ranking.
- **Routes** follows a playlist in order, including repeated tracks. Switch
  playlists in the first column or in the list above the stops on a phone.
- **Journeys** groups listening by month or by session. Use Previous and
  Next on the map to move along a path even with the panel folded. A Cosmos
  link with a specific date follows that day's plays in order.

When you change the lens, the same selected track keeps its identity as its
position moves. The compass returns the highlighted group to view.

## Keyboard and screen readers

Use Tab and Shift+Tab to move between actions. Enter or Space opens a focused
button. Charts use one tab stop each. Their spoken value includes the selected
date or interval and the corresponding measurement.

| Focus | Keys | Action |
| --- | --- | --- |
| Overview | Page Up / Page Down, Home / End | Scroll by most of a viewport, or go to either end |
| Section heading in a wide layout | Up / Down | Read the rest of a tall section without moving the heading |
| Chart | Arrows, Home / End | Inspect a value, or jump to the first or last value |
| Chart with a detail view | Enter / Space | Open the selected day, hour or other detail |
| Skip position strip in Habits | Enter / Space | Show or hide the value without moving to a different interval |
| Artist, album or track panel | Page Up / Page Down, Home / End | Scroll the panel or jump to its top or bottom |
| Artist, album or track panel | Escape | Return one level, then close the panel and restore focus |
| Timeline month list | Page Up / Page Down | Move by a month |
| Cosmos map | Arrows, Home / End | Select a track or a stop on the current path |
| Cosmos map | Shift+arrows, + / −, R | Rotate, zoom, or return to the center |
| Cosmos map | Enter | Inspect the selected track when available |
| Cosmos | I, 1–4 | Toggle the side panel, or select the semantic, instrument, mood or time lens |
| Cosmos side panel | Left / Right | Move between stops on an active route |
| Cosmos side panel | Escape | Close the preference editor or nested stop list, then fold the panel |
| Map flyout | Up / Down, Enter, Escape | Choose an option, apply it, or close the menu |

Use a screen reader's increment and decrement actions to inspect a plot or
move through the map. Activate the skip strip in Habits to show or hide
the current interval's count and percentage. The map also exposes center
and zoom actions. On a touchscreen, hold and slide along a chart to inspect
it. A separate tap activates a point. On small screens the map menu gathers
controls that would otherwise obscure the selection. Back closes the flyout
or the current panel level before leaving Cosmos.

Drag to rotate the map. Hold Shift while dragging or drag with the secondary
mouse button to pan. Scroll to zoom. On a touchscreen use two fingers to pan
or pinch to zoom. A single click selects a star immediately. You can change
direction during a move between stops. The marker starts from its current
position on the path.

## How the views count plays

- The active library and period determine the reports. Switching libraries
  discards pending results. Calendar days and hours use the local time
  recorded with each play, including after travel.
- Rune updates the current report and any open period picker when the local
  player saves a listen or a deletion succeeds. A covered report catches up
  when you return. Incognito plays leave the counts unchanged. Cosmos keeps
  the map you opened while you explore or follow a route. Reopen it to
  include subsequent plays.
- A partial listen describes how much was heard. A track can reach the end
  after a seek and still count as partially played.
- The skip strip divides each track into 40 equal parts. Its percentages
  use skips with a recorded track duration. The time intervals and first
  30 seconds figures use all skips, including those with unknown duration.
  Expand an entry under playback sources for its count, share of plays
  and completion rate.
- The large listening time rounds the total to the nearest minute. Shorter
  event durations keep seconds. The spoken values use the same precision as
  the numbers on screen.
- A collaboration gives each artist a credit in **Spread**. The new-artist
  share counts a play once even when several credited artists are new.
- **Taste** uses tracks with sound analysis. Cosmos can also show local tracks
  that have plays but no analysis. Their radius reflects play count and their
  height reflects mean listening time. They have no assigned sound world.
- The overview samples up to 1,000 stars and keeps the brightest track. The
  counts cover the whole map. Opening Cosmos fills missing projections from
  stored Semantic Tone results in resumable batches. The renderer samples
  up to 8,192 background points while navigation retains the full track index.
- An interactive map reads eight audio traits alongside the coordinates of
  each analyzed track. The local index belongs to the open library. Ranking
  changes the chosen traits by ±0.48, floors the result at zero and compares
  it with each other track by cosine similarity. Where no usable analysis is
  available, nearby tracks follow their positions on the map.

## Checking a change

Use the Flutter version in `.flutter-version`. Fetch the model weights before
compiling native code. A build with Git LFS pointers can read existing results
but cannot analyze new tracks with the embedded model. After changing native
messages or translations, regenerate the bindings and localizations.

```sh
git lfs pull --include "semantic-tone/weights/*"
rinf gen
flutter gen-l10n
flutter test --no-pub lib/test/history*_test.dart
cargo test --locked -p database --test playback_history --test history_cosmos --test semantic_tone_analyze
```

For an end-to-end check, run the app on a desktop with an audio output. The
test creates a temporary library, scans one tagged silent track, waits for
playback to finish, and verifies the live overview, artist panel, Escape key
and selected star. It does not require an existing library.

```sh
flutter test --no-pub -d macos integration_test/history_flow_test.dart
```

For large-library checks, run the two opt-in tests separately. The first
checks 50,000 play events and query plans. The second starts with 100,000
analyzed tracks and no stored map. It checks preview size, full backfill and
the stability of the sample across the first map load. It also times two
batches of 50 in-memory rankings. These measurements exclude rendering
and the Flutter bridge.

```sh
cargo test --locked --release -p database --test playback_history red_team_bench_50k_and_explain_plans -- --ignored --nocapture
cargo test --locked --release -p database --test history_cosmos bench_cosmos_legacy_library_100k -- --ignored --nocapture
```
