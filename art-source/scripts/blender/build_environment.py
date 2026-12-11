"""Trees, rocks, deadwood and undergrowth, built from Poly Haven scans (CC0).

The scans are far too detailed for a game (one sapling is 675,000 triangles),
so this boils them down:

  trees        scanned fir branches are photographed from above onto flat
               see-through cards, and four spruces are built from those cards
               at three levels of detail (about 1,700 / 400 / 4 triangles)
  rocks        four mossy boulders, simplified
  deadwood     a log, a stump and fallen branches, simplified
  undergrowth  grass tufts and a small bush, photographed onto crossed cards
  ground       the ground's textures, shrunk to game size

Get the scans first (art-source/scripts/get-polyhaven.ps1). Then, from the
project root:
  & "C:\\Program Files\\Blender Foundation\\Blender 5.3\\blender.exe" --background --factory-startup --python art-source\\scripts\\blender\\build_environment.py
Build only some of it:  ... -- trees rocks

Sizes the game relies on (client/scripts/map_objects.gd scales them to what
the core says, so what you see is what stops bullets):
  trunk   1 m across at chest height, TREE_H tall
  crown   2 m across (radius 1), TREE_H tall
  rock    fills a 1 x 1 x 1 m box standing on the ground
"""

import math
import os
import random
import sys

import bpy
import numpy as np
from mathutils import Matrix, Vector

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ar15_kit as kit  # noqa: E402  (shared save/export helpers)

ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
SCANS = os.path.join(ROOT, "art-source", "polyhaven")
TEXTURES = os.path.join(ROOT, "art-source", "textures", "environment")
CATEGORY = "environment"

TREE_H = 14.0  # every tree is this tall here; the game scales it


# --------------------------------------------------------------------------
# Scene helpers
# --------------------------------------------------------------------------

def reset():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def load_scan(model):
    """Import a scan; returns its mesh objects by name."""
    path = os.path.join(SCANS, "models", model, model + ".gltf")
    if not os.path.exists(path):
        raise SystemExit(f"[environment] {path} is missing: run art-source\\scripts\\get-polyhaven.ps1")
    before = set(bpy.data.objects)
    bpy.ops.import_scene.gltf(filepath=path)
    return {o.name: o for o in bpy.data.objects if o not in before and o.type == 'MESH'}


def link(name, mesh):
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    return obj


def remove(objects):
    for o in objects:
        bpy.data.objects.remove(o, do_unlink=True)


def polygons(mesh):
    """Each face's centre, as an (n, 3) array."""
    c = np.empty(len(mesh.polygons) * 3, np.float32)
    mesh.polygons.foreach_get("center", c)
    return c.reshape(-1, 3)


def only_faces(source, keep, name):
    """A copy of `source` with just the faces where `keep` is true."""
    import bmesh
    obj = link(name, source.data.copy())
    bm = bmesh.new()
    bm.from_mesh(obj.data)
    bm.faces.ensure_lookup_table()
    bmesh.ops.delete(bm, geom=[f for f, k in zip(bm.faces, keep) if not k], context='FACES')
    bm.to_mesh(obj.data)
    bm.free()
    return obj


def photograph(path, width, height, centre, rotation, frame_w, frame_h, samples=48):
    """Render what's in the scene, evenly lit, on a see-through background:
    flat, shaded only where things crowd together."""
    sc = bpy.context.scene
    sc.render.engine = 'CYCLES'
    sc.cycles.samples = samples
    sc.cycles.use_denoising = False
    sc.cycles.transparent_max_bounces = 64
    sc.render.film_transparent = True
    sc.view_settings.view_transform = 'Standard'
    sc.render.image_settings.file_format = 'PNG'
    sc.render.image_settings.color_mode = 'RGBA'
    world = bpy.data.worlds.new("even light")
    world.use_nodes = True
    world.node_tree.nodes["Background"].inputs[0].default_value = (1, 1, 1, 1)
    sc.world = world
    cam = bpy.data.cameras.new("photo")
    cam.type = 'ORTHO'
    cam.ortho_scale = max(frame_w, frame_h)
    cam.clip_end = 200
    obj = link("photo", cam)
    obj.location = centre
    obj.rotation_euler = rotation
    sc.camera = obj
    sc.render.resolution_x, sc.render.resolution_y = width, height
    os.makedirs(os.path.dirname(path), exist_ok=True)
    sc.render.filepath = path
    bpy.ops.render.render(write_still=True)
    remove([obj])


def finish_cutout(path, gain=1.0, tint=(1, 1, 1), spread=24):
    """Brighten a photograph, and carry its colours out under the see-through
    parts so no dark fringe shows round the edges at a distance."""
    img = bpy.data.images.load(path)
    w, h = img.size
    px = np.empty(w * h * 4, np.float32)
    img.pixels.foreach_get(px)
    px = px.reshape(h, w, 4)
    rgb, a = px[..., :3], px[..., 3]
    rgb[:] = np.clip(rgb * gain * np.array(tint, np.float32), 0, 1)
    known = a > 0.35
    fill = rgb.copy()
    fill[~known] = 0
    mean = rgb[known].mean(axis=0)
    k = known.astype(np.float32)
    for _ in range(spread):
        tot, n = np.zeros_like(fill), np.zeros_like(k)
        for dy, dx in ((0, 1), (0, -1), (1, 0), (-1, 0)):
            tot += np.roll(fill * k[..., None], (dy, dx), (0, 1))
            n += np.roll(k, (dy, dx), (0, 1))
        new = (k == 0) & (n > 0)
        fill[new] = tot[new] / n[new][:, None]
        k[new] = 1
    fill[k == 0] = mean
    px[..., :3] = fill
    img.pixels.foreach_set(px.ravel())
    img.filepath_raw = path
    img.file_format = 'PNG'
    img.save()
    bpy.data.images.remove(img)


def tint_columns(path, tints):
    """Multiply each of an image's equal-width columns by a colour."""
    img = bpy.data.images.load(path)
    w, h = img.size
    px = np.empty(w * h * 4, np.float32)
    img.pixels.foreach_get(px)
    px = px.reshape(h, w, 4)
    for i, tint in enumerate(tints):
        if tint:
            px[:, w * i // len(tints):w * (i + 1) // len(tints), :3] *= np.array(tint, np.float32)
    img.pixels.foreach_set(px.ravel())
    img.filepath_raw = path
    img.file_format = 'PNG'
    img.save()
    bpy.data.images.remove(img)


def material(name, colour_path, normal_path=None, cutout=False, rough=0.95):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    t = m.node_tree
    b = t.nodes["Principled BSDF"]
    b.inputs["Roughness"].default_value = rough
    b.inputs["Metallic"].default_value = 0.0
    c = t.nodes.new("ShaderNodeTexImage")
    c.image = bpy.data.images.load(colour_path, check_existing=True)
    t.links.new(c.outputs["Color"], b.inputs["Base Color"])
    if cutout:
        # Rounding the alpha is how Blender says "cut-out" to glTF.
        r = t.nodes.new("ShaderNodeMath")
        r.operation = 'ROUND'
        t.links.new(c.outputs["Alpha"], r.inputs[0])
        t.links.new(r.outputs[0], b.inputs["Alpha"])
        m.use_backface_culling = False
    else:
        m.use_backface_culling = True
    if normal_path:
        n = t.nodes.new("ShaderNodeTexImage")
        n.image = bpy.data.images.load(normal_path, check_existing=True)
        n.image.colorspace_settings.name = 'Non-Color'
        nm = t.nodes.new("ShaderNodeNormalMap")
        t.links.new(n.outputs["Color"], nm.inputs["Color"])
        t.links.new(nm.outputs["Normal"], b.inputs["Normal"])
    return m


class Shape:
    """A mesh being put together: points, faces, texture coordinates, and the
    way each point faces (for lighting)."""

    def __init__(self):
        self.points, self.faces, self.uvs, self.normals = [], [], [], []

    def add(self, points, uvs, normals, faces):
        base = len(self.points)
        self.points += [tuple(p) for p in points]
        self.normals += [tuple(Vector(n).normalized()) for n in normals]
        self.uvs += [tuple(u) for u in uvs]
        self.faces += [tuple(base + i for i in f) for f in faces]

    def make(self, name, mat):
        me = bpy.data.meshes.new(name)
        me.from_pydata(self.points, [], self.faces)
        uv = me.uv_layers.new(name="UVMap")
        for loop in me.loops:
            uv.data[loop.index].uv = self.uvs[loop.vertex_index]
        me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
        me.normals_split_custom_set_from_vertices(self.normals)
        me.materials.append(mat)
        return link(name, me)


def triangles(obj):
    obj.data.calc_loop_triangles()
    return len(obj.data.loop_triangles)


def shrink_image(image, size, path):
    """Save a smaller copy of an image."""
    img = image.copy()
    img.scale(size, size)
    img.filepath_raw = path
    img.file_format = 'JPEG'
    img.save()
    bpy.data.images.remove(img)


def small_texture(source, name, size=1024):
    """A smaller copy of one of the scans' textures."""
    os.makedirs(TEXTURES, exist_ok=True)
    out = os.path.join(TEXTURES, name + ".jpg")
    img = bpy.data.images.load(os.path.join(SCANS, "textures", source))
    shrink_image(img, size, out)
    bpy.data.images.remove(img)
    return out


def finish(model_id):
    for img in bpy.data.images:
        if img.filepath and not img.packed_file:
            img.pack()
    print(f"[environment] {model_id}: " + ", ".join(
        f"{o.name} {triangles(o)}" for o in sorted(bpy.data.objects, key=lambda o: o.name)
        if o.type == 'MESH'))
    kit.save_outputs(ROOT, model_id, CATEGORY)


# --------------------------------------------------------------------------
# Trees
# --------------------------------------------------------------------------

# Each card: scanned branches laid over each other, as
# (sapling a/b/c, height band, direction in degrees, half the wedge, turn).
BRANCH_CARDS = [
    [("c", (0.5, 1.7), -70, 30, 0), ("b", (1.2, 2.3), 8, 24, 9), ("a", (1.0, 2.1), 215, 20, -9)],
    [("b", (1.2, 2.3), -62, 26, 0), ("c", (0.5, 1.7), 195, 26, -9), ("a", (1.0, 2.1), 45, 22, 8)],
    [("c", (0.5, 1.7), 5, 22, 0), ("a", (1.0, 2.1), 100, 22, 8), ("b", (1.2, 2.3), 190, 22, -8)],
    [("a", (1.0, 2.1), -35, 24, 0)],  # thin, for old lower branches
]
CARD_W, CARD_L = 1.75, 2.8   # what each card shows (m)
# The twig at the end of the thin card, for the very top of each tree.
TIP_UVS = [(0.81, 0.64), (0.874, 0.64), (0.874, 0.82), (0.81, 0.82)]
CARD_TRUNK_GAP = 0.06        # cards start this far out from the sapling's stem

#          name, crown base, crown shape, whorls, branches, tilt low/high, seed
SPRUCES = [
    ("spruce_a", 0.19, 0.85, 27, 7, (-16, 38), 1),   # full
    ("spruce_b", 0.28, 0.75, 29, 6, (-24, 34), 2),   # slender, hanging
    ("spruce_c", 0.36, 0.90, 22, 5, (-12, 30), 3),   # old, thinning
    ("spruce_d", 0.15, 1.00, 27, 7, (-8, 42), 4),    # young, broad at the foot
]


def branch_atlas():
    """Photograph the branch cards, side by side."""
    path = os.path.join(TEXTURES, "spruce_branches.png")
    reset()
    saplings = load_scan("fir_sapling_medium")
    by_letter = {n.split("_")[3]: o for n, o in saplings.items()}
    for i, card in enumerate(BRANCH_CARDS):
        for k, (letter, (lo, hi), heading, half, turn) in enumerate(card):
            src = by_letter[letter]
            c = polygons(src.data)
            angle = np.degrees(np.arctan2(c[:, 1], c[:, 0]))
            off = np.abs((angle - heading + 180) % 360 - 180)
            out = np.hypot(c[:, 0], c[:, 1])
            part = only_faces(src, (c[:, 2] > lo) & (c[:, 2] < hi) & (off < half)
                              & (out > CARD_TRUNK_GAP), f"card{i}_{k}")
            # Turn it to point up the card; each lies a little below the last.
            spin = Matrix.Rotation(math.radians(90 - heading + turn), 4, 'Z')
            squeeze = Matrix.Diagonal((CARD_L / (2 * CARD_W), 1, 1, 1))
            at = Matrix.Translation(((i + 0.5) * CARD_L / 2, 0, -k * 1.5))
            part.matrix_world = at @ squeeze @ spin
    remove(saplings.values())
    photograph(path, 2048, 1024, (CARD_L, CARD_L / 2, 30), (0, 0, 0), CARD_L * 2, CARD_L)
    finish_cutout(path, gain=1.3, tint=(0.84, 0.95, 0.9))
    return path


def trunk(shape, sides, rings, lean, rng):
    """A tapering trunk: 1 m across at chest height."""
    bends = [(rng.uniform(-1, 1) * lean, rng.uniform(-1, 1) * lean) for _ in range(3)]

    def middle(t):
        s = math.sin(t * math.pi)
        s2 = math.sin(t * 2 * math.pi)
        return Vector((bends[0][0] * s + bends[1][0] * s2, bends[0][1] * s + bends[1][1] * s2, 0))

    heights = [0.0, 0.03, 0.11] + [0.11 + 0.89 * ((i + 1) / rings) for i in range(rings)]
    points, uvs, normals, faces = [], [], [], []
    for r, t in enumerate(heights):
        radius = 0.62 if r == 0 else 0.53 if r == 1 else 0.47 * (1 - (t - 0.11) / 0.89) ** 1.7 + 0.03
        z = t * TREE_H - (0.5 if r == 0 else 0)   # the foot goes into the ground
        for s in range(sides + 1):
            a = s / sides * math.tau
            d = Vector((math.cos(a), math.sin(a), 0))
            points.append(middle(t) + d * radius + Vector((0, 0, z)))
            normals.append(d)
            uvs.append((s / sides * 2, z / 2.2))
    for r in range(len(heights) - 1):
        for s in range(sides):
            a = r * (sides + 1) + s
            faces.append((a, a + 1, a + sides + 2, a + sides + 1))
    shape.add(points, uvs, normals, faces)
    return middle


def branch(shape, root, heading, length, width, tilt, droop, card, segments, folded, v0=0.0):
    """One branch card: a strip that droops toward its tip, with a fold along
    the middle so it shows from every side."""
    out = Vector((math.cos(heading), math.sin(heading), 0))
    side = Vector((-out.y, out.x, 0))
    u0, u1 = card / 4, (card + 1) / 4
    across = [(-0.5, u0), (0, (u0 + u1) / 2), (0.5, u1)] if folded else [(-0.5, u0), (0.5, u1)]
    points, uvs, normals, faces = [], [], [], []
    at, angle = Vector(root), tilt
    for i in range(segments + 1):
        v = i / segments
        for x, u in across:
            fold = -abs(x) * 0.45 * width if folded else 0
            p = at + side * (x * width) + Vector((0, 0, fold))
            points.append(p)
            uvs.append((u, v0 + v * (1 - v0)))
            # Lit as if the crown were solid: outward from the trunk and up.
            normals.append(Vector((p.x, p.y, 0)).normalized() + Vector((0, 0, 0.75)))
        step = length / segments
        at = at + (out * math.cos(angle) + Vector((0, 0, math.sin(angle)))) * step
        angle += droop / segments
    n = len(across)
    for i in range(segments):
        for x in range(n - 1):
            a = i * n + x
            faces.append((a, a + 1, a + n + 1, a + n))
    shape.add(points, uvs, normals, faces)


def crown(shape, spec, middle, far):
    """The branches, in rings up the trunk. Radius 1 at its widest."""
    _, base, power, whorls, per, (low, high), seed = spec
    rng = random.Random(seed * 977)
    if far:
        whorls, per = int(whorls * 0.62), per - 1
    old = spec[0] == "spruce_c"
    for w in range(whorls):
        t = w / (whorls - 1)               # 0 lowest ring, 1 the top
        z = TREE_H * (base + (0.965 - base) * t ** 0.92)
        reach = max((1 - t) ** power, 0.07) * min(1, 0.75 + t * 2.2) * 1.18
        turn = rng.uniform(0, math.tau)
        # Short leafy branches close in, so the trunk doesn't show through.
        inner = 0 if (old and t < 0.2) or t > 0.85 else 2 if far else 4
        for b in range(per + inner):
            close = b >= per
            if old and rng.random() < 0.18:
                continue
            a = turn + (b + rng.uniform(-0.28, 0.28)) / per * math.tau
            length = reach * rng.uniform(0.82, 1.06)
            tilt = low + (high - low) * t + rng.uniform(-7, 7)
            # The top few rings point up, to a spire.
            tilt = math.radians(tilt + 45 * max(0, (t - 0.8) / 0.2))
            card = 3 if old and t < 0.2 else rng.randrange(3)
            # Cards are sized in crown radii across but metres up, so tilt
            # and droop are worked out for a typical 3 m crown.
            wide = length * (0.85 if not far else 1.15)
            if close:
                length, wide = length * 0.55, length * 0.7
            root = middle(z / TREE_H) * 0.3 + Vector((0, 0, z + rng.uniform(-0.2, 0.2)))
            part = Shape()
            branch(part, (root.x * 3, root.y * 3, root.z), a, length * 3 / math.cos(tilt * 0.6),
                   wide * 3, tilt, math.radians(-16 if t < 0.7 else 8), card,
                   1 if far or close else 2, True, 0.4 if close else 0.0)
            # Back to a crown of radius 1 (only sideways).
            part.points = [(x / 3, y / 3, q) for x, y, q in part.points]
            shape.add(part.points, part.uvs, part.normals, part.faces)
    # The leader: two crossed cards straight up.
    for a in (0.3, 0.3 + math.pi / 2):
        part = Shape()
        d = Vector((math.cos(a), math.sin(a), 0))
        h0, h1, w = TREE_H * 0.93, TREE_H * 1.01, 0.06
        part.add([d * -w + Vector((0, 0, h0)), d * w + Vector((0, 0, h0)),
                  d * w + Vector((0, 0, h1)), d * -w + Vector((0, 0, h1))],
                 TIP_UVS,
                 [d + Vector((0, 0, 1))] * 4, [(0, 1, 2, 3)])
        shape.add(part.points, part.uvs, part.normals, part.faces)


def shade_inside(mesh):
    """Darken a crown toward its trunk, in a colour attribute "shade". (The
    game's foliage shader does the same.)"""
    shade = mesh.color_attributes.new("shade", 'FLOAT_COLOR', 'POINT')
    for i, v in enumerate(mesh.vertices):
        reach = max(1 - v.co.z / TREE_H, 0.12) * 1.1
        k = 0.45 + 0.55 * min(1, v.co.xy.length / reach)
        shade.data[i].color = (k, k, k, 1)


_flat = {}


def flat_copy(mat, shaded):
    """A copy of a material that shows its plain colour, unlit."""
    if mat in _flat:
        return _flat[mat]
    m = mat.copy()
    t = m.node_tree
    b = t.nodes["Principled BSDF"]
    colour = b.inputs["Base Color"].links[0].from_socket
    alpha = b.inputs["Alpha"].links[0].from_socket if b.inputs["Alpha"].links else None
    if shaded:
        shade = t.nodes.new("ShaderNodeVertexColor")
        shade.layer_name = "shade"
        mix = t.nodes.new("ShaderNodeMix")
        mix.data_type, mix.blend_type = 'RGBA', 'MULTIPLY'
        mix.inputs[0].default_value = 1
        t.links.new(colour, mix.inputs[6])
        t.links.new(shade.outputs["Color"], mix.inputs[7])
        colour = mix.outputs[2]
    glow = t.nodes.new("ShaderNodeEmission")
    t.links.new(colour, glow.inputs["Color"])
    surface = glow.outputs[0]
    if alpha:
        clear = t.nodes.new("ShaderNodeBsdfTransparent")
        pick = t.nodes.new("ShaderNodeMixShader")
        t.links.new(alpha, pick.inputs[0])
        t.links.new(clear.outputs[0], pick.inputs[1])
        t.links.new(surface, pick.inputs[2])
        surface = pick.outputs[0]
    t.links.new(surface, t.nodes["Material Output"].inputs["Surface"])
    _flat[mat] = m
    return m


def build_trees():
    _flat.clear()
    branches = branch_atlas()
    distant = os.path.join(TEXTURES, "spruce_distant.png")
    reset()
    bark = material("Bark", small_texture("pine_bark/pine_bark_diff_2k.jpg", "pine_bark"),
                    small_texture("pine_bark/pine_bark_nor_gl_2k.jpg", "pine_bark_normal"))
    needles = material("Needles", branches, cutout=True)
    for spec in SPRUCES:
        name = spec[0]
        for level, (sides, rings) in (("near", (10, 5)), ("mid", (5, 2))):
            rng = random.Random(spec[6])
            stem = Shape()
            middle = trunk(stem, sides, rings, 0.35, rng)
            stem.make(f"{name}_{level}_trunk", bark)
            top = Shape()
            crown(top, spec, middle, level == "mid")
            top.make(f"{name}_{level}_crown", needles)

    # Photograph each tree from the front and the side for the far distance,
    # at a typical size: a 3 m crown and a 0.65 m trunk on 14 m.
    shown = []
    for i, spec in enumerate(SPRUCES):
        for k in range(2):
            for part, r in (("trunk", 0.65), ("crown", 3.0)):
                src = bpy.data.objects[f"{spec[0]}_near_{part}"]
                o = link("shown", src.data.copy())
                o.data.materials[0] = flat_copy(src.data.materials[0], part == "crown")
                if part == "crown":
                    shade_inside(o.data)
                o.matrix_world = (Matrix.Translation(((i * 2 + k + 0.5) * TREE_H / 2, 0, 0))
                                  @ Matrix.Rotation(k * math.pi / 2, 4, 'Z')
                                  @ Matrix.Diagonal((r, r, 1, 1)))
                shown.append(o)
    real = [o for o in bpy.data.objects if o not in shown]
    for o in real:
        o.hide_render = True
    photograph(distant, 2048, 512, (TREE_H * 2, -40, TREE_H / 2), (math.pi / 2, 0, 0),
               TREE_H * 4, TREE_H)
    for o in real:
        o.hide_render = False
    remove(shown)
    finish_cutout(distant, gain=1.0)
    far = material("Distant", distant, cutout=True)
    half = (TREE_H / 4) / 3.0     # half the photograph's width, in crown radii
    for i, spec in enumerate(SPRUCES):
        s = Shape()
        for k in range(2):
            d = Vector((1, 0, 0)) if k == 0 else Vector((0, -1, 0))
            u0, u1 = (i * 2 + k) / 8, (i * 2 + k + 1) / 8
            s.add([d * -half, d * half, d * half + Vector((0, 0, TREE_H)), d * -half + Vector((0, 0, TREE_H))],
                  [(u0, 0), (u1, 0), (u1, 1), (u0, 1)],
                  [d * -0.6 + Vector((0, 0, 1)), d * 0.6 + Vector((0, 0, 1))] * 2, [(0, 1, 2, 3)])
        s.make(f"{spec[0]}_far_crown", far)
    finish("trees")


# --------------------------------------------------------------------------
# Rocks and deadwood
# --------------------------------------------------------------------------

ROCKS = [("rock_moss_set_02", "rock11"), ("rock_moss_set_02", "rock13"),
         ("rock_moss_set_02", "rock07"), ("rock_moss_set_02", "rock10")]


def simplified(obj, name, target):
    """Cut a scan down to about `target` triangles."""
    mod = obj.modifiers.new("simplify", 'DECIMATE')
    mod.ratio = min(1.0, target / max(1, triangles(obj)))
    dg = bpy.context.evaluated_depsgraph_get()
    me = bpy.data.meshes.new_from_object(obj.evaluated_get(dg))
    me.transform(obj.matrix_world)
    me.name = name
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    return link(name, me)


def stand(obj, unit=False, long_side=0):
    """Put a mesh on the ground at the origin, its longest side along X
    (or Y if `long_side` is 1). `unit`: stretch it to a 1 m cube."""
    me = obj.data
    v = np.empty(len(me.vertices) * 3, np.float32)
    me.vertices.foreach_get("co", v)
    v = v.reshape(-1, 3)
    size = v.max(0) - v.min(0)
    if (size[0] < size[1]) == (long_side == 0):
        v = v[:, [1, 0, 2]] * np.array([1, -1, 1], np.float32)
    lo, hi = v.min(0), v.max(0)
    v -= np.array([(lo[0] + hi[0]) / 2, (lo[1] + hi[1]) / 2, lo[2]], np.float32)
    if unit:
        v /= (hi - lo)
    me.vertices.foreach_set("co", v.astype(np.float32).ravel())
    me.update()


def build_rocks():
    reset()
    scans = {model: load_scan(model) for model in {m for m, _ in ROCKS}}
    for i, (model, part) in enumerate(ROCKS):
        src = next(o for n, o in scans[model].items() if n.endswith(part))
        stand(simplified(src, f"rock_{i}", 900), unit=True)
    for scan in scans.values():
        remove(scan.values())
    finish("rocks")


def build_deadwood():
    reset()
    for model, pieces in (("dead_tree_trunk", {"dead_tree_trunk": ("log", 700)}),
                          ("tree_stump_01", {"tree_stump_01": ("stump", 700)}),
                          ("dry_branches_medium_01", {"dry_branches_medium_01_a": ("stick_a", 220),
                                                      "dry_branches_medium_01_b": ("stick_b", 180),
                                                      "dry_branches_medium_01_c": ("stick_c", 180)})):
        scan = load_scan(model)
        for n, o in scan.items():
            if n in pieces:
                stand(simplified(o, *pieces[n]))
        remove(scan.values())
    finish("deadwood")


# --------------------------------------------------------------------------
# Undergrowth
# --------------------------------------------------------------------------

# (name, the scanned plants on its card, how big the card is in metres)
PLANTS = [
    ("tuft_a", ["grass_medium_01_large_a_LOD0"], 0.75),
    ("tuft_b", ["grass_medium_01_large_b_LOD0"], 0.8),
    ("tuft_c", ["grass_medium_01_large_c_LOD0"], 0.7),
    ("bush", ["shrub_04"], 1.1),
]
CARD_TOP = 0.6  # the plants fill this much of the card's height


def build_undergrowth():
    path = os.path.join(TEXTURES, "undergrowth.png")
    reset()
    scans = {}
    for model in ("grass_medium_01", "shrub_04"):
        scans.update(load_scan(model))
    for i, (name, parts, _) in enumerate(PLANTS):
        placed = []
        for k, part in enumerate(parts):
            me = scans[part].data.copy()
            me.transform(scans[part].matrix_world)
            o = link(f"shown_{name}_{k}", me)
            stand(o)
            placed.append(o)
        # Scaled to fill the card.
        wide = max(v.co.x for o in placed for v in o.data.vertices) * 2
        tall = max(v.co.z for o in placed for v in o.data.vertices)
        scale = min(0.96 / wide, (CARD_TOP - 0.02) / tall)
        for o in placed:
            o.location = (i + 0.5, 0, 0)
            o.scale = (scale,) * 3
    remove(scans.values())
    photograph(path, 2048, 512, (2, -20, 0.5), (math.pi / 2, 0, 0), 4, 1)
    finish_cutout(path, gain=1.25)
    tint_columns(path, [(0.92, 1.0, 0.7)] * 3 + [(0.5, 0.66, 0.42)])  # greener; the bush is very pale
    reset()
    mat = material("Undergrowth", path, cutout=True)
    for i, (name, _, size) in enumerate(PLANTS):
        s = Shape()
        for k in range(3):
            a = k * math.pi / 3
            d = Vector((math.cos(a), math.sin(a), 0)) * size / 2
            up = Vector((0, 0, size * CARD_TOP))
            s.add([-d, d, d + up, -d + up],
                  [(i / 4, 0), ((i + 1) / 4, 0), ((i + 1) / 4, CARD_TOP), (i / 4, CARD_TOP)],
                  [(0, 0, 1)] * 4, [(0, 1, 2, 3)])
        s.make(name, mat)
    finish("undergrowth")


# --------------------------------------------------------------------------
# Ground textures
# --------------------------------------------------------------------------

GROUND = {"grass": "leafy_grass", "moss": "forrest_ground_01", "leaves": "forest_leaves_04",
          "stones": "forest_ground_04", "rock": "mossy_rock"}


def build_ground():
    """The ground's textures, at game size, straight into the game."""
    out = os.path.join(ROOT, "client", "assets", "textures", "ground")
    os.makedirs(out, exist_ok=True)
    for name, scan in GROUND.items():
        for kind, suffix in (("colour", "diff"), ("normal", "nor_gl")):
            src = os.path.join(SCANS, "textures", scan, f"{scan}_{suffix}_2k.jpg")
            img = bpy.data.images.load(src)
            shrink_image(img, 1024, os.path.join(out, f"{name}_{kind}.jpg"))
            bpy.data.images.remove(img)
    print(f"[environment] ground textures -> {out}")


BUILDS = {"trees": build_trees, "rocks": build_rocks, "deadwood": build_deadwood,
          "undergrowth": build_undergrowth, "ground": build_ground}


def main():
    wanted = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    for name in wanted or BUILDS:
        BUILDS[name]()


if __name__ == "__main__":
    main()
