"""Generate the BLEngine desktop window icon.

The Tauri app needs `examples/tauri-quickstart/icons/icon.png` at compile time
(`tauri::generate_context!` embeds it as the default window icon). Committing a
generate-and-review script instead of an unexplained binary keeps the asset reproducible and
diffable: the drawing is a rounded badge with a broadcast motif, produced from pure pixel
math so no image library is needed.

Usage::

    python tools/make_desktop_icon.py            # write the icon
    python tools/make_desktop_icon.py --check    # verify the committed file matches

The output is deterministic: the same script always produces the same bytes, so `--check`
is a real gate (`pixi run just tauri::icon-check`).
"""

from __future__ import annotations

import argparse
import hashlib
import math
import shutil
import struct
import subprocess
import tempfile
import zlib
from pathlib import Path

#: Side length in pixels. Large enough for macOS to downscale to any window size.
SIZE = 256
#: Samples per axis, so edges are antialiased without a drawing library.
SUPERSAMPLE = 4

#: Background gradient, top to bottom.
TOP = (11, 18, 32)
BOTTOM = (24, 39, 65)
#: Broadcast motif.
SIGNAL = (56, 189, 248)
CORE = (224, 242, 254)

#: Transparent border around the badge, as a fraction of the side.
INSET = 0.045
#: Corner radius of the badge, as a fraction of the side.
CORNER = 0.22

#: Motif center: the dot sits left of center so the arcs have room to open rightwards.
CENTER = (0.335, 0.5)
CORE_RADIUS = 0.060
#: Arc bands (inner, outer radius) and the half-angle they span, in normalized units.
ARC_BANDS = ((0.150, 0.186), (0.243, 0.279), (0.336, 0.372))
ARC_SPAN_DEGREES = 56.0

DEFAULT_OUT = (
    Path(__file__).resolve().parent.parent / "examples/tauri-quickstart/icons/icon.png"
)
#: The Tauri macOS bundler needs an `.icns`; its digest marker makes a stale conversion
#: visible instead of silently shipping the previous picture.
DEFAULT_ICNS = DEFAULT_OUT.with_suffix(".icns")
DEFAULT_MARKER = DEFAULT_OUT.with_suffix(".icns.sha256")
#: Exactly the representations `iconutil` requires for a complete `.iconset`.
ICONSET = (
    (16, "icon_16x16.png"),
    (32, "icon_16x16@2x.png"),
    (32, "icon_32x32.png"),
    (64, "icon_32x32@2x.png"),
    (128, "icon_128x128.png"),
    (256, "icon_128x128@2x.png"),
    (256, "icon_256x256.png"),
    (512, "icon_256x256@2x.png"),
    (512, "icon_512x512.png"),
    (1024, "icon_512x512@2x.png"),
)


def write_icns(png: Path, out: Path, marker: Path) -> None:
    """Convert the PNG into the `.icns` the macOS bundle needs, via the system tools."""
    for tool in ("sips", "iconutil"):
        if shutil.which(tool) is None:
            raise SystemExit(
                f"{tool} is required to build {out.name}; this conversion is macOS-only"
            )
    with tempfile.TemporaryDirectory(prefix="blengine-iconset-") as scratch:
        iconset = Path(scratch) / "icon.iconset"
        iconset.mkdir()
        for size, name in ICONSET:
            subprocess.run(
                [
                    "sips",
                    "-z",
                    str(size),
                    str(size),
                    str(png),
                    "--out",
                    str(iconset / name),
                ],
                check=True,
                capture_output=True,
            )
        out.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            ["iconutil", "-c", "icns", str(iconset), "-o", str(out)],
            check=True,
            capture_output=True,
        )
    marker.write_text(
        hashlib.sha256(png.read_bytes()).hexdigest() + "\n", encoding="ascii"
    )
    print(f"{out}: wrote {out.stat().st_size} bytes from {png.name}")


def rounded_box_distance(x: float, y: float, half: float, radius: float) -> float:
    """Signed distance from the center of a rounded square; negative means inside."""
    qx = abs(x) - (half - radius)
    qy = abs(y) - (half - radius)
    outside = math.hypot(max(qx, 0.0), max(qy, 0.0))
    return outside + min(max(qx, qy), 0.0) - radius


def sample(x: float, y: float) -> tuple[float, float, float, float]:
    """Colour and coverage of one point, in normalized coordinates."""
    half = 0.5 - INSET
    if rounded_box_distance(x - 0.5, y - 0.5, half, CORNER) > 0.0:
        return (0.0, 0.0, 0.0, 0.0)

    weight = y
    red = TOP[0] + (BOTTOM[0] - TOP[0]) * weight
    green = TOP[1] + (BOTTOM[1] - TOP[1]) * weight
    blue = TOP[2] + (BOTTOM[2] - TOP[2]) * weight

    offset_x = x - CENTER[0]
    offset_y = y - CENTER[1]
    distance = math.hypot(offset_x, offset_y)
    if distance <= CORE_RADIUS:
        red, green, blue = CORE
    elif abs(math.degrees(math.atan2(offset_y, offset_x))) <= ARC_SPAN_DEGREES:
        for inner, outer in ARC_BANDS:
            if inner <= distance <= outer:
                red, green, blue = SIGNAL
                break
    return (red, green, blue, 1.0)


def render() -> bytes:
    """The RGBA pixel rows, premultiplied while averaging so edges do not fringe."""
    pixels = bytearray()
    step = 1.0 / SUPERSAMPLE
    samples = SUPERSAMPLE * SUPERSAMPLE
    for row in range(SIZE):
        for column in range(SIZE):
            red = green = blue = alpha = 0.0
            for sub_row in range(SUPERSAMPLE):
                y = (row + (sub_row + 0.5) * step) / SIZE
                for sub_column in range(SUPERSAMPLE):
                    x = (column + (sub_column + 0.5) * step) / SIZE
                    sample_red, sample_green, sample_blue, coverage = sample(x, y)
                    red += sample_red * coverage
                    green += sample_green * coverage
                    blue += sample_blue * coverage
                    alpha += coverage
            coverage = alpha / samples
            if coverage <= 0.0:
                pixels += b"\x00\x00\x00\x00"
                continue
            pixels.append(round(red / alpha))
            pixels.append(round(green / alpha))
            pixels.append(round(blue / alpha))
            pixels.append(round(coverage * 255.0))
    return bytes(pixels)


def encode_png(pixels: bytes) -> bytes:
    """A minimal 8-bit RGBA PNG: one filter byte per row, then the compressed IDAT."""
    stride = SIZE * 4
    raw = b"".join(b"\x00" + pixels[y * stride : (y + 1) * stride] for y in range(SIZE))

    def chunk(tag: bytes, payload: bytes) -> bytes:
        return (
            struct.pack(">I", len(payload))
            + tag
            + payload
            + struct.pack(">I", zlib.crc32(tag + payload) & 0xFFFFFFFF)
        )

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--out",
        type=Path,
        default=DEFAULT_OUT,
        help="where to write the icon (default: examples/tauri-quickstart/icons/icon.png)",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="verify the file exists and matches this script instead of writing it",
    )
    parser.add_argument(
        "--icns",
        action="store_true",
        help="also write the macOS .icns conversion (needs sips + iconutil)",
    )
    parser.add_argument(
        "--no-icns",
        action="store_true",
        help="with --check: only require the PNG (a mobile target has no .icns)",
    )
    arguments = parser.parse_args()

    png = encode_png(render())
    if arguments.check:
        digest = hashlib.sha256(png).hexdigest()
        icns = arguments.out.with_suffix(".icns")
        marker = arguments.out.with_suffix(".icns.sha256")
        if not arguments.out.is_file():
            print(f"{arguments.out}: missing; run tools/make_desktop_icon.py")
            return 1
        if arguments.out.read_bytes() != png:
            print(f"{arguments.out}: does not match tools/make_desktop_icon.py")
            return 1
        if arguments.no_icns:
            print(f"{arguments.out}: up to date (PNG only)")
            return 0
        if not icns.is_file() or icns.stat().st_size == 0:
            print(f"{icns}: missing; run tools/make_desktop_icon.py --icns")
            return 1
        if not marker.is_file() or marker.read_text(encoding="ascii").strip() != digest:
            print(f"{icns}: stale conversion; run tools/make_desktop_icon.py --icns")
            return 1
        print(f"{arguments.out}: up to date ({icns.name} matches)")
        return 0

    arguments.out.parent.mkdir(parents=True, exist_ok=True)
    arguments.out.write_bytes(png)
    print(f"{arguments.out}: wrote {len(png)} bytes")
    if arguments.icns:
        write_icns(
            arguments.out,
            arguments.out.with_suffix(".icns"),
            arguments.out.with_suffix(".icns.sha256"),
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
