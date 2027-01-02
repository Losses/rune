#!/usr/bin/env bash
set -euo pipefail

# Build deterministic offline asset packs and a schema-v1 manifest.json for Losses/rune-assets.
# Dependencies: bash, curl, python3.

readonly SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

readonly LINDERA_VERSION="7.4.3"
readonly IPADIC_URL="https://github.com/lindera/lindera/releases/download/v${LINDERA_VERSION}/lindera-ipadic-${LINDERA_VERSION}.zip"
# Matches nix/packages/rune.nix and nix/packages/rune-server.nix.
readonly IPADIC_SHA256="645f711b3e5f17deae814ffe64acbdb333b730122e5c1782d61d9c20eeccbc30"
readonly IPADIC_FORMAT_VERSION=3
readonly MODEL_FORMAT_VERSION=1

OUT_DIR="dist/assets"
IPADIC_ZIP=""
INCLUDE_285D=0

usage() {
  cat <<'EOF'
Usage: build_asset_pack.sh [options]

Options:
  --out <dir>          Output directory (default: dist/assets)
  --ipadic-zip <path>  Reuse a local lindera-ipadic-7.4.3.zip instead of downloading
  --include-285d       Include semantic-tone/weights/semantic_tone_285d_fp16.bin if not an LFS pointer
  -h, --help           Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      OUT_DIR="${2:-}"
      shift 2
      ;;
    --ipadic-zip)
      IPADIC_ZIP="${2:-}"
      shift 2
      ;;
    --include-285d)
      INCLUDE_285D=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Error: unknown option '$1'" >&2
      usage >&2
      exit 2
      ;;
  esac
done

for cmd in curl python3; do
  if ! command -v "$cmd" >/dev/null 2>&1; then
    echo "Error: required command '$cmd' not found" >&2
    exit 1
  fi
done

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rune-asset-pack.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

if [[ -n "$IPADIC_ZIP" ]]; then
  if [[ ! -f "$IPADIC_ZIP" ]]; then
    echo "Error: --ipadic-zip file not found: $IPADIC_ZIP" >&2
    exit 1
  fi
  ZIP_PATH="$IPADIC_ZIP"
else
  ZIP_PATH="${WORK_DIR}/lindera-ipadic-${LINDERA_VERSION}.zip"
  echo "Downloading ${IPADIC_URL} ..."
  curl --fail --location --retry 3 --silent --show-error -o "$ZIP_PATH" "$IPADIC_URL"
fi

ACTUAL_ZIP_SHA="$(python3 -c 'import hashlib,sys; h=hashlib.sha256();
with open(sys.argv[1],"rb") as f:
 for c in iter(lambda: f.read(1<<20), b""): h.update(c)
print(h.hexdigest())' "$ZIP_PATH")"
if [[ "$ACTUAL_ZIP_SHA" != "$IPADIC_SHA256" ]]; then
  echo "Error: IPADIC zip SHA-256 mismatch" >&2
  echo "  expected: ${IPADIC_SHA256}" >&2
  echo "  actual:   ${ACTUAL_ZIP_SHA}" >&2
  exit 1
fi
echo "Verified lindera-ipadic-${LINDERA_VERSION}.zip SHA-256."

NOTICE_PATH="${REPO_ROOT}/assets/licenses/ipadic-NOTICE.txt"
if [[ ! -f "$NOTICE_PATH" ]]; then
  echo "Error: missing notice file: ${NOTICE_PATH}" >&2
  exit 1
fi

MODEL_PATH="${REPO_ROOT}/semantic-tone/weights/semantic_tone_285d_fp16.bin"

python3 - "$ZIP_PATH" "$NOTICE_PATH" "$OUT_DIR" "$LINDERA_VERSION" "$IPADIC_FORMAT_VERSION" "$INCLUDE_285D" "$MODEL_PATH" "$MODEL_FORMAT_VERSION" <<'PY'
import datetime
import gzip
import hashlib
import io
import json
import os
import shutil
import sys
import tarfile
import zipfile

zip_path, notice_path, out_dir, lindera_version, ipadic_fmt_ver, include_285d, model_path, model_fmt_ver = sys.argv[1:9]
ipadic_fmt_ver = int(ipadic_fmt_ver)
include_285d = include_285d == "1"
model_fmt_ver = int(model_fmt_ver)

REQUIRED_IPADIC_FILES = [
    "metadata.json",
    "char_def.bin",
    "unk.bin",
    "matrix.mtx",
    "dict.trie",
    "dict.valsidx",
    "dict.vals",
    "dict.wordsidx",
    "dict.words",
]

def sha256_file(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()

def is_git_lfs_pointer(path: str) -> bool:
    try:
        with open(path, "rb") as f:
            head = f.read(256)
        return head.startswith(b"version https://git-lfs.github.com/spec/v1")
    except OSError:
        return False

# Read the 9 compiled dictionary files from the zip (at root or inside a subdirectory).
payloads: dict[str, bytes] = {}
with zipfile.ZipFile(zip_path, "r") as zf:
    members_by_base: dict[str, list[zipfile.ZipInfo]] = {}
    for info in zf.infolist():
        if info.is_dir():
            continue
        base = os.path.basename(info.filename)
        if base in REQUIRED_IPADIC_FILES:
            members_by_base.setdefault(base, []).append(info)
    missing = [name for name in REQUIRED_IPADIC_FILES if name not in members_by_base]
    if missing:
        raise SystemExit(f"Error: missing required IPADIC files in zip: {missing}")
    for name in REQUIRED_IPADIC_FILES:
        matches = members_by_base[name]
        if len(matches) != 1:
            raise SystemExit(
                f"Error: expected exactly one '{name}' in zip, found {[m.filename for m in matches]}"
            )
        payloads[name] = zf.read(matches[0])

with open(notice_path, "rb") as f:
    payloads["ipadic-NOTICE.txt"] = f.read()

uncompressed_total = sum(len(data) for data in payloads.values())
archive_name = f"ipadic-{lindera_version}.tar.gz"
archive_path = os.path.join(out_dir, archive_name)
tmp_archive_path = archive_path + ".tmp"

with open(tmp_archive_path, "wb") as raw_out:
    with gzip.GzipFile(filename="", mode="wb", fileobj=raw_out, compresslevel=9, mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.USTAR_FORMAT) as tf:
            for name in sorted(payloads):
                data = payloads[name]
                info = tarfile.TarInfo(name=name)
                info.size = len(data)
                info.mtime = 0
                info.mode = 0o644
                info.uid = 0
                info.gid = 0
                info.uname = ""
                info.gname = ""
                tf.addfile(info, io.BytesIO(data))
os.replace(tmp_archive_path, archive_path)

ipadic_size = os.path.getsize(archive_path)
ipadic_sha = sha256_file(archive_path)

assets = [
    {
        "id": "ipadic",
        "version": f"ipadic-{lindera_version}",
        "format_version": ipadic_fmt_ver,
        "format": "tar_gz",
        "url": f"./{archive_name}",
        "sha256": ipadic_sha,
        "size_bytes": ipadic_size,
        "entry_filename": "metadata.json",
        "required_files": REQUIRED_IPADIC_FILES,
        "policy": "on_demand",
    }
]

print(f"Built {archive_name}: {ipadic_size} bytes compressed, {uncompressed_total} bytes uncompressed")
print(f"  sha256: {ipadic_sha}")

if include_285d:
    if not os.path.isfile(model_path):
        raise SystemExit(f"Error: --include-285d requested but model file not found at {model_path}")
    if is_git_lfs_pointer(model_path):
        raise SystemExit(
            f"Error: --include-285d requested but {model_path} is a Git LFS pointer (run 'git lfs pull' first)"
        )
    model_name = "semantic_tone_285d_fp16.bin"
    dst_model = os.path.join(out_dir, model_name)
    shutil.copyfile(model_path, dst_model)
    model_size = os.path.getsize(dst_model)
    model_sha = sha256_file(dst_model)
    assets.append(
        {
            "id": "semantic-tone-285d",
            "version": "285d-fp16-v1",
            "format_version": model_fmt_ver,
            "format": "file",
            "url": f"./{model_name}",
            "sha256": model_sha,
            "size_bytes": model_size,
            "entry_filename": model_name,
            "required_files": [model_name],
            "policy": "on_demand",
        }
    )
    print(f"Copied {model_name}: {model_size} bytes")
    print(f"  sha256: {model_sha}")

source_date_epoch = os.environ.get("SOURCE_DATE_EPOCH")
if source_date_epoch is not None and source_date_epoch.strip() != "":
    try:
        ts = int(source_date_epoch.strip())
    except ValueError as err:
        raise SystemExit(f"Error: invalid SOURCE_DATE_EPOCH='{source_date_epoch}': {err}")
    generated_at = datetime.datetime.fromtimestamp(ts, tz=datetime.timezone.utc)
else:
    generated_at = datetime.datetime.now(datetime.timezone.utc)

manifest = {
    "schema_version": 1,
    "generated_at": generated_at.strftime("%Y-%m-%dT%H:%M:%SZ"),
    "assets": assets,
}
manifest_path = os.path.join(out_dir, "manifest.json")
with open(manifest_path, "w", encoding="utf-8") as f:
    json.dump(manifest, f, indent=2)
    f.write("\n")

print(f"Wrote {manifest_path}")
PY
