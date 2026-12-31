"""Pack a BDF font for `lyrics.rs`: python3 pack.py FONT.bdf OUT.bin OUT.dart

The font is Fusion Pixel Font 12px proportional (ja), v2026.11.10:
https://github.com/TakWolf/fusion-pixel-font

All numbers are little endian. A u32 count, then one 12-byte entry per glyph, sorted by code point:
u32 code point, u32 offset of its bits after the entries, u8 advance, u8 width, u8 height and
u8 left << 4 | height over the lowest row, in font pixels. The bits are rows from the top, each a whole number of
bytes, with the highest bit at the left. Glyphs that do not fit these fields are left out. A letter
that is too tall for its row, such as a capital with an accent, is made shorter.

OUT.dart tells the app which characters the font has: where they begin and end, in turns, each as
its distance from the last in a little-endian base 128 number.
"""

import base64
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


# A row of twelve pixels, two of them below the baseline.
TOP, BOTTOM = 10, -2
# The height of a capital without its accent.
LETTER = 9


def unlike(a, b):
    """How many pixels differ."""
    return (int.from_bytes(a, "big") ^ int.from_bytes(b, "big")).bit_count()


def fit(rows, bottom):
    """Take rows out until the glyph is between BOTTOM and TOP."""
    rows = list(rows)
    while bottom < BOTTOM:
        # A mark under the letter: the gap over it goes first, then a row that repeats.
        below = range(len(rows) + bottom, len(rows) - 1)
        gap = (n for n in below if not any(rows[n]))
        repeated = (n for n in below if rows[n] == rows[n + 1])
        rows.pop(next(gap, next(repeated, -1)))
        bottom += 1
    # The accent is what tells two letters apart, so it stays whole, and the letter gets shorter.
    over = len(rows) + min(bottom, 0)
    gaps = [n for n in range(1, over - 5) if not any(rows[n])]
    top = gaps[-1] + 1 if gaps else max(0, over - LETTER)
    while len(rows) + bottom > TOP:
        # The row that is most like the one above it.
        letter = range(top + 1, len(rows) + min(bottom, 0))
        rows.pop(min(letter, key=lambda n: (unlike(rows[n], rows[n - 1]), n)))
    return rows, bottom


def dart(codes):
    """The Dart file that says which characters there are."""
    has = set(codes)
    edges = sorted({c for c in has if c - 1 not in has} | {c + 1 for c in has if c + 1 not in has})
    numbers = bytearray()
    for before, edge in zip([0, *edges], edges):
        gap = edge - before
        while gap > 127:
            numbers.append(gap & 127 | 128)
            gap >>= 7
        numbers.append(gap)
    text = base64.b64encode(numbers).decode()
    lines = "\n".join(f"    '{text[n : n + 74]}'" for n in range(0, len(text), 74))
    return f"""// Written by visualizer/src/scene/builtin_states/pixel_city/font/pack.py, which
// says how to read it.

/// The characters that the font of City Craft has.
const kPixelFontCharacters =
{lines};
"""


def main():
    codes, entries, bits = [], [], bytearray()
    for code, advance, (width, height, left, bottom), rows in sorted(glyphs(sys.argv[1])):
        if code < 0 or advance > 24 or not (bottom <= 9 and 0 <= left <= 15) or height > 14:
            continue
        stride = max(1, (width + 7) // 8)
        lines = [rows[n : n + stride] for n in range(0, len(rows), stride)]
        lines, bottom = fit(lines, bottom)
        rows, height = b"".join(lines), len(lines)
        place = left << 4 | (bottom + 2)
        codes.append(code)
        entries.append(struct.pack("<IIBBBB", code, len(bits), advance, width, height, place))
        bits += rows
    with open(sys.argv[2], "wb") as out:
        out.write(struct.pack("<I", len(entries)) + b"".join(entries) + bits)
    with open(sys.argv[3], "w", encoding="utf-8") as out:
        out.write(dart(codes))
    print(len(entries), "glyphs")


main()
