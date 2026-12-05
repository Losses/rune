# Flutter's native-assets build hooks run under hooks_runner's whitelisted
# environment, which drops PKG_CONFIG_PATH and PKG_CONFIG_PATH_FOR_TARGET but
# keeps NIX_-prefixed variables (including the wrapper's role markers, so the
# wrapper still reads the _FOR_TARGET input). This shim restores the search
# path from NIX_RUNE_PKG_CONFIG_PATH (exported by the devshell's shellHook and
# the package build's preBuild) so cnativeapi's hook can find GTK, X11 and Xi.
{ writeShellScriptBin, pkg-config }:
writeShellScriptBin "pkg-config" ''
  export PKG_CONFIG_PATH="''${NIX_RUNE_PKG_CONFIG_PATH:-''${PKG_CONFIG_PATH:-}}"
  export PKG_CONFIG_PATH_FOR_TARGET="$PKG_CONFIG_PATH"
  exec ${pkg-config}/bin/pkg-config "$@"
''
