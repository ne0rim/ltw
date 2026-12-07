"""Build the officer's M16A2 with a 2.5x optical sight (flat-top, combat optic).

Starts from YOUR hand-edited art-source/weapons/m16a2/m16a2.blend (so your
edits to the rifle carry over; if it doesn't exist the rifle is built from the
kit), swaps the carry handle and rear sight for a flat-top rail, and adds a
short wide-bodied fixed 2.5x combat optic on a clamp mount.

Always writes art-source/weapons/m16a2_optic/m16a2_optic_generated.blend. The
first run also creates m16a2_optic.blend (yours to hand-edit) and exports the
game .glb from it; after that export your edits with
  .\\art-source\\scripts\\export-weapon.ps1 m16a2_optic

Run from anywhere:
  blender --background --factory-startup --python art-source/scripts/blender/build_m16a2_optic.py -- [--previews DIR]

The optic's axis is parallel to the bore, 80 mm above it. Sockets added:
  socket_optic_eyepiece / socket_optic_objective   the sight line (rear, front)
  socket_optic_eye                                  where the eye sits when aiming
"""

import math
import os
import sys

import bpy

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ar15_kit as kit  # noqa: E402
import build_m16a2 as base  # noqa: E402

ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
BASE_HAND = kit.weapon_paths(ROOT, "m16a2")["hand"]

WEAPON_ID = "m16a2_optic"
MAGNIFICATION = 2.5

# Optic layout (mm, rifle space: +Y muzzle, +Z up). A short, wide-bodied
# fixed-power combat optic on a clamp mount, on a flat-top rail that replaces
# the carry handle.
AXIS_Z = 80.0          # optic centre line
EYEPIECE_Y = -40.0     # rear face of the rubber eyecup
OBJECTIVE_Y = 129.0    # front face of the objective
EYE_RELIEF = 60.0      # eye behind the eyecup when aiming

# Parts of the base rifle the flat-top doesn't have (carry handle, rear sight).
REMOVE_PREFIXES = ("carry_handle", "rear_sight", "elevation_drum", "windage_knob")

EXTRAS = {
    **base.EXTRAS,
    "weapon_id": WEAPON_ID,
    "display_name": "M16A2 (2.5x optic)",
    "optic": "fixed 2.5x combat optic",
    "optic_magnification": MAGNIFICATION,
}


def load_rifle():
    """Open the hand-edited M16A2, or build it from the kit. Returns the armature."""
    if os.path.exists(BASE_HAND):
        bpy.ops.wm.open_mainfile(filepath=BASE_HAND)
        print(f"[{WEAPON_ID}] starting from {BASE_HAND}")
    else:
        kit.reset_scene()
        parts, sockets = kit.build_ar15(base.SPEC)
        kit.apply_all([o for o, _ in parts.values()])
        kit.rig("M16A2", parts, sockets, base.EXTRAS)
        print(f"[{WEAPON_ID}] no hand-edited m16a2.blend; built the rifle from the kit")
    arm = next(o for o in bpy.data.objects if o.type == 'ARMATURE')
    # Start clean: rest pose, no action left assigned.
    if arm.animation_data:
        arm.animation_data.action = None
    for pb in arm.pose.bones:
        pb.location = (0, 0, 0)
        pb.rotation_quaternion = (1, 0, 0, 0)
    return arm


def _boxy(n=3.2, segs=48):
    """Radius multiplier per lathe segment for a rounded-square section."""
    def k(i):
        a = 2 * math.pi * i / segs
        return 1.0 / (abs(math.cos(a)) ** n + abs(math.sin(a)) ** n) ** (1.0 / n)
    return k


def build_scope():
    """Flat-top rail, clamp mount and optic. Returns a list of objects."""
    M = kit.standard_materials()
    glass = kit.material("optic_glass", (0.015, 0.03, 0.045), 0.9, 0.06)
    rubber = kit.material("optic_rubber", (0.022, 0.022, 0.022), 0.0, 0.85)
    z = AXIS_Z
    parts = []

    def add(obj):
        parts.append(obj)
        return obj

    # ---- Flat-top rail on the upper receiver (top at z 15) ----
    add(kit.bevel(kit.box("optic_rail_base", 4, 168, 14, 20, -8.5, 8.5, M["receiver"]), 0.8))
    for i, y in enumerate(range(8, 164, 10)):
        add(kit.bevel(kit.box(f"optic_rail_tooth_{i:02d}", y, y + 5.3, 19, 24, -10.6, 10.6, M["receiver"]), 0.5))

    # ---- Clamp mount: jaws on the rail, a tall block up to the optic ----
    add(kit.bevel(kit.box("optic_mount_jaws", 30, 112, 15, 28, -13.5, 13.5, M["receiver"]), 1.2))
    add(kit.bevel(kit.prism("optic_mount_block", [
        (34, 27), (108, 27), (104, z - 18), (38, z - 18),
    ], 24.0, M["receiver"]), 2.0))
    # Throw-lever knobs on the right side, as in the reference photo
    add(kit.bevel(kit.tube_x("optic_mount_knob_front", 13, 24, 10.5, 92, 30, M["steel"], segs=28), 1.0))
    add(kit.bevel(kit.tube_x("optic_mount_knob_rear", 13, 20, 7.0, 48, 30, M["steel"], segs=24), 0.8))
    add(kit.bevel(kit.box("optic_mount_lever", 48, 92, 27, 33, 13.5, 16.5, M["steel"]), 0.8))

    # ---- Body: wide, rounded-square housing ----
    boxy = _boxy()
    body = kit.lathe_y("optic_body", [
        (-6, 21.5), (-3, 24.5), (4, 27.0), (118, 27.0), (123, 26.4), (127, 24.6), (OBJECTIVE_Y, 23.4),
    ], M["receiver"], segs=48, z=z, radius_pattern=boxy)
    kit.smooth(body, 35)
    add(body)
    # Objective rim, recessed glass
    add(kit.lathe_y("optic_objective_rim", [
        (OBJECTIVE_Y - 2, 24.0), (OBJECTIVE_Y + 3, 24.0), (OBJECTIVE_Y + 3, 20.5), (OBJECTIVE_Y + 1, 20.5),
    ], M["receiver"], segs=48, z=z))
    add(kit.tube_y("optic_lens_objective", OBJECTIVE_Y, OBJECTIVE_Y + 1.6, 20.6, glass, z=z, segs=48))

    # Top housing (raised ridge along the body) with a small back-up sight
    add(kit.bevel(kit.prism("optic_top_housing", [
        (14, z + 20), (24, z + 32), (106, z + 32), (116, z + 20),
    ], 26.0, M["receiver"]), 3.0))
    add(kit.bevel(kit.box("optic_backup_front_post", 104, 109, z + 31, z + 39, -1.6, 1.6, M["steel"]), 0.4))
    add(kit.bevel(kit.box("optic_backup_rear_ears", 22, 28, z + 31, z + 37, -6, 6, M["steel"]), 0.5))
    # Adjustment dial on the left
    add(kit.bevel(kit.tube_x("optic_dial_left", -33, -26, 9.0, 70, z, M["steel"], segs=28), 0.8))

    # ---- Rubber eyecup, ribbed ----
    # Flares out toward the shooter's eye, like the reference photo.
    stations = [(EYEPIECE_Y, 23.0), (EYEPIECE_Y + 2, 26.0)]
    y = EYEPIECE_Y + 4
    rib = True
    while y < -8:
        flare = 2.5 * (-8 - y) / (-8 - EYEPIECE_Y)
        stations.append((y, (23.8 if rib else 22.8) + flare))
        y += 3.0
        rib = not rib
    stations += [(-7, 22.4), (-4, 21.0)]
    cup = kit.lathe_y("optic_eyecup", stations, rubber, segs=48, z=z)
    kit.smooth(cup, 50)
    add(cup)
    add(kit.tube_y("optic_lens_eyepiece", EYEPIECE_Y + 4, EYEPIECE_Y + 5, 16.0, glass, z=z, segs=40))
    return parts


def attach(arm, objs, bone="root"):
    """Skin each object 100% to `bone` and parent it to the armature (like kit.rig)."""
    for obj in objs:
        vg = obj.vertex_groups.new(name=bone)
        vg.add(list(range(len(obj.data.vertices))), 1.0, 'REPLACE')
        mod = obj.modifiers.new("Armature", 'ARMATURE')
        mod.object = arm
        obj.parent = arm


def add_sockets(arm):
    sockets = {
        "socket_optic_eyepiece": (0, EYEPIECE_Y, AXIS_Z),
        "socket_optic_objective": (0, OBJECTIVE_Y, AXIS_Z),
        "socket_optic_eye": (0, EYEPIECE_Y - EYE_RELIEF, AXIS_Z),
    }
    for name, (x, y, zz) in sockets.items():
        old = bpy.data.objects.get(name)
        if old:
            bpy.data.objects.remove(old, do_unlink=True)
        e = kit._link(bpy.data.objects.new(name, None))
        e.empty_display_type = 'ARROWS'
        e.empty_display_size = 0.02
        e.location = (kit.mm(x), kit.mm(y), kit.mm(zz))
        e.parent = arm


def main(argv):
    previews = None
    if "--previews" in argv:
        previews = argv[argv.index("--previews") + 1]

    arm = load_rifle()
    for old in [o for o in bpy.data.objects
                if o.name.startswith("optic_") or o.name.startswith(REMOVE_PREFIXES)]:
        bpy.data.objects.remove(old, do_unlink=True)   # carry handle off; old optic parts
    for name in ("socket_rear_aperture", "socket_top_mount"):
        if bpy.data.objects.get(name):
            bpy.data.objects.remove(bpy.data.objects[name], do_unlink=True)
    scope = build_scope()
    kit.apply_all(scope)
    attach(arm, scope)
    add_sockets(arm)
    for k, v in EXTRAS.items():
        arm[k] = v
    arm.name = "M16A2_Optic"
    arm.data.name = "M16A2_Optic_rig"

    tris = 0
    for obj in scope:
        obj.data.calc_loop_triangles()
        tris += len(obj.data.loop_triangles)
    print(f"[{WEAPON_ID}] added {len(scope)} optic parts ({tris} tris), {MAGNIFICATION}x")

    kit.save_outputs(ROOT, WEAPON_ID)

    if previews:
        os.makedirs(previews, exist_ok=True)
        for p in kit.render_previews(os.path.join(previews, WEAPON_ID)):
            print(f"[{WEAPON_ID}] preview", p)


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else [])
