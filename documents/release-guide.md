# Rune Release Guide

This guide documents the release process for Rune: version numbering, release notes authoring and style conventions, the `scripts/release.ts` automation tool, GitHub Release formatting, and the CI/CD build and store publication pipelines.

---

## 1. Prerequisites & Environment

Before cutting a release, verify:

1. **Clean working tree on `master`**
   ```bash
   git fetch origin
   git status -sb
   ```
   Ensure `master` is up to date with `origin/master` and there are no uncommitted changes.

2. **Required CLI tools**
   - `bun` (runs `scripts/release.ts` and its unit tests)
   - `git` (with push access to `origin`)
   - `gh` (GitHub CLI, authenticated with write access to `Losses/rune` to create/edit releases)

3. **Verify release tooling tests (recommended when `scripts/release.ts` changed)**
   ```bash
   bun test scripts/release.test.ts scripts/release-markdown.test.ts
   ```

---

## 2. Version Numbering & File Mapping

`scripts/release.ts` converts a human-readable tag version into platform-specific version strings across all packaging targets.

### Supported Version Formats

| Tag Format (`tagVersion`) | `rawVersion` | `numericVersion` | `buildNumber` | `msixVersion` | `marketingVersion` (Apple) | `isPrerelease` |
|---|---|---|---|---|---|---|
| `vX.Y.Z-alpha.N` | `X.Y.Z-alpha.N` | `X.Y.(1000 + N)` | `1000 + N` | `X.Y.(1000 + N).0` | `X.Y.Z` | `true` (`--prerelease`) |
| `vX.Y.Z-beta.N` | `X.Y.Z-beta.N` | `X.Y.(2000 + N)` | `2000 + N` | `X.Y.(2000 + N).0` | `X.Y.Z` | `true` (`--prerelease`) |
| `vX.Y.Z-rc.N` | `X.Y.Z-rc.N` | `X.Y.(4000 + N)` | `4000 + N` | `X.Y.(4000 + N).0` | `X.Y.Z` | `true` (`--prerelease`) |
| `vX.Y.Z` | `X.Y.Z` | `X.Y.Z` | `Z` (or `1` if `0`) | `X.Y.Z.0` | `X.Y.Z` | `false` (`--latest`) |

- If `[version]` is omitted when invoking `bun scripts/release.ts`, the tool reads the latest tag via `git describe --tags --abbrev=0` (falling back to `git tag --sort=-v:refname` or `pubspec.yaml`) and auto-increments:
  - `X.Y.Z-alpha.N` → `X.Y.Z-alpha.(N+1)`
  - `X.Y.Z` → `X.Y.(Z+1)`
- Any version matching `/(alpha|beta|rc|dev|pre)/i` is treated as a prerelease (`--prerelease`).

### Files Updated Automatically by `scripts/release.ts`

1. `pubspec.yaml`: `version:` (`numericVersion`) and `msix_version:` (`msixVersion`)
2. `nix/packages/rune.nix`: `version = "<numericVersion>";`
3. `nix/packages/rune-server.nix`: `version = "<numericVersion>";`
4. `nix/platforms/windows/package.nix`: `version = "<numericVersion>";`
5. `rune.iss`: `#define MyAppVersion "<rawVersion>"`
6. `assets/source/linux/rune.metainfo.xml`: prepends a new `<release version="<rawVersion>" date="YYYY-MM-DD">` entry inside `<releases>`
7. `macos/Runner.xcodeproj/project.pbxproj`: `MARKETING_VERSION` and `CURRENT_PROJECT_VERSION`
8. `ios/Runner.xcodeproj/project.pbxproj`: `MARKETING_VERSION` and `CURRENT_PROJECT_VERSION`
9. `android/local.properties` (if present locally, git-ignored): `flutter.versionName` and `flutter.versionCode`

> **Note:** `scripts/release.ts` only stages and commits the tracked files (1–8 above). Do **not** manually generate or commit a `CHANGELOG.md` file.

---

## 3. Gathering Changes & Auditing PRs

Before drafting release notes, inspect **both** the commit log and recently merged PRs since the previous tag (e.g., `v<prev>`):

```bash
# All commits since the previous release tag
git log --no-merges <prev_tag>..HEAD --format="%h | %an | %s"

# Recently merged PRs with merge commit hashes and authors
gh pr list --state merged --limit 40 \
  --json number,title,author,mergedAt,mergeCommit \
  --jq '.[] | "\(.number) | \(.mergedAt) | @\(.author.login) | \(.mergeCommit.oid[0:8]) | \(.title)"'
```

### Checking for Overlap with Previous Releases

If a feature or refactor landed before `<prev_tag>` (for example, check with `git merge-base --is-ancestor <commit> <prev_tag>`), do not repeat it in the new release notes unless there is genuinely new follow-up work in `<prev_tag>..HEAD`.

---

## 4. Release Notes Format & Editorial Conventions

`scripts/release.ts` reads `RELEASE_NOTES.txt` (or `release_notes.txt`, `upgrade.txt`, or a path passed via `-f`/`--file`). These draft filenames are automatically ensured in `.gitignore` and deleted after a successful remote publish.

### Parser Rules (`scripts/release.ts`)

- **Category headings** can use brackets (`[Features]`), Markdown headers (`## Features`, optional trailing `##`), or colons (`Features:`).
- **Allowed categories and aliases** (case-insensitive):
  - `Features`: `features`, `feature`, `new features`
  - `Bugs`: `bugs`, `bug`, `bug fixes`, `bug fix`, `fixes`, `fix`
  - `Performance`: `performance`, `perf`, `improvements`, `improvement`
  - `Security`: `security`
  - `Documentation`: `documentation`, `docs`, `doc`
  - `Refactor`: `refactor`, `refactoring`, `technical changes`, `internal`, `chore`
- **Bullet items** must start with `-`, `*`, or `•` under an active category. Indented continuation lines (2+ spaces or tab) are joined with a space.
- **Trailing punctuation**: `scripts/release.ts` automatically appends `.` if an item does not end with `.`, `!`, or `?`.
- **Comments**: Lines starting with `#` are ignored (and do not open a category).

### Project Style Conventions (Derived from Release History)

Follow the established style in `assets/source/linux/rune.metainfo.xml` (refined in `v2.0.0-alpha.17` and `v2.0.0-alpha.18`+):

1. **Write for end users, not developers**
   - Describe user-visible features, improvements, and bug fixes in plain, user-facing language.
   - State **what** changed for the user, not **how** it is achieved. Do **not** explain technical or operational mechanisms—even in plain English—such as `by ...` clauses describing background preparation, caching, preloading, or internal workflows, and do **not** disclose internal implementation details (such as internal algorithms, data structures, database schemas or migrations, worker threads, shader or rendering internals, SDK/framework version bumps, or compiler/build-only warnings).
     - **Prefer:** `Speed up visualizer startup on Windows.`
     - **Avoid:** `Speed up visualizer startup on Windows by preparing scenes in the background and caching startup data across launches.`

2. **Use only `[Features]`, `[Bugs]`, and `[Security]`**
   - Historically, `rune.metainfo.xml` uses `Features`, `Bugs`, and (when applicable) `Security`.
   - User-visible performance improvements are placed under `[Features]`; omit internal-only refactors, CI/test stabilization, and test-only PRs.

3. **Direct, verb-first, single-topic sentences**
   - Start each item with an imperative/base verb (e.g., `Add ...`, `Support ...`, `Fix ...`, `Accelerate ...`, `Replace ...`).
   - Do **not** use `Topic: description` prefixes.
   - Keep each bullet concise and focused on one coherent topic (or tightly related fixes in the same subsystem).
   - Do **not** pad a feature with decorative sub-details or feature-enumeration lists (such as trailing `with ...` clauses listing visual elements or minor sub-components).
     - **Prefer:** `Add the Endless Subway visualizer scene.`
     - **Avoid:** `Add the Endless Subway visualizer scene with reactive lighting, pixel signage, shifting environments, and album artwork posters.`
   - Do **not** stack redundant near-synonyms or pleonasms (such as `frame rates and smoothness`, `speed and responsiveness`, or `stability and reliability`); choose the single most concrete, accurate term.
     - **Prefer:** `Improve Meadow visualizer frame rates on mobile and low-end GPUs.`
     - **Avoid:** `Improve Meadow visualizer frame rates and smoothness on mobile and low-end GPUs.`

4. **PR and Contributor Attribution**
   - **Single PR**: append `by @<github_handle> in https://github.com/Losses/rune/pull/<number>.`
   - **Grouped multi-PR item**: list each contributor with their own PR numbers:
     `by @UserA (#101, #102), @UserB (#103).`
   - **Direct commits to `master` (no PR)**: omit attribution.
   - **Do not** add a separate `New Contributors` section.
   - Verify exact GitHub usernames from `gh pr list` (git author names can differ from GitHub handles).

5. **Example `RELEASE_NOTES.txt`**
   ```text
   [Features]
   - Index artist, album, ISRC, catalog number, subtitle, label, and genre metadata in the FTS5 search index.
   - Analyze visualizer charts for streamed tracks from the player's download by @XMLHexagram in https://github.com/Losses/rune/pull/1049.

   [Bugs]
   - Restore local library history on upgrade and resume unfinished migrations across restarts by @FFDVDGD in https://github.com/Losses/rune/pull/1046.
   - Reject superseded renderer attachments and resume the source when cast rollback fails by @FFDVDGD (#1037), @Losses (#1040).
   - Keep idle database maintenance read-only and open local catalogs in WAL mode.

   [Security]
   - Bump cross-spawn from 7.0.6 to 7.1.2 in the web panel by @dependabot[bot] in https://github.com/Losses/rune/pull/1035.
   ```

---

## 5. Running the Release

### Step 1: Draft & Dry-Run

Write `RELEASE_NOTES.txt` at the repository root, then run `--dry-run` to validate formatting, computed version numbers, and the generated GitHub Release body without modifying files or Git state:

```bash
bun scripts/release.ts 2.0.0-alpha.21 --dry-run
```

Other useful flags:
- `--no-push`: updates files, creates the local commit and tag, and stops before `git push` and `gh release create`.
- `--skip-git`: updates version files and `rune.metainfo.xml` only; leaves `.gitignore`, Git index/commits, and `RELEASE_NOTES.txt` untouched.

### Step 2: Execute Standard Release

Once the dry-run output looks right:

```bash
bun scripts/release.ts 2.0.0-alpha.21
```

This performs all of the following in sequence:
1. Validates `RELEASE_NOTES.txt`.
2. Updates all 8 tracked version/metadata files (plus `android/local.properties` if present).
3. Stages those files and commits `chore: Bump to \`v<version>\``.
4. Creates tag `v<version>`.
5. Pushes `HEAD` and `v<version>` to `origin`.
6. Creates the GitHub Release via `gh release create` (with `--prerelease` or `--latest`, and automatically prepends the `> [!CAUTION]` test-version warning banner for prereleases, plus the `**Full Changelog**` compare link).
7. Deletes `RELEASE_NOTES.txt`.

### Step 3: Optional Custom Callout Banners on GitHub Release

`scripts/release.ts` automatically adds the standard prerelease `> [!CAUTION]` block. If a release requires an extra notice (for example, a `> [!IMPORTANT]` banner instructing users to run a migration or **Database Maintenance**), edit the GitHub Release body immediately after creation:

```bash
gh release edit v<version> --notes-file /path/to/updated-notes.md
```

> Avoid leaving temporary `.md` files in the repository root; place them in a scratch directory outside the repo or delete them afterward.

### Step 4: Verify Local & Remote State

```bash
git status -sb
git log -n 2 --oneline --decorate
gh release view v<version> --json tagName,isPrerelease,url
```

Ensure the working tree is clean, `HEAD` matches `origin/master` and the new tag, and the GitHub Release exists with the expected prerelease/latest flag.

---

## 6. Post-Tag CI/CD & Store Pipelines

Pushing a tag matching `v*` automatically triggers `.github/workflows/build.yml`.

### Automated Tag-Push Jobs

1. **`check-shaders`** (gate for all builds): runs `flutter test lib/test/shader_runtime_stages_test.dart` to verify all bundled shaders compile for every runtime stage (critical for Skia / `flutter-pi` targets).
2. **`build-windows`** (`x64` and `arm64`): builds via `nova-nix` + `scripts/windows_build.ps1`, packages Portable `.zip`, MSIX, and Inno Setup installer, and uploads them to the GitHub Release.
3. **`build-linux`** (`x64` and `arm64`): builds Linux desktop bundles, packages `.zip`, and uploads to the GitHub Release.
4. **`build-android`** (`arm64-v8a`, `armeabi-v7a`, `x86_64`): builds APKs/AABs with MusicKit for Android and uploads to the GitHub Release.
5. **`build-embedded-linux`** (`arm64` and `armhf`): builds DRM/KMS `flutter-pi` kiosk bundles and uploads to the GitHub Release.
6. **`build-steam-rt4`** (`x64` and `arm64`): builds Steam Runtime 4 bundles and uploads to the GitHub Release.
7. **`build-macos`**: builds, signs/notarizes (when configured), packages `.dmg`, and uploads to the GitHub Release.
8. **App Store / TestFlight / Steam Deploy**:
   - `mac-app-store`, `ios-app-store`, `ios-unsigned`
   - `steam-deploy` (also runnable manually via `workflow_dispatch` with `target=steam-deploy`, `release_tag=v...`, and `upload=true/false` for rehearsal vs. live upload).

### Monitoring CI

Check workflow progress after pushing the tag:

```bash
gh run list --workflow=build.yml --limit 5
gh run watch <run-id>
```

---

## 7. Toolchain Version Bumps (When Needed)

Never edit Flutter versions piecemeal across workflow or Nix files:

- **Flutter**: `.flutter-version` is the single source of truth. Run:
  ```bash
  ./scripts/bump_flutter.sh <X.Y.Z>
  ./scripts/bump_flutter.sh --check
  ```
  This updates `.flutter-version`, `nix/devshells/default.devshell.nix`, `nix/platforms/windows/flutter.nix`, `pubspec.yaml`, and `.github/workflows/build.yml`.
- **Rust**: pinned via `rustVersion` in `nix/devshells/default.devshell.nix` (and platform Nix files).
