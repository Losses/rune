#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
release=build/macos/Build/Products/Release
binary=temp_macos/Rune.app/Contents/Frameworks/rinf.framework/rinf
symbols=temp_macos/symbols
dsym=$symbols/rinf.framework.dSYM
mkdir -p "$symbols"

uuids() {
  xcrun dwarfdump --uuid "$1" | awk '/^UUID:/ {print $2, $3}' | LC_ALL=C sort
}

# Never merge a previous run's files into the new archive, or follow a
# redirected staging directory when clearing the old dSYM.
if [[ "$(cd "$symbols" && pwd -P)" != "$(pwd -P)/$symbols" ]]; then
  echo "Unexpected symbols directory: $symbols" >&2
  exit 1
fi
rm -rf "$dsym"

# CocoaPods may put the framework dSYM in its own product directory.
for source in "$release"/rinf.framework.dSYM "$release"/*/rinf.framework.dSYM; do
  if [[ -d "$source" ]]; then
    ditto "$source" "$dsym"
    break
  fi
done
if [[ ! -d "$dsym" ]]; then
  xcrun dsymutil "$binary" -o "$dsym"
fi

expected=$(uuids "$binary")
if [[ -z "$expected" || "$(uuids "$dsym/Contents/Resources/DWARF/rinf")" != "$expected" ]]; then
  echo 'rinf dSYM UUIDs do not match the staged framework' >&2
  exit 1
fi

# Validate the stripped copy before writing through the framework symlink.
stripped=temp_macos/rinf.stripped
xcrun strip -x -o "$stripped" "$binary"
if [[ "$(uuids "$stripped")" != "$expected" ]]; then
  echo 'strip changed rinf UUIDs' >&2
  exit 1
fi
for arch in arm64 x86_64; do
  # dsymutil can succeed with matching UUIDs even when object files were missing.
  if ! xcrun dwarfdump --arch "$arch" --debug-line "$dsym" |
    awk '/^0x/ && $2 > 0 { found=1 } END { exit !found }'; then
    echo "rinf dSYM has no source line information for $arch" >&2
    exit 1
  fi
  xcrun nm -arch "$arch" -gjU "$binary" | LC_ALL=C sort > temp_macos/exports.before
  xcrun nm -arch "$arch" -gjU "$stripped" | LC_ALL=C sort > temp_macos/exports.after
  diff -u temp_macos/exports.before temp_macos/exports.after
done

echo "rinf: $(/usr/bin/stat -Lf %z "$binary") -> $(/usr/bin/stat -f %z "$stripped") bytes"
cp "$stripped" "$binary"
rm -f "$stripped" temp_macos/exports.before temp_macos/exports.after
