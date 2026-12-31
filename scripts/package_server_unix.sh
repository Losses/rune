#!/usr/bin/env bash
set -euo pipefail

export LC_ALL=C

ROOT_DIR="$(CDPATH="" cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"

WORK_DIR=""
TMP_ARCHIVE=""
TMP_SIDECAR=""
CLEANED_UP=0

cleanup() {
    if [ "$CLEANED_UP" -eq 1 ]; then
        return
    fi
    CLEANED_UP=1
    if [ -n "$TMP_SIDECAR" ] && { [ -e "$TMP_SIDECAR" ] || [ -L "$TMP_SIDECAR" ]; }; then
        rm -f -- "$TMP_SIDECAR"
    fi
    if [ -n "$TMP_ARCHIVE" ] && { [ -e "$TMP_ARCHIVE" ] || [ -L "$TMP_ARCHIVE" ]; }; then
        rm -f -- "$TMP_ARCHIVE"
    fi
    if [ -n "$WORK_DIR" ] && [ -d "$WORK_DIR" ]; then
        rm -rf -- "$WORK_DIR"
    fi
}
trap cleanup EXIT
trap 'cleanup; exit 129' HUP
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

usage() {
    cat <<'EOF'
Usage: scripts/package_server_unix.sh [OPTIONS]

Package Rune Server release binaries into a portable .tar.gz archive.

Required options:
  --tag <tag>              Release tag or version (e.g. v2.0.0)
  --platform <platform>    Target platform: linux or macOS
  --arch <arch>            Target architecture: amd64, arm64, riscv64 (linux), or universal (macOS)
  --bin-dir <path>         Directory containing rune-server and rune-client binaries
  --out-dir <path>         Directory where the output .tar.gz archive will be written

Optional options:
  --strip-tool <tool>      Strip executable to use (default: auto-select; pass "none" to skip)
  --symbols-dir <path>     Directory to copy unstripped binaries into before stripping
  -h, --help               Show this help message and exit
EOF
}

require_value() {
    local flag="$1"
    if [ "$#" -lt 2 ] || [ -z "$2" ] || [[ "$2" == -* ]]; then
        echo "Error: Missing or invalid value for $flag" >&2
        usage >&2
        exit 1
    fi
}

require_eq_value() {
    local flag="$1"
    local val="$2"
    if [ -z "$val" ]; then
        echo "Error: Empty value for $flag" >&2
        usage >&2
        exit 1
    fi
}

TAG=""
PLATFORM=""
ARCH=""
BIN_DIR=""
OUT_DIR=""
STRIP_TOOL=""
STRIP_TOOL_EXPLICIT=false
SYMBOLS_DIR=""

while [ "$#" -gt 0 ]; do
    case "$1" in
        --tag=*)
            TAG="${1#*=}"
            require_eq_value "--tag" "$TAG"
            shift
            ;;
        --tag)
            require_value "$1" "${2:-}"
            TAG="$2"
            shift 2
            ;;
        --platform=*)
            PLATFORM="${1#*=}"
            require_eq_value "--platform" "$PLATFORM"
            shift
            ;;
        --platform)
            require_value "$1" "${2:-}"
            PLATFORM="$2"
            shift 2
            ;;
        --arch=*)
            ARCH="${1#*=}"
            require_eq_value "--arch" "$ARCH"
            shift
            ;;
        --arch)
            require_value "$1" "${2:-}"
            ARCH="$2"
            shift 2
            ;;
        --bin-dir=*)
            BIN_DIR="${1#*=}"
            require_eq_value "--bin-dir" "$BIN_DIR"
            shift
            ;;
        --bin-dir)
            require_value "$1" "${2:-}"
            BIN_DIR="$2"
            shift 2
            ;;
        --out-dir=*)
            OUT_DIR="${1#*=}"
            require_eq_value "--out-dir" "$OUT_DIR"
            shift
            ;;
        --out-dir)
            require_value "$1" "${2:-}"
            OUT_DIR="$2"
            shift 2
            ;;
        --strip-tool=*)
            STRIP_TOOL="${1#*=}"
            require_eq_value "--strip-tool" "$STRIP_TOOL"
            STRIP_TOOL_EXPLICIT=true
            shift
            ;;
        --strip-tool)
            require_value "$1" "${2:-}"
            STRIP_TOOL="$2"
            STRIP_TOOL_EXPLICIT=true
            shift 2
            ;;
        --symbols-dir=*)
            SYMBOLS_DIR="${1#*=}"
            require_eq_value "--symbols-dir" "$SYMBOLS_DIR"
            shift
            ;;
        --symbols-dir)
            require_value "$1" "${2:-}"
            SYMBOLS_DIR="$2"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Error: Unknown argument: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

# Validate required arguments
for pair in \
    "--tag:$TAG" \
    "--platform:$PLATFORM" \
    "--arch:$ARCH" \
    "--bin-dir:$BIN_DIR" \
    "--out-dir:$OUT_DIR"; do
    flag="${pair%%:*}"
    val="${pair#*:}"
    if [ -z "$val" ]; then
        echo "Error: Required option $flag is missing." >&2
        usage >&2
        exit 1
    fi
done

# Strict allowlist validation for --tag (prevent path traversal and odd characters)
if ! [[ "$TAG" =~ ^[A-Za-z0-9][A-Za-z0-9._+-]*$ ]] || [[ "$TAG" == *".."* ]]; then
    echo "Error: Invalid --tag '$TAG' (must match ^[A-Za-z0-9][A-Za-z0-9._+-]*$ and must not contain '..')." >&2
    exit 1
fi

# Reject flag-like --strip-tool values
if [ "$STRIP_TOOL_EXPLICIT" = true ] && [[ "$STRIP_TOOL" == -* ]]; then
    echo "Error: Invalid --strip-tool value '$STRIP_TOOL' (must not start with '-')." >&2
    exit 1
fi

# Normalize and validate platform/arch combinations
case "$PLATFORM" in
    linux)
        case "$ARCH" in
            amd64|arm64|riscv64) ;;
            *)
                echo "Error: Unsupported arch '$ARCH' for linux (expected amd64, arm64, or riscv64)." >&2
                exit 1
                ;;
        esac
        ;;
    macOS|macos)
        PLATFORM="macOS"
        case "$ARCH" in
            universal|amd64|arm64) ;;
            *)
                echo "Error: Unsupported arch '$ARCH' for macOS (expected universal, amd64, or arm64)." >&2
                exit 1
                ;;
        esac
        ;;
    *)
        echo "Error: Unsupported platform '$PLATFORM' (expected linux or macOS)." >&2
        exit 1
        ;;
esac

# Auto-select strip tool when not explicitly provided
if [ "$STRIP_TOOL_EXPLICIT" = false ]; then
    HOST_OS="$(uname -s)"
    HOST_MACHINE="$(uname -m)"
    case "$HOST_MACHINE" in
        x86_64|amd64) HOST_ARCH="amd64" ;;
        aarch64|arm64) HOST_ARCH="arm64" ;;
        riscv64) HOST_ARCH="riscv64" ;;
        *) HOST_ARCH="$HOST_MACHINE" ;;
    esac

    if [ "$PLATFORM" = "linux" ]; then
        if [ "$HOST_OS" = "Linux" ] && [ "$HOST_ARCH" = "$ARCH" ]; then
            STRIP_TOOL="strip"
        else
            CANDIDATES=()
            case "$ARCH" in
                arm64) CANDIDATES=("aarch64-linux-gnu-strip" "llvm-strip") ;;
                riscv64) CANDIDATES=("riscv64-linux-gnu-strip" "llvm-strip") ;;
                amd64) CANDIDATES=("x86_64-linux-gnu-strip" "llvm-strip") ;;
            esac
            for candidate in "${CANDIDATES[@]}"; do
                if command -v "$candidate" >/dev/null 2>&1; then
                    STRIP_TOOL="$candidate"
                    break
                fi
            done
            if [ -z "$STRIP_TOOL" ]; then
                echo "Error: No suitable cross-arch strip tool found for linux/$ARCH on $HOST_OS/$HOST_ARCH. Please pass --strip-tool <tool> (or --strip-tool none)." >&2
                exit 1
            fi
        fi
    else
        if [ "$HOST_OS" = "Darwin" ]; then
            STRIP_TOOL="strip"
        elif command -v llvm-strip >/dev/null 2>&1; then
            STRIP_TOOL="llvm-strip"
        else
            echo "Error: No suitable cross-arch strip tool found for macOS/$ARCH on $HOST_OS/$HOST_ARCH. Please pass --strip-tool <tool> (or --strip-tool none)." >&2
            exit 1
        fi
    fi
fi

# Verify strip tool exists when stripping is enabled
if [ "$STRIP_TOOL" != "none" ]; then
    if ! command -v "$STRIP_TOOL" >/dev/null 2>&1; then
        echo "Error: Strip tool not found: $STRIP_TOOL (pass --strip-tool none to skip stripping)" >&2
        exit 1
    fi
fi

# On macOS (Darwin), codesign is required after stripping so arm64 Mach-O binaries are not SIGKILL'd by AMFI
CODESIGN_AVAILABLE=false
if [ "$PLATFORM" = "macOS" ] && [ "$STRIP_TOOL" != "none" ]; then
    if command -v codesign >/dev/null 2>&1; then
        CODESIGN_AVAILABLE=true
    elif [ "$(uname -s)" = "Darwin" ]; then
        echo "Error: 'codesign' is required on Darwin to re-sign stripped macOS binaries." >&2
        exit 1
    else
        echo "Warning: 'codesign' is unavailable; stripped macOS binaries will not be re-signed." >&2
    fi
fi

# Verify required binaries are regular, non-symlink, non-empty, executable files with matching format/arch
BINARIES=("rune-server" "rune-client")
HAS_FILE_CMD=false
HAS_READELF_CMD=false
if command -v file >/dev/null 2>&1; then
    HAS_FILE_CMD=true
elif [ "$PLATFORM" = "linux" ] && command -v readelf >/dev/null 2>&1; then
    HAS_READELF_CMD=true
else
    if [ "$PLATFORM" = "linux" ]; then
        echo "Error: Neither 'file' nor 'readelf' is available to verify binary format and architecture." >&2
    else
        echo "Error: 'file' is required to verify Mach-O binary format and architecture." >&2
    fi
    exit 1
fi

for bin in "${BINARIES[@]}"; do
    src="$BIN_DIR/$bin"
    if [ ! -f "$src" ] || [ -L "$src" ] || [ ! -s "$src" ]; then
        echo "Error: Missing or invalid required binary (must be a non-empty regular non-symlink file): $src" >&2
        exit 1
    fi
    if [ ! -x "$src" ]; then
        echo "Error: Binary is not executable: $src" >&2
        exit 1
    fi

    if [ "$HAS_FILE_CMD" = true ]; then
        file_desc="$(file -b -- "$src")"
        if [ "$PLATFORM" = "linux" ]; then
            if [[ "$file_desc" != *"ELF"* ]]; then
                echo "Error: Expected ELF binary for linux/$ARCH, got '$file_desc': $src" >&2
                exit 1
            fi
            case "$ARCH" in
                amd64)
                    if [[ "$file_desc" != *"64-bit"* || "$file_desc" != *"x86-64"* ]]; then
                        echo "Error: Architecture mismatch for $src (expected linux/amd64, got '$file_desc')." >&2
                        exit 1
                    fi
                    ;;
                arm64)
                    if [[ "$file_desc" != *"64-bit"* || "$file_desc" != *"aarch64"* ]]; then
                        echo "Error: Architecture mismatch for $src (expected linux/arm64, got '$file_desc')." >&2
                        exit 1
                    fi
                    ;;
                riscv64)
                    if [[ "$file_desc" != *"64-bit"* || "$file_desc" != *"RISC-V"* ]]; then
                        echo "Error: Architecture mismatch for $src (expected linux/riscv64, got '$file_desc')." >&2
                        exit 1
                    fi
                    ;;
            esac
        else
            if [[ "$file_desc" != *"Mach-O"* ]]; then
                echo "Error: Expected Mach-O binary for macOS/$ARCH, got '$file_desc': $src" >&2
                exit 1
            fi
            case "$ARCH" in
                amd64)
                    if [[ "$file_desc" != *"x86_64"* ]]; then
                        echo "Error: Architecture mismatch for $src (expected macOS/amd64, got '$file_desc')." >&2
                        exit 1
                    fi
                    ;;
                arm64)
                    if [[ "$file_desc" != *"arm64"* ]]; then
                        echo "Error: Architecture mismatch for $src (expected macOS/arm64, got '$file_desc')." >&2
                        exit 1
                    fi
                    ;;
                universal)
                    if [[ "$file_desc" != *"universal"* || "$file_desc" != *"x86_64"* || "$file_desc" != *"arm64"* ]]; then
                        echo "Error: Architecture mismatch for $src (expected macOS universal x86_64+arm64, got '$file_desc')." >&2
                        exit 1
                    fi
                    ;;
            esac
        fi
    elif [ "$HAS_READELF_CMD" = true ]; then
        readelf_hdr="$(readelf -h -- "$src")"
        elf_class="$(printf '%s\n' "$readelf_hdr" | awk -F: '/^[[:space:]]*Class:/{sub(/^[[:space:]]+/, "", $2); print $2; exit}')"
        elf_type="$(printf '%s\n' "$readelf_hdr" | awk -F: '/^[[:space:]]*Type:/{sub(/^[[:space:]]+/, "", $2); print $2; exit}')"
        elf_machine="$(printf '%s\n' "$readelf_hdr" | awk -F: '/^[[:space:]]*Machine:/{sub(/^[[:space:]]+/, "", $2); print $2; exit}')"
        if [ "$elf_class" != "ELF64" ]; then
            echo "Error: Expected ELF64 binary for linux/$ARCH, got class '$elf_class': $src" >&2
            exit 1
        fi
        case "$elf_type" in
            EXEC*|DYN*) ;;
            *)
                echo "Error: Expected executable ELF type (EXEC or DYN) for linux/$ARCH, got type '$elf_type': $src" >&2
                exit 1
                ;;
        esac
        case "$ARCH" in
            amd64)
                if [[ "$elf_machine" != *"X86-64"* ]]; then
                    echo "Error: Architecture mismatch for $src (expected linux/amd64, got machine '$elf_machine')." >&2
                    exit 1
                fi
                ;;
            arm64)
                if [[ "$elf_machine" != *"AArch64"* ]]; then
                    echo "Error: Architecture mismatch for $src (expected linux/arm64, got machine '$elf_machine')." >&2
                    exit 1
                fi
                ;;
            riscv64)
                if [[ "$elf_machine" != *"RISC-V"* ]]; then
                    echo "Error: Architecture mismatch for $src (expected linux/riscv64, got machine '$elf_machine')." >&2
                    exit 1
                fi
                ;;
        esac
    fi
done

# Verify required packaging assets exist and are non-empty regular non-symlink files
LICENSE_FILE="$ROOT_DIR/LICENSE"
if [ ! -f "$LICENSE_FILE" ] || [ -L "$LICENSE_FILE" ] || [ ! -s "$LICENSE_FILE" ]; then
    echo "Error: Missing or invalid LICENSE file (must be a non-empty regular non-symlink file): $LICENSE_FILE" >&2
    exit 1
fi

SERVER_README="$ROOT_DIR/packaging/server/README.md"
if [ ! -f "$SERVER_README" ] || [ -L "$SERVER_README" ] || [ ! -s "$SERVER_README" ]; then
    echo "Error: Missing or invalid required README file (must be a non-empty regular non-symlink file): $SERVER_README" >&2
    exit 1
fi

SERVICE_FILE=""
if [ "$PLATFORM" = "linux" ]; then
    SERVICE_FILE="$ROOT_DIR/packaging/server/rune-server.service"
    if [ ! -f "$SERVICE_FILE" ] || [ -L "$SERVICE_FILE" ] || [ ! -s "$SERVICE_FILE" ]; then
        echo "Error: Missing or invalid required systemd service file (must be a non-empty regular non-symlink file): $SERVICE_FILE" >&2
        exit 1
    fi
fi

# Determine bundle directory and archive name
if [ "$PLATFORM" = "macOS" ] && [ "$ARCH" = "universal" ]; then
    BUNDLE_NAME="Rune-Server-${TAG}-macOS"
else
    BUNDLE_NAME="Rune-Server-${TAG}-${PLATFORM}-${ARCH}"
fi
ARCHIVE_NAME="${BUNDLE_NAME}.tar.gz"

mkdir -p -- "$OUT_DIR"
OUT_DIR_ABS="$(CDPATH="" cd -- "$OUT_DIR" && pwd)"
ARCHIVE_PATH="$OUT_DIR_ABS/$ARCHIVE_NAME"

# Copy unstripped binaries to symbols directory before stripping
if [ -n "$SYMBOLS_DIR" ]; then
    mkdir -p -- "$SYMBOLS_DIR"
    BIN_DIR_ABS="$(CDPATH="" cd -- "$BIN_DIR" && pwd -P)"
    SYMBOLS_DIR_ABS="$(CDPATH="" cd -- "$SYMBOLS_DIR" && pwd -P)"
    if [ "$BIN_DIR_ABS" = "$SYMBOLS_DIR_ABS" ]; then
        echo "Error: --symbols-dir must not resolve to the same directory as --bin-dir: $BIN_DIR_ABS" >&2
        exit 1
    fi
    for bin in "${BINARIES[@]}"; do
        if [ -L "$SYMBOLS_DIR/$bin" ]; then
            echo "Error: Refusing to overwrite symlink symbol target: $SYMBOLS_DIR/$bin" >&2
            exit 1
        fi
        if [ -d "$SYMBOLS_DIR/$bin" ]; then
            echo "Error: Refusing to overwrite directory symbol target: $SYMBOLS_DIR/$bin" >&2
            exit 1
        fi
        install -m 0755 -- "$BIN_DIR/$bin" "$SYMBOLS_DIR/$bin"
    done
fi

# Stage files in a temporary directory cleaned up on exit
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rune-server-pkg.XXXXXX")"
STAGE_DIR="$WORK_DIR/$BUNDLE_NAME"
mkdir -p -- "$STAGE_DIR"

for bin in "${BINARIES[@]}"; do
    dst="$STAGE_DIR/$bin"
    install -m 0755 -- "$BIN_DIR/$bin" "$dst"
    if [ "$STRIP_TOOL" != "none" ]; then
        if [ "$PLATFORM" = "macOS" ]; then
            "$STRIP_TOOL" -x "$dst"
            if [ "$CODESIGN_AVAILABLE" = true ]; then
                codesign --force --sign - "$dst"
            fi
        else
            "$STRIP_TOOL" --strip-unneeded "$dst"
        fi
    fi
done

install -m 0644 -- "$LICENSE_FILE" "$STAGE_DIR/LICENSE"
install -m 0644 -- "$SERVER_README" "$STAGE_DIR/README.md"

if [ "$PLATFORM" = "linux" ]; then
    install -m 0644 -- "$SERVICE_FILE" "$STAGE_DIR/rune-server.service"
fi

# Create deterministic, portable gzip-compressed tarball
TMP_ARCHIVE="$(mktemp "$OUT_DIR_ABS/.tmp-rune-pkg.XXXXXX")"
if tar --version 2>/dev/null | grep -qi 'GNU tar'; then
    COPYFILE_DISABLE=1 tar --format=gnu --numeric-owner --owner=0 --group=0 --sort=name --mtime='UTC 1970-01-01' -cf - -C "$WORK_DIR" "$BUNDLE_NAME" | gzip -n > "$TMP_ARCHIVE"
else
    TZ=UTC find "$STAGE_DIR" -exec touch -h -t 197001010000 {} +
    (cd "$WORK_DIR" && find "$BUNDLE_NAME" -print | LC_ALL=C sort) | \
        COPYFILE_DISABLE=1 tar --no-xattrs --no-acls --no-fflags --no-mac-metadata --format=ustar --uid 0 --gid 0 --uname root --gname root --no-recursion -cf - -C "$WORK_DIR" -T - | \
        gzip -n > "$TMP_ARCHIVE"
fi

if [ ! -s "$TMP_ARCHIVE" ]; then
    echo "Error: Created archive is empty: $TMP_ARCHIVE" >&2
    exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
    HASH_LINE="$(sha256sum -- "$TMP_ARCHIVE")"
    SHA256="${HASH_LINE%% *}"
    SHA256="${SHA256#\\}"
elif command -v shasum >/dev/null 2>&1; then
    HASH_LINE="$(shasum -a 256 -- "$TMP_ARCHIVE")"
    SHA256="${HASH_LINE%% *}"
else
    echo "Error: Neither sha256sum nor shasum is available to compute SHA-256 hash." >&2
    exit 1
fi

SHA256="$(printf '%s' "$SHA256" | tr '[:upper:]' '[:lower:]')"
if ! [[ "$SHA256" =~ ^[0-9a-f]{64}$ ]]; then
    echo "Error: Invalid SHA-256 digest computed: '$SHA256'" >&2
    exit 1
fi

TMP_SIDECAR="$(mktemp "$OUT_DIR_ABS/.tmp-rune-sha256.XXXXXX")"
printf '%s  %s\n' "$SHA256" "$ARCHIVE_NAME" > "$TMP_SIDECAR"
chmod -- 0644 "$TMP_ARCHIVE" "$TMP_SIDECAR"

for target in "$ARCHIVE_PATH" "${ARCHIVE_PATH}.sha256"; do
    if [ -L "$target" ]; then
        echo "Error: Refusing to overwrite symlink target: $target" >&2
        exit 1
    fi
    if [ -d "$target" ]; then
        echo "Error: Refusing to overwrite directory target: $target" >&2
        exit 1
    fi
done

mv -f -- "$TMP_ARCHIVE" "$ARCHIVE_PATH"
TMP_ARCHIVE=""
mv -f -- "$TMP_SIDECAR" "${ARCHIVE_PATH}.sha256"
TMP_SIDECAR=""

echo "Archive: $ARCHIVE_PATH"
echo "SHA256:  $SHA256"
