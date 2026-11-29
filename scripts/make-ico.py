#!/usr/bin/env python3
"""Builds a Windows .ico from square 8-bit RGBA PNG files.

    scripts/make-ico.py output.ico 16.png 32.png ... 256.png

Sizes under 256 are stored as bitmaps, which every Windows tool reads; 256 stays PNG.

Rerun only when the app icon changes. The inputs are the macOS 1024 pixel icon cropped
to its middle 864 pixels (Windows icons have a narrower margin), then resized:

    sips -c 864 864 icon_1024x1024.png --out cropped.png
    sips -z 16 16 cropped.png --out 16.png      # and likewise for each size
"""
import struct
import sys
import zlib


def chunks(data):
    at = 8
    while at < len(data):
        length, kind = struct.unpack(">I4s", data[at : at + 8])
        yield kind, data[at + 8 : at + 8 + length]
        at += length + 12


def decode(data):
    """Returns (size, rows of RGBA bytes)."""
    parts = list(chunks(data))
    width, height, depth, color, _, _, interlace = struct.unpack(">IIBBBBB", parts[0][1])
    channels = {2: 3, 6: 4}.get(color)
    if width != height or depth != 8 or channels is None or interlace:
        raise SystemExit("expected a square, 8-bit RGB or RGBA, non-interlaced PNG")
    raw = zlib.decompress(b"".join(body for kind, body in parts if kind == b"IDAT"))
    stride = width * channels
    rows, previous, at = [], bytes(stride), 0
    for _ in range(height):
        kind, line = raw[at], bytearray(raw[at + 1 : at + 1 + stride])
        at += stride + 1
        for i in range(stride):
            left = line[i - channels] if i >= channels else 0
            up = previous[i]
            corner = previous[i - channels] if i >= channels else 0
            if kind == 1:
                line[i] = (line[i] + left) & 255
            elif kind == 2:
                line[i] = (line[i] + up) & 255
            elif kind == 3:
                line[i] = (line[i] + (left + up) // 2) & 255
            elif kind == 4:
                guess = left + up - corner
                nearest = min((left, up, corner), key=lambda v: abs(guess - v))
                line[i] = (line[i] + nearest) & 255
        previous = bytes(line)
        if channels == 3:
            line = b"".join(bytes(line[i : i + 3]) + b"\xff" for i in range(0, stride, 3))
        rows.append(bytes(line))
    return width, rows


def bitmap(size, rows):
    """A 32-bit icon bitmap: header, pixels bottom-up in BGRA, then an unused mask."""
    pixels = bytearray()
    for row in reversed(rows):
        for i in range(0, len(row), 4):
            r, g, b, a = row[i : i + 4]
            pixels += bytes((b, g, r, a))
    mask = bytes((size + 31) // 32 * 4 * size)
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, len(pixels) + len(mask), 0, 0, 0, 0)
    return header + bytes(pixels) + mask


def main():
    output, *inputs = sys.argv[1:]
    images = []
    for path in inputs:
        with open(path, "rb") as file:
            data = file.read()
        size, rows = decode(data)
        images.append((size, data if size >= 256 else bitmap(size, rows)))
    images.sort()
    offset = 6 + 16 * len(images)
    directory = struct.pack("<HHH", 0, 1, len(images))
    for size, body in images:
        directory += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(body), offset)
        offset += len(body)
    with open(output, "wb") as file:
        file.write(directory + b"".join(body for _, body in images))


if __name__ == "__main__":
    main()
