#!/usr/bin/env bash
set -euo pipefail

# Single-source Flutter version bump script.
# Updates .flutter-version and propagates the version to Nix and pubspec.yaml.
# GitHub Actions workflows read .flutter-version directly.
#
# Usage:
#   ./scripts/bump_flutter.sh <version>          # e.g. 3.47.6
#   ./scripts/bump_flutter.sh --check            # verify all files match .flutter-version

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION_FILE="$REPO_ROOT/.flutter-version"
DEVSHELL_NIX="$REPO_ROOT/nix/devshells/default.devshell.nix"
WINDOWS_FLUTTER_NIX="$REPO_ROOT/nix/platforms/windows/flutter.nix"
PUBSPEC="$REPO_ROOT/pubspec.yaml"
WORKFLOWS=(
  "$REPO_ROOT/.github/workflows/build.yml"
  "$REPO_ROOT/.github/workflows/linter.yml"
)

usage() {
  echo "Usage: $0 <X.Y.Z> | --check" >&2
  exit 1
}

if [[ $# -ne 1 ]]; then
  usage
fi

if [[ "$1" == "--check" ]]; then
  expected="$(tr -d '[:space:]' < "$VERSION_FILE")"
  IFS='.' read -r major minor _patch <<< "$expected"
  expected_pkg="pkgs.flutter${major}${minor}"

  status=0
  if ! grep -Fq "flutterPkg = ${expected_pkg};" "$DEVSHELL_NIX"; then
    echo "MISMATCH: $DEVSHELL_NIX does not set flutterPkg = ${expected_pkg};" >&2
    status=1
  fi
  if ! grep -Fq ", version ? \"${expected}\"" "$WINDOWS_FLUTTER_NIX"; then
    echo "MISMATCH: $WINDOWS_FLUTTER_NIX default version is not \"${expected}\"" >&2
    status=1
  fi
  if ! grep -Fq "\"${expected}\" = {" "$WINDOWS_FLUTTER_NIX"; then
    echo "MISMATCH: $WINDOWS_FLUTTER_NIX flutterManifests is missing \"${expected}\"" >&2
    status=1
  fi
  for wf in "${WORKFLOWS[@]}"; do
    if ! grep -Fq "FLUTTER_VERSION: \"${expected}\"" "$wf"; then
      echo "MISMATCH: $wf does not set FLUTTER_VERSION: \"${expected}\"" >&2
      status=1
    fi
  done
  if [[ $status -eq 0 ]]; then
    echo "OK: all Flutter version references match .flutter-version ($expected)"
  fi
  exit $status
fi

NEW_VERSION="$1"
if [[ ! "$NEW_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "ERROR: version must be in X.Y.Z format (got: $NEW_VERSION)" >&2
  exit 1
fi

IFS='.' read -r MAJOR MINOR _PATCH <<< "$NEW_VERSION"
NEW_NIX_PKG="pkgs.flutter${MAJOR}${MINOR}"

echo "Bumping Flutter version to $NEW_VERSION..."

# 1. Single source of truth
printf '%s\n' "$NEW_VERSION" > "$VERSION_FILE"
echo "  updated .flutter-version -> $NEW_VERSION"

# 2. POSIX Nix devshell (major.minor attribute)
python3 - "$DEVSHELL_NIX" "$NEW_NIX_PKG" <<'PY'
import pathlib, re, sys
path = pathlib.Path(sys.argv[1])
pkg = sys.argv[2]
text = path.read_text()
new_text, n = re.subn(r'(flutterPkg\s*=\s*)pkgs\.flutter\d+;', rf'\g<1>{pkg};', text)
if n != 1:
    sys.exit(f"ERROR: expected 1 flutterPkg line in {path}, matched {n}")
path.write_text(new_text)
PY
echo "  updated nix/devshells/default.devshell.nix -> $NEW_NIX_PKG"

# 3. Windows Nix flutter.nix default version
python3 - "$WINDOWS_FLUTTER_NIX" "$NEW_VERSION" <<'PY'
import pathlib, re, sys
path = pathlib.Path(sys.argv[1])
ver = sys.argv[2]
text = path.read_text()
new_text, n = re.subn(r'(,\s*version\s*\?\s*")[^"]+(")', rf'\g<1>{ver}\g<2>', text)
if n != 1:
    sys.exit(f"ERROR: expected 1 default version line in {path}, matched {n}")
path.write_text(new_text)
PY
echo "  updated nix/platforms/windows/flutter.nix default version -> $NEW_VERSION"

# 4. pubspec.yaml lower bound (major.minor.0)
python3 - "$PUBSPEC" "${MAJOR}.${MINOR}.0" <<'PY'
import pathlib, re, sys
path = pathlib.Path(sys.argv[1])
floor = sys.argv[2]
text = path.read_text()
new_text, n = re.subn(r'(\bflutter:\s*">=)[0-9]+\.[0-9]+\.[0-9]+(")', rf'\g<1>{floor}\g<2>', text)
if n != 1:
    sys.exit(f"ERROR: expected 1 flutter constraint in {path}, matched {n}")
path.write_text(new_text)
PY
echo "  updated pubspec.yaml flutter constraint -> >=${MAJOR}.${MINOR}.0"

# 5. GitHub Actions workflows
for wf in "${WORKFLOWS[@]}"; do
  python3 - "$wf" "$NEW_VERSION" <<'PY'
import pathlib, re, sys
path = pathlib.Path(sys.argv[1])
ver = sys.argv[2]
text = path.read_text()
new_text, n = re.subn(r'(FLUTTER_VERSION:\s*")[^"]+(")', rf'\g<1>{ver}\g<2>', text)
if n != 1:
    sys.exit(f"ERROR: expected 1 FLUTTER_VERSION line in {path}, matched {n}")
path.write_text(new_text)
PY
  echo "  updated ${wf#"$REPO_ROOT"/} -> $NEW_VERSION"
done

# 6. Check Windows manifest entry & patches
echo ""
echo "Post-bump checks:"
if ! grep -Fq "\"${NEW_VERSION}\" = {" "$WINDOWS_FLUTTER_NIX"; then
  echo "  [ACTION REQUIRED] Add \"${NEW_VERSION}\" to flutterManifests in nix/platforms/windows/flutter.nix"
  if command -v curl >/dev/null 2>&1 && command -v jq >/dev/null 2>&1; then
    entry="$(curl -fsSL https://storage.googleapis.com/flutter_infra_release/releases/releases_windows.json \
      | jq -r --arg v "$NEW_VERSION" '.releases[] | select(.version == $v and .channel == "stable") | "    archive = \"\(.archive | split("/") | last)\";\n    sha256 = \"\(.sha256)\";"' \
      | head -n 2 || true)"
    if [[ -n "$entry" ]]; then
      echo "  Official Windows release metadata:"
      echo "$entry"
    fi
  fi
fi
echo "  - Check Windows SDK patches in nix/platforms/windows/flutter.nix (axPatch / imePatch)"
echo "  - If minor version changed, verify android/gradle/wrapper/gradle-wrapper.properties compatibility"
echo "  - Run './scripts/bump_flutter.sh --check' once manifest updates are complete"
