#!/usr/bin/env bash
set -euo pipefail

# Pre-warm Rune's embedded Linux OpenGL ES 3.0 shader and Mesa disk caches
# so the first visualizer open does not stall on cold compilation.

export MESA_SHADER_CACHE_DIR="${MESA_SHADER_CACHE_DIR:-/var/cache/rune/mesa_shader_cache}"
export MESA_SHADER_CACHE_MAX_SIZE="${MESA_SHADER_CACHE_MAX_SIZE:-256M}"
export XDG_CACHE_HOME="${XDG_CACHE_HOME:-/var/cache/rune}"

PROGRAM_CACHE_DIR="${RUNE_PROGRAM_CACHE_DIR:-$XDG_CACHE_HOME/rune/gl_program_cache}"
STAMP_FILE="${RUNE_WARMUP_STAMP:-/var/cache/rune/.shader_warmed}"
TIER="${RUNE_WARMUP_TIER:-t0}"

WARMUP_BIN="${RUNE_SHADER_WARMUP_BIN:-}"
if [ -z "$WARMUP_BIN" ]; then
    if [ -x "/opt/rune-embedded/bin/rune-shader-warmup" ]; then
        WARMUP_BIN="/opt/rune-embedded/bin/rune-shader-warmup"
    elif command -v rune-shader-warmup >/dev/null 2>&1; then
        WARMUP_BIN="$(command -v rune-shader-warmup)"
    else
        echo "Error: rune-shader-warmup binary not found" >&2
        exit 1
    fi
fi

mkdir -p "$MESA_SHADER_CACHE_DIR" "$PROGRAM_CACHE_DIR" "$(dirname "$STAMP_FILE")"

"$WARMUP_BIN" --tier "$TIER" --cache-dir "$PROGRAM_CACHE_DIR" "$@"

touch "$STAMP_FILE"
