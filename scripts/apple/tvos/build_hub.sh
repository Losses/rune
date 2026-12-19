#!/usr/bin/env bash

# Builds the Rust hub as a static library for the tvOS SDK Xcode is building
# against and copies it to ${BUILT_PRODUCTS_DIR}/libhub.a, which the `rinf`
# framework target in tvos/Runner.xcodeproj force-loads. rinf's Dart side opens
# `rinf.framework/rinf` on Apple platforms, so the hub has to live in a
# framework of that name.
#
# Xcode runs this as a build phase with PLATFORM_NAME, ARCHS, CONFIGURATION,
# BUILT_PRODUCTS_DIR, DERIVED_FILE_DIR and TVOS_DEPLOYMENT_TARGET set.

set -euo pipefail

: "${PLATFORM_NAME:?PLATFORM_NAME is not set; run this from the Xcode build}"
: "${ARCHS:?ARCHS is not set; run this from the Xcode build}"
: "${CONFIGURATION:?CONFIGURATION is not set; run this from the Xcode build}"
: "${BUILT_PRODUCTS_DIR:?BUILT_PRODUCTS_DIR is not set; run this from the Xcode build}"
: "${DERIVED_FILE_DIR:?DERIVED_FILE_DIR is not set; run this from the Xcode build}"

case "${PLATFORM_NAME}:${ARCHS}" in
  appletvos:arm64) TRIPLE="aarch64-apple-tvos" ;;
  appletvsimulator:arm64) TRIPLE="aarch64-apple-tvos-sim" ;;
  *)
    echo "error: the Rust hub has no target for PLATFORM_NAME=${PLATFORM_NAME} ARCHS=${ARCHS}" >&2
    exit 1
    ;;
esac

case "${CONFIGURATION}" in
  Debug*) PROFILE_DIR="debug"; PROFILE_ARGS=() ;;
  Release* | Profile*) PROFILE_DIR="release"; PROFILE_ARGS=(--release) ;;
  *)
    echo "error: the Rust hub has no profile for CONFIGURATION=${CONFIGURATION}" >&2
    exit 1
    ;;
esac

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd -P)"

# Xcode starts build phases without the login shell's PATH, and puts its own
# toolchain directories first. Those make cargo compile build scripts and
# proc macros, which run on the Mac, against the tvOS SDK.
CLEAN_PATH="$(printf '%s' "${PATH}" | tr ':' '\n' | grep -v 'Contents/Developer/' | paste -sd ':' -)"
export PATH="${CARGO_HOME:-${HOME}/.cargo}/bin:${CLEAN_PATH}"

if ! command -v cargo >/dev/null 2>&1; then
  echo "error: cargo was not found in ${CARGO_HOME:-${HOME}/.cargo}/bin or PATH; set CARGO_HOME for a toolchain installed elsewhere" >&2
  exit 1
fi

# Xcode also exports SDKROOT as the tvOS SDK. rustc and cc skip an SDKROOT of
# another platform, but CMake takes it as the sysroot of whatever it builds,
# the Mac's build scripts included. Without it each tool asks xcrun for the
# SDK of the platform it is compiling for.
unset SDKROOT

export TVOS_DEPLOYMENT_TARGET="${TVOS_DEPLOYMENT_TARGET:-15.0}"

# Named on the command line so that the library copied below is the one this
# build wrote, whatever a cargo config file says.
TARGET_DIR="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"

cd "${REPO_ROOT}"
cargo build -p hub --lib --target "${TRIPLE}" --target-dir "${TARGET_DIR}" \
  ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"}

BUILT_LIB="${TARGET_DIR}/${TRIPLE}/${PROFILE_DIR}/libhub.a"
if [[ ! -f "${BUILT_LIB}" ]]; then
  echo "error: cargo did not produce ${BUILT_LIB}" >&2
  exit 1
fi

mkdir -p "${BUILT_PRODUCTS_DIR}" "${DERIVED_FILE_DIR}"

# Xcode does not track a library named only in OTHER_LDFLAGS, so on its own a
# changed libhub.a would not relink the framework. The stamp file is the
# framework target's one source: it changes exactly when cargo writes the
# library anew. It is told by size and time, since the library is gigabytes
# in a debug build and reading it on every build costs more than the build.
COPIED_LIB="${BUILT_PRODUCTS_DIR}/libhub.a"
STAMP="${DERIVED_FILE_DIR}/rinf_hub_stamp.c"
STAMP_CONTENT="static const char rinf_hub_stamp[] __attribute__((used)) = \"libhub.a ${TRIPLE} ${PROFILE_DIR} $(stat -f '%z %m' "${BUILT_LIB}")\";"
if [[ ! -f "${COPIED_LIB}" || ! -f "${STAMP}" || "$(cat "${STAMP}")" != "${STAMP_CONTENT}" ]]; then
  cp "${BUILT_LIB}" "${COPIED_LIB}"
  printf '%s\n' "${STAMP_CONTENT}" > "${STAMP}"
fi
