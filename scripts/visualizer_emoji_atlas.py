#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "pillow==11.3.0",
#   "numpy==2.3.4",
#   "scipy==1.16.3",
# ]
# ///
"""Writes the Emoji Tunnel scene's emoji atlas, its distance-field atlas and the licence text.

Outputs (default directory assets/visualizer/emoji_tunnel):

* emoji.webp   2048 x 2048 RGBA, lossy WebP, 8 x 8 cells of 256 px, cell k at column k % 8,
               row k // 8 (top-left origin). Each cell holds one Fluent Emoji (3D) picture, cropped
               to its opaque box, scaled to fit 224 x 224 and centred, so every cell has at least
               16 transparent pixels on each side (mip levels up to 3 never mix two cells). The
               alpha is straight; the colour of every texel with alpha <= 0.5 is bled from the
               nearest solid texel (within 24 px) or the cell's mean solid colour, so bilinear
               and mip filtering never pull in fringe colour.
* emoji_sdf.webp  256 x 256 RGBA linear data, lossless WebP, 8 x 8 cells of 32 px, made at
               256 px per cell and box-downsampled: R,G = rim normal (0.5 + 0.5 * n, +x right, +y up), B = signed
               distance (0.5 at the edge, > 0.5 inside), A = dome height.
* LICENSE-FluentEmoji.txt  the upstream LICENSE, byte for byte.

The sources are downloaded from the pinned commit of microsoft/fluentui-emoji and every file is
checked against the sha256 table below, so the output is the same on every run (with the pinned
dependencies in the header above). Run
`uv run scripts/visualizer_emoji_atlas.py --print-hashes` to list the hashes of a fresh download
(used once to fill the table). Usage:

    uv run scripts/visualizer_emoji_atlas.py [--cache DIR] [--out DIR]

Both files are saved with `exact=True`: without it libwebp rewrites the colour of texels with
alpha 0, which breaks the edge bleed and the neutral normals of the distance field. The byte
size of the files differs a little between libwebp versions; the budgets below are the contract.

The atlas order is the contract with visualizer/src/scene/builtin_states/emoji_tunnel.rs (pools,
expression pops): do not reorder EMOJIS.
"""

import argparse
import hashlib
import io
import os
import sys
import tempfile
import urllib.parse
import urllib.request
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.ndimage import distance_transform_edt, gaussian_filter, maximum_filter

COMMIT = "1ffb34c752ecf5d402f04cfb4b392c77f57c54bc"
RAW = f"https://raw.githubusercontent.com/microsoft/fluentui-emoji/{COMMIT}"

LICENSE_SHA256 = "c2cfccb812fe482101a8f04597dfc5a9991a6b2748266c47ac91b6a5aae15383"
LICENSE_BYTES = 1141

# Index = atlas cell. Rows of eight: Quiet 0-2, Normal 3-5, High 6-7.
EMOJIS = [
    "Musical note", "Musical notes", "Headphone", "Crescent moon",
    "Glowing star", "Sparkles", "Ringed planet", "Dizzy",
    "Cherry blossom", "Lotus", "Snowflake", "Water wave",
    "Bubbles", "Crystal ball", "Gem stone", "Four leaf clover",
    "Butterfly", "Dolphin", "Blue heart", "Purple heart",
    "White heart", "Light blue heart", "Relieved face", "Smiling face with smiling eyes",
    "Microphone", "Guitar", "Saxophone", "Trumpet",
    "Musical keyboard", "Drum", "Grinning face", "Beaming face with smiling eyes",
    "Winking face with tongue", "Smiling face with heart-eyes", "Cat face", "Dog face",
    "Fox", "Panda", "Penguin", "Rabbit face",
    "Unicorn", "Octopus", "Strawberry", "Cherries",
    "Peach", "Doughnut", "Shortcake", "Lollipop",
    "Star-struck", "Smiling face with sunglasses", "Partying face", "Grinning squinting face",
    "Fire", "High voltage", "Collision", "Rocket",
    "Flying saucer", "Mirror ball", "Party popper", "Confetti ball",
    "Sparkling heart", "Heart on fire", "Rainbow", "Crown",
]

# sha256 of each source PNG at COMMIT, by emoji name.
SHA256 = {
    "Musical note": "24f7ec2e5cdf032c3605ec8c57399f72b96585ea6495f8da59695f5ea86da2ff",
    "Musical notes": "72bd5c2870b7bcad31bb591a789107c92825b7dd844006366e6fc4e1fa31ab36",
    "Headphone": "e7c26d433340b1706f20c733558da412cbf70b1a95048d51a80eb0ed2c0a02c9",
    "Crescent moon": "0a5b5192390983789d430e37582dfda343be19bf8246feda73108484771ba09d",
    "Glowing star": "a8041e122bfebbc72ff85c294568561ae77dc97ae322f747292c082901a3bef7",
    "Sparkles": "e4490c9ff74a3fd73a8f99c760d65b6ed51b8a3e4ad28da137fec050b77e1058",
    "Ringed planet": "e810d03a3d347da5d0cf50cace209c413c963bae9a3c72d7e396ef858574087d",
    "Dizzy": "e32cf2e338b41862c0e8e4e60e198cc19146b9ae55e2d78f05b778aeaed594b5",
    "Cherry blossom": "e911aad0884966bbeb2a3feda131d5b5aa2fb3d70284e97b9cc1e94a75f953c0",
    "Lotus": "68fa9716e5a993f9307637e5db422cd55392b35a4dd9be35242516858139470e",
    "Snowflake": "82f12779eb8658ebd4bae02c8136c4588bea55cdf60536d4d88f5eb530e7cb90",
    "Water wave": "b9e2164113966a33f547f336ba5e8b3517bdc28dca7a6646fc3ade9d99e2454c",
    "Bubbles": "3a1ce03e8f2b4056ca8447095cf77d3859460bc720a8e068b5c5679221da9435",
    "Crystal ball": "f42c5484bea4f33f7ba8ee2b5c7e2a51d17a9fcec36f2ba92334f62b7f95eb43",
    "Gem stone": "50dd4109b524203fc9e208e24498f6f468c54f104b4eb41e914dec203e841820",
    "Four leaf clover": "37b310abbb0914050cb033ffcb99fe25b09c4e47d1d0ef93988f60f6fd849d07",
    "Butterfly": "2ee52f94c6383dafdd29f471d04c17141563d7fff790d33e16781a751f72b397",
    "Dolphin": "03ba3937393cf760b90a3d20fc2ca36fa1219713b54838088c2b1bbe67c11181",
    "Blue heart": "8aa6e1c088684e048c32f23bf66b5a23a95d65cbfda4592e3530c7cae7593a34",
    "Purple heart": "183e6b57c851f7ede51732d61ddee9d36d2882c0e385c575da42553330d27619",
    "White heart": "653fc282b8cec750a170a75b32cb413d9c4fb8f90ed32b9360299f8a30a45a77",
    "Light blue heart": "4c3dd1fde51caf47dc25a83e6806e582deda6fd9d8a12864a86d6abd9f56f26d",
    "Relieved face": "847ffd80565cb5762d524f86c93a75ddd91cb32de5e0992b7f8507855fcf1ab5",
    "Smiling face with smiling eyes": "73dce77bd423b2531809763025d20faca40d2391fd12dc1fc88a986872d8214a",
    "Microphone": "99ccf1ae9f0df5a0449441da687cd5337581c029f452db8ed135f14c6a6e0121",
    "Guitar": "a993e9066855f890c1c89eaa0295e75fbc5a1accb17db41fcb3b05c888fb9b27",
    "Saxophone": "3ee61258ef1bf10ca0eaf4a1804a65788566b47c3b0153043c5a9a4f57cde1db",
    "Trumpet": "78496ef4bc77bb188f7f49ca5c89db9a68c19589d9da874a0e73c99a18ad29a6",
    "Musical keyboard": "dbaa3e3571d5baf68ca705bd233bc26a5ab58b8a3cb106f54c08a61d3420a8e2",
    "Drum": "490d2d2c795508b7059a73bf308dce18018155527f95ed2643546c60e6664549",
    "Grinning face": "175d214df45fe18f6f106a9a094b695689d98abe6f343295fcbd690a7ee4f0ab",
    "Beaming face with smiling eyes": "043c9fced9114368d73af7d1689cfcfc1ed42883456642770912f3d5e978dda3",
    "Winking face with tongue": "d89d3542df5bf0c60300a6ebe88dd050278f9eec1c5cefd447ba7766e7f346fa",
    "Smiling face with heart-eyes": "2b5ab00dd73673faa86463eac8787b7fc366935c4d82a54451df33443190b9cc",
    "Cat face": "d930f2aee8ae47cb3ca26f2594ddd15df42345d952b5903b776adf4a728860b5",
    "Dog face": "7db4c311218a47053e490ec53e7b3995bb83246b0d6992e135868a5220bb32e7",
    "Fox": "1a3bc43212405fb03d8d2bcc709c7f39c99d4a19af06d406cae4724e5fe2b0ad",
    "Panda": "31524ed035f8d769bc7d437268f30a65eb309ea216e84c09823d4f36c2f97070",
    "Penguin": "c513a326631f3758e3ef9729ed2aa3bba46432340657ae63f32fd0332f648341",
    "Rabbit face": "49e3894d0e17c2eeea2b81f50d36ff407731d8b1983f3b5d71a7f7304dcbd5b3",
    "Unicorn": "7d4a8a3e1040e9ba2b5a562413e258ebacc812e5c6d87946b3de53a66d1736b4",
    "Octopus": "4dfd49959bc303d641dca3b36c35c3d4d3c4b248c9394aa5879fe2c5edfeb089",
    "Strawberry": "446d640c24e146d03e8382c61ae52862848b11aadf74e7b47d200bc44d2f0223",
    "Cherries": "3ebbdc0c13ab42cdf9b5ed27f444b17e92a01b08eac76a4c893c2210e86bca73",
    "Peach": "16c8580f3d7e81234fb8dc0e2a56853efc2735d851ad26f55fba94d13341753a",
    "Doughnut": "5527fa6a366ad366a45f84b71432e8a54aa502debea3b53d3926c2823fcdf986",
    "Shortcake": "0acebe0de7e4d5393c8825ee1a233ea8780e52bfec71ab52dd3e0135e8a9fb37",
    "Lollipop": "7ef53e6ecee64e3f032d4a6dca45f4ab6ee32df95c8d2911f934cc9d53767ee0",
    "Star-struck": "89a14e242892cbe067095b75eb51cd55692841bceb384a45a90f8f3f8b9b2e9b",
    "Smiling face with sunglasses": "e98cb43a7a531289c82eb57441eb20cd88cb53b895c212d8e3abf05dd2647da1",
    "Partying face": "e01bd94de6b85468f6e59da55d380985c363f6bc300b412d18290f143f7e44a9",
    "Grinning squinting face": "b9a3e632bd3cceb6e3d9233989c7629dc651ea3b970f53a94665cd67b0ea556d",
    "Fire": "d56355132d73df1741edcf37cb4e21ad54f1c46eeb76fa17224607abf4128c3f",
    "High voltage": "f8f9d3ed8a6f350f1e3f009fb8b3f3bcc20276c008b2ce391bef057ea062ca71",
    "Collision": "124ac1fc19f11512b0370197e6ddbd7b035f193df52c75e569f8e9059b7ccc13",
    "Rocket": "4636925a1dfc76a45dc83c08b983699d39143a0978f794a4e2dfb6cbffdcd7ab",
    "Flying saucer": "13e744b9e055c03fe4a5ca89d46ed17d8f33e169c4d928870e0d6886c77e61c7",
    "Mirror ball": "128ceb2aee9555fd12ba2790f2f94d8ae89bd641fe6459857b9247bb6326fc77",
    "Party popper": "70a8e2f9daf1646be9e773751b7f3b6b281a2415cf29c3c3aeebd9c923cdc3e0",
    "Confetti ball": "92dc91f0566a3e103c71bf8e96ef693aa7509cf810b239203ae2d8b66a11bf0b",
    "Sparkling heart": "c458860ef79e7baedd7346104fb1f6cd27f2be165200c94fb3d7781c75269ae7",
    "Heart on fire": "0dfc88192e5ea866be9300a568ca62e0505ea1878b8615c70e3f49fcb3c3da36",
    "Rainbow": "81c60a96369047dd287b9fb54d02d29fe1e9b7fe3f00924330037e861b1fbd81",
    "Crown": "817095bb1423468afa155317ba04ca333957d51757a8d3326856ee8707c0edd6",
}

CELL = 256
PAD = 16
INNER = CELL - 2 * PAD
GRID = 8
SDF_CELL = 32
EMOJI_BUDGET = 524_288
SDF_BUDGET = 131_072
# Bytes of the previous PNG atlas (emoji.png) this pair replaced: the two files together must not exceed it.
PAIR_BUDGET = 662_862


def source_name(name):
    return name.lower().replace(" ", "_") + "_3d.png"


def source_url(name):
    return f"{RAW}/assets/{urllib.parse.quote(name)}/3D/{source_name(name)}"


def fetch(url, path):
    if path.exists():
        return path.read_bytes()
    path.parent.mkdir(parents=True, exist_ok=True)
    with urllib.request.urlopen(url, timeout=60) as response:
        data = response.read()
    path.write_bytes(data)
    return data


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def pack_cell(image):
    """Returns (rgb straight float [0,1], alpha float [0,1]) for one 256 px cell."""
    alpha8 = np.asarray(image)[..., 3]
    ys, xs = np.where(alpha8 > 12)
    image = image.crop((xs.min(), ys.min(), xs.max() + 1, ys.max() + 1))
    w, h = image.size
    scale = min(INNER / w, INNER / h)
    nw, nh = max(1, round(w * scale)), max(1, round(h * scale))
    arr = np.asarray(image).astype(np.float32) / 255
    premul = arr.copy()
    premul[..., :3] *= premul[..., 3:]
    chans = [
        np.asarray(Image.fromarray(premul[..., k]).resize((nw, nh), Image.Resampling.LANCZOS))
        for k in range(4)
    ]
    small = np.stack(chans, -1).clip(0, 1)
    cell = np.zeros((CELL, CELL, 4), np.float32)
    oy, ox = (CELL - nh) // 2, (CELL - nw) // 2
    cell[oy:oy + nh, ox:ox + nw] = small
    al = cell[..., 3]
    rgb = np.where(al[..., None] > 1e-4, cell[..., :3] / np.maximum(al[..., None], 1e-4), 0).clip(0, 1)
    solid = al > 0.5
    dist, (iy, ix) = distance_transform_edt(~solid, return_indices=True)
    bled = rgb[iy, ix]
    mean = rgb[solid].mean(0)
    bled = np.where((dist <= 24)[..., None], bled, mean)
    rgb = np.where(solid[..., None], rgb, bled)
    return rgb, al, solid


def sdf_cell(solid):
    """R,G rim normal, B signed distance, A dome height, as float [0,1] at 256 px."""
    d_in = distance_transform_edt(solid)
    d_out = distance_transform_edt(~solid)
    b = np.clip(0.5 + (d_in - d_out) / 64, 0, 1)
    dn = np.clip(d_in / 48, 0, 1)
    hm = gaussian_filter(np.sqrt(np.clip(2 * dn - dn * dn, 0, 1)), 2.2)
    gy, gx = np.gradient(hm)
    nx = -gx * 16
    ny = gy * 16
    inv = 1 / np.sqrt(nx * nx + ny * ny + 1)
    nx *= inv
    ny *= inv
    return np.stack([nx * 0.5 + 0.5, ny * 0.5 + 0.5, b, hm], -1)


def verify(out, atlas, sdf):
    """Decodes the written files again and checks the contract; exits on the first failure."""
    emoji_img = Image.open(out / "emoji.webp")
    sdf_img = Image.open(out / "emoji_sdf.webp")
    for img, size, name in ((emoji_img, CELL * GRID, "emoji.webp"), (sdf_img, SDF_CELL * GRID, "emoji_sdf.webp")):
        if img.size != (size, size) or img.mode != "RGBA":
            sys.exit(f"{name}: expected {size}x{size} RGBA, got {img.size} {img.mode}")
    if not np.array_equal(np.asarray(sdf_img.convert("RGBA")), sdf):
        sys.exit("emoji_sdf.webp is not lossless")
    got = np.asarray(emoji_img.convert("RGBA"))
    a = got[..., 3]
    near = (a <= 2) & (maximum_filter((a > 128).astype(np.uint8), size=5) > 0)
    lit = got[..., :3].max(-1) > 0
    ratio = lit[near].mean() if near.any() else 0.0
    if ratio < 0.95:
        sys.exit(f"edge bleed survives in only {ratio:.3f} of the texels next to the picture")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--cache", type=Path, default=Path("target/fluent-emoji-cache"))
    parser.add_argument("--out", type=Path, default=Path("assets/visualizer/emoji_tunnel"))
    parser.add_argument("--print-hashes", action="store_true", help="print the sha256 table and stop")
    args = parser.parse_args()

    assert len(EMOJIS) == GRID * GRID and len(set(EMOJIS)) == GRID * GRID

    sources = {}
    for name in EMOJIS:
        sources[name] = fetch(source_url(name), args.cache / COMMIT / source_name(name))
    licence = fetch(f"{RAW}/LICENSE", args.cache / COMMIT / "LICENSE")

    if args.print_hashes:
        for name in EMOJIS:
            print(f'    "{name}": "{sha256(sources[name])}",')
        print(f"LICENSE {sha256(licence)} {len(licence)}")
        return

    for name in EMOJIS:
        got = sha256(sources[name])
        if SHA256.get(name) != got:
            sys.exit(f"{name}: sha256 {got} is not the pinned {SHA256.get(name)}")
    if sha256(licence) != LICENSE_SHA256 or len(licence) != LICENSE_BYTES:
        sys.exit("LICENSE does not match the pinned file")

    atlas = np.zeros((CELL * GRID, CELL * GRID, 4), np.uint8)
    sdf = np.zeros((SDF_CELL * GRID, SDF_CELL * GRID, 4), np.uint8)
    for index, name in enumerate(EMOJIS):
        row, col = divmod(index, GRID)
        image = Image.open(io.BytesIO(sources[name])).convert("RGBA")
        rgb, alpha, solid = pack_cell(image)
        cell = np.concatenate([rgb, alpha[..., None]], -1)
        atlas[row * CELL:(row + 1) * CELL, col * CELL:(col + 1) * CELL] = (cell * 255 + 0.5).clip(0, 255)
        field = sdf_cell(solid).astype(np.float32)
        # Resize each float32 channel on its own: a 4-channel resize premultiplies RGB by A.
        small = np.stack([
            np.asarray(Image.fromarray(field[..., k]).resize((SDF_CELL, SDF_CELL), Image.Resampling.BOX))
            for k in range(4)
        ], -1)
        sdf[row * SDF_CELL:(row + 1) * SDF_CELL, col * SDF_CELL:(col + 1) * SDF_CELL] = (small * 255 + 0.5).clip(0, 255).astype(np.uint8)

    args.out.mkdir(parents=True, exist_ok=True)
    # Build and verify in a staging directory on the same filesystem; the published assets stay
    # untouched unless every check passes.
    with tempfile.TemporaryDirectory(dir=args.out, prefix=".stage-") as stage_name:
        stage = Path(stage_name)
        # exact=True keeps the RGB under alpha 0 (the edge bleed and the neutral SDF normals).
        Image.fromarray(atlas).save(
            stage / "emoji.webp", "WEBP", quality=90, alpha_quality=95, method=6, exact=True)
        Image.fromarray(sdf).save(
            stage / "emoji_sdf.webp", "WEBP", lossless=True, quality=100, method=6, exact=True)
        (stage / "LICENSE-FluentEmoji.txt").write_bytes(licence)
        verify(stage, atlas, sdf)

        total = 0
        for file, budget in (("emoji.webp", EMOJI_BUDGET), ("emoji_sdf.webp", SDF_BUDGET)):
            size = (stage / file).stat().st_size
            total += size
            print(f"{file} {size} bytes (budget {budget})")
            if size > budget:
                sys.exit(f"{file} is over its budget")
        print(f"pair {total} bytes (budget {PAIR_BUDGET})")
        if total > PAIR_BUDGET:
            sys.exit("the pair is over its budget")

        for file in ("emoji.webp", "emoji_sdf.webp", "LICENSE-FluentEmoji.txt"):
            os.replace(stage / file, args.out / file)
    print(f"LICENSE-FluentEmoji.txt {len(licence)} bytes")


if __name__ == "__main__":
    main()
