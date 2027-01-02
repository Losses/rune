#!/usr/bin/env sh
# Only the two distribution recipes opt in. A plain Flutter build, macos-build
# and standalone Cargo binaries must still work without a separate data folder.
set -eu
build_script=${1:?Usage: ./scripts/macos_stage_release.sh <build-script>}
cd "$(dirname "$0")/.."

export RUNE_MACOS_RESOURCES_DIR="$PWD/temp_macos/Rune.app/Contents/Resources"
export LINDERA_BUILD_DICTIONARY_CACHE_DIR="${LINDERA_BUILD_DICTIONARY_CACHE_DIR:-$PWD/build/lindera-cache}"
# Flutter forwards FLUTTER_XCODE_* as build settings to the CargoKit script phase.
export FLUTTER_XCODE_RUNE_MACOS_RESOURCES_DIR="$RUNE_MACOS_RESOURCES_DIR"
export FLUTTER_XCODE_LINDERA_BUILD_DICTIONARY_CACHE_DIR="$LINDERA_BUILD_DICTIONARY_CACHE_DIR"
"$build_script"
./scripts/macos_3_prepare_before_sign.sh
./scripts/macos_ipadic.sh

# Preserve the relative paths used by the visualizer and include attribution.
font=visualizer/src/scene/builtin_states/pixel_city/font
textures=$RUNE_MACOS_RESOURCES_DIR/visualizer
ditto assets/visualizer "$textures"
cp "$font/fusion-pixel-12px-ja.bin" "$font/OFL.txt" "$textures/"

# Fail before signing if a cached or misconfigured CargoKit build still embeds
# any staged payload. License text may also appear in the app's credits.
python3 - "$RUNE_MACOS_RESOURCES_DIR" <<'PY'
import mmap
import sys
from pathlib import Path

resources = Path(sys.argv[1])
binary = resources.parent / "Frameworks/rinf.framework/rinf"
with binary.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as image:
    for folder in (resources / "ipadic", resources / "visualizer"):
        payloads = [
            path
            for path in folder.rglob("*")
            if path.is_file()
            and path.name not in {"NOTICE.txt", "OFL.txt"}
            and not path.match("LICENSE-*.txt")
            and not path.match("OFL-*.txt")
        ]
        if not payloads:
            sys.exit(f"No staged resources in {folder}")
        for path in sorted(payloads):
            data = path.read_bytes()
            if not data or image.find(data) >= 0:
                sys.exit(f"Expected a non-empty, external-only resource: {path.relative_to(resources)}")
PY

./scripts/macos_4_prepare_symbols.sh
