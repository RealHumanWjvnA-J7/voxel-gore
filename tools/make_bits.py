"""Makes the textures and models of the bits and drops. All of it is drawn here, from noise."""
import json, os, random
from PIL import Image

ROOT = os.path.join(os.path.dirname(__file__), "..", "assets", "voxel_gore")


def cloth(seed, low, high, soft):
    rng = random.Random(seed)
    g = [[rng.random() for _ in range(16)] for _ in range(16)]
    for _ in range(soft):
        g = [[(g[y][x] * 2 + g[y - 1][x] + g[(y + 1) % 16][x] + g[y][x - 1] + g[y][(x + 1) % 16]) / 6 for x in range(16)] for y in range(16)]
    lo, hi = min(map(min, g)), max(map(max, g))
    return [[low + (high - low) * (v - lo) / (hi - lo) for v in row] for row in g]


def flesh():
    # Fibres along one way.
    g = cloth(3, 150, 255, 1)
    return [[v * (0.82 if x % 4 == 0 else 1.0) for x, v in enumerate(row)] for row in g]


def bone():
    g = cloth(5, 205, 255, 2)
    return [[v * (0.8 if (x * 7 + y * 11) % 23 == 0 else 1.0) for x, v in enumerate(row)] for y, row in enumerate(g)]


def brain():
    # Folds: where the noise crosses its middle runs a furrow.
    g = cloth(11, 0, 1, 1)
    return [[165 if abs(v - 0.5) < 0.09 else 215 + 40 * abs(v - 0.5) for v in row] for row in g]


def gut():
    # Rings across it.
    g = cloth(17, 215, 255, 1)
    return [[v * (0.78 if y % 4 == 3 else 1.0) for v in row] for y, row in enumerate(g)]


def drop():
    return [[255] * 16 for _ in range(16)]


for name, make in [("flesh", flesh), ("bone", bone), ("brain", brain), ("gut", gut), ("drop", drop)]:
    img = Image.new("RGBA", (16, 16))
    for y, row in enumerate(make()):
        for x, v in enumerate(row):
            v = max(0, min(255, int(v)))
            img.putpixel((x, y), (v, v, v, 255))
    img.save(os.path.join(ROOT, "textures", "block", f"bit_{name}.png"))
    # A bit is small: each side shows its own four texels square.
    at = {"down": (0, 0), "up": (4, 0), "north": (8, 0), "south": (12, 0), "west": (0, 4), "east": (4, 4)}
    faces = {
        side: {"uv": [u, v, u + 4, v + 4], "texture": "#all", "tintindex": 0} for side, (u, v) in at.items()
    }
    model = {
        "textures": {"all": f"voxel_gore:block/bit_{name}", "particle": f"voxel_gore:block/bit_{name}"},
        "elements": [{"from": [0, 0, 0], "to": [16, 16, 16], "shade": name != "drop", "faces": faces}],
    }
    with open(os.path.join(ROOT, "models", "bit", f"{name}.json"), "w") as f:
        json.dump(model, f, indent=2)
        f.write("\n")

# The same two as a wound shows them, in a body.
for name, make in [("brain", brain), ("gut", gut)]:
    img = Image.new("RGBA", (16, 16))
    for y, row in enumerate(make()):
        for x, v in enumerate(row):
            v = max(0, min(255, int(v)))
            img.putpixel((x, y), (v, v, v, 255))
    img.save(os.path.join(ROOT, "textures", "entity", f"{name}.png"))
