class_name CommandInput
extends Node3D
## The player's command keys. Selection lives here (it's the player's UI
## state); orders go to the Rust sim, which carries them out.
##
##   Ctrl+1/2/3 = toggle 1/2/3 Section, Ctrl+4 = toggle Platoon HQ
##   Ctrl+M     = selected units move to the point under the crosshair
##   Ctrl+F     = selected units fire at the point under the crosshair
##   Ctrl+G     = selected units take cover from the enemy at the point
##                under the crosshair (behind trees, rocks, sandbags)
##   Hold Q     = command wheel (see CommandWheel)
##   Shift      = held while giving any order: queue it after the units'
##                current orders instead of replacing them

signal selection_changed(unit_ids: PackedInt32Array)
signal order_given(order: String, unit_ids: PackedInt32Array, target: Vector3)

@export var sim: SimBridge
@export var platoon: PlatoonView
@export var player: Player
## How far the crosshair can pick a point (metres).
@export var max_order_range := 1500.0
## How long order markers stay up (seconds).
@export var marker_time := 6.0

var selected := PackedInt32Array()
var last_message := ""

var _markers: Array = []    # [node, time_left]


## Unit ids in key order: 1-3 = rifle sections, 4 = platoon HQ.
func unit_for_key(n: int) -> int:
	var sections := []
	var hq := -1
	for u in platoon.my_units():
		if u.kind == "rifle_section":
			sections.append(u.id)
		elif u.kind == "platoon_hq":
			hq = u.id
	sections.sort()
	if n >= 1 and n <= sections.size():
		return sections[n - 1]
	return hq if n == 4 else -1


func _unhandled_input(event: InputEvent) -> void:
	for n in range(1, 5):
		if event.is_action_pressed("select_unit_%d" % n):
			toggle_unit(unit_for_key(n))
			get_viewport().set_input_as_handled()
			return
	if event.is_action_pressed("order_move"):
		order_move()
		get_viewport().set_input_as_handled()
	elif event.is_action_pressed("order_fire"):
		order_fire()
		get_viewport().set_input_as_handled()
	elif event.is_action_pressed("order_take_cover"):
		order_take_cover()
		get_viewport().set_input_as_handled()


func toggle_unit(unit_id: int) -> void:
	if unit_id < 0:
		return
	var i := selected.find(unit_id)
	if i >= 0:
		selected.remove_at(i)
	else:
		selected.append(unit_id)
	platoon.set_selected_units(selected)
	selection_changed.emit(selected)


func order_move() -> void:
	order_move_to(aim_point(), player.global_rotation.y, queueing())


## Order the selected units to move to `target`, forming up facing `facing`
## (yaw): now, or `after` their current orders.
func order_move_to(target: Vector3, facing: float, after := false) -> void:
	if not _check_selection("move"):
		return
	sim.order_move(selected, target, facing, after)
	_order_feedback("move", target, after)


## Is the player asking to queue (Shift held)?
static func queueing() -> bool:
	return Input.is_key_pressed(KEY_SHIFT)


## The selected units that can take an order (`Order::name`, e.g. "fire"),
## and the names of those that can't.
func split_by_order(order: String) -> Array:
	var can := PackedInt32Array()
	var cannot := PackedStringArray()
	for u in platoon.units:
		if selected.has(u.id):
			if (u.get("orders", PackedStringArray()) as PackedStringArray).has(order):
				can.append(u.id)
			else:
				cannot.append(u.name)
	return [can, cannot]


## Select just this unit (or nothing, with -1).
func select_only(unit_id: int) -> void:
	selected = PackedInt32Array() if unit_id < 0 else PackedInt32Array([unit_id])
	platoon.set_selected_units(selected)
	selection_changed.emit(selected)


func order_fire() -> void:
	order_fire_at_point(aim_point(), queueing())


## Order the selected units to fire one magazine each at `target`: now, or
## `after` their current orders.
func order_fire_at_point(target: Vector3, after := false) -> void:
	if not _check_selection("fire"):
		return
	sim.order_fire_at(selected, target, after)
	_order_feedback("fire", target, after)


func order_take_cover() -> void:
	order_take_cover_from(aim_point(), queueing())


## Order the selected units into cover from an enemy at `threat` (a point on
## the ground): each soldier gets behind the nearest tree, rock or sandbags on
## the far side from it. Now, or `after` their current orders.
func order_take_cover_from(threat: Vector3, after := false) -> void:
	if not _check_selection("take_cover"):
		return
	sim.order_take_cover(selected, threat, after)
	_order_feedback("take_cover", threat, after)


## Set the selected units' fire mode ("hold_fire", "return_fire", "alert"):
## now, or `after` their current orders. It holds through later moves.
func order_fire_mode(mode: String, after := false) -> void:
	if not _check_selection("fire_mode"):
		return
	sim.order_fire_mode(selected, mode, after)
	var calls := PackedStringArray()
	for u in platoon.units:
		if selected.has(u.id):
			calls.append(u.callsign)
	last_message = "%s%s %s" % ["QUEUED " if after else "",
		PlatoonView.fire_mode_text(mode).to_upper(), " ".join(calls)]
	order_given.emit("fire_mode", selected, Vector3.ZERO)


## Change the selected units' formation, e.g. ("arrowhead", "open"): now, or
## `after` their current orders.
func order_formation(shape: String, spacing: String, after := false) -> void:
	if not _check_selection("formation"):
		return
	sim.order_formation(selected, shape, spacing, after)
	var calls := PackedStringArray()
	for u in platoon.units:
		if selected.has(u.id):
			calls.append(u.callsign)
	last_message = "%sFORMATION %s → %s, %s" % ["QUEUED " if after else "", " ".join(calls),
		shape.replace("_", " "), spacing]
	order_given.emit("formation", selected, Vector3.ZERO)


## Point on the ground under the crosshair (or far ahead if aiming at the sky).
func aim_point() -> Vector3:
	var cam := get_viewport().get_camera_3d()
	var from := cam.global_position
	var dir := -cam.global_basis.z
	var q := PhysicsRayQueryParameters3D.create(from, from + dir * max_order_range, 1)
	q.exclude = [player.get_rid()]
	var hit := get_world_3d().direct_space_state.intersect_ray(q)
	if hit:
		return hit.position
	var flat := Vector3(dir.x, 0.0, dir.z).normalized()
	var p := from + flat * 150.0
	return Vector3(p.x, platoon.ground_height(p.x, p.z), p.z)


func selection_text() -> String:
	if selected.is_empty():
		return "none"
	var names := PackedStringArray()
	for u in platoon.units:
		if selected.has(u.id):
			names.append("%s [%s]" % [u.name, u.callsign])
	return ", ".join(names)


## Something is selected, and at least one of the selected units can take
## `order` (the sim refuses it for the rest).
func _check_selection(order: String) -> bool:
	if selected.is_empty():
		last_message = "No unit selected (Ctrl+1-4)"
		return false
	var split := split_by_order(order)
	if (split[0] as PackedInt32Array).is_empty():
		last_message = "%s can't take a %s order" % [", ".join(split[1]), order]
		return false
	return true


func _order_feedback(order: String, target: Vector3, after := false) -> void:
	var split := split_by_order(order)
	var calls := PackedStringArray()
	for u in platoon.units:
		if (split[0] as PackedInt32Array).has(u.id):
			calls.append(u.callsign)
	var dist := player.global_position.distance_to(target)
	last_message = "%s%s %s → %.0f m" % ["QUEUED " if after else "", order.to_upper(),
		" ".join(calls), dist]
	if not (split[1] as PackedStringArray).is_empty():
		last_message += " (not %s)" % ", ".join(split[1])
	_spawn_marker(order + (" (queued)" if after else ""), target, " ".join(calls))
	order_given.emit(order, selected, target)


func _spawn_marker(order: String, target: Vector3, calls: String) -> void:
	var m := Node3D.new()
	var pole := MeshInstance3D.new()
	var cyl := CylinderMesh.new()
	cyl.top_radius = 0.04
	cyl.bottom_radius = 0.04
	cyl.height = 2.5
	var mat := StandardMaterial3D.new()
	mat.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	mat.albedo_color = Color(0.05, 0.05, 0.05) if order.begins_with("move") else Color(1.0, 1.0, 1.0)
	cyl.material = mat
	pole.mesh = cyl
	pole.position.y = 1.25
	m.add_child(pole)
	var ring := MeshInstance3D.new()
	var torus := TorusMesh.new()
	torus.inner_radius = 1.6 if order.begins_with("move") else 2.6
	torus.outer_radius = torus.inner_radius + 0.25
	torus.material = mat
	ring.mesh = torus
	ring.position.y = 0.05
	m.add_child(ring)
	var label := Label3D.new()
	label.text = "%s\n%s" % [order.to_upper(), calls]
	label.billboard = BaseMaterial3D.BILLBOARD_ENABLED
	label.fixed_size = true
	label.pixel_size = 0.0012
	label.font_size = 28
	label.outline_size = 8
	label.no_depth_test = true
	label.position.y = 2.9
	m.add_child(label)
	var scene := get_tree().current_scene
	(scene if scene else get_tree().root).add_child(m)
	m.global_position = target
	_markers.append([m, marker_time])


func _process(delta: float) -> void:
	for i in range(_markers.size() - 1, -1, -1):
		_markers[i][1] -= delta
		if _markers[i][1] <= 0.0:
			_markers[i][0].queue_free()
			_markers.remove_at(i)
