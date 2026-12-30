#!/usr/bin/env python3
"""Generate original Apache-2.0 furniture, separately from the application bundle.

Python stdlib only. GLB writing reuses the reviewed first-party example builder;
thumbnail decoding/rasterization uses the actual native Rust core. Coordinates
are glTF metres, +Y up; catalog dimensions are [width, depth, height] in mm.
No external furniture, photographs, textures or catalog data is used.
"""

import argparse
import ctypes as C
import hashlib
import importlib.util
import json
import math
import pathlib
import shutil
import struct
import sys

ROOT = pathlib.Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    "original_boxes", ROOT / "examples/welcome-home/generate.py"
)
original = importlib.util.module_from_spec(spec)
spec.loader.exec_module(original)
box = original.box
WOOD, FABRIC, LIGHT, DARK = (
    [0.64, 0.44, 0.27],
    [0.35, 0.51, 0.52],
    [0.90, 0.88, 0.81],
    [0.21, 0.24, 0.26],
)
WHITE = [0.95, 0.94, 0.92]
WARM_GLOW = [0.98, 0.91, 0.68]
BRASS = [0.76, 0.62, 0.34]
TERRACOTTA = [0.70, 0.40, 0.28]
LEAF = [0.27, 0.50, 0.31]
RUG_WARM = [0.68, 0.58, 0.48]
RUG_ACCENT = [0.46, 0.39, 0.34]
GLASS_MIRROR = [0.76, 0.84, 0.88]
METAL = [0.74, 0.76, 0.78]
COUNTER = [0.89, 0.87, 0.83]
WALNUT = [0.46, 0.31, 0.19]
CUSHION_ALT = [0.40, 0.56, 0.57]
BOOK_A = [0.66, 0.34, 0.27]
BOOK_B = [0.30, 0.44, 0.56]
BOOK_C = [0.78, 0.69, 0.50]


def cyl(x, y, z, r_bottom, r_top, height, color, segments=16):
    """Vertical frustum/cylinder/disc centered at (x, y, z) in glTF metres (+Y up)."""
    return ("cyl", [x, y, z], [r_bottom, r_top, height, segments], color)


def hcyl(x, y, z, radius, length, axis, color, segments=12):
    """Horizontal cylinder along 'x' or 'z', centered at (x, y, z)."""
    return ("hcyl", [x, y, z], [radius, length, axis, segments], color)


def bevel_box(x, y, z, w, h, d, b_xz, b_y, color):
    """Axis-aligned solid with horizontal corner chamfers (b_xz) and top/bottom edge bevels (b_y)."""
    return ("bevel_box", [x, y, z], [w, h, d, b_xz, b_y], color)


def rot_box(x, y, z, w, h, d, rx_deg, ry_deg, rz_deg, color):
    """Oriented box rotated by (rx_deg, ry_deg, rz_deg) around its center."""
    return ("rot_box", [x, y, z], [w, h, d, rx_deg, ry_deg, rz_deg], color)


def ring(x, y, z, r_major, r_tube, color, segs=12, tube_segs=4):
    """Horizontal torus ring centered at (x, y, z) in the XZ plane."""
    return ("ring", [x, y, z], [r_major, r_tube, segs, tube_segs], color)


def _tri(vertices, normals, a, b, c, n=None):
    if n is None:
        e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
        e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]]
        nx = e1[1] * e2[2] - e1[2] * e2[1]
        ny = e1[2] * e2[0] - e1[0] * e2[2]
        nz = e1[0] * e2[1] - e1[1] * e2[0]
        ln = math.sqrt(nx * nx + ny * ny + nz * nz)
        if ln < 1e-12:
            return
        n = [nx / ln, ny / ln, nz / ln]
    for v in (a, b, c):
        vertices.extend(v)
        normals.extend(n)


def _emit_part(part):
    """Emit (vertices, normals, color) for any supported procedural primitive."""
    vertices, normals = [], []
    if len(part) == 4 and isinstance(part[0], str):
        tag, center, params, color = part
        cx, cy, cz = center
        if tag == "cyl":
            rb, rt, h, segs = params
            y0, y1 = cy - h / 2, cy + h / 2
            angles = [2.0 * math.pi * i / segs for i in range(segs)]
            cos_a = [math.cos(a) for a in angles]
            sin_a = [math.sin(a) for a in angles]
            slope = (rb - rt) / max(h, 1e-6)
            n_scale = 1.0 / math.hypot(1.0, slope)
            for i in range(segs):
                j = (i + 1) % segs
                b0 = [cx + rb * cos_a[i], y0, cz + rb * sin_a[i]]
                b1 = [cx + rb * cos_a[j], y0, cz + rb * sin_a[j]]
                t0 = [cx + rt * cos_a[i], y1, cz + rt * sin_a[i]]
                t1 = [cx + rt * cos_a[j], y1, cz + rt * sin_a[j]]
                n0 = [cos_a[i] * n_scale, slope * n_scale, sin_a[i] * n_scale]
                n1 = [cos_a[j] * n_scale, slope * n_scale, sin_a[j] * n_scale]
                if rb > 1e-6:
                    for v, n in [(b0, n0), (t0, n0), (b1, n1)]:
                        vertices.extend(v)
                        normals.extend(n)
                if rt > 1e-6:
                    for v, n in [(t0, n0), (t1, n1), (b1, n1)]:
                        vertices.extend(v)
                        normals.extend(n)
                if rt > 1e-6:
                    for v in [[cx, y1, cz], t1, t0]:
                        vertices.extend(v)
                        normals.extend([0.0, 1.0, 0.0])
                if rb > 1e-6:
                    for v in [[cx, y0, cz], b0, b1]:
                        vertices.extend(v)
                        normals.extend([0.0, -1.0, 0.0])
        elif tag == "hcyl":
            r, length, axis, segs = params
            half = length / 2.0
            angles = [2.0 * math.pi * i / segs for i in range(segs)]
            cos_a = [math.cos(a) for a in angles]
            sin_a = [math.sin(a) for a in angles]

            def pt(along, u, v):
                if axis == "x":
                    return [cx + along, cy + u, cz + v]
                return [cx + u, cy + v, cz + along]

            def nrm(u, v):
                if axis == "x":
                    return [0.0, u, v]
                return [u, v, 0.0]

            end_pos = [1.0, 0.0, 0.0] if axis == "x" else [0.0, 0.0, 1.0]
            end_neg = [-end_pos[0], 0.0, -end_pos[2]]
            c_neg = pt(-half, 0.0, 0.0)
            c_pos = pt(half, 0.0, 0.0)
            for i in range(segs):
                j = (i + 1) % segs
                p0 = pt(-half, r * cos_a[i], r * sin_a[i])
                p1 = pt(-half, r * cos_a[j], r * sin_a[j])
                q0 = pt(half, r * cos_a[i], r * sin_a[i])
                q1 = pt(half, r * cos_a[j], r * sin_a[j])
                n0 = nrm(cos_a[i], sin_a[i])
                n1 = nrm(cos_a[j], sin_a[j])
                for v, n in [(p0, n0), (p1, n1), (q1, n1), (p0, n0), (q1, n1), (q0, n0)]:
                    vertices.extend(v)
                    normals.extend(n)
                _tri(vertices, normals, c_pos, q0, q1, end_pos)
                _tri(vertices, normals, c_neg, p1, p0, end_neg)
        elif tag == "bevel_box":
            w, h, d, b_xz, b_y = params
            hx, hy, hz = w / 2.0, h / 2.0, d / 2.0
            by = min(max(b_y, 0.0), hy * 0.45)
            bxz = min(max(b_xz, 0.0), hx * 0.45, hz * 0.45)

            def profile(rx, rz, chamfer):
                if chamfer > 1e-6:
                    c = min(chamfer, rx * 0.45, rz * 0.45)
                    return [
                        (-rx + c, -rz),
                        (-rx, -rz + c),
                        (-rx, rz - c),
                        (-rx + c, rz),
                        (rx - c, rz),
                        (rx, rz - c),
                        (rx, -rz + c),
                        (rx - c, -rz),
                    ]
                return [(-rx, -rz), (-rx, rz), (rx, rz), (rx, -rz)]

            if by > 1e-6:
                inset = min(by, hx * 0.4, hz * 0.4)
                rings = [
                    (cy - hy, profile(hx - inset, hz - inset, max(bxz - inset * 0.4, 0.0))),
                    (cy - hy + by, profile(hx, hz, bxz)),
                    (cy + hy - by, profile(hx, hz, bxz)),
                    (cy + hy, profile(hx - inset, hz - inset, max(bxz - inset * 0.4, 0.0))),
                ]
            else:
                p = profile(hx, hz, bxz)
                rings = [(cy - hy, p), (cy + hy, p)]

            m = len(rings[0][1])
            for k in range(len(rings) - 1):
                ya, pa = rings[k]
                yb, pb = rings[k + 1]
                for i in range(m):
                    j = (i + 1) % m
                    a0 = [cx + pa[i][0], ya, cz + pa[i][1]]
                    a1 = [cx + pa[j][0], ya, cz + pa[j][1]]
                    b0 = [cx + pb[i][0], yb, cz + pb[i][1]]
                    b1 = [cx + pb[j][0], yb, cz + pb[j][1]]
                    _tri(vertices, normals, a0, a1, b1)
                    _tri(vertices, normals, a0, b1, b0)
            y_top, p_top = rings[-1]
            c_top = [cx, y_top, cz]
            for i in range(m):
                j = (i + 1) % m
                _tri(
                    vertices,
                    normals,
                    c_top,
                    [cx + p_top[i][0], y_top, cz + p_top[i][1]],
                    [cx + p_top[j][0], y_top, cz + p_top[j][1]],
                    [0.0, 1.0, 0.0],
                )
            y_bot, p_bot = rings[0]
            c_bot = [cx, y_bot, cz]
            for i in range(m):
                j = (i + 1) % m
                _tri(
                    vertices,
                    normals,
                    c_bot,
                    [cx + p_bot[j][0], y_bot, cz + p_bot[j][1]],
                    [cx + p_bot[i][0], y_bot, cz + p_bot[i][1]],
                    [0.0, -1.0, 0.0],
                )
        elif tag == "rot_box":
            w, h, d, rx_d, ry_d, rz_d = params
            sx, cx_r = math.sin(math.radians(rx_d)), math.cos(math.radians(rx_d))
            sy, cy_r = math.sin(math.radians(ry_d)), math.cos(math.radians(ry_d))
            sz, cz_r = math.sin(math.radians(rz_d)), math.cos(math.radians(rz_d))

            def rot(v):
                x, y, z = v
                y, z = cx_r * y - sx * z, sx * y + cx_r * z
                x, z = cy_r * x + sy * z, -sy * x + cy_r * z
                x, y = cz_r * x - sz * y, sz * x + cz_r * y
                return [x, y, z]

            size = [w, h, d]
            for axis in range(3):
                a, b = (axis + 1) % 3, (axis + 2) % 3
                for sign in (-1, 1):
                    face = []
                    for u, v in [(-1, -1), (1, -1), (1, 1), (-1, 1)]:
                        lp = [0.0, 0.0, 0.0]
                        lp[axis] = sign * size[axis] / 2.0
                        lp[a] = u * size[a] / 2.0
                        lp[b] = v * size[b] / 2.0
                        rp = rot(lp)
                        face.append([cx + rp[0], cy + rp[1], cz + rp[2]])
                    ln = [0.0, 0.0, 0.0]
                    ln[axis] = float(sign)
                    rn = rot(ln)
                    order = [0, 1, 2, 0, 2, 3] if sign > 0 else [0, 2, 1, 0, 3, 2]
                    for idx in order:
                        vertices.extend(face[idx])
                        normals.extend(rn)
        elif tag == "ring":
            r_maj, r_tube, segs, tsegs = params
            for i in range(segs):
                ni = (i + 1) % segs
                a0 = 2.0 * math.pi * i / segs
                a1 = 2.0 * math.pi * ni / segs
                ca0, sa0 = math.cos(a0), math.sin(a0)
                ca1, sa1 = math.cos(a1), math.sin(a1)
                for k in range(tsegs):
                    nk = (k + 1) % tsegs
                    b0 = 2.0 * math.pi * k / tsegs
                    b1 = 2.0 * math.pi * nk / tsegs
                    cb0, sb0 = math.cos(b0), math.sin(b0)
                    cb1, sb1 = math.cos(b1), math.sin(b1)

                    def tpt(ca, sa, cb, sb):
                        rr = r_maj + r_tube * cb
                        return [cx + rr * ca, cy + r_tube * sb, cz + rr * sa]

                    def tnrm(ca, sa, cb, sb):
                        return [cb * ca, sb, cb * sa]

                    p00 = tpt(ca0, sa0, cb0, sb0)
                    p01 = tpt(ca0, sa0, cb1, sb1)
                    p10 = tpt(ca1, sa1, cb0, sb0)
                    p11 = tpt(ca1, sa1, cb1, sb1)
                    n00 = tnrm(ca0, sa0, cb0, sb0)
                    n01 = tnrm(ca0, sa0, cb1, sb1)
                    n10 = tnrm(ca1, sa1, cb0, sb0)
                    n11 = tnrm(ca1, sa1, cb1, sb1)
                    for v, n in [
                        (p00, n00),
                        (p01, n01),
                        (p11, n11),
                        (p00, n00),
                        (p11, n11),
                        (p10, n10),
                    ]:
                        vertices.extend(v)
                        normals.extend(n)
        else:
            raise ValueError(f"Unknown primitive tag: {tag}")
        return vertices, normals, color

    center, size, color = part
    for axis in range(3):
        a, b = (axis + 1) % 3, (axis + 2) % 3
        for sign in [-1, 1]:
            face = []
            for u, v in [(-1, -1), (1, -1), (1, 1), (-1, 1)]:
                p = list(center)
                p[axis] += sign * size[axis] / 2
                p[a] += u * size[a] / 2
                p[b] += v * size[b] / 2
                face.append(p)
            order = [0, 1, 2, 0, 2, 3] if sign > 0 else [0, 2, 1, 0, 3, 2]
            for idx in order:
                vertices.extend(face[idx])
                n = [0.0, 0.0, 0.0]
                n[axis] = float(sign)
                normals.extend(n)
    return vertices, normals, color


def part_bounds(part):
    if len(part) == 3 and not isinstance(part[0], str):
        c, s, _ = part
        return (
            [c[0] - s[0] / 2, c[1] - s[1] / 2, c[2] - s[2] / 2],
            [c[0] + s[0] / 2, c[1] + s[1] / 2, c[2] + s[2] / 2],
        )
    vertices, _, _ = _emit_part(part)
    return (
        [min(vertices[i::3]) for i in range(3)],
        [max(vertices[i::3]) for i in range(3)],
    )


def write_mixed_glb(name, parts, *, directory, generator):
    """Write a deterministic indexed GLB grouping parts by material color."""
    blob = bytearray()
    views, accessors, primitives, materials = [], [], [], []
    groups = []
    by_color = {}

    for part in parts:
        vertices, normals, color = _emit_part(part)
        if not vertices:
            continue
        key = tuple(color)
        if key not in by_color:
            by_color[key] = (list(color), [], [])
            groups.append(by_color[key])
        _, gv, gn = by_color[key]
        gv.extend(vertices)
        gn.extend(normals)

    for color, raw_v, raw_n in groups:
        # Deduplicate identical (position, normal) vertices per color group into
        # an indexed UNSIGNED_SHORT primitive, keeping geometry rich and < 44 KiB.
        v_map = {}
        u_pos, u_nrm, indices = [], [], []
        n_verts = len(raw_v) // 3
        for idx in range(n_verts):
            px, py, pz = raw_v[3 * idx : 3 * idx + 3]
            nx, ny, nz = raw_n[3 * idx : 3 * idx + 3]
            vkey = (
                round(px, 6),
                round(py, 6),
                round(pz, 6),
                round(nx, 4),
                round(ny, 4),
                round(nz, 4),
            )
            vi = v_map.get(vkey)
            if vi is None:
                vi = len(u_pos) // 3
                v_map[vkey] = vi
                u_pos.extend((px, py, pz))
                u_nrm.extend((nx, ny, nz))
            indices.append(vi)

        attrs = {}
        for semantic, data in [("POSITION", u_pos), ("NORMAL", u_nrm)]:
            if len(blob) % 4:
                blob.extend(b"\0" * (4 - len(blob) % 4))
            start = len(blob)
            blob.extend(struct.pack("<" + "f" * len(data), *data))
            views.append(
                {"buffer": 0, "byteOffset": start, "byteLength": len(blob) - start}
            )
            acc = {
                "bufferView": len(views) - 1,
                "componentType": 5126,
                "count": len(data) // 3,
                "type": "VEC3",
            }
            if semantic == "POSITION":
                acc["min"] = [min(data[i::3]) for i in range(3)]
                acc["max"] = [max(data[i::3]) for i in range(3)]
            accessors.append(acc)
            attrs[semantic] = len(accessors) - 1

        if len(blob) % 4:
            blob.extend(b"\0" * (4 - len(blob) % 4))
        idx_start = len(blob)
        assert len(u_pos) // 3 <= 65535, f"{name}: vertex count exceeds u16"
        blob.extend(struct.pack("<" + "H" * len(indices), *indices))
        views.append(
            {"buffer": 0, "byteOffset": idx_start, "byteLength": len(blob) - idx_start}
        )
        accessors.append(
            {
                "bufferView": len(views) - 1,
                "componentType": 5123,
                "count": len(indices),
                "type": "SCALAR",
            }
        )
        idx_accessor = len(accessors) - 1

        is_metal = color in (METAL, BRASS)
        materials.append(
            {
                "pbrMetallicRoughness": {
                    "baseColorFactor": [*color, 1],
                    "metallicFactor": 0.35 if is_metal else 0,
                    "roughnessFactor": 0.45 if is_metal else 0.85,
                }
            }
        )
        primitives.append(
            {"attributes": attrs, "indices": idx_accessor, "material": len(materials) - 1}
        )

    doc = {
        "asset": {"version": "2.0", "generator": generator},
        "buffers": [{"byteLength": len(blob)}],
        "bufferViews": views,
        "accessors": accessors,
        "materials": materials,
        "meshes": [{"primitives": primitives}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    }
    text = json.dumps(doc, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    blob.extend(b"\0" * (-len(blob) % 4))
    out = b"glTF" + struct.pack("<II", 2, 28 + len(text) + len(blob))
    out += (
        struct.pack("<II", len(text), 0x4E4F534A)
        + text
        + struct.pack("<II", len(blob), 0x004E4942)
        + blob
    )
    path = directory / f"{name}.glb"
    path.write_bytes(out)
    return path


# Optional default placement metadata for non-default realistic fixtures/decor.
LAYOUT_HINTS = {
    "pendant-ceiling-lamp": {"defaultAttachment": "ceiling", "role": "lampCeiling"},
    "flush-ceiling-lamp": {"defaultAttachment": "ceiling", "role": "lampCeiling"},
    "wall-sconce": {"defaultAttachment": "wall", "role": "lampWall", "defaultElevationMm": 1800},
    "floor-lamp": {"defaultAttachment": "floor", "role": "lampFloor"},
    "table-lamp": {"defaultAttachment": "floor", "role": "lampTable"},
    "decora-light-switch": {"defaultAttachment": "wall", "role": "switch", "defaultElevationMm": 1150},
    "us-light-switch": {"defaultAttachment": "wall", "role": "switch", "defaultElevationMm": 1150},
    "us-duplex-receptacle": {"defaultAttachment": "wall", "role": "receptacle", "defaultElevationMm": 350},
    "gfci-receptacle": {"defaultAttachment": "wall", "role": "receptacle", "defaultElevationMm": 1100},
    "eu-light-switch": {"defaultAttachment": "wall", "role": "switch", "defaultElevationMm": 1100},
    "eu-wall-receptacle": {"defaultAttachment": "wall", "role": "receptacle", "defaultElevationMm": 300},
    "wall-thermostat": {"defaultAttachment": "wall", "role": "thermostat", "defaultElevationMm": 1450},
    "baseboard-heater": {"defaultAttachment": "wall", "role": "radiator", "defaultElevationMm": 0},
    "panel-radiator": {"defaultAttachment": "wall", "role": "radiator", "defaultElevationMm": 120},
    "rectangular-area-rug": {"defaultAttachment": "floorSurface", "role": "rug"},
    "large-area-rug": {"defaultAttachment": "floorSurface", "role": "rug"},
    "round-area-rug": {"defaultAttachment": "floorSurface", "role": "rug"},
    "window-curtains": {"defaultAttachment": "wall", "role": "curtain", "defaultElevationMm": 100},
    "wall-mirror": {"defaultAttachment": "wall", "role": "decor", "defaultElevationMm": 1200},
    "framed-wall-art": {"defaultAttachment": "wall", "role": "decor", "defaultElevationMm": 1450},
    "potted-houseplant": {"defaultAttachment": "floor", "role": "decor"},
    "computer-monitor": {"defaultAttachment": "floor", "role": "decor"},
    "desktop-pc": {"defaultAttachment": "floor", "role": "furniture"},
    "office-printer": {"defaultAttachment": "floor", "role": "decor"},
    "tv-screen": {"defaultAttachment": "floor", "role": "decor"},
    "wall-tv": {"defaultAttachment": "wall", "role": "decor", "defaultElevationMm": 1100},
    "chest-freezer": {"defaultAttachment": "floor", "role": "furniture"},
    "water-heater": {"defaultAttachment": "floor", "role": "furniture"},
    "furnace": {"defaultAttachment": "floor", "role": "furniture"},
}

# Independently invented generic designs and dimensions, not branded products.
# kind, id, display name, category, width/depth/height mm, optional variation.
RECIPES = [
    ("chair", "dining-chair", "Dining chair", "Seating", 450, 500, 850),
    (
        "chair",
        "slat-back-chair",
        "Slat-back dining chair",
        "Seating",
        460,
        520,
        900,
        "slats",
    ),
    (
        "chair",
        "upholstered-chair",
        "Upholstered dining chair",
        "Seating",
        500,
        550,
        880,
        "padded",
    ),
    ("chair", "dining-armchair", "Dining armchair", "Seating", 580, 560, 900, "arms"),
    ("chair", "lounge-chair", "Lounge chair", "Seating", 780, 820, 850, "arms"),
    ("chair", "low-lounge-chair", "Low lounge chair", "Seating", 720, 800, 680, "arms"),
    ("stool", "kitchen-stool", "Kitchen stool", "Seating", 380, 380, 450),
    ("stool", "counter-stool", "Counter stool", "Seating", 400, 400, 650),
    ("chair", "bar-chair", "Bar chair", "Seating", 440, 480, 1050),
    ("bench", "two-seat-bench", "Two-seat bench", "Seating", 1100, 400, 450),
    ("bench", "three-seat-bench", "Three-seat bench", "Seating", 1600, 420, 450),
    (
        "bench",
        "entry-bench",
        "Upholstered entry bench",
        "Seating",
        1000,
        420,
        480,
        "padded",
    ),
    ("ottoman", "square-ottoman", "Square ottoman", "Seating", 600, 600, 420),
    ("ottoman", "wide-ottoman", "Wide ottoman", "Seating", 1000, 600, 420),
    ("ottoman", "floor-pouf", "Floor pouf", "Seating", 550, 550, 320),
    ("stool", "footstool", "Footstool", "Seating", 450, 350, 300, "padded"),
    ("chair", "desk-chair", "Desk chair", "Seating", 520, 550, 900, "padded"),
    ("chair", "task-armchair", "Task armchair", "Seating", 620, 600, 1000, "arms"),
    ("chair", "visitor-chair", "Visitor chair", "Seating", 520, 570, 800, "slats"),
    ("chair", "child-chair", "Child chair", "Seating", 320, 350, 600),
    ("sofa", "compact-loveseat", "Compact loveseat", "Sofas", 1400, 800, 800),
    ("sofa", "two-seat-sofa", "Two-seat sofa", "Sofas", 1700, 900, 850),
    ("sofa", "wide-two-seat-sofa", "Wide two-seat sofa", "Sofas", 1900, 950, 850),
    ("sofa", "three-seat-sofa", "Three-seat sofa", "Sofas", 2200, 900, 850),
    ("sofa", "four-seat-sofa", "Four-seat sofa", "Sofas", 2800, 950, 850),
    ("sofa", "high-back-sofa", "High-back loveseat", "Sofas", 1600, 850, 1050),
    ("sofa", "low-sofa", "Low sofa", "Sofas", 2100, 1000, 650),
    (
        "sofa",
        "left-sectional",
        "Left-chaise sectional",
        "Sofas",
        2600,
        1600,
        850,
        "left",
    ),
    (
        "sofa",
        "right-sectional",
        "Right-chaise sectional",
        "Sofas",
        2600,
        1600,
        850,
        "right",
    ),
    ("sofa", "chaise-lounge", "Chaise lounge", "Sofas", 800, 1650, 800),
    ("table", "small-dining-table", "Two-person dining table", "Tables", 800, 700, 750),
    (
        "table",
        "four-person-table",
        "Four-person dining table",
        "Tables",
        1200,
        800,
        750,
    ),
    ("table", "six-person-table", "Six-person dining table", "Tables", 1800, 900, 750),
    (
        "table",
        "eight-person-table",
        "Eight-person dining table",
        "Tables",
        2400,
        1000,
        750,
    ),
    ("table", "counter-table", "Counter-height table", "Tables", 1400, 700, 950),
    ("table", "coffee-table", "Coffee table", "Tables", 1100, 600, 420),
    ("table", "square-coffee-table", "Square coffee table", "Tables", 800, 800, 400),
    ("table", "low-coffee-table", "Low coffee table", "Tables", 1200, 650, 300),
    ("table", "side-table", "Side table", "Tables", 450, 450, 520),
    ("table", "tall-side-table", "Tall side table", "Tables", 400, 400, 650),
    ("table", "console-table", "Console table", "Tables", 1200, 350, 800),
    ("table", "narrow-console", "Narrow console table", "Tables", 900, 280, 750),
    ("table", "child-table", "Child table", "Tables", 700, 600, 500),
    ("table", "utility-table", "Utility table", "Tables", 1500, 600, 740),
    ("table", "large-work-table", "Large work table", "Tables", 2000, 900, 760),
    ("bed", "child-bed", "Child bed", "Beds", 800, 1700, 750),
    ("bed", "single-bed", "Single bed", "Beds", 950, 2100, 900),
    ("bed", "long-single-bed", "Long single bed", "Beds", 1000, 2250, 900),
    ("bed", "double-bed", "Double bed", "Beds", 1450, 2100, 950),
    ("bed", "queen-bed", "Queen bed", "Beds", 1650, 2150, 1000),
    ("bed", "king-bed", "King bed", "Beds", 1850, 2150, 1000),
    ("bed", "super-king-bed", "Super-king bed", "Beds", 2050, 2150, 1100),
    ("bed", "daybed", "Daybed", "Beds", 950, 2100, 800, "daybed"),
    ("crib", "crib", "Baby crib", "Beds", 750, 1450, 1000),
    ("bed", "bunk-bed", "Bunk bed", "Beds", 1000, 2150, 1750, "bunk"),
    ("cabinet", "single-wardrobe", "Single wardrobe", "Storage", 600, 600, 2000),
    ("cabinet", "double-wardrobe", "Double wardrobe", "Storage", 1200, 600, 2100),
    ("cabinet", "triple-wardrobe", "Triple wardrobe", "Storage", 1800, 600, 2100),
    ("cabinet", "low-wardrobe", "Low wardrobe", "Storage", 1000, 550, 1500),
    (
        "cabinet",
        "three-drawer-dresser",
        "Three-drawer dresser",
        "Storage",
        900,
        450,
        800,
        "drawers",
    ),
    ("cabinet", "wide-dresser", "Wide dresser", "Storage", 1400, 450, 850, "drawers"),
    (
        "cabinet",
        "tall-drawer-chest",
        "Tall drawer chest",
        "Storage",
        650,
        450,
        1200,
        "drawers",
    ),
    (
        "cabinet",
        "small-nightstand",
        "Small nightstand",
        "Storage",
        400,
        350,
        500,
        "drawers",
    ),
    (
        "cabinet",
        "wide-nightstand",
        "Wide nightstand",
        "Storage",
        550,
        400,
        550,
        "drawers",
    ),
    ("shelf", "two-shelf-bookcase", "Two-shelf bookcase", "Storage", 700, 300, 800),
    (
        "shelf",
        "three-shelf-bookcase",
        "Three-shelf bookcase",
        "Storage",
        800,
        300,
        1200,
    ),
    ("shelf", "tall-bookcase", "Tall bookcase", "Storage", 800, 320, 2000),
    ("shelf", "low-bookcase", "Low wide bookcase", "Storage", 1400, 300, 750),
    ("shelf", "four-cube-shelf", "Four-cube shelf", "Storage", 760, 360, 760, "cubes"),
    ("shelf", "six-cube-shelf", "Six-cube shelf", "Storage", 1100, 360, 760, "cubes"),
    ("cabinet", "compact-sideboard", "Compact sideboard", "Storage", 1200, 420, 800),
    ("cabinet", "wide-sideboard", "Wide sideboard", "Storage", 1800, 450, 850),
    ("cabinet", "shoe-cabinet", "Shoe cabinet", "Storage", 800, 250, 1000),
    ("cabinet", "compact-tv-stand", "Compact TV stand", "Storage", 1200, 400, 450),
    ("cabinet", "wide-tv-stand", "Wide TV stand", "Storage", 1800, 450, 500),
    ("desk", "compact-desk", "Compact desk", "Office", 900, 500, 740),
    ("desk", "standard-desk", "Standard desk", "Office", 1200, 600, 740),
    ("desk", "wide-desk", "Wide desk", "Office", 1600, 750, 750),
    ("desk", "left-corner-desk", "Left-return desk", "Office", 1600, 1200, 750, "left"),
    (
        "desk",
        "right-corner-desk",
        "Right-return desk",
        "Office",
        1600,
        1200,
        750,
        "right",
    ),
    ("desk", "standing-desk", "Standing desk", "Office", 1400, 700, 1100),
    (
        "cabinet",
        "filing-cabinet",
        "Filing cabinet",
        "Office",
        450,
        600,
        1050,
        "drawers",
    ),
    (
        "cabinet",
        "rolling-pedestal",
        "Under-desk pedestal",
        "Office",
        420,
        500,
        600,
        "drawers",
    ),
    ("shelf", "printer-stand", "Printer stand", "Office", 600, 500, 700),
    ("table", "meeting-table", "Meeting table", "Office", 2200, 1000, 740),
    (
        "cabinet",
        "kitchen-base-cabinet",
        "Kitchen base cabinet",
        "Kitchen and bathroom",
        600,
        600,
        900,
    ),
    (
        "cabinet",
        "kitchen-wall-cabinet",
        "Kitchen wall cabinet",
        "Kitchen and bathroom",
        800,
        350,
        700,
    ),
    (
        "cabinet",
        "pantry-cabinet",
        "Tall pantry cabinet",
        "Kitchen and bathroom",
        600,
        600,
        2100,
    ),
    (
        "sink",
        "sink-cabinet",
        "Kitchen sink cabinet",
        "Kitchen and bathroom",
        900,
        600,
        900,
    ),
    (
        "cabinet",
        "kitchen-island",
        "Kitchen island",
        "Kitchen and bathroom",
        1600,
        800,
        900,
    ),
    (
        "appliance",
        "refrigerator",
        "Refrigerator",
        "Kitchen and bathroom",
        650,
        700,
        1850,
    ),
    (
        "appliance",
        "oven",
        "Freestanding oven",
        "Kitchen and bathroom",
        600,
        600,
        900,
        "oven",
    ),
    (
        "appliance",
        "washing-machine",
        "Washing machine",
        "Kitchen and bathroom",
        600,
        600,
        850,
        "washer",
    ),
    (
        "sink",
        "bathroom-vanity",
        "Bathroom vanity",
        "Kitchen and bathroom",
        800,
        500,
        850,
    ),
    (
        "cabinet",
        "bathroom-tower",
        "Bathroom storage tower",
        "Kitchen and bathroom",
        350,
        350,
        1700,
    ),
    ("bench", "garden-bench", "Garden bench", "Outdoor", 1500, 500, 800, "back"),
    ("chair", "patio-chair", "Patio armchair", "Outdoor", 620, 650, 900, "arms"),
    ("table", "patio-table", "Patio table", "Outdoor", 1400, 800, 750),
    ("sofa", "outdoor-loveseat", "Outdoor loveseat", "Outdoor", 1500, 800, 800),
    (
        "cabinet",
        "outdoor-storage-box",
        "Outdoor storage box",
        "Outdoor",
        1200,
        550,
        600,
    ),
    # Realistic home layout starter pack (M1): lighting, electrical/HVAC, textiles/decor & bath.
    ("lamp", "pendant-ceiling-lamp", "Pendant ceiling lamp", "Lighting", 360, 360, 620, "pendant"),
    ("lamp", "flush-ceiling-lamp", "Flush ceiling dome", "Lighting", 340, 340, 110, "flush"),
    ("lamp", "wall-sconce", "Wall sconce", "Lighting", 140, 160, 260, "sconce"),
    ("lamp", "floor-lamp", "Floor lamp", "Lighting", 360, 360, 1600, "floor"),
    ("lamp", "table-lamp", "Table lamp", "Lighting", 240, 240, 420, "table"),
    ("electrical", "decora-light-switch", "Decora light switch (NA)", "Electrical and HVAC", 70, 20, 115, "switch_decora"),
    ("electrical", "us-light-switch", "Toggle light switch (NA)", "Electrical and HVAC", 70, 24, 115, "switch_us"),
    ("electrical", "us-duplex-receptacle", "Duplex receptacle (NA 15A)", "Electrical and HVAC", 70, 18, 115, "outlet_us"),
    ("electrical", "gfci-receptacle", "GFCI receptacle (NA)", "Electrical and HVAC", 70, 20, 115, "outlet_gfci"),
    ("electrical", "eu-light-switch", "Light switch (EU)", "Electrical and HVAC", 86, 22, 86, "switch_eu"),
    ("electrical", "eu-wall-receptacle", "Wall receptacle (EU)", "Electrical and HVAC", 86, 20, 86, "outlet_eu"),
    ("electrical", "wall-thermostat", "Wall thermostat", "Electrical and HVAC", 120, 28, 85, "thermostat"),
    ("radiator", "baseboard-heater", "Electric baseboard heater", "Electrical and HVAC", 1500, 90, 180, "baseboard"),
    ("radiator", "panel-radiator", "Panel radiator", "Electrical and HVAC", 1000, 100, 600),
    ("rug", "rectangular-area-rug", "Area rug (medium)", "Textiles and decor", 2000, 1400, 10, "rect"),
    ("rug", "large-area-rug", "Area rug (large)", "Textiles and decor", 2800, 2000, 10, "rect_warm"),
    ("rug", "round-area-rug", "Round area rug", "Textiles and decor", 1600, 1600, 10, "round"),
    ("curtain", "window-curtains", "Window curtains", "Textiles and decor", 1600, 110, 2200),
    ("wall_decor", "wall-mirror", "Wall mirror", "Textiles and decor", 600, 30, 900, "mirror"),
    ("wall_decor", "framed-wall-art", "Framed wall art", "Textiles and decor", 700, 32, 520, "art"),
    ("plant", "potted-houseplant", "Potted houseplant", "Textiles and decor", 380, 380, 920),
    ("bath", "toilet", "Toilet", "Kitchen and bathroom", 380, 660, 780, "toilet"),
    ("bath", "bathtub", "Bathtub", "Kitchen and bathroom", 1700, 750, 560, "tub"),
    ("na_appliance", "electric-range", "Range / stove (30 in)", "Kitchen and bathroom", 760, 680, 1180, "range"),
    ("na_appliance", "dishwasher", "Dishwasher (24 in)", "Kitchen and bathroom", 610, 610, 860, "dishwasher"),
    ("na_appliance", "microwave-oven", "Countertop microwave", "Kitchen and bathroom", 540, 410, 310, "microwave"),
    ("na_appliance", "clothes-dryer", "Clothes dryer (27 in)", "Kitchen and bathroom", 685, 760, 1060, "dryer"),
    ("na_appliance", "french-door-fridge", "French-door fridge (36 in)", "Kitchen and bathroom", 910, 820, 1780, "fridge"),
    ("na_appliance", "chest-freezer", "Chest freezer", "Kitchen and bathroom", 950, 620, 850, "chest_freezer"),
    ("na_appliance", "water-heater", "Water heater", "Electrical and HVAC", 560, 560, 1520, "water_heater"),
    ("na_appliance", "furnace", "HVAC furnace", "Electrical and HVAC", 540, 720, 1320, "furnace"),
    ("electronics", "computer-monitor", "Computer monitor", "Office", 610, 220, 450, "monitor"),
    ("electronics", "desktop-pc", "Desktop PC tower", "Office", 220, 460, 470, "tower"),
    ("electronics", "office-printer", "Office printer", "Office", 430, 390, 280, "printer"),
    ("electronics", "tv-screen", "Television (stand)", "Storage", 1240, 240, 760, "tv_stand_screen"),
    ("electronics", "wall-tv", "Wall-mounted TV", "Textiles and decor", 1240, 60, 710, "wall_tv"),
]


def geometry(recipe):
    kind, slug, _, _, wm, dm, hm, *option = recipe
    w, d, h = wm / 1000, dm / 1000, hm / 1000
    style = option[0] if option else ""
    parts = []

    def add(x, y, z, width, height, depth, color=WOOD):
        parts.append(box(x, y, z, width, height, depth, color))

    def legs(top, thick=0.055):
        for x in [-w / 2 + thick, w / 2 - thick]:
            for z in [-d / 2 + thick, d / 2 - thick]:
                add(x, top / 2, z, thick, top, thick)

    def tapered_legs(top, r_bot=0.016, r_top=0.026, inset_x=0.055, inset_z=0.055, color=WALNUT, segs=8):
        ix = min(inset_x, w * 0.25)
        iz = min(inset_z, d * 0.25)
        for sx in (-1, 1):
            for sz in (-1, 1):
                parts.append(
                    cyl(
                        sx * (w / 2 - ix),
                        top / 2,
                        sz * (d / 2 - iz),
                        r_bot,
                        r_top,
                        top,
                        color,
                        segments=segs,
                    )
                )

    def shaker_panel(cx, cy, cz, pw, ph, facing=-1, frame_col=WHITE, panel_col=LIGHT, pull=None):
        """Recessed shaker door/drawer front on -Z (facing=-1) or +Z (facing=+1)."""
        st = min(0.042, pw * 0.16, ph * 0.22)
        ft = 0.016
        # Recessed center panel
        add(cx, cy, cz - facing * 0.004, max(pw - 0.006, 0.02), max(ph - 0.006, 0.02), 0.010, panel_col)
        # Perimeter shaker rails and stiles proud of center panel
        fz = cz + facing * 0.004
        add(cx, cy + ph / 2 - st / 2, fz, pw, st, ft, frame_col)
        add(cx, cy - ph / 2 + st / 2, fz, pw, st, ft, frame_col)
        inner_h = max(ph - 2 * st, 0.01)
        add(cx - pw / 2 + st / 2, cy, fz, st, inner_h, ft, frame_col)
        add(cx + pw / 2 - st / 2, cy, fz, st, inner_h, ft, frame_col)
        if pull == "horiz":
            pl = min(pw * 0.34, 0.16)
            pz = cz + facing * 0.022
            add(cx, cy, pz, pl, 0.013, 0.012, METAL)
            for sx in (-1, 1):
                add(cx + sx * (pl * 0.36), cy, cz + facing * 0.014, 0.010, 0.010, 0.014, DARK)
        elif pull in ("left", "right"):
            px = cx + (-1 if pull == "left" else 1) * (pw / 2 - st * 0.55)
            pl = min(ph * 0.26, 0.15)
            py = cy + ph * 0.12 if ph > 0.45 else cy
            pz = cz + facing * 0.022
            add(px, py, pz, 0.013, pl, 0.012, METAL)
            for sy in (-1, 1):
                add(px, py + sy * (pl * 0.36), cz + facing * 0.014, 0.010, 0.010, 0.014, DARK)
        elif pull in ("bottom-left", "bottom-right"):
            px = cx + (-1 if pull == "bottom-left" else 1) * (pw / 2 - st * 0.55)
            pl = min(ph * 0.22, 0.12)
            py = cy - ph / 2 + st + pl * 0.45
            pz = cz + facing * 0.022
            add(px, py, pz, 0.013, pl, 0.012, METAL)
            for sy in (-1, 1):
                add(px, py + sy * (pl * 0.36), cz + facing * 0.014, 0.010, 0.010, 0.014, DARK)

    if kind == "table":
        if slug in ("side-table", "tall-side-table"):
            # Round chamfered side/coffee table with lower round shelf & tapered legs.
            r = w / 2.0
            parts.append(cyl(0, h - 0.014, 0, r, r - 0.008, 0.028, WOOD, segments=16))
            parts.append(cyl(0, h - 0.032, 0, r - 0.022, r, 0.008, WOOD, segments=16))
            parts.append(cyl(0, h * 0.28, 0, r * 0.72, r * 0.72, 0.018, WALNUT, segments=16))
            leg_h = h - 0.036
            ring_r = r * 0.68
            for k in range(4):
                ang = math.pi / 4 + k * math.pi / 2
                parts.append(
                    cyl(
                        ring_r * math.cos(ang),
                        leg_h / 2,
                        ring_r * math.sin(ang),
                        0.012,
                        0.020,
                        leg_h,
                        WALNUT,
                        segments=8,
                    )
                )
        elif slug in ("coffee-table", "square-coffee-table", "low-coffee-table"):
            # Chamfered coffee table with recessed apron, lower shelf & slender tapered legs.
            top_h = 0.038
            parts.append(bevel_box(0, h - top_h / 2, 0, w, top_h, d, 0.018, 0.009, WOOD))
            apron_h = min(0.042, h * 0.14)
            add(0, h - top_h - apron_h / 2, 0, w - 0.10, apron_h, d - 0.10, WALNUT)
            shelf_y = max(0.08, h * 0.28)
            parts.append(
                bevel_box(0, shelf_y, 0, w - 0.09, 0.020, d - 0.09, 0.010, 0.004, WOOD)
            )
            tapered_legs(h - top_h, r_bot=0.014, r_top=0.023, inset_x=0.055, inset_z=0.055)
        else:
            # Dining / meeting / counter / work tables: chamfered top, apron frame, tapered legs.
            top_h = 0.042
            parts.append(bevel_box(0, h - top_h / 2, 0, w, top_h, d, 0.016, 0.010, WOOD))
            apron_h = 0.058
            ay = h - top_h - apron_h / 2
            inset = min(0.055, w * 0.12, d * 0.12)
            rail_t = 0.026
            for sz in (-1, 1):
                add(0, ay, sz * (d / 2 - inset), w - 2 * inset, apron_h, rail_t, WALNUT)
            for sx in (-1, 1):
                add(sx * (w / 2 - inset), ay, 0, rail_t, apron_h, d - 2 * inset, WALNUT)
            tapered_legs(h - top_h, r_bot=0.018, r_top=0.032, inset_x=inset, inset_z=inset)
    elif kind == "stool":
        if style == "padded":
            # Upholstered footstool with bevelled cushion & short tapered legs.
            leg_h = h * 0.42
            tapered_legs(leg_h, r_bot=0.014, r_top=0.022, inset_x=0.045, inset_z=0.045)
            parts.append(
                bevel_box(0, (h + leg_h) / 2, 0, w, h - leg_h, d, 0.020, 0.018, FABRIC)
            )
        else:
            # Kitchen / counter bar stool: round chamfered seat, tapered legs, metallic footrest ring.
            r = w / 2.0
            seat_h = 0.048
            parts.append(cyl(0, h - 0.016, 0, r, r - 0.012, 0.032, WOOD, segments=16))
            parts.append(cyl(0, h - 0.040, 0, r - 0.026, r, 0.016, WALNUT, segments=16))
            leg_h = h - seat_h
            ring_r = r * 0.68
            for k in range(4):
                ang = math.pi / 4 + k * math.pi / 2
                parts.append(
                    cyl(
                        ring_r * math.cos(ang),
                        leg_h / 2,
                        ring_r * math.sin(ang),
                        0.013,
                        0.020,
                        leg_h,
                        WALNUT,
                        segments=8,
                    )
                )
            parts.append(ring(0, h * 0.34, 0, ring_r, 0.010, METAL, segs=12, tube_segs=4))
    elif kind in ["desk", "bench"]:
        seat = h * 0.55 if style == "back" else h
        add(0, seat - 0.025, 0, w, 0.05, d, FABRIC if style == "padded" else WOOD)
        legs(seat - 0.05)
        if style == "back":
            add(0, (seat + h) / 2, d / 2 - 0.025, w, h - seat, 0.05)
        if kind == "desk":
            if style in ["left", "right"]:
                # Cut-out worktop: two rectangles rather than a solid footprint.
                parts[0] = box(0, h - 0.025, d / 2 - 0.25, w, 0.05, 0.5, WOOD)
                add(
                    (-1 if style == "left" else 1) * (w / 2 - 0.25),
                    h - 0.025,
                    -0.25,
                    0.5,
                    0.05,
                    d - 0.5,
                )
            else:
                add(w * 0.3, h * 0.43, 0, w * 0.23, h * 0.65, d * 0.8, LIGHT)
    elif kind == "chair":
        seat = h * 0.51 if h < 1 else h * 0.70
        if style == "arms":
            # Sculpted accent armchair / lounge chair: tapered legs, bevelled cushion,
            # reclined wrap backrest, and rounded armrests.
            leg_h = max(0.14, seat - 0.13)
            tapered_legs(leg_h, r_bot=0.015, r_top=0.025, inset_x=0.065, inset_z=0.065)
            # Base wood frame rail
            add(0, leg_h + 0.022, 0, w * 0.86, 0.044, d * 0.86, WALNUT)
            # Plush bevelled seat cushion
            cush_h = max(0.09, seat - leg_h - 0.03)
            arm_w = min(0.085, w * 0.13)
            inner_w = max(w - 2 * arm_w, w * 0.62)
            parts.append(
                bevel_box(
                    0,
                    leg_h + 0.03 + cush_h / 2,
                    -d * 0.04,
                    inner_w,
                    cush_h,
                    d * 0.82,
                    0.022,
                    0.020,
                    CUSHION_ALT,
                )
            )
            # Sculpted angled backrest + subtle side wings
            back_h = max(0.24, h - seat + 0.06)
            back_y = seat - 0.04 + back_h / 2
            parts.append(
                rot_box(
                    0,
                    back_y,
                    d / 2 - 0.085,
                    inner_w * 0.88,
                    back_h * 0.96,
                    0.085,
                    -10.0,
                    0.0,
                    0.0,
                    FABRIC,
                )
            )
            for sx in (-1, 1):
                parts.append(
                    rot_box(
                        sx * (inner_w * 0.44),
                        back_y - 0.02,
                        d / 2 - 0.125,
                        0.085,
                        back_h * 0.84,
                        0.12,
                        -8.0,
                        sx * 22.0,
                        0.0,
                        FABRIC,
                    )
                )
            # Rounded armrests flush with ±w/2
            arm_top = seat + (h - seat) * 0.46
            arm_r = arm_w / 2.0
            arm_body_h = max(0.06, arm_top - arm_r - (leg_h + 0.03))
            arm_d = d * 0.86
            for sx in (-1, 1):
                ax = sx * (w / 2 - arm_r)
                add(ax, leg_h + 0.03 + arm_body_h / 2, 0.0, arm_w, arm_body_h, arm_d, FABRIC)
                parts.append(
                    hcyl(ax, arm_top - arm_r, 0.0, arm_r, arm_d, "z", FABRIC, segments=12)
                )
        elif slug == "bar-chair":
            # Tall bar chair with tapered legs, footrest rails, bevelled seat & backrest.
            tapered_legs(seat - 0.06, r_bot=0.014, r_top=0.022, inset_x=0.045, inset_z=0.045)
            fy = seat * 0.38
            ix, iz = w / 2 - 0.045, d / 2 - 0.045
            for sz in (-1, 1):
                parts.append(hcyl(0, fy, sz * iz, 0.009, w - 0.09, "x", METAL, segments=8))
            for sx in (-1, 1):
                parts.append(hcyl(sx * ix, fy, 0, 0.009, d - 0.09, "z", METAL, segments=8))
            parts.append(bevel_box(0, seat - 0.035, 0, w, 0.07, d, 0.018, 0.014, FABRIC))
            parts.append(
                bevel_box(0, (seat + h) / 2, d / 2 - 0.035, w * 0.94, h - seat, 0.06, 0.015, 0.012, WOOD)
            )
        else:
            tapered_legs(seat - 0.08, r_bot=0.014, r_top=0.022, inset_x=0.045, inset_z=0.045)
            parts.append(bevel_box(0, seat - 0.042, 0, w, 0.084, d, 0.016, 0.014, FABRIC))
            if style == "slats":
                for x in [-w * 0.4, 0, w * 0.4]:
                    add(x, (seat + h) / 2, d / 2 - 0.025, 0.05, h - seat, 0.045)
                add(0, h - 0.035, d / 2 - 0.025, w, 0.065, 0.05)
            else:
                parts.append(
                    bevel_box(
                        0,
                        (seat + h) / 2,
                        d / 2 - 0.035,
                        w,
                        h - seat,
                        0.068,
                        0.014,
                        0.012,
                        FABRIC if style == "padded" else WOOD,
                    )
                )
    elif kind == "sofa":
        # Architectural sofa: subtle tapered wood legs, recessed plinth, rounded armrests,
        # distinct bevelled seat & back cushions with shadow gaps.
        seat = min(0.44, h * 0.56)
        leg_h = 0.08 if h < 0.72 else 0.12
        base_h = 0.11
        base_top = leg_h + base_h
        cush_h = max(0.11, seat - base_top)
        arm_w = min(0.13, w * 0.14)
        arm_r = arm_w / 2.0
        arm_h = min(seat + 0.22, h * 0.74)
        back_t = 0.13
        main_d = min(d, 0.95) if style in ("left", "right") else d
        main_z_center = d / 2 - main_d / 2

        # Tapered wood legs at outer corners
        tapered_legs(leg_h, r_bot=0.017, r_top=0.027, inset_x=0.075, inset_z=0.075)
        # Recessed under-frame rail
        add(0, leg_h + base_h / 2, main_z_center, w - 0.08, base_h, main_d - 0.08, DARK)

        # Rounded armrests (solid lower body + horizontal cylindrical cap)
        arm_body_h = max(0.08, arm_h - arm_r - leg_h)
        for sx in (-1, 1):
            ax = sx * (w / 2 - arm_r)
            add(ax, leg_h + arm_body_h / 2, main_z_center, arm_w, arm_body_h, main_d, FABRIC)
            parts.append(
                hcyl(ax, arm_h - arm_r, main_z_center, arm_r, main_d, "z", FABRIC, segments=12)
            )

        # Upholstered back shell
        shell_h = max(0.18, h - leg_h - 0.05)
        add(0, leg_h + shell_h / 2, d / 2 - back_t / 2, w - 0.02, shell_h, back_t, FABRIC)

        # Separated bevelled seat cushions
        inner_w = max(w - 2 * arm_w, 0.4)
        n_cush = 1 if inner_w < 0.85 else (2 if inner_w < 1.55 else (3 if inner_w < 2.25 else 4))
        gap = 0.016
        cw = (inner_w - gap * (n_cush + 1)) / n_cush
        seat_d = main_d - back_t - 0.02
        seat_z = d / 2 - back_t - seat_d / 2 - 0.01
        for i in range(n_cush):
            cx = -inner_w / 2 + gap + cw / 2 + i * (cw + gap)
            parts.append(
                bevel_box(cx, base_top + cush_h / 2, seat_z, cw, cush_h, seat_d, 0.0, 0.022, CUSHION_ALT)
            )

        # Separated bevelled back cushions reaching full height h
        bc_h = max(0.18, h - seat)
        bc_d = min(0.18, main_d * 0.22)
        bc_z = d / 2 - back_t - bc_d / 2 + 0.01
        for i in range(n_cush):
            cx = -inner_w / 2 + gap + cw / 2 + i * (cw + gap)
            parts.append(
                bevel_box(cx, seat + bc_h / 2, bc_z, cw * 0.98, bc_h, bc_d, 0.0, 0.024, CUSHION_ALT)
            )

        # Chaise extension for left/right sectionals
        if style in ("left", "right"):
            side = -1 if style == "left" else 1
            chaise_w = min(0.82, w * 0.34)
            chaise_d = d - main_d
            chaise_x = side * (w / 2 - chaise_w / 2)
            chaise_z = -d / 2 + chaise_d / 2
            add(chaise_x, leg_h + base_h / 2, chaise_z, chaise_w - 0.04, base_h, chaise_d - 0.04, DARK)
            parts.append(
                bevel_box(
                    chaise_x,
                    base_top + cush_h / 2,
                    chaise_z,
                    chaise_w,
                    cush_h,
                    chaise_d,
                    0.0,
                    0.022,
                    CUSHION_ALT,
                )
            )
    elif kind == "ottoman":
        leg_h = 0.06
        tapered_legs(leg_h, r_bot=0.016, r_top=0.024, inset_x=0.06, inset_z=0.06)
        parts.append(
            bevel_box(0, (h + leg_h) / 2, 0, w, h - leg_h, d, 0.024, 0.022, FABRIC)
        )
    elif kind in ["bed", "crib"]:
        if kind == "crib":
            add(0, 0.28, 0, w, 0.12, d, LIGHT)
            for x in [-w / 2 + 0.025, w / 2 - 0.025]:
                for i in range(9):
                    add(x, 0.55, -d / 2 + 0.03 + (d - 0.06) * i / 8, 0.035, 0.9, 0.035)
                add(x, h - 0.025, 0, 0.05, 0.05, d)
            for z in [-d / 2 + 0.03, d / 2 - 0.03]:
                add(0, h / 2, z, w, h, 0.06)
        else:
            for y in [0.35, 1.35] if style == "bunk" else [0.35]:
                add(0, y - 0.15, 0, w, 0.15, d)
                add(0, y, 0, w - 0.08, 0.15, d - 0.12, LIGHT)
                add(0, y + 0.09, -d * 0.15, w - 0.09, 0.03, d * 0.55, FABRIC)
                add(0, y + 0.12, d * 0.32, w * 0.72, 0.09, d * 0.18, LIGHT)
            add(0, h / 2, d / 2 - 0.035, w, h, 0.07)
            if style in ["bunk", "daybed"]:
                add(-w / 2 + 0.025, h / 2, 0, 0.05, h, d)
                add(w / 2 - 0.025, h / 2, 0, 0.05, h, d)
    elif slug == "kitchen-island":
        # Architectural kitchen island: chamfered overhang countertop, shaker doors & drawers,
        # recessed plinth toe-kick, and paneled seating back.
        plinth_h = 0.095
        top_h = 0.048
        body_d = d * 0.72
        body_z = -d / 2 + body_d / 2 + 0.036  # overhang extends toward +Z seating side
        add(0, plinth_h / 2, body_z, w - 0.08, plinth_h, body_d - 0.07, DARK)
        body_h = h - plinth_h - top_h
        add(0, plinth_h + body_h / 2, body_z, w - 0.03, body_h, body_d, WHITE)
        # Chamfered overhanging countertop
        parts.append(bevel_box(0, h - top_h / 2, 0, w, top_h, d, 0.014, 0.008, COUNTER))
        # Three shaker bays on working front (-Z)
        bays = 3
        bay_w = (w - 0.07) / bays
        drawer_h = 0.16
        door_h = body_h - drawer_h - 0.024
        front_z = body_z - body_d / 2 - 0.006
        back_z = body_z + body_d / 2 + 0.006
        for i in range(bays):
            bx = -(w - 0.07) / 2 + bay_w / 2 + i * bay_w
            # Sleek bevelled drawer front + bar pull
            add(bx, h - top_h - drawer_h / 2 - 0.008, front_z, bay_w - 0.010, drawer_h - 0.008, 0.016, WHITE)
            add(bx, h - top_h - drawer_h / 2 - 0.008, front_z - 0.014, min(bay_w * 0.34, 0.15), 0.013, 0.012, METAL)
            shaker_panel(
                bx,
                plinth_h + door_h / 2 + 0.008,
                front_z,
                bay_w - 0.010,
                door_h - 0.008,
                facing=-1,
                pull="right" if i == 0 else "left",
            )
        # Clean wide paneled wainscot trim on seating back (+Z)
        shaker_panel(
            0,
            plinth_h + body_h / 2,
            back_z,
            w - 0.08,
            body_h - 0.024,
            facing=1,
            pull=None,
        )
    elif slug in ("kitchen-base-cabinet", "sink-cabinet"):
        # Kitchen base / sink cabinet: recessed plinth, overhanging countertop, shaker doors & pulls.
        plinth_h = 0.095
        top_h = 0.042
        body_d = d - 0.036
        body_z = 0.018
        body_h = h - plinth_h - top_h
        add(0, plinth_h / 2, body_z + 0.02, w - 0.03, plinth_h, body_d - 0.05, DARK)
        add(0, plinth_h + body_h / 2, body_z, w, body_h, body_d, WHITE)
        parts.append(bevel_box(0, h - top_h / 2, 0, w, top_h, d, 0.010, 0.007, COUNTER))
        front_z = body_z - body_d / 2 - 0.006
        if slug == "kitchen-base-cabinet":
            drawer_h = 0.165
            door_h = body_h - drawer_h - 0.022
            shaker_panel(
                0,
                h - top_h - drawer_h / 2 - 0.008,
                front_z,
                w - 0.018,
                drawer_h - 0.008,
                facing=-1,
                pull="horiz",
            )
            shaker_panel(
                0,
                plinth_h + door_h / 2 + 0.008,
                front_z,
                w - 0.018,
                door_h - 0.008,
                facing=-1,
                pull="right",
            )
        else:
            # Sink cabinet: twin shaker doors, top apron, recessed basin & gooseneck faucet.
            apron_h = 0.14
            door_h = body_h - apron_h - 0.022
            shaker_panel(
                0,
                h - top_h - apron_h / 2 - 0.008,
                front_z,
                w - 0.018,
                apron_h - 0.008,
                facing=-1,
                pull=None,
            )
            dw = (w - 0.024) / 2
            for sx, side in [(-1, "right"), (1, "left")]:
                shaker_panel(
                    sx * (dw / 2 + 0.004),
                    plinth_h + door_h / 2 + 0.008,
                    front_z,
                    dw - 0.006,
                    door_h - 0.008,
                    facing=-1,
                    pull=side,
                )
            # Basin rim & recessed sink interior flush at countertop height
            add(0, h - 0.006, -0.02, w * 0.62, 0.012, d * 0.56, METAL)
            add(0, h - 0.012, -0.02, w * 0.54, 0.010, d * 0.46, DARK)
            # Low-profile brushed-metal faucet kept within height h
            parts.append(cyl(0, h - 0.010, d * 0.32, 0.014, 0.012, 0.020, METAL, segments=8))
    elif slug == "kitchen-wall-cabinet":
        # Upper kitchen wall cabinet: crown trim lip + twin recessed shaker doors with bottom pulls.
        crown_h = 0.026
        body_h = h - crown_h
        add(0, body_h / 2, 0.008, w, body_h, d - 0.020, WHITE)
        parts.append(bevel_box(0, h - crown_h / 2, 0, w, crown_h, d, 0.008, 0.006, LIGHT))
        front_z = -d / 2 + 0.014
        dw = (w - 0.022) / 2
        for sx, pull in [(-1, "bottom-right"), (1, "bottom-left")]:
            shaker_panel(
                sx * (dw / 2 + 0.004),
                body_h / 2,
                front_z,
                dw - 0.006,
                body_h - 0.016,
                facing=-1,
                pull=pull,
            )
    elif slug == "pantry-cabinet":
        # Tall pantry cabinet with recessed plinth and upper/lower shaker doors.
        plinth_h = 0.095
        body_h = h - plinth_h
        add(0, plinth_h / 2, 0.02, w - 0.03, plinth_h, d - 0.06, DARK)
        add(0, plinth_h + body_h / 2, 0.008, w, body_h, d - 0.024, WHITE)
        front_z = -d / 2 + 0.014
        lower_h = body_h * 0.42
        upper_h = body_h - lower_h - 0.018
        shaker_panel(0, plinth_h + lower_h / 2 + 0.004, front_z, w - 0.018, lower_h - 0.008, facing=-1, pull="right")
        shaker_panel(0, plinth_h + lower_h + 0.014 + upper_h / 2, front_z, w - 0.018, upper_h - 0.008, facing=-1, pull="bottom-right")
    elif slug == "refrigerator":
        # Counter-depth top-fridge / bottom-freezer refrigerator with plinth, bevelled doors & metal handles.
        plinth_h = 0.065
        add(0, plinth_h / 2, 0.02, w - 0.05, plinth_h, d - 0.08, DARK)
        body_d = d - 0.065
        body_z = 0.032
        add(0, plinth_h + (h - plinth_h) / 2, body_z, w, h - plinth_h, body_d, LIGHT)
        # Split reveal shadow seam between fridge & freezer
        split_y = h * 0.35
        door_z = body_z - body_d / 2 - 0.016
        # Freezer bottom door
        fz_h = split_y - plinth_h - 0.014
        parts.append(
            bevel_box(0, plinth_h + fz_h / 2 + 0.004, door_z, w - 0.008, fz_h, 0.032, 0.008, 0.008, WHITE)
        )
        # Fridge upper door
        fr_h = h - split_y - 0.014
        parts.append(
            bevel_box(0, split_y + fr_h / 2 + 0.006, door_z, w - 0.008, fr_h, 0.032, 0.008, 0.008, WHITE)
        )
        # Vertical brushed-metal cylindrical handles with standoffs on left edge
        hx = -w / 2 + 0.055
        hz = -d / 2 + 0.011
        for hy, hl in [(split_y + fr_h * 0.40, fr_h * 0.42), (plinth_h + fz_h * 0.52, fz_h * 0.56)]:
            parts.append(cyl(hx, hy, hz, 0.010, 0.010, hl, METAL, segments=8))
            for sy in (-1, 1):
                add(hx, hy + sy * (hl * 0.38), door_z - 0.020, 0.012, 0.012, 0.022, DARK)
    elif kind == "shelf" and style != "cubes":
        # Architectural bookcase: recessed plinth, side stiles, cornice cap, distinct shelves,
        # solid back, and tasteful book & divider accents.
        t = min(0.028, w * 0.05, d * 0.09)
        plinth_h = 0.068
        crown_h = 0.026
        add(0, plinth_h / 2, 0.012, w - 0.02, plinth_h, d - 0.032, WALNUT)
        # Back panel
        add(0, plinth_h + (h - plinth_h - crown_h) / 2, d / 2 - 0.009, w - t, h - plinth_h - crown_h, 0.018, LIGHT)
        # Side stiles
        for sx in (-1, 1):
            add(sx * (w / 2 - t / 2), (plinth_h + h - crown_h) / 2, 0, t, h - plinth_h - crown_h, d - 0.008, WOOD)
        # Top chamfered cornice cap
        parts.append(bevel_box(0, h - crown_h / 2, 0, w, crown_h, d, 0.008, 0.006, WOOD))
        # Bottom shelf & interior shelves
        inner_h = h - plinth_h - crown_h
        n = max(2, round(inner_h / 0.34))
        add(0, plinth_h + t / 2, 0, w - 2 * t, t, d - 0.014, WOOD)
        book_colors = [BOOK_A, BOOK_B, BOOK_C, DARK, TERRACOTTA, FABRIC]
        for i in range(1, n):
            sy = plinth_h + inner_h * i / n
            add(0, sy, 0, w - 2 * t, t, d - 0.014, WOOD)
        # Subtle book clusters & divider accents on each shelf bay
        inner_w = w - 2 * t - 0.03
        bay_h = inner_h / n - t
        for i in range(n):
            floor_y = plinth_h + inner_h * i / n + (t if i == 0 else t / 2)
            # Place a neat cluster of 3 upright books on alternating left/right side
            side = -1 if i % 2 == 0 else 1
            start_x = side * (inner_w * 0.36)
            for k in range(3):
                bh = min(bay_h * (0.72 - 0.08 * ((i + k) % 3)), 0.24)
                bw = 0.028
                bx = start_x - side * (k * 0.032)
                bc = book_colors[(i * 3 + k) % len(book_colors)]
                add(bx, floor_y + bh / 2, 0.01, bw, bh, min(d * 0.62, 0.19), bc)
            # Subtle leaned book next to cluster
            lean_h = min(bay_h * 0.64, 0.21)
            lean_x = start_x - side * 0.115
            parts.append(
                rot_box(
                    lean_x,
                    floor_y + lean_h * 0.48,
                    0.01,
                    0.024,
                    lean_h,
                    min(d * 0.58, 0.18),
                    0.0,
                    0.0,
                    side * 14.0,
                    book_colors[(i + 4) % len(book_colors)],
                )
            )
            # Subtle vertical divider on wide bookcases
            if w >= 1.1:
                add(0, floor_y + bay_h / 2, 0.0, 0.018, bay_h, d - 0.03, WALNUT)
    elif kind in ["shelf", "cabinet", "sink", "appliance"]:
        # Open cube shelves, wardrobes, dressers, vanities and freestanding appliances. Front faces point -Z.
        t = min(0.035, w * 0.08, d * 0.08)
        add(0, h / 2, d / 2 - t / 2, w, h, t, LIGHT)
        for x in [-w / 2 + t / 2, w / 2 - t / 2]:
            add(x, h / 2, 0, t, h, d)
        for y in [t / 2, h - t / 2]:
            add(0, y, 0, w, t, d)
        if kind == "shelf":
            n = max(1, round(h / 0.4))
            for i in range(1, n):
                add(0, h * i / n, 0, w, t, d)
            if style == "cubes":
                for i in range(1, round(w / 0.38)):
                    add(-w / 2 + w * i / round(w / 0.38), h / 2, 0, t, h, d)
        else:
            n = max(1, round(h / 0.28)) if style == "drawers" else 2
            for i in range(n):
                y = (i + 0.5) * h / n
                add(0, y, -d / 2 + t / 2, w - 0.012, h / n - 0.012, t, LIGHT)
                add(w * 0.23, y, -d / 2, w * 0.13, 0.025, 0.025, DARK)
            if kind == "sink":
                add(0, h - 0.045, 0, w * 0.65, 0.02, d * 0.60, DARK)
                add(0, h - 0.055, 0, w * 0.5, 0.02, d * 0.42, LIGHT)
            if kind == "appliance" and style in ["oven", "washer"]:
                add(0, h * 0.43, -d / 2 - 0.001, w * 0.72, h * 0.53, 0.012, DARK)
    elif kind == "lamp":
        if style == "pendant":
            parts.append(cyl(0, h - 0.015, 0, 0.055, 0.055, 0.03, DARK))
            parts.append(cyl(0, h * 0.62, 0, 0.008, 0.008, h * 0.72, DARK))
            parts.append(cyl(0, 0.14, 0, w / 2, w * 0.18, 0.24, LIGHT))
            parts.append(cyl(0, 0.04, 0, 0.042, 0.042, 0.08, WARM_GLOW))
        elif style == "flush":
            parts.append(cyl(0, h - 0.015, 0, w / 2, w / 2, 0.03, BRASS))
            parts.append(cyl(0, (h - 0.03) / 2, 0, w * 0.42, w * 0.48, h - 0.03, WARM_GLOW))
        elif style == "sconce":
            # Backplate on +Z (against wall), arm & shade projecting toward -Z (into room)
            add(0, h * 0.45, d / 2 - 0.012, w * 0.72, h * 0.52, 0.024, BRASS)
            add(0, h * 0.45, 0.01, 0.024, 0.024, d * 0.55, BRASS)
            parts.append(cyl(0, h * 0.65, -d / 2 + w * 0.42, w * 0.42, w * 0.34, h * 0.68, WARM_GLOW))
        elif style == "floor":
            # Weighted two-tier circular base, slender brass stem with collar, flared drum/cone shade.
            parts.append(cyl(0, 0.012, 0, w * 0.42, w * 0.39, 0.024, DARK, segments=12))
            parts.append(cyl(0, 0.034, 0, w * 0.20, w * 0.11, 0.020, BRASS, segments=12))
            stem_h = h - 0.24
            parts.append(cyl(0, 0.04 + stem_h / 2, 0, 0.012, 0.010, stem_h, BRASS, segments=8))
            parts.append(cyl(0, h * 0.48, 0, 0.018, 0.018, 0.020, DARK, segments=8))
            parts.append(cyl(0, h - 0.22, 0, 0.022, 0.016, 0.055, BRASS, segments=8))
            shade_h = 0.34
            shade_y = h - shade_h / 2
            parts.append(cyl(0, shade_y, 0, w / 2, w * 0.35, shade_h, WARM_GLOW, segments=16))
            parts.append(cyl(0, h - 0.005, 0, w * 0.355, w * 0.35, 0.010, BRASS, segments=16))
            parts.append(cyl(0, h - shade_h + 0.005, 0, w / 2, w * 0.495, 0.010, BRASS, segments=16))
        else:  # table lamp
            parts.append(cyl(0, h * 0.24, 0, w * 0.28, w * 0.22, h * 0.48, TERRACOTTA))
            parts.append(cyl(0, h * 0.72, 0, w / 2, w * 0.38, h * 0.54, WARM_GLOW))
    elif kind == "electrical":
        # Wallplate on +Z (flush to wall), face/rocker/sockets toward -Z (into room)
        add(0, h / 2, d / 2 - 0.005, w, h, 0.01, WHITE)
        if style == "switch_eu":
            add(0, h / 2, -d / 2 + 0.006, w * 0.62, h * 0.62, 0.012, LIGHT)
        elif style == "switch_decora":
            add(0, h / 2, -d / 2 + 0.005, w * 0.48, h * 0.62, 0.010, LIGHT)
        elif style == "switch_us":
            add(0, h / 2, -d / 2 + 0.007, w * 0.18, h * 0.24, 0.014, LIGHT)
        elif style == "outlet_eu":
            add(0, h / 2, d / 2 - 0.012, w * 0.66, h * 0.66, 0.008, LIGHT)
            add(-w * 0.14, h / 2, -d / 2 + 0.004, 0.008, 0.008, 0.008, DARK)
            add(w * 0.14, h / 2, -d / 2 + 0.004, 0.008, 0.008, 0.008, DARK)
        elif style == "outlet_us":
            for dy in [-h * 0.2, h * 0.2]:
                add(0, h / 2 + dy, -d / 2 + 0.004, w * 0.48, h * 0.26, 0.008, DARK)
        elif style == "outlet_gfci":
            for dy in [-h * 0.24, h * 0.24]:
                add(0, h / 2 + dy, -d / 2 + 0.004, w * 0.46, h * 0.20, 0.008, DARK)
            add(-w * 0.11, h / 2, -d / 2 + 0.005, w * 0.16, h * 0.08, 0.010, LIGHT)
            add(w * 0.11, h / 2, -d / 2 + 0.005, w * 0.16, h * 0.08, 0.010, TERRACOTTA)
        else:  # thermostat
            add(0, h / 2, 0, w * 0.94, h * 0.92, d * 0.78, WHITE)
            add(0, h * 0.56, -d / 2 + 0.003, w * 0.64, h * 0.44, 0.006, DARK)
    elif kind == "radiator":
        if style == "baseboard":
            add(0, h / 2, 0, w, h, d, WHITE)
            add(0, h * 0.72, -d / 2 + 0.005, w * 0.94, h * 0.22, 0.01, DARK)
        else:
            # Panel radiator: wall brackets on +Z, ribbed body and top grille toward -Z
            add(0, h / 2, d * 0.15, w * 0.94, h * 0.94, d * 0.62, WHITE)
            ribs = max(6, round(w / 0.07))
            for i in range(ribs):
                rx = -w * 0.46 + (w * 0.92) * i / max(ribs - 1, 1)
                add(rx, h / 2, -d * 0.26, 0.022, h * 0.96, d * 0.46, LIGHT)
            add(0, h - 0.015, 0, w, 0.03, d, WHITE)
            add(w / 2 - 0.025, 0.08, -d * 0.1, 0.05, 0.05, 0.05, BRASS)
    elif kind == "rug":
        if style == "round":
            parts.append(cyl(0, h / 2, 0, w / 2, w / 2, h, RUG_WARM))
            parts.append(cyl(0, h * 0.7, 0, w * 0.36, w * 0.36, h * 0.6, RUG_ACCENT))
        else:
            col = RUG_WARM if style == "rect_warm" else FABRIC
            add(0, h / 2, 0, w, h, d, col)
            add(0, h * 0.75, 0, w * 0.86, h * 0.5, d * 0.84, LIGHT)
    elif kind == "curtain":
        # Rod across top, left & right gathered drapery panels
        add(0, h - 0.02, 0, w, 0.03, 0.03, DARK)
        for side in [-1, 1]:
            px = side * (w * 0.38)
            add(px, (h - 0.04) / 2, 0, w * 0.22, h - 0.04, d, FABRIC)
            add(px - side * 0.05, (h - 0.04) / 2, -d * 0.18, w * 0.07, h - 0.04, d * 0.64, LIGHT)
    elif kind == "wall_decor":
        add(0, h / 2, d * 0.15, w, h, d * 0.7, WOOD if style == "art" else DARK)
        inner = GLASS_MIRROR if style == "mirror" else FABRIC
        add(0, h / 2, -d * 0.25, w - 0.08, h - 0.08, d * 0.48, inner)
    elif kind == "plant":
        parts.append(cyl(0, h * 0.17, 0, w * 0.26, w * 0.36, h * 0.34, TERRACOTTA))
        parts.append(cyl(0, h * 0.42, 0, 0.025, 0.02, h * 0.26, WOOD))
        parts.append(cyl(0, h * 0.70, 0, w * 0.48, w * 0.18, h * 0.56, LEAF))
    elif kind == "bath":
        if style == "toilet":
            add(0, h * 0.56, d * 0.30, w * 0.92, h * 0.68, d * 0.34, WHITE)
            parts.append(cyl(0, h * 0.22, -d * 0.12, w * 0.34, w * 0.48, h * 0.44, WHITE))
            add(0, h * 0.46, -d * 0.12, w * 0.88, 0.04, d * 0.52, LIGHT)
        else:  # bathtub
            add(0, 0.06, 0, w, 0.12, d, WHITE)
            add(0, h / 2, d / 2 - 0.04, w, h, 0.08, WHITE)
            add(0, h / 2, -d / 2 + 0.04, w, h, 0.08, WHITE)
            add(-w / 2 + 0.04, h / 2, 0, 0.08, h, d, WHITE)
            add(w / 2 - 0.04, h / 2, 0, 0.08, h, d, WHITE)
            add(w / 2 - 0.08, h + 0.05, 0, 0.08, 0.10, 0.06, BRASS)
    elif kind == "na_appliance":
        if style == "range":
            cook_h = 0.91
            add(0, cook_h / 2, 0, w, cook_h, d, LIGHT)
            add(0, cook_h + (h - cook_h) / 2, d / 2 - 0.05, w, h - cook_h, 0.10, DARK)
            add(0, cook_h * 0.50, -d / 2 + 0.01, w * 0.80, cook_h * 0.46, 0.02, DARK)
            for bx in [-w * 0.24, w * 0.24]:
                for bz in [-d * 0.20, d * 0.16]:
                    parts.append(cyl(bx, cook_h + 0.008, bz, 0.09, 0.09, 0.016, DARK))
        elif style == "dishwasher":
            add(0, h / 2, 0, w, h, d, LIGHT)
            add(0, h - 0.06, -d / 2 + 0.01, w * 0.92, 0.09, 0.02, DARK)
            add(0, h - 0.16, -d / 2 + 0.015, w * 0.65, 0.025, 0.03, DARK)
        elif style == "microwave":
            add(0, h / 2, 0, w, h, d, LIGHT)
            add(-w * 0.10, h / 2, -d / 2 + 0.008, w * 0.68, h * 0.78, 0.016, DARK)
            add(w * 0.36, h / 2, -d / 2 + 0.008, w * 0.18, h * 0.78, 0.016, WHITE)
        elif style == "dryer":
            body_h = 0.92
            add(0, body_h / 2, 0, w, body_h, d, WHITE)
            add(0, body_h + (h - body_h) / 2, d / 2 - 0.06, w, h - body_h, 0.12, LIGHT)
            add(0, body_h * 0.54, -d / 2 + 0.01, w * 0.62, body_h * 0.52, 0.02, DARK)
        elif style == "chest_freezer":
            plinth_h = 0.05
            lid_h = 0.09
            body_h = h - plinth_h - lid_h
            add(0, plinth_h / 2, 0.006, w - 0.04, plinth_h, d - 0.05, DARK)
            add(0, plinth_h + body_h / 2, 0.006, w - 0.01, body_h, d - 0.022, WHITE)
            parts.append(
                bevel_box(0, h - lid_h / 2, 0.004, w, lid_h, d - 0.008, 0.012, 0.008, WHITE)
            )
            # Horizontal top-lid handle & lower temperature control panel proud on -Z
            parts.append(hcyl(0, h - lid_h * 0.55, -d / 2 + 0.011, 0.011, w * 0.36, "x", METAL, segments=8))
            add(w * 0.34, plinth_h + 0.10, -d / 2 + 0.014, 0.11, 0.06, 0.012, DARK)
        elif style == "water_heater":
            r = w / 2.0
            pan_h = 0.04
            tank_h = h - pan_h - 0.18
            parts.append(cyl(0, pan_h / 2, 0, r, r, pan_h, DARK, segments=16))
            parts.append(cyl(0, pan_h + tank_h / 2, 0, r * 0.96, r * 0.96, tank_h, LIGHT, segments=16))
            # Top draft hood & twin supply risers reaching full height h
            parts.append(cyl(0, pan_h + tank_h + 0.06, 0, r * 0.34, r * 0.24, 0.12, METAL, segments=12))
            parts.append(cyl(0, h - 0.03, 0, r * 0.22, r * 0.22, 0.06, METAL, segments=12))
            for sx in (-1, 1):
                parts.append(cyl(sx * r * 0.44, pan_h + tank_h + 0.08, 0, 0.016, 0.016, 0.16, BRASS, segments=8))
            # Front access cover & thermostat box proud on -Z
            add(0, pan_h + tank_h * 0.28, -r * 0.95, w * 0.26, 0.22, 0.024, DARK)
            add(0, pan_h + tank_h * 0.72, -r * 0.95, w * 0.24, 0.16, 0.020, WHITE)
        elif style == "furnace":
            plenum_h = 0.16
            body_h = h - plenum_h
            # Main insulated HVAC cabinet + slightly narrower upper supply plenum
            add(0, body_h / 2, 0.008, w, body_h, d - 0.016, METAL)
            add(0, body_h + plenum_h / 2, 0.008, w * 0.88, plenum_h, d * 0.86, LIGHT)
            # Split upper blower & lower burner access doors proud on -Z
            add(0, body_h * 0.73, -d / 2 + 0.010, w * 0.90, body_h * 0.44, 0.012, DARK)
            add(0, body_h * 0.25, -d / 2 + 0.010, w * 0.90, body_h * 0.42, 0.012, DARK)
            # Intake louver bands proud of lower service panel
            for row in range(3):
                ly = body_h * (0.16 + row * 0.07)
                add(0, ly, -d / 2 + 0.002, w * 0.68, 0.018, 0.004, LIGHT)
        else:  # french-door fridge (36 in counter-depth)
            plinth_h = 0.068
            add(0, plinth_h / 2, 0.024, w - 0.06, plinth_h, d - 0.09, DARK)
            body_d = d - 0.072
            body_z = 0.036
            add(0, plinth_h + (h - plinth_h) / 2, body_z, w, h - plinth_h, body_d, LIGHT)
            # Crisp dark recessed reveal strip between freezer drawer & upper French doors
            split_y = h * 0.345
            door_z = body_z - body_d / 2 - 0.018
            # Bottom pull-out freezer drawer
            fz_h = split_y - plinth_h - 0.014
            parts.append(
                bevel_box(0, plinth_h + fz_h / 2 + 0.004, door_z, w - 0.010, fz_h, 0.034, 0.009, 0.009, WHITE)
            )
            # Left & right split French doors with crisp center vertical seam
            fr_h = h - split_y - 0.014
            dw = (w - 0.022) / 2
            for sx in (-1, 1):
                parts.append(
                    bevel_box(
                        sx * (dw / 2 + 0.005),
                        split_y + fr_h / 2 + 0.006,
                        door_z,
                        dw,
                        fr_h,
                        0.034,
                        0.009,
                        0.009,
                        WHITE,
                    )
                )
            # Vertical brushed-metal cylindrical handles with standoffs on French doors
            hz = -d / 2 + 0.011
            hl = fr_h * 0.46
            hy = split_y + fr_h * 0.46
            for hx in (-0.044, 0.044):
                parts.append(cyl(hx, hy, hz, 0.011, 0.011, hl, METAL, segments=8))
                for sy in (-1, 1):
                    add(hx, hy + sy * (hl * 0.38), door_z - 0.021, 0.013, 0.013, 0.024, DARK)
            # Horizontal brushed-metal freezer handle with standoffs
            fhl = w * 0.62
            fhy = plinth_h + fz_h * 0.74
            parts.append(hcyl(0, fhy, hz, 0.011, fhl, "x", METAL, segments=8))
            for sx in (-1, 1):
                add(sx * (fhl * 0.38), fhy, door_z - 0.021, 0.013, 0.013, 0.024, DARK)
    elif kind == "electronics":
        if style == "monitor":
            base_h = 0.014
            panel_h = h * 0.72
            panel_d = min(0.032, d * 0.18)
            panel_y = h - panel_h / 2
            panel_z = -d * 0.12
            # Weighted desktop foot spanning full depth d
            add(0, base_h / 2, 0, w * 0.42, base_h, d, DARK)
            # Support neck + horizontal VESA arm firmly joining neck to back of display housing
            neck_h = max(0.08, panel_y - base_h)
            neck_z = d * 0.14
            neck_d = d * 0.16
            add(0, base_h + neck_h / 2, neck_z, w * 0.09, neck_h, neck_d, METAL)
            arm_z0 = panel_z + panel_d / 2 - 0.008
            arm_z1 = neck_z + neck_d / 2
            add(
                0,
                panel_y,
                (arm_z0 + arm_z1) / 2,
                w * 0.16,
                panel_h * 0.24,
                max(0.016, arm_z1 - arm_z0),
                METAL,
            )
            # Display housing + proud front screen & chin facing -Z
            add(0, panel_y, panel_z, w, panel_h, panel_d, DARK)
            front_z = panel_z - panel_d / 2
            add(0, panel_y + 0.008, front_z - 0.002, w * 0.94, panel_h * 0.88, 0.004, GLASS_MIRROR)
            add(0, panel_y - panel_h / 2 + 0.010, front_z - 0.002, w * 0.96, 0.018, 0.004, METAL)
        elif style == "tower":
            foot_h = 0.016
            body_h = h - foot_h
            for sx in (-1, 1):
                for sz in (-1, 1):
                    add(sx * (w * 0.36), foot_h / 2, sz * (d * 0.38), 0.035, foot_h, 0.045, DARK)
            add(0.002, foot_h + body_h / 2, 0.006, w - 0.004, body_h, d - 0.012, DARK)
            # Front brushed-metal intake bezel & top I/O accent proud on -Z
            add(0.002, foot_h + body_h * 0.50, -d / 2 + 0.007, w * 0.82, body_h * 0.86, 0.010, METAL)
            add(0.002, foot_h + body_h * 0.88, -d / 2 + 0.001, w * 0.50, 0.014, 0.002, LIGHT)
            # Side tempered-glass window accent proud on -X side
            add(-w / 2 + 0.002, foot_h + body_h * 0.52, 0.02, 0.004, body_h * 0.72, d * 0.72, GLASS_MIRROR)
        elif style == "printer":
            base_h = h * 0.62
            lid_top_h = 0.024
            lid_body_h = h - base_h - lid_top_h
            add(0, base_h / 2, 0.006, w, base_h, d - 0.012, WHITE)
            # Scanner body below a distinct dark top cover (no coplanar top faces)
            add(0, base_h + lid_body_h / 2, d * 0.04, w * 0.94, lid_body_h, d * 0.90, LIGHT)
            add(0, h - lid_top_h / 2, d * 0.04, w * 0.88, lid_top_h, d * 0.84, DARK)
            # Front output slot, lower paper tray, and metal pull proud on -Z
            add(0, base_h * 0.78, -d / 2 + 0.007, w * 0.74, base_h * 0.24, 0.010, DARK)
            add(0, base_h * 0.26, -d / 2 + 0.007, w * 0.78, base_h * 0.34, 0.010, LIGHT)
            add(0, base_h * 0.30, -d / 2 + 0.001, w * 0.26, 0.016, 0.002, METAL)
        elif style == "tv_stand_screen":
            base_h = 0.022
            panel_h = h * 0.86
            panel_d = min(0.050, d * 0.24)
            panel_y = h - panel_h / 2
            add(0, base_h / 2, 0, w * 0.46, base_h, d, DARK)
            neck_h = max(0.08, panel_y - panel_h * 0.25 - base_h)
            for sx in (-1, 1):
                add(sx * (w * 0.14), base_h + neck_h / 2, d * 0.06, 0.035, neck_h, 0.05, METAL)
            add(0, panel_y, 0, w, panel_h, panel_d, DARK)
            add(0, panel_y + 0.006, -panel_d / 2 - 0.002, w * 0.96, panel_h * 0.92, 0.004, GLASS_MIRROR)
        else:  # wall_tv (wall bracket on +Z, screen facing -Z)
            bracket_d = d * 0.35
            panel_d = d - bracket_d - 0.004
            add(0, h / 2, d / 2 - bracket_d / 2, w * 0.45, h * 0.45, bracket_d, METAL)
            add(0, h / 2, -d / 2 + 0.004 + panel_d / 2, w, h, panel_d, DARK)
            add(0, h / 2 + 0.005, -d / 2 + 0.002, w * 0.96, h * 0.93, 0.004, GLASS_MIRROR)
    return parts


class Buf(C.Structure):
    _fields_ = [("data", C.c_void_p), ("len", C.c_uint64), ("token", C.c_uint64)]


def generate(output, bridge):
    output.mkdir(parents=True, exist_ok=False)
    models, thumbs = output / "models", output / "thumbnails"
    models.mkdir()
    thumbs.mkdir()
    lib = C.CDLL(str(bridge))
    lib.domowik_plan_create_default.argtypes = [C.POINTER(C.c_uint64)]
    lib.domowik_plan_assets.argtypes = [
        C.c_uint64,
        C.c_char_p,
        C.c_uint64,
        C.POINTER(Buf),
    ]
    lib.domowik_plan_close.argtypes = [C.c_uint64]
    lib.domowik_buffer_free.argtypes = [C.c_uint64]
    handle = C.c_uint64()
    assert lib.domowik_plan_create_default(C.byref(handle)) == 0
    entries = []
    try:
        for recipe in RECIPES:
            _, slug, name, category, *_ = recipe
            parts = geometry(recipe)
            path = write_mixed_glb(
                slug,
                parts,
                directory=models,
                generator="Domowik original furniture catalog v1; Apache-2.0",
            )
            raw = path.read_bytes()
            length = struct.unpack_from("<I", raw, 12)[0]
            doc = json.loads(raw[20 : 20 + length])
            doc["asset"]["copyright"] = "Copyright Domowik contributors; Apache-2.0"
            doc["asset"]["extras"] = {
                "license": "Apache-2.0",
                "licenseText": (ROOT / "LICENSE").read_text(),
                "notice": "Domowik original furniture catalog v1. Copyright Domowik contributors. Original generic designs; no external catalog content.",
                "catalogId": slug,
                "source": "Domowik original procedural catalog v1",
            }
            text = json.dumps(doc, separators=(",", ":")).encode()
            text += b" " * (-len(text) % 4)
            binary = raw[20 + length :]
            raw = (
                b"glTF"
                + struct.pack("<II", 2, 20 + len(text) + len(binary))
                + struct.pack("<II", len(text), 0x4E4F534A)
                + text
                + binary
            )
            path.write_bytes(raw)
            digest = hashlib.sha256(raw).hexdigest()
            final = models / f"{slug}.{digest}.glb"
            path.rename(final)
            request = json.dumps(
                {
                    "kind": "thumbnail",
                    "file": str(final.resolve()),
                    "sourceDirectory": str(models.resolve()),
                }
            ).encode()
            out = Buf()
            code = lib.domowik_plan_assets(handle, request, len(request), C.byref(out))
            if code:
                raise RuntimeError(f"Rust decoder/thumbnail refused {slug}: {code}")
            try:
                preview = json.loads(C.string_at(out.data, out.len))
            finally:
                lib.domowik_buffer_free(out.token)
            png = bytes(preview["png"])
            png_hash = hashlib.sha256(png).hexdigest()
            png_path = thumbs / f"{slug}.{png_hash}.png"
            png_path.write_bytes(png)
            # Dimensions are measured from the actual recipe, not assumed from
            # its nominal size (handles/rails can extend the silhouette).
            bounds = [part_bounds(p) for p in parts]
            dimensions = [
                round(
                    1000
                    * (
                        max(hi[i] for _, hi in bounds)
                        - min(lo[i] for lo, _ in bounds)
                    )
                )
                for i in [0, 2, 1]
            ]
            entry = {
                "id": slug,
                "name": name,
                "category": category,
                "dimensionsMm": dimensions,
                "license": "Apache-2.0",
                "model": {
                    "path": str(final.relative_to(output)),
                    "sha256": digest,
                    "bytes": len(raw),
                },
                "thumbnail": {
                    "path": str(png_path.relative_to(output)),
                    "sha256": png_hash,
                    "bytes": len(png),
                },
            }
            if slug in LAYOUT_HINTS:
                entry.update(LAYOUT_HINTS[slug])
            entries.append(entry)
    finally:
        lib.domowik_plan_close(handle)
    assert len(entries) == len(RECIPES) and len({e["id"] for e in entries}) == len(RECIPES)
    index = {
        "catalogVersion": 1,
        "id": "domowik-common-furniture-v1",
        "models": entries,
    }
    (output / "index.json").write_text(json.dumps(index, separators=(",", ":")) + "\n")
    shutil.copyfile(ROOT / "LICENSE", output / "LICENSE.txt")
    (output / "NOTICE.txt").write_text(
        "Domowik original furniture catalog v1\nCopyright Domowik contributors. Apache-2.0; see LICENSE.txt.\nOriginal invented generic designs/dimensions. No external models, textures, images or catalogs.\nGenerated by catalog/generate.py and the first-party Welcome Home GLB box builder.\nThumbnails derived by the Domowik Rust model decoder/rasterizer.\nEach model retains its license/provenance in glTF asset metadata.\n"
    )
    print(
        f"Generated {len(entries)} original models; index {len((output / 'index.json').read_bytes())} B; "
        f"models {sum(e['model']['bytes'] for e in entries)} B; thumbnails {sum(e['thumbnail']['bytes'] for e in entries)} B"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=pathlib.Path, required=True)
    parser.add_argument(
        "--bridge",
        type=pathlib.Path,
        default=ROOT
        / (
            "frontend/target/release/libdomowik_bridge."
            + ("dylib" if sys.platform == "darwin" else "so")
        ),
    )
    args = parser.parse_args()
    generate(args.output, args.bridge)
