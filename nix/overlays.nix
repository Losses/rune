{ rust-overlay }:
[
  (import rust-overlay)
  # Temporary: Flutter 3.50.2 with the Wayland subsurface deadlock fix
  # (flutter/flutter#196663) from nixpkgs PR #599480, which has not reached
  # nixos-unstable yet. Drop this overlay once the locked nixpkgs ships 3.50.2.
  (final: prev: {
    flutter350 = (import (prev.fetchFromGitHub {
      owner = "Henry-Hiles";
      repo = "nixpkgs";
      rev = "03eb0ffef169cc27621bf33942b83356592a5727";
      hash = "sha256-M4nfhnUM7MQBDeZiMqLYaPv+AM8KqsBbsnuh3269Ja0=";
    }) {
      system = prev.system;
      config.allowUnfree = true;
    }).flutter350;
  })
]
