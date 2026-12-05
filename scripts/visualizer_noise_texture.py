#!/usr/bin/env python3
"""Writes assets/visualizer/noise.png, the visualizer's shared noise texture.

The texture holds one tile of 2D gradient noise, the kind `rv_noise` in
lib/shaders/visualizer/prelude.glsl computes: unit gradients on an integer
lattice, blended with the quintic fade. The tile is 16 x 16 lattice cells at
16 texels per cell (256 texels), followed by a copy of its first column and
row (257 x 257 in all), so a shader that reads it at
`(fract(p / 16) * 256 + 0.5) / 257` with bilinear filtering wraps seamlessly
although Flutter clamps image samplers at the edge (`rvNoiseTex` in
lib/shaders/visualizer/noise_tex.glsl).

Each texel stores `noise / 1.5 + 0.5` as an 8-bit grey value; the shader
decodes `(value - 0.5) * 1.5`. Gradient noise with unit gradients stays
within about +-0.71, so the range has room to spare.

The output is deterministic: running the script again writes the same bytes.
Usage: python3 scripts/visualizer_noise_texture.py [output.png]
"""

import math
import struct
import sys
import zlib
from pathlib import Path

CELLS = 16
TEXELS_PER_CELL = 16
SIZE = CELLS * TEXELS_PER_CELL + 1


def gradients():
    """One unit gradient per lattice point of the tile, from a fixed seed."""
    state = 0x9E3779B9
    table = []
    for _ in range(CELLS * CELLS):
        # xorshift32
        state ^= (state << 13) & 0xFFFFFFFF
        state ^= state >> 17
        state ^= (state << 5) & 0xFFFFFFFF
        angle = (state / 0x100000000) * 2.0 * math.pi
        table.append((math.cos(angle), math.sin(angle)))
    return table


def fade(t):
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0)


def noise(x, y, table):
    ix, iy = math.floor(x), math.floor(y)
    fx, fy = x - ix, y - iy

    def corner(cx, cy):
        gx, gy = table[(cy % CELLS) * CELLS + (cx % CELLS)]
        return gx * (fx - (cx - ix)) + gy * (fy - (cy - iy))

    ux, uy = fade(fx), fade(fy)
    a = corner(ix, iy)
    b = corner(ix + 1, iy)
    c = corner(ix, iy + 1)
    d = corner(ix + 1, iy + 1)
    top = a + (b - a) * ux
    bottom = c + (d - c) * ux
    return top + (bottom - top) * uy


def png_grey(width, height, rows):
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    raw = b"".join(b"\x00" + bytes(row) for row in rows)
    header = struct.pack(">IIBBBBB", width, height, 8, 0, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else (
        Path(__file__).resolve().parent.parent / "assets" / "visualizer" / "noise.png"
    )
    table = gradients()
    rows = []
    for y in range(SIZE):
        row = []
        for x in range(SIZE):
            # The last column and row repeat the first: the tile wraps there.
            v = noise(
                (x % (SIZE - 1)) / TEXELS_PER_CELL,
                (y % (SIZE - 1)) / TEXELS_PER_CELL,
                table,
            )
            row.append(max(0, min(255, round((v / 1.5 + 0.5) * 255.0))))
        rows.append(row)
    out.write_bytes(png_grey(SIZE, SIZE, rows))
    print(f"wrote {out} ({SIZE}x{SIZE})")


if __name__ == "__main__":
    main()
