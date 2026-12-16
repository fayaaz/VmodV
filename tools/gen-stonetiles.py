#!/usr/bin/env python3
"""Generate the bundled procedural stone-tile texture set (CC0 / first-party).

The Plane9 "Relief Tunnel" preset references `stonetiles_diffuse.jpg` plus
sibling normal/roughness/metallic/AO maps. The upstream texture files have no
recorded provenance or licence, so VmodV does not redistribute them; this
script recreates an equivalent warm stone-slab surface procedurally from
deterministic periodic noise (no third-party inputs, released as CC0-1.0).

Usage: python3 tools/gen-stonetiles.py [resources/point10/textures]
Writes 512x512 PNGs:
  stonetiles_diffuse.png, stonetiles_normal.png, stonetiles_height.png,
  stonetiles_roughness.png, stonetiles_metallic.png, stonetiles_ao.png
"""
from __future__ import annotations

import math
import struct
import sys
import zlib
from pathlib import Path

SIZE = 512
TILES_X = 1
TILES_Y = 4


def _clamp(value: float, low: float = 0.0, high: float = 1.0) -> float:
    return low if value < low else high if value > high else value


def _fract(value: float) -> float:
    return value - math.floor(value)


def _hash(ix: int, iy: int, seed: int) -> float:
    # Deterministic integer hash kept as a float in [0, 1).
    n = (ix * 374761393 + iy * 668265263 + seed * 1442695041) & 0xFFFFFFFF
    n = ((n ^ (n >> 13)) * 1274126177) & 0xFFFFFFFF
    n ^= n >> 16
    return (n & 0xFFFFFFFF) / 4294967296.0


def _value_noise(x: float, y: float, period: int, seed: int) -> float:
    # x/y are in lattice-cell units already; wrapping makes the field tile.
    ix = math.floor(x)
    iy = math.floor(y)
    fx = x - ix
    fy = y - iy
    sx = fx * fx * (3.0 - 2.0 * fx)
    sy = fy * fy * (3.0 - 2.0 * fy)

    def wrap(a: int) -> int:
        return a % period

    a = _hash(wrap(ix), wrap(iy), seed)
    b = _hash(wrap(ix + 1), wrap(iy), seed)
    c = _hash(wrap(ix), wrap(iy + 1), seed)
    d = _hash(wrap(ix + 1), wrap(iy + 1), seed)
    top = a + (b - a) * sx
    bottom = c + (d - c) * sx
    return top + (bottom - top) * sy


def _fbm(u: float, v: float, seed: int, octaves: int = 4) -> float:
    total = 0.0
    amp = 0.5
    norm = 0.0
    freq = 4
    for octave in range(octaves):
        total += _value_noise(u * freq, v * freq, freq, seed + octave * 17) * amp
        norm += amp
        amp *= 0.5
        freq *= 2
    return total / norm


def _smoothstep(edge0: float, edge1: float, x: float) -> float:
    t = _clamp((x - edge0) / (edge1 - edge0))
    return t * t * (3.0 - 2.0 * t)


def _tile(u: float, v: float) -> tuple[int, float, float, float]:
    row = int((v * TILES_Y) % TILES_Y)
    shift = 0.5 if row % 2 else 0.0
    lx = _fract(u * TILES_X + shift)
    ly = _fract(v * TILES_Y)
    edge_x = min(lx, 1.0 - lx) / TILES_X
    edge_y = min(ly, 1.0 - ly) / TILES_Y
    edge = min(edge_x, edge_y)
    return row, lx, ly, edge


def _cracks(u: float, v: float) -> float:
    # Two periodic contour fields make an irregular network of dark fissures
    # that survives mipmapping because the features are large and bold.
    crack = 0.0
    for seed, center, width in ((81, 0.50, 0.020), (113, 0.42, 0.013)):
        distance = abs(_fbm(u, v, seed, 4) - center)
        crack = max(crack, 1.0 - _smoothstep(0.0, width, distance))
    return crack


def _height(u: float, v: float) -> float:
    row, lx, ly, edge = _tile(u, v)
    seam = _smoothstep(0.003, 0.022, edge)
    tile_hash = _hash(row, int((v * TILES_Y) % TILES_Y), 7)
    tilt_x = (_hash(row, 1, 11) - 0.5) * 0.10
    tilt_y = (_hash(row, 2, 13) - 0.5) * 0.10
    face = (
        0.78
        + tile_hash * 0.10
        + (lx - 0.5) * tilt_x
        + (ly - 0.5) * tilt_y
    )
    lumps = (_fbm(u, v, 3, 5) - 0.5) * 0.52
    pits = _smoothstep(0.64, 0.84, _fbm(u, v, 29, 4))
    cracks = _cracks(u, v)
    height = seam * (face + lumps - cracks * 0.26 - pits * 0.12) + (1.0 - seam) * 0.12
    return _clamp(height)


def _pixels() -> tuple[list[float], list[tuple[int, int, int]], list[float], list[float]]:
    heights = [0.0] * (SIZE * SIZE)
    for y in range(SIZE):
        v = y / SIZE
        for x in range(SIZE):
            u = x / SIZE
            heights[y * SIZE + x] = _height(u, v)

    diffuse: list[tuple[int, int, int]] = []
    roughness = [0.0] * (SIZE * SIZE)
    ao = [0.0] * (SIZE * SIZE)
    for y in range(SIZE):
        v = y / SIZE
        for x in range(SIZE):
            u = x / SIZE
            index = y * SIZE + x
            h = heights[index]
            row, lx, ly, edge = _tile(u, v)
            seam = _smoothstep(0.003, 0.024, edge)
            mottle = _fbm(u, v, 41, 5)
            mineral = _fbm(u, v, 71, 4)
            speck = _value_noise(u * 128.0, v * 128.0, 128, 89)
            cracks = _cracks(u, v)
            tile_tint = 0.86 + 0.22 * _hash(row, 3, 31)
            veins = _smoothstep(0.58, 0.80, _fbm(u, v, 97, 3))
            shade = 0.64 + 0.42 * mottle + 0.16 * (speck - 0.5) - 0.14 * veins
            stone_r = 0.62 * tile_tint * shade
            stone_g = 0.55 * tile_tint * shade
            stone_b = 0.50 * tile_tint * shade
            crack_r, crack_g, crack_b = 0.26, 0.22, 0.20
            mix_crack = _clamp(cracks * 0.85)
            r = (crack_r + (stone_r - crack_r) * (1.0 - mix_crack)) * (0.72 + 0.38 * h)
            g = (crack_g + (stone_g - crack_g) * (1.0 - mix_crack)) * (0.72 + 0.38 * h)
            b = (crack_b + (stone_b - crack_b) * (1.0 - mix_crack)) * (0.72 + 0.38 * h)
            grout_r, grout_g, grout_b = 0.24, 0.21, 0.19
            r = grout_r + (r - grout_r) * seam
            g = grout_g + (g - grout_g) * seam
            b = grout_b + (b - grout_b) * seam
            diffuse.append(
                (
                    int(round(_clamp(r) * 255)),
                    int(round(_clamp(g) * 255)),
                    int(round(_clamp(b) * 255)),
                )
            )
            roughness[index] = _clamp(
                0.94 - seam * (0.18 + 0.12 * mottle) + 0.06 * mineral + 0.08 * cracks
            )
            ao[index] = _clamp(
                0.30 + 0.70 * seam * (0.72 + 0.28 * h) * (1.0 - 0.55 * cracks)
            )
    return heights, diffuse, roughness, ao


def _normal(heights: list[float]) -> list[tuple[int, int, int]]:
    out: list[tuple[int, int, int]] = []
    strength = 9.0
    for y in range(SIZE):
        for x in range(SIZE):
            hl = heights[y * SIZE + (x - 1) % SIZE]
            hr = heights[y * SIZE + (x + 1) % SIZE]
            hu = heights[((y - 1) % SIZE) * SIZE + x]
            hd = heights[((y + 1) % SIZE) * SIZE + x]
            nx = (hl - hr) * strength
            ny = (hu - hd) * strength
            nz = 1.0
            inv = 1.0 / math.sqrt(nx * nx + ny * ny + nz * nz)
            out.append(
                (
                    int(round(_clamp(nx * inv * 0.5 + 0.5) * 255)),
                    int(round(_clamp(ny * inv * 0.5 + 0.5) * 255)),
                    int(round(_clamp(nz * inv * 0.5 + 0.5) * 255)),
                )
            )
    return out


def _png(width: int, height: int, rows: list[bytes]) -> bytes:
    def chunk(kind: bytes, data: bytes) -> bytes:
        return (
            struct.pack(">I", len(data))
            + kind
            + data
            + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
        )

    raw = b"".join(b"\x00" + row for row in rows)
    signature = b"\x89PNG\r\n\x1a\n"
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        signature
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def _rgb_rows(pixels: list[tuple[int, int, int]]) -> list[bytes]:
    return [
        bytes(channel for pixel in pixels[y * SIZE : (y + 1) * SIZE] for channel in pixel)
        for y in range(SIZE)
    ]


def _gray_rows(values: list[float]) -> list[bytes]:
    rows: list[bytes] = []
    for y in range(SIZE):
        row = bytearray()
        for value in values[y * SIZE : (y + 1) * SIZE]:
            byte = int(round(_clamp(value) * 255))
            row.extend((byte, byte, byte))
        rows.append(bytes(row))
    return rows


def main() -> int:
    out_dir = (
        Path(sys.argv[1]) if len(sys.argv) > 1 else Path("resources/point10/textures")
    )
    out_dir.mkdir(parents=True, exist_ok=True)
    heights, diffuse, roughness, ao = _pixels()
    normal = _normal(heights)

    files = {
        "stonetiles_diffuse.png": _rgb_rows(diffuse),
        "stonetiles_normal.png": _rgb_rows(normal),
        "stonetiles_height.png": _gray_rows(heights),
        "stonetiles_roughness.png": _gray_rows(roughness),
        "stonetiles_metallic.png": _gray_rows([0.0] * (SIZE * SIZE)),
        "stonetiles_ao.png": _gray_rows(ao),
    }
    for name, rows in files.items():
        path = out_dir / name
        path.write_bytes(_png(SIZE, SIZE, rows))
        print(f"wrote {path} ({path.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
