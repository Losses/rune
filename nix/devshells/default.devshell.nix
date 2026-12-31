{ pkgs, masterPkgs, androidPkgs, androidSdk, rust-bin,
  prebuiltOpenSSL, withAndroid
}:

let
  inherit (pkgs.stdenv.hostPlatform) isLinux isDarwin;
  # Let Xcode supply clang, xcrun and the SDK instead of injecting Nix's SDK.
  mkShell = if isDarwin then pkgs.mkShellNoCC else pkgs.mkShell;
  pinnedJDK = pkgs.jdk17;

  # Pinned toolchains. Bump these two lines to upgrade Rust / Flutter;
  # `nix flake update` alone will NOT move them.
  rustVersion = "1.98.1";
  flutterPkg = pkgs.flutter350;

  # rinf code generator, pinned to the rinf version in native/hub/Cargo.toml.
  rinfCli = import ../packages/rinf-cli.nix { inherit pkgs; };

  pkgConfigShim = pkgs.callPackage ../packages/pkg-config-shim.nix { };

  rustHost = pkgs.stdenv.hostPlatform.rust.rustcTarget;
  rustTargets = pkgs.lib.unique ([ rustHost ]
    ++ pkgs.lib.optionals isDarwin [ "aarch64-apple-darwin" "x86_64-apple-darwin" ]
    ++ pkgs.lib.optionals withAndroid [
      "armv7-linux-androideabi" "aarch64-linux-android" "i686-linux-android" "x86_64-linux-android"
    ]);
  rustToolchain = (rust-bin.stable.${rustVersion}.default.override {
    extensions = [ "rust-src" "rustfmt" "clippy" "rust-analyzer" ];
    targets = builtins.filter (target: target != rustHost) rustTargets;
  }).overrideAttrs (pkgs.lib.optionalAttrs isDarwin {
    # rust-overlay otherwise puts Nix's clang ahead of Xcode even in mkShellNoCC.
    depsHostHostPropagated = [ ];
    propagatedBuildInputs = [ ];
  });

  # cargokit (rinf's build layer) refuses to use a plain cargo: it always
  # locates `rustup` (hard-coding "$HOME/.cargo/bin" ahead of PATH) and
  # builds via `rustup run stable cargo build`, which silently picks up
  # whatever stale toolchain lives in ~/.rustup instead of the Nix one.
  # This shim answers cargokit's queries and delegates the real build to
  # the Nix-provided toolchain above.
  rustupShim = pkgs.writeShellScriptBin "rustup" ''
    case "$1" in
      toolchain)
        case "$2" in
          list) echo "stable-${rustHost} (default)" ;;
          install) echo "rustup-shim: toolchain is managed by Nix, skipping install of '$3'" ;;
          *) echo "rustup-shim: unsupported 'toolchain $2'" >&2; exit 1 ;;
        esac
        ;;
      target)
        case "$2" in
          list)
            printf '%s\n' ${pkgs.lib.escapeShellArgs rustTargets}
            ;;
          add) echo "rustup-shim: target is managed by Nix, skipping add of '$4'" ;;
          *) echo "rustup-shim: unsupported 'target $2'" >&2; exit 1 ;;
        esac
        ;;
      component)
        case "$2" in
          add) : ;;
          *) echo "rustup-shim: unsupported 'component $2'" >&2; exit 1 ;;
        esac
        ;;
      run)
        shift 2
        exec "$@"
        ;;
      --version)
        echo "rustup 1.28.2 (nix-shim, rustc ${rustVersion})"
        ;;
      *)
        echo "rustup-shim: unsupported command '$1'" >&2
        exit 1
        ;;
    esac
  '';

  # NDK setup
  ndkVersion = "27.1.12297006";
  ndkRoot = "${androidSdk}/share/android-sdk/ndk/${ndkVersion}";
  ndkHost = if isDarwin then "darwin-x86_64" else "linux-x86_64";
  toolchainPath = "${ndkRoot}/toolchains/llvm/prebuilt/${ndkHost}";
  sysrootPath = "${toolchainPath}/sysroot";
  toolchainBinPath = "${toolchainPath}/bin";
  cmakeToolchainFile = "${ndkRoot}/build/cmake/android.toolchain.cmake";

  # Android Build Tools setup for aapt2
  buildToolsVersion = "34.0.0";
  aapt2Path = "${androidSdk}/share/android-sdk/build-tools/${buildToolsVersion}/aapt2";

in
mkShell {
  name = "Rune Development Shell";

  buildInputs = with pkgs; [
    circleci-cli
    gh
    rustupShim
    rustToolchain
    rinfCli
    yq
    openssl
    pkgConfigShim
    pkg-config
    flutterPkg
    cmake
    pcre2
    ninja
    unzip
    curl
    eza
    fd
    zstd.dev
    sqlite.dev
  ] ++ lib.optionals withAndroid [
    android-studio
    pinnedJDK
  ] ++ lib.optionals isDarwin [
    just
    cocoapods
    protobuf
    protoc-gen-dart
    create-dmg
  ] ++ lib.optionals isLinux [
    clang
    wayland
    gtk3
    libpulseaudio
    pulseaudioFull
    fontconfig
    mesa
    libxkbcommon
    pkgs.libx11
    libGL
    alsa-lib.dev
    wayland.dev
    util-linux.dev
    libsysprof-capture
    libayatana-appindicator
    libnotify.dev
    libselinux.dev
  ];

  env = {
    RUST_BACKTRACE = 1;
    NIX_NIX_DEV_SHELL = "true";
  } // pkgs.lib.optionalAttrs withAndroid {
    JAVA_HOME = "${pinnedJDK}";
    ANDROID_HOME = "${androidSdk}/share/android-sdk";
    ANDROID_NDK_PATH = ndkRoot;
    NIX_ANDROID_NDK_ROOT = ndkRoot;
    NIX_CFLAGS = "-I${sysrootPath}/usr/include";
    NIX_CXXFLAGS = "-I${sysrootPath}/usr/include/c++/v1";
    NIX_BINDGEN_EXTRA_CLANG_ARGS = "--sysroot=${sysrootPath}";
    NIX_RUSTFLAGS = "-Clink-arg=--sysroot=${sysrootPath}";
    NIX_TOOLCHAIN_BIN_PATH = toolchainBinPath;
    NIX_ANDROID_SDK = androidSdk;
    NIX_PINNED_JDK = pinnedJDK;
    NIX_GRADLE_OPTS = "-Dorg.gradle.project.android.aapt2FromMavenOverride=${aapt2Path}";
  };

  shellHook = ''
    alias ls=eza
    alias find=fd
    ${pkgs.lib.optionalString isDarwin ''
      # CocoaPods needs UTF-8. LC_CTYPE and LC_ALL can override LANG.
      export LANG="''${LANG:-en_US.UTF-8}"
      for locale_var in LANG LC_CTYPE LC_ALL; do
        case "''${!locale_var-}" in
          ""|*[Uu][Tt][Ff]-8|*[Uu][Tt][Ff]8) ;;
          *) export "$locale_var=en_US.UTF-8" ;;
        esac
      done
      unset locale_var
    ''}
    ${pkgs.lib.optionalString withAndroid ''
      flutter config --jdk-dir "${pinnedJDK}"
    ''}
    ${pkgs.lib.optionalString isLinux ''
      # Flutter loads the Vulkan loader at run time on Linux.
      export LD_LIBRARY_PATH=${pkgs.lib.makeLibraryPath (with pkgs; [ wayland fontconfig libxkbcommon libx11 libGL vulkan-loader ])}:$LD_LIBRARY_PATH
    ''}
    # Keep user-installed cargo binaries (protoc-gen-prost, ...) reachable,
    # but AFTER the Nix toolchain so they can never shadow it (the Nix rinf
    # intentionally shadows the broken prebuilt one in ~/.cargo/bin).
    export PATH="$PATH:$HOME/.cargo/bin:$HOME/.pub-cache/bin"

    # Native-assets build hooks only see NIX_-prefixed variables; the
    # pkg-config shim reads the search path back from this one. The devshell
    # serves the target role, so the populated list is _FOR_TARGET.
    export NIX_RUNE_PKG_CONFIG_PATH="$PKG_CONFIG_PATH_FOR_TARGET''${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"

    # mkShell accumulates -isystem flags from every (transitive) input with
    # heavy duplication; past a certain size gcc fails to spawn cc1/collect2
    # with "posix_spawn: Argument list too long". Dedupe the flag lists
    # pairwise (flags come as "-isystem <path>" pairs, order preserved).
    dedupe_flag_pairs() {
      local var="$1"
      local val="''${!var}"
      [ -n "$val" ] || return 0
      local new
      new=$(printf '%s\n' $val | paste -d' ' - - | awk '!seen[$0]++' | paste -sd' ')
      export "$var=$new"
    }
    dedupe_flag_pairs NIX_CFLAGS_COMPILE
    dedupe_flag_pairs NIX_CFLAGS_COMPILE_FOR_TARGET
    dedupe_flag_pairs NIX_LDFLAGS
    dedupe_flag_pairs NIX_LDFLAGS_FOR_TARGET

    if [ -e "$HOME/.cargo/bin/rustup" ]; then
      echo "WARNING: $HOME/.cargo/bin/rustup exists. cargokit checks that path BEFORE PATH,"
      echo "so it would bypass the Nix toolchain. Remove it to keep builds reproducible."
    fi

    echo "Nix shell is ready for ${rustHost} development."
  '' + pkgs.lib.optionalString withAndroid ''
    setup_android_env() {
      echo "Setting up environment for Android cross-compilation..."
      export _NATIVE_PATH=$PATH
      export ANDROID_NDK_ROOT="${ndkRoot}"
      export ANDROID_NDK_PATH="${ndkRoot}"
      export CFLAGS="-I$PWD/android/compat -I${sysrootPath}/usr/include"
      export CXXFLAGS="-I$PWD/android/compat -I${sysrootPath}/usr/include/c++/v1"
      export BINDGEN_EXTRA_CLANG_ARGS="--sysroot=${sysrootPath}"
      export RUSTFLAGS="-Clink-arg=--sysroot=${sysrootPath}"
      export GRADLE_OPTS="-Dorg.gradle.project.android.aapt2FromMavenOverride=${aapt2Path}"
      export PKG_CONFIG_PATH="${toolchainBinPath}"
      export PKG_CONFIG_SYSROOT_DIR="${sysrootPath}"
      export _JAVA_OPTIONS="-Dorg.gradle.projectcachedir=$(mktemp -d)"

      # Point to the correct subdirectories within the fetched archive
      # This now perfectly mirrors the logic from your build.sh script.
      export ARMV7_LINUX_ANDROIDEABI_OPENSSL_DIR="${prebuiltOpenSSL}/armeabi-v7a"
      export AARCH64_LINUX_ANDROID_OPENSSL_DIR="${prebuiltOpenSSL}/arm64-v8a"
      export I686_LINUX_ANDROID_OPENSSL_DIR="${prebuiltOpenSSL}/x86"
      export X86_64_LINUX_ANDROID_OPENSSL_DIR="${prebuiltOpenSSL}/x86_64"

      # Gradle 9 refuses to configure a project whose directory is read-only,
      # and the Nix Flutter SDK lives in the read-only store. Give
      # :integration_test a writable copy; android/settings.gradle picks it up
      # through this variable.
      export RUNE_NIX_INTEGRATION_TEST_DIR="''${XDG_CACHE_HOME:-$HOME/.cache}/rune/flutter-integration-test-android"
      rm -rf "$RUNE_NIX_INTEGRATION_TEST_DIR"
      mkdir -p "$RUNE_NIX_INTEGRATION_TEST_DIR"
      ${pkgs.coreutils}/bin/cp -rL --no-preserve=mode "${flutterPkg}/packages/integration_test/android/." "$RUNE_NIX_INTEGRATION_TEST_DIR/"

      export PATH="${toolchainBinPath}:${androidSdk}/share/android-sdk/platform-tools:${androidSdk}/share/android-sdk/tools:${androidSdk}/share/android-sdk/tools/bin:$PATH"
      echo "Android environment is ready."
    }

    teardown_android_env() {
      echo "Restoring native build environment..."
      if [ -n "$_NATIVE_PATH" ]; then export PATH=$_NATIVE_PATH && unset _NATIVE_PATH; fi
      unset ANDROID_NDK_ROOT ANDROID_NDK_PATH CMAKE_TOOLCHAIN_FILE CFLAGS BINDGEN_EXTRA_CLANG_ARGS RUSTFLAGS GRADLE_OPTS PKG_CONFIG_PATH PKG_CONFIG_SYSROOT_DIR
      unset ARMV7_LINUX_ANDROIDEABI_OPENSSL_DIR AARCH64_LINUX_ANDROID_OPENSSL_DIR I686_LINUX_ANDROID_OPENSSL_DIR X86_64_LINUX_ANDROID_OPENSSL_DIR
      unset RUNE_NIX_INTEGRATION_TEST_DIR
      echo "Native environment restored."
    }
    export -f setup_android_env teardown_android_env

    echo "To build for Android, run: setup_android_env"
    echo "To return to native mode, run: teardown_android_env"
  '';
}
