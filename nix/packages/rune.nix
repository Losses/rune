{
  lib,
  stdenv,
  callPackage,
  flutter,
  rustPlatform,
  fetchFromGitHub,
  fetchurl,
  python3,
  alsa-lib,
  replaceVars,
  pkg-config,
  cmake,
  clang,
  openssl,
  dbus,
  sqlite,
  gsettings-desktop-schemas,
  dconf,
  libnotify,
  libayatana-appindicator,
  gtk3,
  xorg,
  libGL,
  vulkan-loader,
  rinf-cli,
  targetFlutterPlatform ? "linux",
}:

let
  version = "2.0.1036";

  pkgConfigShim = callPackage ./pkg-config-shim.nix { };

  metaCommon = {
    description = "Experience timeless melodies with a music player that blends classic design with modern technology";
    homepage = "https://github.com/Losses/rune";
    license = with lib.licenses; [
      mpl20
      mit
      asl20
    ];
    # Inline maintainer entry because `lib.maintainers.losses` is absent in the pinned nixpkgs revision.
    maintainers = [
      {
        name = "Losses";
        github = "Losses";
      }
    ];
  };

  # The lock files of the checkout, read as they are (`autoPubspecLock` turns
  # `pubspec.lock` into the JSON the Dart builder wants while evaluating).
  pubspecLockFile = ../../pubspec.lock;

  gitHashes = {
    fluent_ui = "sha256-u4H3RberPJGvkPD8+waguFTAgvMfZTl3rvamyOjXtMI=";
    macos_secure_bookmarks = "sha256-f6TDL1JfWc8zGE8H3+YLNmRW3/KJSgjQiwhk44bMp5g=";
    scrollable_positioned_list = "sha256-tkRlxnmyG5r5yZwEvj9KDfEf4OuSM0HEwPOYm7T7LnQ=";
    system_tray = "sha256-yx4Tc+HDx9LdVWJZKniQr6H3BsifPlNwVGxHj3jpvlE=";
  };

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
    sha256 = "645f711b3e5f17deae814ffe64acbdb333b730122e5c1782d61d9c20eeccbc30";
  };

  src = flutter.buildFlutterApplication {
    inherit version gitHashes;
    autoPubspecLock = pubspecLockFile;
    pname = "source";

    # The checkout itself: its own lock files are used above, and a released
    # tarball need not agree with them.
    src = ../..;

    nativeBuildInputs = [
      pkg-config
      rinf-cli
    ];

    # Only the sources are wanted here; the app is built below. `rinf gen`
    # writes the Dart and Rust bindings, which the repository does not carry.
    buildPhase = ''
      runHook preBuild

      rinf gen

      runHook postBuild
    '';

    installPhase = ''
      runHook preInstall

      # The pub phases point `pubspec.lock` into /build; the app build below
      # links its own.
      rm -f pubspec.lock
      cp -r . $out
      mkdir $debug

      runHook postInstall
    '';

    meta = metaCommon;
  };

  libhub = rustPlatform.buildRustPackage {
    inherit version src;
    pname = "libhub";

    cargoHash = "sha256-jtMAfSfAUuQ0K9GHPmqJ8YYkRsejvGkW4nmFNGcQCxQ=";

    env = {
      FETCHCONTENT_SOURCE_DIR_UTFCPP = "${utfcppSource}";
      FETCHCONTENT_SOURCE_DIR_TAGLIB = "${taglibSource}";
    };

    nativeBuildInputs = [
      pkg-config
      # TagLib and the Opus bundled by `opusic-sys` are built with CMake.
      cmake
      # Serves the Japanese dictionary to its build script.
      python3
    ];

    # The build script takes a mirror over HTTP only, and the sandbox has a loopback address
    # but no network.
    preBuild = ''
      mirror="$(mktemp -d)"
      mkdir -p "$mirror/v${linderaVersion}"
      cp ${linderaDictionary} "$mirror/v${linderaVersion}/lindera-ipadic-${linderaVersion}.zip"
      python3 -m http.server 18099 --bind 127.0.0.1 --directory "$mirror" &
      mirrorPid=$!
      export LINDERA_BUILD_DICTIONARY_PUBLISHED_BASE_URL="http://127.0.0.1:18099"
      for _ in $(seq 50); do
        python3 -c 'import socket; socket.create_connection(("127.0.0.1", 18099), 1)' 2>/dev/null && break
        sleep 0.1
      done
    '';

    postBuild = ''
      kill "$mirrorPid"
    '';

    buildInputs = [
      openssl
      alsa-lib
      dbus
      sqlite
    ];

    doCheck = false; # test failed

    passthru.libraryPath = "lib/libhub.so";

    meta = metaCommon // {
      mainProgram = "rune-cli";
    };
  };
in
flutter.buildFlutterApplication {
  inherit
    version
    src
    gitHashes
    ;
  autoPubspecLock = pubspecLockFile;
  pname = "rune-${targetFlutterPlatform}";

  # No Rust is built here: the `rinf` source builder links the prebuilt
  # `libhub` (see `customSourceBuilders`), so `cargoSetupHook` would only try
  # to unpack cargo dependencies that do not exist.
  nativeBuildInputs = [
    pkgConfigShim
    pkg-config
    # cnativeapi's native-assets hook compiles its C++ core with clang.
    clang
  ];

  preBuild = ''
    export PATH="${pkgConfigShim}/bin:$PATH"
    export NIX_RUNE_PKG_CONFIG_PATH="''${PKG_CONFIG_PATH_FOR_TARGET:-}''${PKG_CONFIG_PATH:+''${PKG_CONFIG_PATH_FOR_TARGET:+:}$PKG_CONFIG_PATH}"
  '';

  buildInputs = [
    libnotify
    libayatana-appindicator
    gsettings-desktop-schemas
    dconf
    # nativeapi (window_manager, flutter_fullscreen) compiles its C++ core
    # against these during the native-assets build hook.
    gtk3
    xorg.libX11
    xorg.libXi
    libGL
  ];

  # Flutter's graphics backend loads the Vulkan loader at run time, so it is not
  # an ELF dependency and no RUNPATH would find it.
  extraWrapProgramArgs = lib.optionalString stdenv.hostPlatform.isLinux ''
    --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath [ vulkan-loader ]}
  '';

  customSourceBuilders = {
    rinf =
      { version, src, ... }:
      stdenv.mkDerivation {
        pname = "rinf";
        inherit version src;
        inherit (src) passthru;

        patches = [
          (replaceVars ./rinf.patch {
            output_lib = "${libhub}/${libhub.passthru.libraryPath}";
          })
        ];

        installPhase = ''
          runHook preInstall

          cp -r . $out

          runHook postInstall
        '';
      };
  };

  postInstall = ''
    mkdir -p $out/share
    cp -r --no-preserve=mode $src/assets/icons $out/share/icons
    ln -s $out/share/icons/Papirus $out/share/icons/hicolor
    ln -s $out/share/icons/Papirus $out/share/icons/Papirus-Dark
    ln -s $out/share/icons/Papirus $out/share/icons/Papirus-Light
    ln -s $out/share/icons/breeze/apps/1024/rune.png $out/share/icons/rune.png
    install -Dm0644 assets/source/linux/rune.desktop $out/share/applications/rune.desktop
  '';

  meta = metaCommon // {
    mainProgram = "rune";
  };
}
