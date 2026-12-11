"""Read a map sketch (made by map_sketch.py, then drawn on) into the files the
map generator builds from.

    art-source/maps/<map>/<map>_sketch.blend
 -> art-source/maps/<map>/sketch/heights.f32   ground, one every 4 m (513 x 513,
                                               rows north to south)
                                land.u8       what's where (LAND in map_sketch.py)
                                places.u8     which town or farm each spot is in
                                              (0: none; n: places.json[n - 1])
                                places.json   the towns and farms
                                roads.json    the roads, traced to lines (x, z)
                                forces.json   who starts where, facing which way

Run it in Blender with the sketch open (Scripting tab, Run Script), or from
the project root:
  & "C:\\Program Files\\Blender Foundation\\Blender 5.3\\blender.exe" -b art-source\\maps\\mortain\\mortain_sketch.blend --python art-source\\scripts\\blender\\read_sketch.py
Then make the map: cargo run --release --bin mapgen -- mortain

World: metres, x east, z south (Blender's -y), y up.
"""

import json
import math
import os

import bpy
import numpy as np
from mathutils import Vector

SIZE_M = 2048.0
N = 513
STEP = SIZE_M / (N - 1)  # 4 m
FIELDS, WOODS, TOWN, ROAD, WATER, OPEN = range(6)
# A grey patch at least this big (m²), after closing the gaps the streets
# make, is a town; smaller ones are farms.
TOWN_AREA_M2 = 12000.0
# Bits of traced road shorter than this that end in nothing are brush
# wobble, not roads (m).
SPUR_M = 14.0


def main():
    path = bpy.data.filepath
    if not path:
        raise SystemExit("Open the sketch (a saved .blend) first.")
    folder = os.path.dirname(path)
    out = os.path.join(folder, "sketch")
    os.makedirs(out, exist_ok=True)

    ground = bpy.data.objects["Ground"]
    me = ground.data
    n = len(me.vertices)
    if n != N * N:
        raise SystemExit(f"Ground has {n} points, expected {N * N}: was it remeshed?")
    co = np.empty(n * 3, np.float32)
    me.vertices.foreach_get("co", co)
    co = co.reshape(N, N, 3)
    # Ground's own transform (in case it was moved).
    mw = np.array(ground.matrix_world, np.float32)
    co = co @ mw[:3, :3].T + mw[:3, 3]
    heights = co[:, :, 2].astype("<f4")

    colours = np.empty(n * 4, np.float32)
    me.color_attributes["land"].data.foreach_get("color", colours)
    colours = colours.reshape(N, N, 4)[:, :, :3]
    palette = np.array([c.color[:] for c in bpy.data.palettes["Map"].colors], np.float32)
    land = ((colours[:, :, None, :] - palette[None, None]) ** 2).sum(-1).argmin(-1).astype(np.uint8)

    places, place_list = find_places(land)
    roads = trace(land == ROAD)
    forces = read_forces()

    heights.tofile(os.path.join(out, "heights.f32"))
    land.tofile(os.path.join(out, "land.u8"))
    places.astype(np.uint8).tofile(os.path.join(out, "places.u8"))
    dump(os.path.join(out, "places.json"), place_list)
    dump(os.path.join(out, "roads.json"), roads)
    dump(os.path.join(out, "forces.json"), forces)
    km = sum(length(r) for r in roads) / 1000.0
    towns = sum(p["kind"] == "town" for p in place_list)
    print(f"read {path}: {len(roads)} roads ({km:.1f} km), {towns} towns, "
          f"{len(place_list) - towns} farms, {len(forces)} forces -> {out}")
    return {"roads": len(roads), "road_km": round(km, 2), "towns": towns,
            "farms": len(place_list) - towns, "forces": len(forces)}


def dump(path, value):
    with open(path, "w") as f:
        json.dump(value, f, indent=1)


def world(r, c):
    """A sample (row, column) as a spot (x, z)."""
    return [round(float(c) * STEP - SIZE_M / 2, 2), round(float(r) * STEP - SIZE_M / 2, 2)]


# ---------------------------------------------------------------- masks

def shift(m, dr, dc, fill=False):
    out = np.full_like(m, fill)
    rs = slice(max(dr, 0), N + min(dr, 0))
    rd = slice(max(-dr, 0), N + min(-dr, 0))
    cs = slice(max(dc, 0), N + min(dc, 0))
    cd = slice(max(-dc, 0), N + min(-dc, 0))
    out[rs, cs] = m[rd, cd]
    return out


def grow(m, r):
    out = m.copy()
    for dr in range(-r, r + 1):
        for dc in range(-r, r + 1):
            if dr * dr + dc * dc <= r * r:
                out |= shift(m, dr, dc)
    return out


def shrink(m, r):
    return ~grow(~m, r)


def label(m):
    """Connected parts of a mask (8 neighbours): ids from 1, and the count."""
    ids = np.zeros(m.shape, np.int32)
    count = 0
    todo = np.argwhere(m)
    for r0, c0 in todo:
        if ids[r0, c0]:
            continue
        count += 1
        stack = [(r0, c0)]
        ids[r0, c0] = count
        while stack:
            r, c = stack.pop()
            for dr in (-1, 0, 1):
                for dc in (-1, 0, 1):
                    rr, cc = r + dr, c + dc
                    if 0 <= rr < N and 0 <= cc < N and m[rr, cc] and not ids[rr, cc]:
                        ids[rr, cc] = count
                        stack.append((rr, cc))
    return ids, count


def find_places(land):
    """Towns and farms: grey patches, joined across the streets inside them."""
    grey = land == TOWN
    built = grey | ((land == ROAD) & grow(grey, 2))
    closed = shrink(grow(built, 3), 3) & (grey | (land == ROAD))
    ids, count = label(closed)
    places = np.zeros((N, N), np.int32)
    out = []
    for k in range(1, count + 1):
        cells = np.argwhere(ids == k)
        if not (land[ids == k] == TOWN).any():
            continue
        area = len(cells) * STEP * STEP
        r, c = cells.mean(0)
        out.append({
            "kind": "town" if area >= TOWN_AREA_M2 else "farm",
            "centre": world(r, c),
            "area_m2": round(area),
        })
        places[ids == k] = len(out)
    return places, out


# ---------------------------------------------------------------- roads

def thin(m):
    """Zhang-Suen thinning: a mask worn down to lines one sample wide."""
    m = m.copy()
    while True:
        changed = False
        for step in (0, 1):
            p = [shift(m, dr, dc) for dr, dc in
                 ((-1, 0), (-1, 1), (0, 1), (1, 1), (1, 0), (1, -1), (0, -1), (-1, -1))]
            b = sum(q.astype(np.int8) for q in p)
            a = sum(((~p[i]) & p[(i + 1) % 8]).astype(np.int8) for i in range(8))
            if step == 0:
                c1 = ~(p[0] & p[2] & p[4])
                c2 = ~(p[2] & p[4] & p[6])
            else:
                c1 = ~(p[0] & p[2] & p[6])
                c2 = ~(p[0] & p[4] & p[6])
            gone = m & (b >= 2) & (b <= 6) & (a == 1) & c1 & c2
            if gone.any():
                m &= ~gone
                changed = True
        if not changed:
            return m


NEIGHBOURS = [(-1, 0), (-1, 1), (0, 1), (1, 1), (1, 0), (1, -1), (0, -1), (-1, -1)]


def trace(mask):
    """Roads as lines: thin the paint, then follow it from crossing to crossing."""
    pts = {tuple(p) for p in np.argwhere(thin(mask))}

    def nbrs(p):
        return [(p[0] + dr, p[1] + dc) for dr, dc in NEIGHBOURS if (p[0] + dr, p[1] + dc) in pts]

    # Crossings and ends: samples without exactly two neighbours, a cluster
    # of them counted as one.
    cluster = {}
    groups = []
    for p in pts:
        if len(nbrs(p)) == 2 or p in cluster:
            continue
        k = len(groups)
        group, stack = [], [p]
        cluster[p] = k
        while stack:
            q = stack.pop()
            group.append(q)
            for r in nbrs(q):
                if len(nbrs(r)) != 2 and r not in cluster:
                    cluster[r] = k
                    stack.append(r)
        groups.append(group)
    centre = [tuple(np.mean(g, 0)) for g in groups]

    # Edges: runs of two-neighbour samples between clusters.
    edges = []
    used = set()
    for p, k in cluster.items():
        for q in nbrs(p):
            if q in cluster or q in used:
                continue
            path = [q]
            used.add(q)
            prev, cur = p, q
            end = None
            while True:
                nxt = [r for r in nbrs(cur) if r != prev and r not in used]
                hit = [r for r in nxt if r in cluster]
                if hit and (len(path) > 1 or cluster[hit[0]] != k or len(nxt) == 1):
                    end = cluster[hit[0]]
                    break
                nxt = [r for r in nxt if r not in cluster]
                if not nxt:
                    break
                prev, cur = cur, nxt[0]
                used.add(cur)
                path.append(cur)
            if end is None:
                continue
            edges.append([k, end, [centre[k]] + path + [centre[end]]])
    # Loops with no crossing on them (a ring road drawn on its own).
    for p in pts:
        if p in cluster or p in used:
            continue
        path, prev, cur = [p], None, p
        used.add(p)
        while True:
            nxt = [r for r in nbrs(cur) if r != prev and r not in used]
            if not nxt:
                break
            prev, cur = cur, nxt[0]
            used.add(cur)
            path.append(cur)
        if len(path) > 3:
            k = len(centre)
            centre.append(p)
            edges.append([k, k, path + [p]])

    def ends_at(k):
        return sum((e[0] == k) + (e[1] == k) for e in edges)

    def run_m(e):
        return sum(math.hypot(b[0] - a[0], b[1] - a[1]) for a, b in zip(e[2], e[2][1:])) * STEP

    for _ in range(6):
        # Cut brush wobble (short dead ends) and join runs that only pass
        # through a "crossing" two roads meet at.
        before = len(edges)
        edges = [e for e in edges
                 if not (run_m(e) < SPUR_M and len(edges) > 1
                         and e[0] != e[1] and 1 in (ends_at(e[0]), ends_at(e[1]))
                         and max(ends_at(e[0]), ends_at(e[1])) > 1)]
        joined = True
        while joined:
            joined = False
            for k in range(len(centre)):
                at = [i for i, e in enumerate(edges) if k in (e[0], e[1])]
                if len(at) != 2 or at[0] == at[1]:
                    continue
                a, b = edges[at[0]], edges[at[1]]
                if a is b or (a[0] == a[1]) or (b[0] == b[1]):
                    continue
                pa = a[2] if a[1] == k else a[2][::-1]
                pb = b[2] if b[0] == k else b[2][::-1]
                ka = a[0] if a[1] == k else a[1]
                kb = b[1] if b[0] == k else b[0]
                edges = [e for i, e in enumerate(edges) if i not in at]
                edges.append([ka, kb, pa + pb[1:]])
                joined = True
                break
        if len(edges) == before:
            break

    out = []
    for _, _, path in edges:
        xy = [world(r, c) for r, c in path]
        if len(xy) < 2 or length(xy) < SPUR_M:
            continue
        out.append(soften(simplify(xy, 1.5)))
    return out


def simplify(pts, tol):
    """Douglas-Peucker: drop points within `tol` of the line."""
    if len(pts) < 3:
        return pts
    a, b = np.array(pts[0]), np.array(pts[-1])
    ab = b - a
    L = np.hypot(*ab)
    best, idx = 0.0, 0
    for i in range(1, len(pts) - 1):
        p = np.array(pts[i])
        if L < 1e-6:
            d = np.hypot(*(p - a))
        else:
            d = abs(ab[0] * (p - a)[1] - ab[1] * (p - a)[0]) / L
        if d > best:
            best, idx = d, i
    if best <= tol:
        return [pts[0], pts[-1]]
    return simplify(pts[: idx + 1], tol)[:-1] + simplify(pts[idx:], tol)


def soften(pts):
    """Round the corners (Chaikin, twice), keeping the ends where they are."""
    for _ in range(2):
        if len(pts) < 3:
            break
        out = [pts[0]]
        for p, q in zip(pts, pts[1:]):
            out.append([p[0] * 0.75 + q[0] * 0.25, p[1] * 0.75 + q[1] * 0.25])
            out.append([p[0] * 0.25 + q[0] * 0.75, p[1] * 0.25 + q[1] * 0.75])
        out.append(pts[-1])
        pts = out[:1] + out[2:-2] + out[-1:] if len(out) > 4 else out
    return [[round(x, 2), round(z, 2)] for x, z in pts]


def length(line):
    return sum(math.hypot(b[0] - a[0], b[1] - a[1]) for a, b in zip(line, line[1:]))


# ---------------------------------------------------------------- forces

def read_forces():
    out = []
    for side, coll in (("Blue", "Blue forces"), ("Red", "Red forces")):
        c = bpy.data.collections.get(coll)
        if c is None:
            continue
        for o in sorted(c.all_objects, key=lambda o: natural(o.name)):
            if o.type != "EMPTY":
                continue
            loc = o.matrix_world.translation
            # The arrow points along its local +z, laid flat by map_sketch.py.
            d = o.matrix_world.to_3x3() @ Vector((0.0, 0.0, 1.0))
            facing = math.degrees(math.atan2(d.x, d.y)) % 360.0
            out.append({
                "name": o.name,
                "side": o.get("side", side),
                "x": round(loc.x, 2),
                "z": round(-loc.y, 2),
                "facing": round(facing, 1),
            })
    return out


def natural(name):
    import re
    return [int(t) if t.isdigit() else t for t in re.split(r"(\d+)", name)]


if __name__ == "__main__":
    result = main()
