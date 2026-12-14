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


def cyl(x, y, z, r_bottom, r_top, height, color, segments=16):
    """Vertical frustum/cylinder/disc centered at (x, y, z) in glTF metres (+Y up)."""
    return ("cyl", [x, y, z], [r_bottom, r_top, height, segments], color)


def part_bounds(part):
    if len(part) == 4 and part[0] == "cyl":
        _, c, params, _ = part
        r = max(params[0], params[1])
        h = params[2]
        return (
            [c[0] - r, c[1] - h / 2, c[2] - r],
            [c[0] + r, c[1] + h / 2, c[2] + r],
        )
    c, s, _ = part
    return (
        [c[0] - s[0] / 2, c[1] - s[1] / 2, c[2] - s[2] / 2],
        [c[0] + s[0] / 2, c[1] + s[1] / 2, c[2] + s[2] / 2],
    )


def write_mixed_glb(name, parts, *, directory, generator):
    """Write a deterministic GLB supporting both axis-aligned boxes and cylinders/frustums."""
    if all(not (len(p) == 4 and p[0] == "cyl") for p in parts):
        return original.model(name, parts, directory=directory, generator=generator)

    blob = bytearray()
    views, accessors, primitives, materials = [], [], [], []

    for part in parts:
        vertices, normals = [], []
        if len(part) == 4 and part[0] == "cyl":
            _, center, (rb, rt, h, segs), color = part
            cx, cy, cz = center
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
                # Side quad (CCW from outside)
                if rb > 1e-6:
                    for v, n in [(b0, n0), (t0, n0), (b1, n1)]:
                        vertices.extend(v)
                        normals.extend(n)
                if rt > 1e-6:
                    for v, n in [(t0, n0), (t1, n1), (b1, n1)]:
                        vertices.extend(v)
                        normals.extend(n)
                # Top cap (+Y)
                if rt > 1e-6:
                    for v in [[cx, y1, cz], t1, t0]:
                        vertices.extend(v)
                        normals.extend([0.0, 1.0, 0.0])
                # Bottom cap (-Y)
                if rb > 1e-6:
                    for v in [[cx, y0, cz], b0, b1]:
                        vertices.extend(v)
                        normals.extend([0.0, -1.0, 0.0])
        else:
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

        attrs = {}
        for semantic, data in [("POSITION", vertices), ("NORMAL", normals)]:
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
        materials.append(
            {
                "pbrMetallicRoughness": {
                    "baseColorFactor": [*color, 1],
                    "metallicFactor": 0,
                    "roughnessFactor": 0.85,
                }
            }
        )
        primitives.append({"attributes": attrs, "material": len(materials) - 1})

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
]


def geometry(recipe):
    kind, _, _, _, wm, dm, hm, *option = recipe
    w, d, h = wm / 1000, dm / 1000, hm / 1000
    style = option[0] if option else ""
    parts = []

    def add(x, y, z, width, height, depth, color=WOOD):
        parts.append(box(x, y, z, width, height, depth, color))

    def legs(top, thick=0.055):
        for x in [-w / 2 + thick, w / 2 - thick]:
            for z in [-d / 2 + thick, d / 2 - thick]:
                add(x, top / 2, z, thick, top, thick)

    if kind in ["table", "desk", "stool", "bench"]:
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
        add(0, seat - 0.045, 0, w, 0.09, d, FABRIC)
        legs(seat - 0.09)
        if style == "slats":
            for x in [-w * 0.4, 0, w * 0.4]:
                add(x, (seat + h) / 2, d / 2 - 0.025, 0.055, h - seat, 0.05)
            add(0, h - 0.035, d / 2 - 0.025, w, 0.07, 0.05)
        else:
            add(
                0,
                (seat + h) / 2,
                d / 2 - 0.035,
                w,
                h - seat,
                0.07,
                FABRIC if style == "padded" else WOOD,
            )
        if style == "arms":
            for x in [-w / 2 + 0.035, w / 2 - 0.035]:
                add(x, seat + (h - seat) * 0.42, 0, 0.07, 0.07, d)
    elif kind in ["sofa", "ottoman"]:
        seat = h if kind == "ottoman" else min(0.45, h * 0.6)
        add(0, 0.09, 0, w * 0.9, 0.18, d * 0.9, DARK)
        if style in ["left", "right"]:
            side = -1 if style == "left" else 1
            add(0, seat / 2 + 0.06, d / 2 - 0.45, w, seat - 0.12, 0.9, FABRIC)
            add(
                side * (w / 2 - 0.4),
                seat / 2 + 0.06,
                -0.45,
                0.8,
                seat - 0.12,
                d - 0.9,
                FABRIC,
            )
        else:
            add(0, (seat + 0.16) / 2, 0, w, seat - 0.16, d, FABRIC)
        if kind == "sofa":
            add(0, (seat + h) / 2, d / 2 - 0.07, w, h - seat, 0.14, FABRIC)
            for x in [-w / 2 + 0.06, w / 2 - 0.06]:
                add(
                    x,
                    seat,
                    d / 2 - min(d, 0.9) / 2,
                    0.12,
                    h * 0.38,
                    min(d, 0.9),
                    FABRIC,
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
    elif kind in ["shelf", "cabinet", "sink", "appliance"]:
        # Open shelves, cabinets and appliance silhouettes. Front faces point -Z.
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
            parts.append(cyl(0, 0.015, 0, w * 0.42, w * 0.42, 0.03, DARK))
            parts.append(cyl(0, h * 0.46, 0, 0.014, 0.014, h * 0.88, BRASS))
            parts.append(cyl(0, h - 0.16, 0, w / 2, w * 0.36, 0.32, WARM_GLOW))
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
        else:  # french-door fridge
            add(0, h / 2, 0, w, h, d, LIGHT)
            add(0, h * 0.18, -d / 2 + 0.012, w * 0.96, h * 0.30, 0.024, WHITE)
            for sx in [-w * 0.245, w * 0.245]:
                add(sx, h * 0.67, -d / 2 + 0.012, w * 0.47, h * 0.62, 0.024, WHITE)
            for hx in [-0.035, 0.035]:
                add(hx, h * 0.64, -d / 2 - 0.012, 0.02, h * 0.36, 0.024, DARK)
            add(0, h * 0.28, -d / 2 - 0.012, w * 0.56, 0.022, 0.024, DARK)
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
