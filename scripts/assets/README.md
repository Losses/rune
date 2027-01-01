# Rune Offline Asset Pack

This directory contains the scripts used to build and publish optional offline assets for Rune.
By default, Rune reads the latest release catalog from:

```text
https://github.com/Losses/rune-assets/releases/latest/download/manifest.json
```

## Contents

- `build_asset_pack.sh`: Downloads and verifies `lindera-ipadic-7.4.3.zip`, extracts the 9 compiled dictionary files plus `assets/licenses/ipadic-NOTICE.txt`, writes a deterministic `ipadic-7.4.3.tar.gz`, and generates a schema-v1 `manifest.json`.
- `publish-assets.yml`: GitHub Actions workflow template for `Losses/rune-assets/.github/workflows/`.

## Build Locally

Run the script from the repository root:

```bash
./scripts/assets/build_asset_pack.sh --out dist/assets
```

Use `--ipadic-zip <path>` to reuse a local copy of `lindera-ipadic-7.4.3.zip`.
Add `--include-285d` to copy `semantic-tone/weights/semantic_tone_285d_fp16.bin` when the file is present and not a Git LFS pointer.

## Publish to `Losses/rune-assets`

1. Create the public GitHub repository `Losses/rune-assets`.
2. Copy `scripts/assets/build_asset_pack.sh`, `assets/licenses/ipadic-NOTICE.txt`, and `scripts/assets/publish-assets.yml` (to `.github/workflows/publish-assets.yml`) into that repository.
3. Push a tag such as `v2027.01` or run the `Publish Rune Assets` workflow manually with a release tag.
4. Confirm that `https://github.com/Losses/rune-assets/releases/latest/download/manifest.json` returns valid JSON and relative archive URLs resolve.

## Checksum Policy

The SHA-256 of `lindera-ipadic-7.4.3.zip` in `build_asset_pack.sh` must match `nix/packages/rune.nix` and `nix/packages/rune-server.nix`. Update all three files together when upgrading `lindera`.
