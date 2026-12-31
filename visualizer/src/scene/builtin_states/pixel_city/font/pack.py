"""Pack a BDF font for `lyrics.rs`: python3 pack.py FONT.bdf OUT.bin

The font is Fusion Pixel Font 12px proportional (ja), v2026.11.10:
https://github.com/TakWolf/fusion-pixel-font

All numbers are little endian. A u32 count, then one 12-byte entry per glyph, sorted by code point:
u32 code point, u32 offset of its bits after the entries, u8 advance, u8 width, u8 height and
u8 left << 4 | height over the lowest row, in font pixels. The bits are rows from the top, each a whole number of
bytes, with the highest bit at the left. Glyphs that do not fit these fields are left out. A letter
that is too tall for its row, such as a capital with an accent, loses rows that repeat the one above.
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


# A row of twelve pixels, two of them below the baseline.
TOP, BOTTOM = 10, -2


def fit(rows, bottom):
    """Take rows out until the glyph is between BOTTOM and TOP."""
    rows = list(rows)
    while bottom < BOTTOM:
        # The tail of a cedilla or an ogonek.
        below = range(len(rows) + bottom, len(rows) - 1)
        rows.pop(next((n for n in below if rows[n] == rows[n + 1]), -1))
        bottom += 1
    while len(rows) + bottom > TOP:
        runs = []
        for n in range(1, len(rows) + min(bottom, 0)):
            if rows[n] == rows[n - 1]:
                start = runs[-1][1] if runs and runs[-1][2] == n - 1 else n - 1
                runs.append((n - start, start, n))
        # The empty rows are between a letter and its accent, which they keep apart.
        empty = [n for n in range(1, len(rows)) if not any(rows[n])]
        if runs:
            rows.pop(max(runs)[2])
        elif empty:
            rows.pop(empty[0])
        else:
            rows.pop(0)
    return rows, bottom


def main():
    entries, bits = [], bytearray()
    for code, advance, (width, height, left, bottom), rows in sorted(glyphs(sys.argv[1])):
        if code < 0 or advance > 24 or not (bottom <= 9 and 0 <= left <= 15) or height > 14:
            continue
        stride = max(1, (width + 7) // 8)
        lines = [rows[n : n + stride] for n in range(0, len(rows), stride)]
        lines, bottom = fit(lines, bottom)
        rows, height = b"".join(lines), len(lines)
        place = left << 4 | (bottom + 2)
        entries.append(struct.pack("<IIBBBB", code, len(bits), advance, width, height, place))
        bits += rows
    with open(sys.argv[2], "wb") as out:
        out.write(struct.pack("<I", len(entries)) + b"".join(entries) + bits)
    print(len(entries), "glyphs")


main()
