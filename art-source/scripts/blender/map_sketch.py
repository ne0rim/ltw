"""Make a map sketch in Blender: the map's ground, coloured by what's on it,
with a marker for each force. Sculpt the ground, paint the colours, move the
markers, save. Claude reads the saved file and turns it into the map.

    art-source/maps/<map>/heights_4m.f32   ground heights, one every 4 m
    art-source/maps/<map>/land_4m.u8       what's where (see LAND)
    art-source/maps/<map>/forces.json      who starts where
 -> art-source/maps/<map>/<map>_sketch.blend

Run it in Blender's Scripting tab (open this file, press Run Script) with an
empty or saved file open: it starts a new file. Or from the project root:
  & "C:\\Program Files\\Blender Foundation\\Blender 5.3\\blender.exe" --python art-source\\scripts\\blender\\map_sketch.py

How to draw:
  - Ground: Sculpt Mode. Draw (raise, Ctrl to lower), Clay Strips (build up),
    Smooth (Shift), Flatten. Big brushes: the map is 2 km across.
  - What's where: Vertex Paint mode, pick a colour from the "Map" palette:
        light green  fields with hedgerows     dark green  woods
        grey         town                      tan         roads, tracks
        blue         water                     sand        open ground, rock
    Roads and water can be drawn thin; I'll trace them.
  - Forces: move and turn the arrows (blue: ours, red: enemy). Duplicate one
    (Shift+D) for another platoon. Name them as you like.
  - Notes: add a Text object anywhere ("church here", "steep cliff").
"""

import json
import math
import os

import bpy
import numpy as np

MAP = "mortain"
SIZE_M = 2048.0
N = 513  # points per side, 4 m apart
HERE = os.path.dirname(os.path.abspath(__file__)) if "__file__" in dir() else ""
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
if not os.path.isdir(os.path.join(ROOT, "art-source")):
    # Run from Blender's text editor: find the project from the text's path.
    txt = next((t for t in bpy.data.texts if t.filepath.endswith("map_sketch.py")), None)
    ROOT = os.path.abspath(os.path.join(os.path.dirname(bpy.path.abspath(txt.filepath)), "..", "..", ".."))
FOLDER = os.path.join(ROOT, "art-source", "maps", MAP)

# What's where: name and colour, in the order of the numbers in land_4m.u8.
LAND = [
    ("fields", (0.45, 0.62, 0.28)),
    ("woods", (0.08, 0.28, 0.08)),
    ("town", (0.55, 0.55, 0.55)),
    ("road", (0.62, 0.48, 0.30)),
    ("water", (0.15, 0.35, 0.85)),
    ("open", (0.85, 0.78, 0.55)),
]


def main():
    if bpy.data.is_dirty and bpy.data.filepath == "" and bpy.app.background is False:
        if any(o.type == 'MESH' for o in bpy.data.objects if o.name not in ("Cube",)):
            raise SystemExit("Save or close your open work first: this starts a new file.")
    bpy.ops.wm.read_homefile(use_empty=True)
    heights = np.fromfile(os.path.join(FOLDER, "heights_4m.f32"), "<f4").reshape(N, N)
    land = np.fromfile(os.path.join(FOLDER, "land_4m.u8"), "u1").reshape(N, N)

    # The ground: x east, y north (the game's -z), z up; centred on the origin.
    step = SIZE_M / (N - 1)
    xs = np.arange(N) * step - SIZE_M / 2
    gx, gz = np.meshgrid(xs, xs)  # row = game z (south), column = x
    verts = np.stack([gx, -gz, heights], -1).reshape(-1, 3)
    i = np.arange(N - 1)
    a = (i[:, None] * N + i[None, :]).ravel()
    faces = np.stack([a, a + N, a + N + 1, a + 1], -1)
    me = bpy.data.meshes.new("Ground")
    me.vertices.add(len(verts))
    me.vertices.foreach_set("co", verts.astype(np.float32).ravel())
    me.loops.add(faces.size)
    me.loops.foreach_set("vertex_index", faces.astype(np.int32).ravel())
    me.polygons.add(len(faces))
    me.polygons.foreach_set("loop_start", (np.arange(len(faces)) * 4).astype(np.int32))
    me.polygons.foreach_set("loop_total", np.full(len(faces), 4, np.int32))
    me.update()
    me.polygons.foreach_set("use_smooth", [True] * len(faces))
    colours = np.array([c for _, c in LAND] + [(1, 0, 1)], np.float32)
    rgba = np.concatenate([colours[np.minimum(land.ravel(), len(LAND))], np.ones((N * N, 1), np.float32)], 1)
    attr = me.color_attributes.new("land", 'FLOAT_COLOR', 'POINT')
    attr.data.foreach_set("color", rgba.ravel())
    me.color_attributes.active_color = attr
    mat = bpy.data.materials.new("Land")
    mat.use_nodes = True
    node = mat.node_tree.nodes.new("ShaderNodeAttribute")
    node.attribute_name = "land"
    mat.node_tree.links.new(node.outputs["Color"], mat.node_tree.nodes["Principled BSDF"].inputs["Base Color"])
    me.materials.append(mat)
    ground = bpy.data.objects.new("Ground", me)
    bpy.context.scene.collection.objects.link(ground)

    # Forces: an arrow each, pointing the way it faces.
    forces = json.load(open(os.path.join(FOLDER, "forces.json")))
    for side in ("Blue", "Red"):
        col = bpy.data.collections.new(f"{side} forces")
        bpy.context.scene.collection.children.link(col)
        for f in (f for f in forces if f["side"] == side):
            e = bpy.data.objects.new(f["name"], None)
            e.empty_display_type = 'SINGLE_ARROW'
            e.empty_display_size = 40
            e.location = (f["x"], -f["z"], f["y"] + 3)
            # The arrow points along local +Z: lay it flat, then turn to its
            # heading (clockwise from north).
            e.rotation_euler = (-math.pi / 2, 0, -math.radians(f["facing"]))
            e.color = (0.2, 0.4, 1, 1) if side == "Blue" else (1, 0.2, 0.2, 1)
            e["side"] = side
            col.objects.link(e)

    # The colours, ready to paint with.
    pal = bpy.data.palettes.new("Map")
    for _, c in LAND:
        pal.colors.new().color = c
    ts = bpy.context.scene.tool_settings
    if ts.vertex_paint is None:
        bpy.ops.object.mode_set  # (no UI in background mode)
    try:
        bpy.context.view_layer.objects.active = ground
        ground.select_set(True)
        bpy.ops.paint.vertex_paint_toggle()
        ts.vertex_paint.palette = pal
        bpy.ops.paint.vertex_paint_toggle()
    except RuntimeError:
        pass

    # Views: the whole map, colours showing, far enough to see it all.
    for screen in bpy.data.screens:
        for area in screen.areas:
            if area.type == 'VIEW_3D':
                for space in area.spaces:
                    if space.type == 'VIEW_3D':
                        space.clip_end = 20000
                        space.clip_start = 1
                        space.shading.type = 'SOLID'
                        space.shading.color_type = 'VERTEX'
                        space.overlay.show_floor = False
    if not bpy.app.background:
        for area in bpy.context.screen.areas:
            if area.type == 'VIEW_3D':
                with bpy.context.temp_override(area=area, region=area.regions[-1]):
                    bpy.ops.view3d.view_all()
    bpy.context.scene.unit_settings.length_unit = 'METERS'

    out = os.path.join(FOLDER, f"{MAP}_sketch.blend")
    if os.path.exists(out):
        print(f"[map sketch] {out} already exists: not saved over. Save this one yourself if you want it.")
    else:
        bpy.ops.wm.save_as_mainfile(filepath=out)
        print(f"[map sketch] saved {out}")


main()
