{
  lib,
  rustPlatform,
  fetchFromGitHub,
  fetchurl,
  python3,
  pkg-config,
  cmake,
  openssl,
  alsa-lib,
  dbus,
  sqlite,
}:

let
  version = "2.0.1036";

  # Match the revisions declared in metadata/native/CMakeLists.txt.
  utfcppSource = fetchFromGitHub {
    owner = "Losses";
    repo = "utfcpp";
    rev = "161c216be03e671dbc0ee8cace084d3d82b18932";
    hash = "sha256-CeJ2+d7kgN+H1XKLsoqvwIgr1BYtMxKGAK61bb+eY7s=";
  };

  taglibSource = fetchFromGitHub {
    owner = "Losses";
    repo = "taglib";
    rev = "7333be146c0a412d345f7e73554e383ebb8d6fc3";
    hash = "sha256-TEawukG0PrcXjD6sDzTlFJ8rwPiS6sgQqZPrEwSzfzU=";
  };

  # The Japanese dictionary `lindera-ipadic` embeds, which its build script downloads. Match
  # the version of `lindera` in name-reading/Cargo.toml; the crate checks the same SHA-256.
  linderaVersion = "7.4.3";
  linderaDictionary = fetchurl {
    url = "https://github.com/lindera/lindera/releases/download/v${linderaVersion}/lindera-ipadic-${linderaVersion}.zip";
    hash = "sha256-ZF9xGz5fF96ugU/+ZKy9szO3MBIuXBeC1h2cIO7MvDA=";
  };

  # Keep only the root Cargo files, pubspec.yaml (read by native/hub/build.rs), visualizer
  # shader/asset directories, and the local crates reachable from the workspace members.
  src = lib.fileset.toSource {
    root = ../..;
    fileset = lib.fileset.unions [
      ../../Cargo.toml
      ../../Cargo.lock
      ../../pubspec.yaml
      ../../lib/shaders/visualizer
      ../../assets/visualizer
      ../../analysis
      ../../apple-music
      ../../asset-store
      ../../chart-analyzer
      ../../cli
      ../../database
      ../../discovery
      ../../fsio
      ../../fsio-browse
      ../../fsio-media-source
      ../../generative-art
      ../../gpu-benchmark
      ../../gpu-catalog
      ../../hand-puppet
      ../../http-request
      ../../lyric
      ../../media-compute
      ../../metadata
      ../../midas2
      ../../migration
      ../../name-reading
      ../../native/hub
      ../../native/requests
      ../../playback
      ../../scrobbling
      ../../semantic-tone
      ../../simple-channel
      ../../stream-download
      ../../subsonic
      ../../sync
      ../../sync-orm
      ../../tag-editor
      ../../visualizer
      ../../visualizer-gl
    ];
  };
in
rustPlatform.buildRustPackage {
  inherit version src;
  pname = "rune-server";

  # Matches libhub in nix/packages/rune.nix (Cargo.lock contains git dependencies).
  cargoHash = "sha256-nYH1/TQ/p+3RCcl61Il9lkwWDX3J6UeC2r+O+yhsVyQ=";

  cargoBuildFlags = [
    "-p"
    "hub"
    "--bin"
    "rune-server"
    "--bin"
    "rune-client"
    "--features"
    "embed-ipadic"
  ];

  env = {
    FETCHCONTENT_SOURCE_DIR_UTFCPP = "${utfcppSource}";
    FETCHCONTENT_SOURCE_DIR_TAGLIB = "${taglibSource}";
    VERGEN_IDEMPOTENT = "1";
  };

  nativeBuildInputs = [
    pkg-config
    # TagLib and the Opus bundled by `opusic-sys` are built with CMake.
    cmake
    # Serves the Japanese dictionary to its build script.
    python3
  ];

  dontUseCmakeConfigure = true;

  # The build script takes a mirror over HTTP only, and the sandbox has a loopback address
  # but no network. Bind ephemeral port 0 so parallel builds cannot collide.
  preBuild = ''
    mirror="$(mktemp -d)"
    mirrorPid=""
    cleanupMirror() {
      unset LINDERA_BUILD_DICTIONARY_PUBLISHED_BASE_URL
      if [ -n "''${mirrorPid:-}" ]; then
        kill "$mirrorPid" 2>/dev/null || true
        wait "$mirrorPid" 2>/dev/null || true
        mirrorPid=""
      fi
      if [ -n "''${mirror:-}" ]; then
        rm -rf "$mirror"
      fi
    }
    appendToVar exitHooks cleanupMirror
    appendToVar failureHooks cleanupMirror

    mkdir -p "$mirror/files/v${linderaVersion}"
    cp "${linderaDictionary}" "$mirror/files/v${linderaVersion}/lindera-ipadic-${linderaVersion}.zip"

    python3 - "$mirror" "$mirror/files" <<'EOF' &
    import functools
    import http.server
    import os
    import sys

    state_dir = sys.argv[1]
    serve_dir = sys.argv[2]
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=serve_dir)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    port_tmp = os.path.join(state_dir, "port.tmp")
    port_file = os.path.join(state_dir, "port")
    with open(port_tmp, "w", encoding="ascii") as f:
        f.write(str(server.server_address[1]))
    os.replace(port_tmp, port_file)
    server.serve_forever()
    EOF
    mirrorPid=$!

    mirrorPort=""
    for _ in $(seq 50); do
      if ! kill -0 "$mirrorPid" 2>/dev/null; then
        echo "lindera HTTP mirror exited unexpectedly" >&2
        exit 1
      fi
      if [ -s "$mirror/port" ]; then
        mirrorPort="$(cat "$mirror/port")"
        break
      fi
      sleep 0.1
    done

    if ! [[ "$mirrorPort" =~ ^[0-9]+$ ]] || (( 10#$mirrorPort < 1 || 10#$mirrorPort > 65535 )); then
      echo "Timed out waiting for lindera HTTP mirror to bind a valid port (got '$mirrorPort')" >&2
      exit 1
    fi

    export LINDERA_BUILD_DICTIONARY_PUBLISHED_BASE_URL="http://127.0.0.1:''${mirrorPort}"
  '';

  postBuild = ''
    if declare -F cleanupMirror >/dev/null; then
      cleanupMirror
    fi
  '';

  postInstall = ''
    if [ ! -d "$out/bin" ] || [ -L "$out/bin" ]; then
      echo "Expected real directory at $out/bin" >&2
      exit 1
    fi

    for bin in rune-server rune-client; do
      if [ ! -f "$out/bin/$bin" ] || [ -L "$out/bin/$bin" ] || [ ! -x "$out/bin/$bin" ]; then
        echo "Missing expected regular executable: $out/bin/$bin" >&2
        exit 1
      fi
    done

    unexpected="$(find "$out" -mindepth 1 \
      ! \( -path "$out/bin" -type d \) \
      ! \( -path "$out/bin/rune-server" -type f \) \
      ! \( -path "$out/bin/rune-client" -type f \))"
    if [ -n "$unexpected" ]; then
      echo "Unexpected files installed in $out:" >&2
      echo "$unexpected" >&2
      exit 1
    fi
  '';

  buildInputs = [
    openssl
    alsa-lib
    dbus
    sqlite
  ];

  doCheck = false; # Workspace tests require audio, display, or network access.

  meta = {
    description = "Headless server and client binaries for the Rune music player";
    homepage = "https://github.com/Losses/rune";
    license = lib.licenses.mpl20;
    # Inline maintainer entry because `lib.maintainers.losses` is absent in the pinned nixpkgs revision.
    maintainers = [
      {
        name = "Losses";
        github = "Losses";
      }
    ];
    platforms = lib.platforms.linux;
    mainProgram = "rune-server";
  };
}
