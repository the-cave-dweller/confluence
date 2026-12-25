#!/usr/bin/env python3
"""Converts the framebuffer file Xvfb writes with -fbdir (XWD format) to PNG.

    python3 tests/xwd2png.py Xvfb_screen0 out.png
"""

import struct
import sys
import zlib


def read(src):
    """The width of the picture and its rows, of three bytes for each pixel."""
    data = open(src, "rb").read()
    header = struct.unpack(">25I", data[:100])
    header_size, width, height = header[0], header[4], header[5]
    bits_per_pixel, bytes_per_line, ncolors = header[11], header[12], header[19]
    byte_order = header[7]
    if bits_per_pixel != 32:
        raise SystemExit(f"unsupported depth: {bits_per_pixel} bits per pixel")
    offset = header_size + ncolors * 12
    rows = []
    for y in range(height):
        line = data[offset + y * bytes_per_line : offset + y * bytes_per_line + width * 4]
        row = bytearray(width * 3)
        if byte_order == 0:  # least significant byte first: B G R X
            row[0::3], row[1::3], row[2::3] = line[2::4], line[1::4], line[0::4]
        else:  # X R G B
            row[0::3], row[1::3], row[2::3] = line[1::4], line[2::4], line[3::4]
        rows.append(bytes(row))
    return width, rows


def main(src, dst):
    width, rows = read(src)

    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", width, len(rows), 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(b"".join(b"\x00" + row for row in rows), 6))
    png += chunk(b"IEND", b"")
    open(dst, "wb").write(png)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
