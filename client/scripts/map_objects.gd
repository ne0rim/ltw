@tool
class_name MapObjects
extends Node3D
## Shows the map's objects (barricades, ammo boxes, trees, boulders) around a
## focus (the player, or the dev camera). The core owns where things are and
## what they do (for example what stops bullets); this node only shows them
## and gives the player something to bump into.
##
## Drawing is batched so a whole wood costs a few draw calls, not thousands:
##   - Trees and boulders are drawn as MultiMeshes, one per mesh part (trunk,
##     crown, rock...) per `tile_m` tile. Tiles within `view_radius_m` of the
##     focus are built, and freed once more than `keep_margin_m` further out.
##   - Their collision (no meshes) is only built within `collision_radius_m`
##     of the player: only the player's body needs it (shots are traced by
##     the core).
##   - Barricades and ammo boxes are few: ordinary nodes, streamed by distance.
## The check repeats whenever the focus has moved `recheck_distance_m`.
##
## In the editor it shows every object of the scene's map (Main's `map_id`)
## from the map files, so you can see them while editing.
##
## Trees and boulders use the models in `tree_models` / `boulder_models` if
## any are set (object variant n uses model n, wrapping), scaled to the size
## the core gives them; otherwise simple stand-in shapes. Models should stand
## on their origin with their front facing -Z; each of their meshes becomes a
## batch (with the mesh's own materials). Collision always matches the core:
## the trunk for a tree, the box for a boulder.

const AMMO_BOX_SCENE := preload("res://scenes/props/ammo_box.tscn")
## Sandbag colour.
const BARRICADE_COLOR := Color(0.52, 0.47, 0.35)

@export var sim: SimBridge
@export var player: Player
## What objects stream around (the player unless set, e.g. the dev camera).
var focus: Node3D
## Objects closer than this are shown (m).
@export var view_radius_m := 600.0
## Shown objects are kept until this much further away, so objects at the edge
## don't flicker in and out (m).
@export var keep_margin_m := 50.0
## Look again after the focus has moved this far (m).
@export var recheck_distance_m := 20.0
## Trees and boulders are batched in square tiles this wide (m).
@export var tile_m := 128.0
## Tree and boulder collision is built this close to the player (m).
@export var collision_radius_m := 150.0
@export_tool_button("Reload map") var _reload_map_button := reload_editor_map

@export_group("Models")
## Tree models, one per variant (scaled to each tree's height).
@export var tree_models: Array[PackedScene] = []
## Boulder models, one per variant (scaled to each boulder's size).
@export var boulder_models: Array[PackedScene] = []
## Trees and boulders aren't drawn beyond this distance (m).
@export var nature_draw_distance_m := 500.0

var _props := {}       # object id -> Node3D (barricades, ammo boxes)
var _tiles := {}       # Vector2i -> Node3D holding the tile's batches
var _tile_counts := {} # Vector2i -> objects drawn in the tile
var _colliders := {}   # object id -> StaticBody3D (trees, boulders)
var _checked_at := Vector3.INF
var _collision_checked_at := Vector3.INF
var _sandbags: StandardMaterial3D
# Stand-in meshes, shared by every tree and boulder (made on first use).
var _stand_ins := {}
# Model parts per (kind, variant): {parts: [[mesh, Transform3D]], size: Vector3}.
var _model_parts := {}


func _ready() -> void:
	_sandbags = StandardMaterial3D.new()
	_sandbags.albedo_color = BARRICADE_COLOR
	_sandbags.roughness = 0.95
	if Engine.is_editor_hint():
		reload_editor_map()


## Editor: show every object of the scene's map, from the map files.
func reload_editor_map() -> void:
	_clear()
	var root: Node = owner if owner else get_tree().edited_scene_root
	var id: String = str(root.get("map_id")) if root and root.get("map_id") else ""
	var file := MapFile.new()
	if id == "" or not file.open(id):
		return
	var by_tile := {}
	for o in file.get_map_objects():
		if o.kind == "tree" or o.kind == "boulder":
			var key := _tile_of(o.position)
			if not by_tile.has(key):
				by_tile[key] = []
			by_tile[key].append(o)
		else:
			var node := _build_prop(o)
			if node:
				_props[o.id] = node
	for key in by_tile:
		_build_tile(key, by_tile[key])


## Forget everything shown and look again (after a new map is loaded).
func reset() -> void:
	_clear()
	_checked_at = Vector3.INF
	_collision_checked_at = Vector3.INF
	refresh()


func _clear() -> void:
	for group in [_props, _tiles, _colliders]:
		for node in group.values():
			node.queue_free()
		group.clear()
	_tile_counts.clear()


func _process(_delta: float) -> void:
	if Engine.is_editor_hint():
		return  # no streaming while editing: everything is shown
	var f := _focus_node()
	if f and f.global_position.distance_to(_checked_at) >= recheck_distance_m:
		refresh()
	if player and player.global_position.distance_to(_collision_checked_at) >= recheck_distance_m:
		_refresh_collision()


## Show what came into range around the focus and drop what left it.
func refresh() -> void:
	if Engine.is_editor_hint() or not sim or not _focus_node():
		return
	var here := _focus_node().global_position
	_checked_at = here
	var reach := view_radius_m + keep_margin_m

	# Barricades and ammo boxes.
	var keep := {}
	var nature := {}  # tile -> objects in it
	for o in sim.get_map_objects_near(here, reach + tile_m):
		if o.kind == "tree" or o.kind == "boulder":
			var key := _tile_of(o.position)
			if not nature.has(key):
				nature[key] = []
			nature[key].append(o)
			continue
		if _flat(o.position, here) > reach:
			continue
		keep[o.id] = true
		if _flat(o.position, here) <= view_radius_m and not _props.has(o.id):
			var node := _build_prop(o)
			if node:
				_props[o.id] = node
	for id in _props.keys():
		if not keep.has(id):
			_props[id].queue_free()
			_props.erase(id)

	# Tree and boulder tiles: build those near enough, drop those too far.
	var half_diag := tile_m * 0.7072
	for key in nature:
		var d := _flat(_tile_centre(key), here)
		if d - half_diag <= view_radius_m and not _tiles.has(key):
			_build_tile(key, nature[key])
	for key in _tiles.keys():
		if _flat(_tile_centre(key), here) - half_diag > reach:
			_tiles[key].queue_free()
			_tiles.erase(key)
			_tile_counts.erase(key)


## Collision for trees and boulders near the player.
func _refresh_collision() -> void:
	if Engine.is_editor_hint() or not sim or not player:
		return
	var here := player.global_position
	_collision_checked_at = here
	var keep := {}
	for o in sim.get_map_objects_near(here, collision_radius_m + keep_margin_m):
		if o.kind != "tree" and o.kind != "boulder":
			continue
		keep[o.id] = true
		if not _colliders.has(o.id) and _flat(o.position, here) <= collision_radius_m:
			var body := _collider(o)
			add_child(body)
			_colliders[o.id] = body
	for id in _colliders.keys():
		if not keep.has(id):
			_colliders[id].queue_free()
			_colliders.erase(id)


## How many objects are shown right now (for the dev panel and tests).
func shown_count() -> int:
	var n := _props.size()
	for c in _tile_counts.values():
		n += c
	return n


## How many batches (MultiMeshes) draw the trees and boulders.
func batch_count() -> int:
	var n := 0
	for tile in _tiles.values():
		n += tile.get_child_count()
	return n


# ------------------------------------------------------------------ tiles

func _tile_of(p: Vector3) -> Vector2i:
	return Vector2i(floori(p.x / tile_m), floori(p.z / tile_m))


func _tile_centre(key: Vector2i) -> Vector3:
	return Vector3((key.x + 0.5) * tile_m, 0.0, (key.y + 0.5) * tile_m)


## One tile's trees and boulders: every mesh part they use becomes one
## MultiMesh holding all of that part's copies in the tile.
func _build_tile(key: Vector2i, objects: Array) -> void:
	var batches := {}  # mesh -> Array[Transform3D]
	var count := 0
	for o in objects:
		if _tile_of(o.position) != key:
			continue
		count += 1
		for part in _parts(o):
			var mesh: Mesh = part[0]
			if not batches.has(mesh):
				batches[mesh] = []
			batches[mesh].append(part[1])
	var tile := Node3D.new()
	tile.name = "Tile_%d_%d" % [key.x, key.y]
	for mesh in batches:
		var xforms: Array = batches[mesh]
		var mm := MultiMesh.new()
		mm.transform_format = MultiMesh.TRANSFORM_3D
		mm.mesh = mesh
		mm.instance_count = xforms.size()
		for i in xforms.size():
			mm.set_instance_transform(i, xforms[i])
		var mmi := MultiMeshInstance3D.new()
		mmi.multimesh = mm
		mmi.visibility_range_end = nature_draw_distance_m
		tile.add_child(mmi)
	add_child(tile)
	_tiles[key] = tile
	_tile_counts[key] = count


## The meshes that draw one tree or boulder, each with its world transform.
func _parts(o: Dictionary) -> Array:
	var at := Transform3D(Basis(Vector3.UP, o.yaw), o.position)
	var out := []
	if o.kind == "tree":
		var height: float = o.height
		if not tree_models.is_empty():
			var model := _model(tree_models, "tree", int(o.variant))
			var s: Vector3 = model.size
			var fit := Vector3.ONE * (height / s.y if s.y > 0.001 else 1.0)
			for part in model.parts:
				out.append([part[0], at * Transform3D(Basis.from_scale(fit)) * part[1]])
			return out
		var trunk_r: float = o.length * 0.5
		var canopy: float = o.canopy
		out.append([_stand_in("trunk"), at * _box(0.25 * height,
			Vector3(trunk_r * 2.0, height * 0.5, trunk_r * 2.0))])
		if int(o.variant) % 2 == 0:
			out.append([_stand_in("cone"), at * _box(height * 0.6,
				Vector3(canopy * 2.0, height * 0.8, canopy * 2.0))])
		else:
			out.append([_stand_in("crown"), at * _box(height - canopy * 0.85,
				Vector3(canopy * 2.0, canopy * 1.7, canopy * 2.0))])
		return out
	# A boulder.
	var size := Vector3(o.length, o.height, o.thickness)
	if not boulder_models.is_empty():
		var model := _model(boulder_models, "boulder", int(o.variant))
		var s: Vector3 = model.size
		var fit := Vector3.ONE
		if s.x > 0.001 and s.y > 0.001 and s.z > 0.001:
			fit = Vector3(size.x / s.x, size.y / s.y, size.z / s.z)
		for part in model.parts:
			out.append([part[0], at * Transform3D(Basis.from_scale(fit)) * part[1]])
		return out
	out.append([_stand_in("rock_%d" % (int(o.variant) % 4)), at * _box(size.y * 0.5, size)])
	return out


## A unit mesh scaled to `size`, raised so its middle is `centre_y` up.
func _box(centre_y: float, size: Vector3) -> Transform3D:
	return Transform3D(Basis.from_scale(size), Vector3(0.0, centre_y, 0.0))


## A model's meshes (with their transforms inside the model) and its size,
## worked out once per variant.
func _model(models: Array[PackedScene], kind: String, variant: int) -> Dictionary:
	var key := "%s_%d" % [kind, variant % models.size()]
	if _model_parts.has(key):
		return _model_parts[key]
	var root: Node3D = models[variant % models.size()].instantiate()
	var parts := []
	var bounds := AABB()
	var first := true
	for m in root.find_children("*", "MeshInstance3D", true, false):
		var mi := m as MeshInstance3D
		if not mi.mesh:
			continue
		# The mesh's transform relative to the model's root.
		var xf := mi.transform
		var p := mi.get_parent()
		while p and p != root:
			if p is Node3D:
				xf = (p as Node3D).transform * xf
			p = p.get_parent()
		parts.append([mi.mesh, xf])
		var box := xf * mi.get_aabb()
		bounds = box if first else bounds.merge(box)
		first = false
	root.free()
	var entry := {"parts": parts, "size": bounds.size}
	_model_parts[key] = entry
	return entry


## Collision for a tree (its trunk) or boulder (its box), as the core has it.
func _collider(o: Dictionary) -> StaticBody3D:
	var body := StaticBody3D.new()
	body.name = "%s_%d" % [String(o.kind).capitalize(), o.id]
	body.position = o.position
	body.rotation.y = o.yaw
	var col := CollisionShape3D.new()
	if o.kind == "tree":
		var shape := CylinderShape3D.new()
		shape.radius = o.length * 0.5
		shape.height = o.height
		col.shape = shape
		col.position.y = o.height * 0.5
	else:
		var shape := BoxShape3D.new()
		shape.size = Vector3(o.length, o.height, o.thickness)
		col.shape = shape
		col.position.y = o.height * 0.5
	body.add_child(col)
	return body


# ------------------------------------------------------------------ props

func _build_prop(o: Dictionary) -> Node3D:
	match o.kind:
		"barricade":
			var b := _barricade(o)
			add_child(b)
			return b
		"ammo_box":
			var box: AmmoBox = AMMO_BOX_SCENE.instantiate()
			box.sim = sim
			box.player = player
			add_child(box)
			box.global_position = o.position
			box.rotation.y = o.yaw
			return box
	push_warning("MapObjects: no look for '%s'" % o.kind)
	return null


## Unit-sized stand-in meshes (1 m across and tall), made once.
func _stand_in(kind: String) -> Mesh:
	if _stand_ins.has(kind):
		return _stand_ins[kind]
	var mesh: PrimitiveMesh
	var mat := StandardMaterial3D.new()
	mat.roughness = 0.95
	match kind:
		"trunk":
			var c := CylinderMesh.new()
			c.top_radius = 0.35
			c.bottom_radius = 0.5
			c.height = 1.0
			c.radial_segments = 8
			mesh = c
			mat.albedo_color = Color(0.32, 0.24, 0.17)
		"cone":
			var c := CylinderMesh.new()
			c.top_radius = 0.0
			c.bottom_radius = 0.5
			c.height = 1.0
			c.radial_segments = 8
			mesh = c
			mat.albedo_color = Color(0.17, 0.30, 0.17)
		"crown":
			var s := SphereMesh.new()
			s.radius = 0.5
			s.height = 1.0
			s.radial_segments = 10
			s.rings = 6
			mesh = s
			mat.albedo_color = Color(0.22, 0.36, 0.18)
		_:
			# Rocks: low-segment spheres look like faceted stones; the
			# variant changes the facets.
			var v := int(kind.get_slice("_", 1))
			var s := SphereMesh.new()
			s.radius = 0.5
			s.height = 1.0
			s.radial_segments = 5 + v
			s.rings = 3 + v % 2
			mesh = s
			mat.albedo_color = Color(0.42, 0.41, 0.39).darkened(0.08 * v)
	mesh.material = mat
	_stand_ins[kind] = mesh
	return mesh


## A low sandbag wall: length across its front (local X), its front facing
## local -Z (the object's yaw), standing on its position.
func _barricade(o: Dictionary) -> Node3D:
	var size := Vector3(o.length, o.height, o.thickness)
	var body := StaticBody3D.new()
	body.name = "Barricade_%d" % o.id
	body.position = o.position
	body.rotation.y = o.yaw

	var mesh := BoxMesh.new()
	mesh.size = size
	mesh.material = _sandbags
	var view := MeshInstance3D.new()
	view.mesh = mesh
	view.position.y = size.y * 0.5
	body.add_child(view)

	var shape := BoxShape3D.new()
	shape.size = size
	var col := CollisionShape3D.new()
	col.shape = shape
	col.position.y = size.y * 0.5
	body.add_child(col)
	return body


func _flat(a: Vector3, b: Vector3) -> float:
	return Vector2(a.x - b.x, a.z - b.z).length()


func _focus_node() -> Node3D:
	return focus if focus else player
