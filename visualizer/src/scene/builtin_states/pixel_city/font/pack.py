"""Pack a BDF font for `lyrics.rs`: python3 pack.py FONT.bdf OUT.bin

The font is Fusion Pixel Font 12px proportional (ja), v2026.11.10:
https://github.com/TakWolf/fusion-pixel-font

All numbers are little endian. A u32 count, then one 12-byte entry per glyph, sorted by code point:
u32 code point, u32 offset of its bits after the entries, u8 advance, u8 width, u8 height and
u8 left << 4 | height over the lowest row, in font pixels. The bits are rows from the top, each a whole number of
bytes, with the highest bit at the left. Glyphs that do not fit these fields are left out.
"""

import struct
import sys


def glyphs(path):
    code = advance = 0
    box = (0, 0, 0, 0)
    rows = None
    with open(path, encoding="utf-8") as bdf:
        for line in bdf:
            word, _, rest = line.strip().partition(" ")
            if word == "ENCODING":
                code = int(rest.split()[0])
            elif word == "DWIDTH":
                advance = int(rest.split()[0])
            elif word == "BBX":
                box = tuple(int(v) for v in rest.split())
            elif word == "BITMAP":
                rows = []
            elif word == "ENDCHAR":
                yield code, advance, box, b"".join(rows)
                rows = None
            elif rows is not None:
                rows.append(bytes.fromhex(word))


def main():
    entries, bits = [], bytearray()
    for code, advance, (width, height, left, bottom), rows in sorted(glyphs(sys.argv[1])):
        # Only what stays in a row of twelve pixels, two of them below the baseline.
        if code < 0 or advance > 24 or not (-2 <= bottom <= 9 and 0 <= left <= 15):
            continue
        if height + bottom > 10:
            continue
        place = left << 4 | (bottom + 2)
        entries.append(struct.pack("<IIBBBB", code, len(bits), advance, width, height, place))
        bits += rows
    with open(sys.argv[2], "wb") as out:
        out.write(struct.pack("<I", len(entries)) + b"".join(entries) + bits)
    print(len(entries), "glyphs")


main()
