{ rust-overlay }:
[
  (import rust-overlay)
  # Temporary: Flutter 3.50.4 (Dart 3.14.4) from nixpkgs PR #567033, which has
  # not reached nixos-unstable yet. Drop this overlay once the locked nixpkgs
  # ships 3.50.4.
  (final: prev: {
    flutter350 =
      let
        upstream = (import (prev.fetchFromGitHub {
          owner = "r-ryantm";
          repo = "nixpkgs";
          rev = "11d61eb729dc4be657f337445679a6f65c205261";
          hash = "sha256-HPYcbVLvdbm8Dd3hxG0t/LY/ZyZ0XhmGyuzrxylTATE=";
        }) {
          system = prev.stdenv.hostPlatform.system;
          config.allowUnfree = true;
        }).flutter350;
        # Fix flutter/flutter#198207: stop retrying deferred semantics geometry
        # updates on every flushSemantics() for offstage/excluded subtrees.
        # Override passthru.sdk too so sdk-symlink.nix links the patched tree
        # instead of the unpatched upstream unwrapped store path.
        patchedUnwrapped = upstream.unwrapped.overrideAttrs (old: {
          patches = (old.patches or [ ]) ++ [
            ../scripts/patches/flutter-198207.patch
          ];
          passthru = (old.passthru or { }) // {
            sdk = patchedUnwrapped;
          };
        });
      in
      upstream.override {
        flutter = patchedUnwrapped;
      };
  })
]
