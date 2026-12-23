"""Build-only: draw the converter's camera mark as build/app.icns (macOS, no Pillow).

Same shapes and colours as tools/windows_icon.py, on the macOS icon grid."""
from pathlib import Path
import struct
import subprocess
import zlib

ROOT = Path(__file__).resolve().parents[1]
SIZE, SS = 1024, 3
# (kind, x0, y0, x1, y1, radius, colour) in the 256-unit space of the Windows icon.
SHAPES = [("r", 4, 4, 252, 252, 56, "193343"), ("r", 37, 68, 220, 198, 26, "ebf5f4"),
          ("r", 76, 49, 143, 91, 13, "ebf5f4"), ("e", 70, 76, 183, 189, 0, "193343"),
          ("e", 85, 91, 168, 174, 0, "27c4ce"), ("e", 102, 108, 151, 157, 0, "193343"),
          ("e", 185, 83, 204, 102, 0, "e46729")]
# macOS icons leave a margin around the rounded square.
SCALE, OFFSET = 0.82, 0.09 * 256


def inside(kind, x0, y0, x1, y1, r, x, y):
    if kind == "e":
        a, b = (x1 - x0) / 2, (y1 - y0) / 2
        return ((x - x0 - a) / a) ** 2 + ((y - y0 - b) / b) ** 2 <= 1
    if not (x0 <= x <= x1 and y0 <= y <= y1):
        return False
    cx = min(max(x, x0 + r), x1 - r)
    cy = min(max(y, y0 + r), y1 - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r


def render():
    shapes = [(k, *(v * SCALE + OFFSET for v in (x0, y0, x1, y1)), r * SCALE,
               tuple(bytes.fromhex(c))) for k, x0, y0, x1, y1, r, c in SHAPES]
    unit = 256 / SIZE
    rows = []
    for py in range(SIZE):
        row = bytearray([0])
        for px in range(SIZE):
            total = [0, 0, 0, 0]
            for s in range(SS * SS):
                x = (px + (s % SS + .5) / SS) * unit
                y = (py + (s // SS + .5) / SS) * unit
                for kind, x0, y0, x1, y1, r, colour in reversed(shapes):
                    if inside(kind, x0, y0, x1, y1, r, x, y):
                        for i in range(3):
                            total[i] += colour[i]
                        total[3] += 1
                        break
            n = total[3]
            row += bytes([total[0] // n, total[1] // n, total[2] // n, 255 * n // (SS * SS)] if n
                         else [0, 0, 0, 0])
        rows.append(bytes(row))

    def chunk(tag, data):
        body = tag + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"".join(rows), 9)) + chunk(b"IEND", b""))


def main():
    build = ROOT / "build"
    icons = build / "app.iconset"
    icons.mkdir(parents=True, exist_ok=True)
    source = build / "app-1024.png"
    source.write_bytes(render())
    for size in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            name = f"icon_{size}x{size}{'@2x' if scale == 2 else ''}.png"
            subprocess.run(["sips", "-z", str(size * scale), str(size * scale), str(source),
                            "--out", str(icons / name)], check=True, capture_output=True)
    subprocess.run(["iconutil", "-c", "icns", str(icons), "-o", str(build / "app.icns")], check=True)


if __name__ == "__main__":
    main()
