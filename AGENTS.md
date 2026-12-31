# Rune Player — Agent Guidelines

## Quick Reference Commands
- **Dev shell**: `nix develop` for native builds; for Android on Linux or macOS, enter `nix develop .#android` and run `setup_android_env`.
- **Lint all**: `just lint`
- **Rust lint**: `cargo fmt -- --check && cargo clippy -- -D warnings`
- **Flutter lint**: `flutter analyze .`
- **Rune custom Dart lints**: `dart analyze .` (`flutter analyze` does not report rules from `scripts/rune_lints/`; run its tests with `dart test` in `scripts/rune_lints/`)
- **Rust tests**: `cargo test` (single test: `cargo test <test_name>`)
- **Rust bench**: `cargo bench` (in `analysis/`)
- **Flutter tests**: `flutter test lib/test` (single test: `flutter test lib/test/widgets/reveal_update_test.dart`)
- **Real-app E2E**: `scripts/e2e_library_flow.sh` (tests live in root `integration_test/`)
- **Build / Run**: `flutter build <target>`, `flutter run`, or `./scripts/macos_2_run.sh` (macOS)

## Toolchain & Version Management
- **Flutter version single source of truth**: `.flutter-version`.
  - GitHub Actions workflows read `.flutter-version` directly.
  - To upgrade Flutter, always run `./scripts/bump_flutter.sh <X.Y.Z>` (updates `.flutter-version`, `nix/devshells/default.devshell.nix`, `nix/platforms/windows/flutter.nix`, and `pubspec.yaml`), then verify with `./scripts/bump_flutter.sh --check`.
- **Rust version**: pinned in `nix/devshells/default.devshell.nix` (`rustVersion`). `nix flake update` alone will not move Rust or Flutter.
- **No `rustup` in Nix devshell**: Do NOT add `rustup` to the devshell. `rinf`'s `cargokit` invokes `rustup` and checks `$HOME/.cargo/bin` before `PATH`; the devshell ships a shim `rustup` forwarding to the Nix toolchain. If `$HOME/.cargo/bin/rustup` exists, delete it.

## Project Layout
- Rust workspace crates live at the repository root.
- Flutter app code and unit/widget tests live under `lib/` and `lib/test/`.
- Real-app end-to-end tests live in `integration_test/` at the repo root (`flutter test` only builds and launches the real app there).
- Follow the existing component-based UI structure and `rinf` message-passing architecture.

## Code Style & Boundaries
- **Dart**: Follow Flutter lints, prefer relative imports, strong typing (no `any`), proper `try`/`catch`.
- **Rust**: Rust 2021 edition, clippy clean (`-D warnings`), `snake_case`, `anyhow::Result<T>` for error handling.
- **Documentation**: Document public APIs with doc comments.
- **Notices (Never use toasts)**: Never use `InfoBar`, `displayInfoBar`, or `SnackBar` (rejected by the `no_toast` lint rule). Report errors/info in a dialog (`showInformationDialog`, `showErrorDialog`); background notices go through `NoticeQueue`.
- **Fluent UI dependency**: Maintain Fluent UI changes in `Losses/fluent_ui`, pin its Git commit in `pubspec.yaml`, and update `pubspec.lock` and the Nix Git hash. Never vendor/copy it into this repository.
- **PRs**: Keep changes focused and verify lints pass for all platforms.
