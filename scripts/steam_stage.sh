#!/usr/bin/env bash
set -euo pipefail

# Prepares and validates the 3-platform depot staging tree (windows, linux, macos)
# for game-ci/steam-deploy / SteamPipe upload.

usage() {
    cat <<'EOF'
Usage: ./scripts/steam_stage.sh --output-dir <dir>
  [--linux-arch <x64|arm64>]
  (--windows-dir <dir> | --windows-zip <file>)
  (--linux-dir <dir>   | --linux-zip <file>)
  (--macos-dir <dir>   | --macos-zip <file>)

Options:
  --output-dir <dir>     Destination staging root (will contain windows/, linux/, macos/)
  --linux-arch <arch>    Expected Linux ELF architecture (x64 or arm64; verified via readelf)
  --windows-dir <dir>    Directory containing Windows release files
  --windows-zip <file>   ZIP archive containing Windows release files
  --linux-dir <dir>      Directory containing SteamRT4 Linux bundle files
  --linux-zip <file>     ZIP archive containing SteamRT4 Linux bundle files
  --macos-dir <dir>      Directory containing Rune.app
  --macos-zip <file>     ZIP archive containing Rune.app (symlinks preserved)
  --help, -h             Show this help message and exit
EOF
}

log() {
    echo "[steam_stage] $*"
}

die() {
    echo "[steam_stage] Error: $*" >&2
    exit 1
}

OUTPUT_DIR=""
LINUX_ARCH=""
WINDOWS_DIR=""
WINDOWS_ZIP=""
LINUX_DIR=""
LINUX_ZIP=""
MACOS_DIR=""
MACOS_ZIP=""

parse_args() {
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --output-dir)
                [ "$#" -ge 2 ] || die "Missing value for --output-dir"
                OUTPUT_DIR="$2"
                shift 2
                ;;
            --output-dir=*)
                OUTPUT_DIR="${1#*=}"
                shift
                ;;
            --linux-arch)
                [ "$#" -ge 2 ] || die "Missing value for --linux-arch"
                LINUX_ARCH="$2"
                shift 2
                ;;
            --linux-arch=*)
                LINUX_ARCH="${1#*=}"
                shift
                ;;
            --windows-dir)
                [ "$#" -ge 2 ] || die "Missing value for --windows-dir"
                WINDOWS_DIR="$2"
                shift 2
                ;;
            --windows-dir=*)
                WINDOWS_DIR="${1#*=}"
                shift
                ;;
            --windows-zip)
                [ "$#" -ge 2 ] || die "Missing value for --windows-zip"
                WINDOWS_ZIP="$2"
                shift 2
                ;;
            --windows-zip=*)
                WINDOWS_ZIP="${1#*=}"
                shift
                ;;
            --linux-dir)
                [ "$#" -ge 2 ] || die "Missing value for --linux-dir"
                LINUX_DIR="$2"
                shift 2
                ;;
            --linux-dir=*)
                LINUX_DIR="${1#*=}"
                shift
                ;;
            --linux-zip)
                [ "$#" -ge 2 ] || die "Missing value for --linux-zip"
                LINUX_ZIP="$2"
                shift 2
                ;;
            --linux-zip=*)
                LINUX_ZIP="${1#*=}"
                shift
                ;;
            --macos-dir)
                [ "$#" -ge 2 ] || die "Missing value for --macos-dir"
                MACOS_DIR="$2"
                shift 2
                ;;
            --macos-dir=*)
                MACOS_DIR="${1#*=}"
                shift
                ;;
            --macos-zip)
                [ "$#" -ge 2 ] || die "Missing value for --macos-zip"
                MACOS_ZIP="$2"
                shift 2
                ;;
            --macos-zip=*)
                MACOS_ZIP="${1#*=}"
                shift
                ;;
            --help|-h)
                usage
                exit 0
                ;;
            *)
                die "Unknown argument: $1"
                ;;
        esac
    done

    [ -n "$OUTPUT_DIR" ] || die "--output-dir is required"

    EXPECTED_ELF_MACHINE=""
    if [ -n "$LINUX_ARCH" ]; then
        case "$LINUX_ARCH" in
            x64|amd64|x86_64)
                EXPECTED_ELF_MACHINE="Advanced Micro Devices X86-64"
                ;;
            arm64|aarch64)
                EXPECTED_ELF_MACHINE="AArch64"
                ;;
            *)
                die "Unsupported --linux-arch: $LINUX_ARCH (expected x64 or arm64)"
                ;;
        esac
        command -v readelf >/dev/null 2>&1 || die "readelf is required for --linux-arch verification"
    fi

    if [ -n "$WINDOWS_DIR" ] && [ -n "$WINDOWS_ZIP" ]; then
        die "Specify only one of --windows-dir or --windows-zip"
    fi
    if [ -z "$WINDOWS_DIR" ] && [ -z "$WINDOWS_ZIP" ]; then
        die "One of --windows-dir or --windows-zip is required"
    fi
    if [ -n "$WINDOWS_DIR" ]; then
        [ -d "$WINDOWS_DIR" ] || die "Windows directory does not exist: $WINDOWS_DIR"
    else
        [ -f "$WINDOWS_ZIP" ] || die "Windows ZIP does not exist: $WINDOWS_ZIP"
    fi

    if [ -n "$LINUX_DIR" ] && [ -n "$LINUX_ZIP" ]; then
        die "Specify only one of --linux-dir or --linux-zip"
    fi
    if [ -z "$LINUX_DIR" ] && [ -z "$LINUX_ZIP" ]; then
        die "One of --linux-dir or --linux-zip is required"
    fi
    if [ -n "$LINUX_DIR" ]; then
        [ -d "$LINUX_DIR" ] || die "Linux directory does not exist: $LINUX_DIR"
    else
        [ -f "$LINUX_ZIP" ] || die "Linux ZIP does not exist: $LINUX_ZIP"
    fi

    if [ -n "$MACOS_DIR" ] && [ -n "$MACOS_ZIP" ]; then
        die "Specify only one of --macos-dir or --macos-zip"
    fi
    if [ -z "$MACOS_DIR" ] && [ -z "$MACOS_ZIP" ]; then
        die "One of --macos-dir or --macos-zip is required"
    fi
    if [ -n "$MACOS_DIR" ]; then
        [ -d "$MACOS_DIR" ] || die "macOS directory does not exist: $MACOS_DIR"
    else
        [ -f "$MACOS_ZIP" ] || die "macOS ZIP does not exist: $MACOS_ZIP"
    fi
}

stage_source() {
    local label="$1"
    local src_dir="$2"
    local src_zip="$3"
    local dest_dir="$4"

    rm -rf "$dest_dir"
    mkdir -p "$dest_dir"

    if [ -n "$src_dir" ]; then
        log "Copying $label from directory: $src_dir"
        cp -a "$src_dir/." "$dest_dir/"
    else
        log "Extracting $label from ZIP: $src_zip"
        unzip -q "$src_zip" -d "$dest_dir"
    fi
}

stage_windows() {
    local win_out="$OUTPUT_DIR/windows"
    stage_source "windows" "$WINDOWS_DIR" "$WINDOWS_ZIP" "$win_out"

    # Strip any stray release packages placed alongside portable files in CI.
    rm -f "$win_out/"*.zip "$win_out/"*.msix "$win_out/"*-Setup.exe

    [ -f "$win_out/rune.exe" ] || die "Missing Windows executable: $win_out/rune.exe"
    [ -d "$win_out/data" ] || die "Missing Windows data directory: $win_out/data"
}

stage_linux() {
    local lin_out="$OUTPUT_DIR/linux"
    stage_source "linux" "$LINUX_DIR" "$LINUX_ZIP" "$lin_out"

    rm -f "$lin_out/"*.zip

    # GitHub Actions artifact upload/download strips POSIX execute bits.
    chmod 0755 \
        "$lin_out/steam_launch.sh" \
        "$lin_out/xdg-user-dir" \
        "$lin_out/rune"

    local exec_path
    for exec_path in \
        "$lin_out/steam_launch.sh" \
        "$lin_out/xdg-user-dir" \
        "$lin_out/rune"; do
        [ -x "$exec_path" ] || die "Linux executable missing +x permission: $exec_path"
    done

    sh -n "$lin_out/steam_launch.sh" || die "POSIX syntax check failed: $lin_out/steam_launch.sh"
    sh -n "$lin_out/xdg-user-dir" || die "POSIX syntax check failed: $lin_out/xdg-user-dir"

    local req_file
    for req_file in \
        "$lin_out/lib/libhub.so" \
        "$lin_out/lib/libflutter_linux_gtk.so" \
        "$lin_out/lib/libapp.so" \
        "$lin_out/lib/libgtk-3.so.0" \
        "$lin_out/lib/libayatana-appindicator3.so.1" \
        "$lin_out/share/glib-2.0/schemas/gschemas.compiled"; do
        [ -f "$req_file" ] || die "Missing required Linux bundle file: $req_file"
    done

    if [ -n "$EXPECTED_ELF_MACHINE" ]; then
        local machine
        machine="$(LC_ALL=C readelf -h "$lin_out/rune" | awk -F: '/Machine:/ { gsub(/^[[:space:]]+|[[:space:]]+$/, "", $2); print $2 }')"
        if [ "$machine" != "$EXPECTED_ELF_MACHINE" ]; then
            die "Unexpected Linux ELF machine in $lin_out/rune: got '$machine', expected '$EXPECTED_ELF_MACHINE'"
        fi
        log "Verified Linux ELF machine: $machine (arch=$LINUX_ARCH)"
    fi
}

stage_macos() {
    local mac_out="$OUTPUT_DIR/macos"
    stage_source "macos" "$MACOS_DIR" "$MACOS_ZIP" "$mac_out"

    rm -rf "$mac_out/__MACOSX"

    local app_dir="$mac_out/Rune.app"
    [ -d "$app_dir" ] || die "Missing macOS bundle directory: $app_dir"
    [ -x "$app_dir/Contents/MacOS/Rune" ] || die "Missing or non-executable macOS binary: $app_dir/Contents/MacOS/Rune"
    [ -f "$app_dir/Contents/_CodeSignature/CodeResources" ] || die "Missing macOS code signature: $app_dir/Contents/_CodeSignature/CodeResources"

    local flutter_current="$app_dir/Contents/Frameworks/FlutterMacOS.framework/Versions/Current"
    [ -L "$flutter_current" ] || die "Expected framework symlink missing or dereferenced: $flutter_current"

    local symlink_count dangling
    symlink_count="$(find "$app_dir" -type l | wc -l | tr -d '[:space:]')"
    [ "$symlink_count" -gt 0 ] || die "No symlinks found in $app_dir"

    dangling="$(find -L "$app_dir" -type l)"
    if [ -n "$dangling" ]; then
        die "Found dangling symlink(s) in $app_dir: $dangling"
    fi

    MACOS_SYMLINKS="$symlink_count"
}

print_summary() {
    local depot dir files size
    for depot in windows linux macos; do
        dir="$OUTPUT_DIR/$depot"
        files="$(find "$dir" \( -type f -o -type l \) | wc -l | tr -d '[:space:]')"
        size="$(du -sh "$dir" | awk '{print $1}')"
        if [ "$depot" = "macos" ]; then
            log "Depot $depot: $files entries, $size, ${MACOS_SYMLINKS} symlinks (0 dangling)"
        else
            log "Depot $depot: $files files, $size"
        fi
    done
    log "Staging verification passed."
}

main() {
    parse_args "$@"
    mkdir -p "$OUTPUT_DIR"
    MACOS_SYMLINKS=0

    stage_windows
    stage_linux
    stage_macos
    print_summary
}

main "$@"
