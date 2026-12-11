class_name TacticalMap
extends Control
## Full-screen 2D map of the current map area: a height map with contours,
## every soldier in the platoon, unit orders, and a panel of unit stats.
## North (-Z) is up. Open and close it with `toggle()` (the HUD binds T).
##
## Enemy soldiers are shown in red. (Until sight exists the map shows all of
## them; later it will only show what your side has spotted.)
##
## Mouse: left-click a soldier to select their unit (Shift+click adds or
## removes), left-click empty ground to clear the selection, right-click to
## move the selected units there. They form up facing the way they travel.
##
## Edit mode (dev mode only): units of either side can be selected (Alt+click
## picks the whole platoon) and right-click puts them down there at once,
## keeping their formation and facing away from where they were. Their AI
## platoon then plans again. It has its own selection, so the player's
## command selection is untouched.
##
## The "area" is the whole test terrain for now. Later it becomes one part of
## a larger map, and the map gains terrain types and objects.

## Colour per unit on your side: platoon HQ, then 1, 2, 3 Section.
const UNIT_COLORS := [Color("e8e8e8"), Color("e0b84c"), Color("5fb3c9"), Color("8fc98a")]
## Every enemy unit is red (HQ a little darker).
const ENEMY_COLOR := Color("e2574c")
const DEAD_COLOR := Color(0.45, 0.45, 0.45)
## Edit mode's selection and banner.
const EDIT_COLOR := Color(1.0, 0.8, 0.15)

@export var area_name: String = "Test area"
## Faint grid line spacing (metres).
@export var grid_m: float = 50.0
## Length of the scale bar (metres).
@export var scale_bar_m: float = 100.0
## Space around the map (pixels).
@export var margin: float = 24.0
## How close a click must be to a soldier to pick their unit (pixels).
@export var pick_radius_px: float = 14.0

@onready var _image: TextureRect = $MapImage
@onready var _markers: Control = $Markers
@onready var _panel: HudPanel = $SquadPanel

## Map objects (from `MapObjects.objects`): trees, boulders and barricades
## are drawn on the map.
var objects: Array = []:
	set(v):
		objects = v
		if _static:
			_static.queue_redraw()

var _static: Control
var _static_rect := Rect2()  # map rect the still layer was drawn for

var _terrain: Terrain
var _platoon: PlatoonView
## The player's platoon's mission (SimBridge.get_mission), kept fresh by the
## HUD while the map is open. Its area and current objective are drawn.
var mission: Dictionary = {}
var _player: Player
var _command: CommandInput
var _bounds := Rect2()          # world XZ shown on the map
var _map_rect := Rect2()        # where it sits on screen
var _built := false

## Dev mode's edit mode (set by the HUD): select either side, right-click places.
var edit_mode := false:
	set(v):
		edit_mode = v
		_edit_selected = PackedInt32Array()
var _edit_selected := PackedInt32Array()
var _hover := Vector2(-1, -1)   # mouse position over the map (for the placement preview)


func setup(terrain: Terrain, platoon: PlatoonView, player: Player, command: CommandInput) -> void:
	_terrain = terrain
	_platoon = platoon
	_player = player
	_command = command


func _ready() -> void:
	visible = false
	# The still layer sits between the height map and the moving markers.
	_static = Control.new()
	_static.name = "StaticLayer"
	_static.mouse_filter = Control.MOUSE_FILTER_IGNORE
	add_child(_static)
	move_child(_static, _markers.get_index())
	_static.draw.connect(_draw_static)
	_markers.draw.connect(_draw_markers)
	resized.connect(_layout)


func toggle() -> void:
	if visible:
		close()
	else:
		open()


func open() -> void:
	if not _built:
		_build_height_texture()
	visible = true
	_layout()
	Input.mouse_mode = Input.MOUSE_MODE_VISIBLE


func close() -> void:
	visible = false
	Input.mouse_mode = Input.MOUSE_MODE_CAPTURED


func _gui_input(event: InputEvent) -> void:
	if event is InputEventMouseMotion:
		_hover = event.position
	var mb := event as InputEventMouseButton
	if not mb or not mb.pressed or not _built or not _map_rect.has_point(mb.position):
		return
	if edit_mode:
		if mb.button_index == MOUSE_BUTTON_LEFT:
			_edit_select(mb.position, mb.shift_pressed, mb.alt_pressed)
			accept_event()
		elif mb.button_index == MOUSE_BUTTON_RIGHT:
			_edit_place(mb.position)
			accept_event()
		return
	if mb.button_index == MOUSE_BUTTON_LEFT:
		_click_select(mb.position, mb.shift_pressed)
		accept_event()
	elif mb.button_index == MOUSE_BUTTON_RIGHT:
		_click_move(mb.position, mb.shift_pressed)
		accept_event()


func _click_select(at: Vector2, add: bool) -> void:
	var unit_id := _unit_at(at)
	if add:
		_command.toggle_unit(unit_id)
	else:
		_command.select_only(unit_id)


## Right-click: move there (Shift: after the units' current orders).
func _click_move(at: Vector2, after := false) -> void:
	var target := _to_world(at)
	# Face the way the units travel: from where they'll be (the end of their
	# queue, if queueing; else their centre) toward the target.
	var from := Vector3.ZERO
	var n := 0
	for s in _platoon.soldiers:
		if _command.selected.has(s.unit_id) and not s.is_player:
			from += s.position
			n += 1
	if after:
		var ends := _queue_ends()
		if not ends.is_empty():
			from = Vector3.ZERO
			for e in ends:
				from += e
			n = ends.size()
	var facing := _player.global_rotation.y
	if n > 0:
		var d := target - from / n
		if Vector2(d.x, d.z).length() > 0.5:
			facing = atan2(-d.x, -d.z)  # yaw 0 looks down -Z
	_command.order_move_to(target, facing, after)


# ------------------------------------------------------------------ edit mode

## Left-click in edit mode: select the clicked soldier's unit (Alt: their
## whole platoon; Shift: add or remove). Empty ground clears the selection.
func _edit_select(at: Vector2, add: bool, whole_platoon: bool) -> void:
	var unit_id := _unit_at(at, true)
	if unit_id >= 0 and whole_platoon:
		unit_id = _top_unit(unit_id)
	if add:
		if unit_id < 0:
			return
		var i := _edit_selected.find(unit_id)
		if i >= 0:
			_edit_selected.remove_at(i)
		else:
			_edit_selected.append(unit_id)
	else:
		_edit_selected = PackedInt32Array() if unit_id < 0 else PackedInt32Array([unit_id])


## Right-click in edit mode: put the selected units down here.
func _edit_place(at: Vector2) -> void:
	if _edit_selected.is_empty():
		return
	var target := _to_world(at)
	var p := _placement(target)
	if p.is_empty():
		return
	_command.sim.dev_place_units(_edit_selected, target, p.facing)


## The highest unit above `unit_id` (its platoon).
func _top_unit(unit_id: int) -> int:
	var by_id := {}
	for u in _platoon.units:
		by_id[u.id] = u
	var id := unit_id
	while by_id.has(id) and int(by_id[id].parent_id) >= 0:
		id = int(by_id[id].parent_id)
	return id


## The living soldiers of the edit selection (sub-units included).
func _edit_soldiers() -> Array:
	var ids := {}
	var todo := Array(_edit_selected)
	var by_id := {}
	for u in _platoon.units:
		by_id[u.id] = u
	while not todo.is_empty():
		var id: int = todo.pop_back()
		if ids.has(id) or not by_id.has(id):
			continue
		ids[id] = true
		todo.append_array(Array(by_id[id].child_unit_ids))
	return _platoon.soldiers.filter(func(s: Dictionary) -> bool:
		return ids.has(s.unit_id) and s.life != "dead")


## Where the selection would go if put down at `target`: the facing (away
## from where they are now) and each soldier's new spot, matching the sim's
## dev_place_units. Empty if nothing is selected.
func _placement(target: Vector3) -> Dictionary:
	var soldiers := _edit_soldiers()
	if soldiers.is_empty():
		return {}
	var centre := Vector3.ZERO
	for s in soldiers:
		centre += s.position
	centre /= soldiers.size()
	# Heading: the first selected unit's leader, as the sim does.
	var heading: float = soldiers[0].yaw
	for u in _platoon.units:
		if u.id == _edit_selected[0]:
			for s in soldiers:
				if s.id == u.leader_soldier_id:
					heading = s.yaw
	var d := target - centre
	var facing := heading
	if Vector2(d.x, d.z).length() > 0.5:
		facing = atan2(-d.x, -d.z)  # yaw 0 looks down -Z
	var turn := facing - heading
	var spots := PackedVector3Array()
	for s in soldiers:
		var o: Vector3 = s.position - centre
		spots.append(target + Vector3(o.x * cos(turn) + o.z * sin(turn), 0.0,
			-o.x * sin(turn) + o.z * cos(turn)))
	return {"facing": facing, "spots": spots}


## Where each selected unit's orders end (its last queued or current target).
func _queue_ends() -> Array:
	var out := []
	for u in _platoon.units:
		if not _command.selected.has(u.id):
			continue
		var q: Array = u.get("queue", [])
		if not q.is_empty():
			out.append(q[-1].target)
		elif u.order != "none":
			out.append(u.order_target)
	return out


## A move (ring), fire (cross) or take cover (triangle toward the enemy
## point) mark at a map point.
func _order_mark(m: Control, at: Vector2, order: String, c: Color) -> void:
	if order == "move":
		m.draw_arc(at, 6.0, 0.0, TAU, 20, c, 2.0)
	elif order == "take_cover":
		m.draw_polyline(PackedVector2Array([at + Vector2(-6, 5), at + Vector2(0, -6),
			at + Vector2(6, 5), at + Vector2(-6, 5)]), c, 2.0)
	elif order == "fire":
		m.draw_line(at + Vector2(-6, -6), at + Vector2(6, 6), c, 2.0)
		m.draw_line(at + Vector2(-6, 6), at + Vector2(6, -6), c, 2.0)


## Unit of the soldier nearest to a screen point, or -1 if none is close.
## Only our side's soldiers unless `any_side` (edit mode).
func _unit_at(at: Vector2, any_side := false) -> int:
	var best := -1
	var best_d := pick_radius_px
	for s in _platoon.soldiers:
		if s.life == "dead" or (s.side != _platoon.my_side and not any_side):
			continue
		var p := _to_map(_player.global_position if s.is_player else s.position)
		var d := p.distance_to(at)
		if d < best_d:
			best_d = d
			best = s.unit_id
	return best


func _process(_delta: float) -> void:
	if not visible:
		return
	_layout()  # the unit panel's width changes with its text
	_markers.queue_redraw()
	_panel.set_lines(_squad_lines())


# ------------------------------------------------------------------ height map

## Upload the terrain's height grid as a float texture; the shader does the rest.
func _build_height_texture() -> void:
	var n := _terrain.get_sample_count()
	var grid := _terrain.get_height_grid()
	if n < 2 or grid.size() != n * n:
		return
	var lo := INF
	var hi := -INF
	for h in grid:
		lo = minf(lo, h)
		hi = maxf(hi, h)
	var img := Image.create_from_data(n, n, false, Image.FORMAT_RF, grid.to_byte_array())
	var mat := _image.material as ShaderMaterial
	mat.set_shader_parameter("heights", ImageTexture.create_from_image(img))
	mat.set_shader_parameter("min_height", lo)
	mat.set_shader_parameter("max_height", hi)
	mat.set_shader_parameter("texel", Vector2.ONE / n)
	mat.set_shader_parameter("cell_m", _terrain.get_cell_size())
	# Any texture works as the TextureRect's own; the shader reads `heights`.
	_image.texture = ImageTexture.create_from_image(img)
	_bounds = _terrain.get_bounds()
	_built = true
	_static.queue_redraw()


func _layout() -> void:
	# Square map on the left; the unit panel sits top-right.
	var side := minf(size.y - margin * 2.0, size.x - _panel.size.x - margin * 3.0)
	side = maxf(side, 64.0)
	_map_rect = Rect2(Vector2(margin, (size.y - side) * 0.5), Vector2(side, side))
	_image.position = _map_rect.position
	_image.size = _map_rect.size
	_markers.position = Vector2.ZERO
	_markers.size = size
	var moved := _static.size != size or _static_rect != _map_rect
	_static.position = Vector2.ZERO
	_static.size = size
	if moved:
		_static_rect = _map_rect
		_static.queue_redraw()


## Screen to world, on the ground.
func _to_world(screen: Vector2) -> Vector3:
	var uv := (screen - _map_rect.position) / _map_rect.size
	var xz := _bounds.position + uv * _bounds.size
	return Vector3(xz.x, _terrain.get_height_at(xz.x, xz.y), xz.y)


## World XZ to screen.
func _to_map(world: Vector3) -> Vector2:
	var uv := (Vector2(world.x, world.z) - _bounds.position) / _bounds.size
	return _map_rect.position + uv * _map_rect.size


# ------------------------------------------------------------------ markers

## The parts of the map that don't move (grid, trees, boulders, barricades),
## drawn once into their own layer and redrawn only when the map is opened,
## resized or its objects change. Drawing thousands of trees every frame
## would make the map crawl.
func _draw_static() -> void:
	if not _built:
		return
	var m := _static
	var px_per_m := _map_rect.size.x / _bounds.size.x

	# Grid.
	var x := ceilf(_bounds.position.x / grid_m) * grid_m
	while x < _bounds.end.x:
		var sx := _to_map(Vector3(x, 0, 0)).x
		m.draw_line(Vector2(sx, _map_rect.position.y), Vector2(sx, _map_rect.end.y), Color(1, 1, 1, 0.08))
		x += grid_m
	var z := ceilf(_bounds.position.y / grid_m) * grid_m
	while z < _bounds.end.y:
		var sy := _to_map(Vector3(0, 0, z)).y
		m.draw_line(Vector2(_map_rect.position.x, sy), Vector2(_map_rect.end.x, sy), Color(1, 1, 1, 0.08))
		z += grid_m
	m.draw_rect(_map_rect, Color(0, 0, 0, 0.9), false, 2.0)

	# Trees (dark green, sized by canopy) and boulders (grey), under everything.
	for o in objects:
		if o.kind == "tree":
			var r := maxf(1.2, float(o.canopy) * px_per_m)
			m.draw_circle(_to_map(o.position), r, Color(0.12, 0.25, 0.12, 0.85))
		elif o.kind == "boulder":
			m.draw_circle(_to_map(o.position), maxf(1.0, float(o.length) * 0.5 * px_per_m), Color(0.6, 0.6, 0.58))
		elif o.kind == "building" or o.kind == "hedgerow":
			var right := Vector3(cos(o.yaw), 0.0, -sin(o.yaw))
			var front := Vector3(-sin(o.yaw), 0.0, -cos(o.yaw))
			var hl := right * float(o.length) * 0.5
			var ht := front * float(o.thickness) * 0.5
			var c: Vector3 = o.position
			var pts := PackedVector2Array([_to_map(c - hl - ht), _to_map(c + hl - ht), _to_map(c + hl + ht), _to_map(c - hl + ht)])
			m.draw_colored_polygon(pts, Color(0.55, 0.52, 0.48) if o.kind == "building" else Color(0.2, 0.32, 0.12, 0.9))
		elif o.kind == "log":
			var along: Vector3 = Vector3(cos(o.yaw), 0.0, -sin(o.yaw)) * float(o.length) * 0.5
			m.draw_line(_to_map(o.position - along), _to_map(o.position + along), Color(0.42, 0.31, 0.2), 1.5)

	# Barricades: a thick line along their front.
	for o in objects:
		if o.kind != "barricade":
			continue
		var yaw: float = o.yaw
		var half: float = o.length * 0.5
		var centre: Vector3 = o.position
		var right := Vector3(cos(yaw), 0.0, -sin(yaw)) * half
		var a := _to_map(centre - right)
		var b := _to_map(centre + right)
		m.draw_line(a, b, Color.BLACK, 5.0)
		m.draw_line(a, b, Color("c9b27c"), 3.0)


func _draw_markers() -> void:
	if not _built:
		return
	var font := get_theme_default_font()
	var m := _markers
	var px_per_m := _map_rect.size.x / _bounds.size.x

	var colors := _unit_colors()
	var by_id := {}
	for s in _platoon.soldiers:
		by_id[s.id] = s

	# The mission's area, and where the current objective is.
	if not mission.is_empty():
		var at := _to_map(mission.area_centre)
		var r: float = mission.area_radius * px_per_m
		var zone := Color(0.85, 0.2, 0.15) if mission.kind == "attack area" else Color(0.2, 0.4, 0.9)
		m.draw_circle(at, r, Color(zone, 0.12))
		m.draw_arc(at, r, 0.0, TAU, 48, Color(zone, 0.9), 2.0)
		_label(font, at + Vector2(-r, -r - 6.0), String(mission.area_name).to_upper(), zone, 13)
		for o in mission.objectives:
			if o.state != "active":
				continue
			var p := _to_map(o.point)
			var d := 7.0
			m.draw_colored_polygon(PackedVector2Array([p + Vector2(0, -d), p + Vector2(d, 0),
				p + Vector2(0, d), p + Vector2(-d, 0)]), Color(1.0, 0.85, 0.3))
			_label(font, p + Vector2(10, 4), o.name, Color(1.0, 0.85, 0.3), 12)

	# The AI's plans for our side: routes still to walk (dotted), fire bases
	# (squares) and the assault form-up (triangle).
	for u in _platoon.units:
		if u.side != _platoon.my_side:
			continue
		var c: Color = colors.get(u.id, Color(0.9, 0.9, 0.9))
		var route: PackedVector3Array = u.get("route", PackedVector3Array())
		if not route.is_empty():
			var pts := PackedVector2Array([_unit_centre(u, by_id)])
			for p in route:
				pts.append(_to_map(p))
			for i in pts.size() - 1:
				m.draw_dashed_line(pts[i], pts[i + 1], Color(c, 0.9), 1.5, 3.0)
			for i in range(1, pts.size()):
				m.draw_circle(pts[i], 2.5, Color(c, 0.9))
		for p in u.get("fire_bases", PackedVector3Array()):
			var q := _to_map(p)
			m.draw_rect(Rect2(q - Vector2(6, 6), Vector2(12, 12)), Color(1.0, 0.55, 0.2), false, 2.0)
			_label(font, q + Vector2(9, 4), "FIRE BASE", Color(1.0, 0.55, 0.2), 11)
		var fup = u.get("form_up")
		if fup != null:
			var q := _to_map(fup)
			m.draw_colored_polygon(PackedVector2Array([q + Vector2(0, -8), q + Vector2(7, 5),
				q + Vector2(-7, 5)]), Color(1.0, 0.85, 0.3, 0.9))
			_label(font, q + Vector2(9, 4), "ASSAULT FUP", Color(1.0, 0.85, 0.3), 11)

	# Orders: a line from each unit to its objective.
	for u in _platoon.my_units():
		if u.order == "none":
			continue
		var c: Color = colors.get(u.id, Color.WHITE)
		var from := _unit_centre(u, by_id)
		var to := _to_map(u.order_target)
		m.draw_dashed_line(from, to, Color(c, 0.8), 1.5, 6.0)
		_order_mark(m, to, u.order, c)
		# Queued orders: a dotted line on from the current one, numbered.
		var prev := to
		var k := 1
		for q in u.get("queue", []):
			var at := _to_map(q.target)
			if q.order != "formation":
				m.draw_dashed_line(prev, at, Color(c, 0.6), 1.5, 3.0)
				_order_mark(m, at, q.order, Color(c, 0.8))
				_label(font, at + Vector2(8, -6), str(k), c, 12)
				prev = at
			k += 1

	# Soldiers.
	for s in _platoon.soldiers:
		if s.is_player:
			continue
		var p := _to_map(s.position)
		var c: Color = colors.get(s.unit_id, Color.WHITE)
		if s.life == "dead":
			m.draw_line(p + Vector2(-3, -3), p + Vector2(3, 3), DEAD_COLOR, 1.5)
			m.draw_line(p + Vector2(-3, 3), p + Vector2(3, -3), DEAD_COLOR, 1.5)
			continue
		if s.life != "healthy":
			c = c.darkened(0.45)
		if edit_mode:
			if _edit_selected.has(s.unit_id) or _edit_selected.has(_top_unit(s.unit_id)):
				m.draw_arc(p, 7.5, 0.0, TAU, 16, EDIT_COLOR, 2.0)
		elif _command.selected.has(s.unit_id):
			m.draw_arc(p, 7.5, 0.0, TAU, 16, Color.WHITE, 1.5)
		if s.slot == 0:  # section commander
			m.draw_rect(Rect2(p - Vector2(4.5, 4.5), Vector2(9, 9)), Color.BLACK)
			m.draw_rect(Rect2(p - Vector2(3.5, 3.5), Vector2(7, 7)), c)
		else:
			m.draw_circle(p, 4.5, Color.BLACK)
			m.draw_circle(p, 3.5, c)

	# Unit labels (▶ = selected).
	for u in _platoon.units:
		if u.kind == "platoon" or u.soldier_ids.is_empty():
			continue
		var at := _unit_centre(u, by_id) + Vector2(10, -10)
		var picked: bool = _edit_selected.has(u.id) or _edit_selected.has(_top_unit(u.id)) \
			if edit_mode else _command.selected.has(u.id)
		var text: String = ("▶ " if picked else "") + u.callsign
		_label(font, at, text, colors.get(u.id, Color.WHITE), 14)

	if edit_mode:
		_draw_edit(m, font)

	# The player: an arrow pointing where they face (yaw 0 looks north).
	var pp := _to_map(_player.global_position)
	var yaw := _player.global_rotation.y
	var fwd := Vector2(-sin(yaw), -cos(yaw))
	var right := Vector2(-fwd.y, fwd.x)
	var tri := PackedVector2Array([pp + fwd * 11.0, pp - fwd * 6.0 + right * 6.5, pp - fwd * 6.0 - right * 6.5])
	m.draw_colored_polygon(tri, Color.WHITE)
	m.draw_polyline(tri + PackedVector2Array([tri[0]]), Color.BLACK, 1.5)
	_label(font, pp + Vector2(12, 14), "YOU", Color.WHITE, 12)

	# North arrow, scale bar, title.
	var top := _map_rect.position
	var north_w := font.get_string_size("N ↑", HORIZONTAL_ALIGNMENT_LEFT, -1, 16).x
	_label(font, top + Vector2(_map_rect.size.x - north_w - 16, 26), "N ↑", Color.WHITE, 16)
	var bar := scale_bar_m * px_per_m
	var b0 := Vector2(top.x + 16, _map_rect.end.y - 18)
	m.draw_line(b0, b0 + Vector2(bar, 0), Color.BLACK, 5.0)
	m.draw_line(b0, b0 + Vector2(bar, 0), Color.WHITE, 2.0)
	_label(font, b0 + Vector2(0, -8), "%d m" % int(scale_bar_m), Color.WHITE, 12)
	_label(font, top + Vector2(16, 26), "%s · %d × %d m" % [area_name.to_upper(),
		int(_bounds.size.x), int(_bounds.size.y)], Color.WHITE, 16)


## Edit mode: a banner, and where the selection would land under the mouse.
func _draw_edit(m: Control, font: Font) -> void:
	var banner := "EDIT MODE · click: select (Shift add, Alt platoon) · right-click: place here"
	var w := font.get_string_size(banner, HORIZONTAL_ALIGNMENT_LEFT, -1, 13).x
	# Along the bottom edge, clear of the title, north arrow and objective labels.
	_label(font, Vector2(_map_rect.get_center().x - w * 0.5 + 40.0, _map_rect.end.y - 14), banner, EDIT_COLOR, 13)
	if _edit_selected.is_empty() or not _map_rect.has_point(_hover):
		return
	var p := _placement(_to_world(_hover))
	if p.is_empty():
		return
	for spot in p.spots:
		m.draw_arc(_to_map(spot), 3.5, 0.0, TAU, 12, Color(EDIT_COLOR, 0.8), 1.5)
	var fwd := Vector2(-sin(p.facing), -cos(p.facing))
	m.draw_line(_hover, _hover + fwd * 18.0, EDIT_COLOR, 2.0)


func _label(font: Font, at: Vector2, text: String, color: Color, size_px: int) -> void:
	_markers.draw_string_outline(font, at, text, HORIZONTAL_ALIGNMENT_LEFT, -1, size_px, 4, Color.BLACK)
	_markers.draw_string(font, at, text, HORIZONTAL_ALIGNMENT_LEFT, -1, size_px, color)


## Screen position of a unit's centre (average of its living soldiers).
func _unit_centre(u: Dictionary, by_id: Dictionary) -> Vector2:
	var sum := Vector2.ZERO
	var n := 0
	for id in u.soldier_ids:
		var s: Dictionary = by_id.get(id, {})
		if s.is_empty() or s.life == "dead":
			continue
		sum += _to_map(_player.global_position if s.is_player else s.position)
		n += 1
	return sum / n if n > 0 else _to_map(u.order_target)


## HQ first, then the rifle sections in order.
func _unit_colors() -> Dictionary:
	var out := {}
	var section_no := 0
	for u in _platoon.units:
		if u.side != _platoon.my_side:
			out[u.id] = ENEMY_COLOR.darkened(0.25) if u.kind == "platoon_hq" else ENEMY_COLOR
		elif u.kind == "platoon_hq":
			out[u.id] = UNIT_COLORS[0]
		elif u.kind == "rifle_section":
			section_no += 1
			out[u.id] = UNIT_COLORS[mini(section_no, UNIT_COLORS.size() - 1)]
	return out


# ------------------------------------------------------------------ unit panel

func _squad_lines() -> PackedStringArray:
	var by_id := {}
	for s in _platoon.soldiers:
		by_id[s.id] = s
	var lines := PackedStringArray()
	var total := 0
	var effective := 0
	for s in _platoon.soldiers:
		if s.side != _platoon.my_side:
			continue
		total += 1
		if s.life in ["healthy", "wounded"]:
			effective += 1
	lines.append("1 Platoon · %d/%d effective" % [effective, total])
	for u in _platoon.my_units():
		var fit := 0
		var down := 0
		for id in u.soldier_ids:
			var s: Dictionary = by_id.get(id, {})
			match s.get("life", ""):
				"healthy": fit += 1
				"wounded": fit += 1
				"incapacitated", "dead": down += 1
		var leader: Dictionary = by_id.get(u.leader_soldier_id, {})
		var mark := "▶ " if _command.selected.has(u.id) else ""
		# Two lines a unit, so the list stays clear of the orders box below.
		var queued: int = u.get("queue", []).size()
		lines.append("%s[%s] %s · %s %s" % [mark, u.callsign, u.name,
			leader.get("rank", "?"), leader.get("name", "no leader")])
		lines.append("   %d/%d fit%s · %s%s · %s · %d rds · %s" % [fit, u.soldier_ids.size(),
			(", %d down" % down) if down > 0 else "", u.status,
			(" +%d queued" % queued) if queued > 0 else "",
			PlatoonView.fire_mode_text(u.get("fire_mode", "")), u.rounds,
			PlatoonView.formation_text(u)])
	lines.append("")
	if edit_mode:
		lines.append("EDIT · Click: select any unit · Shift: add · Alt: platoon")
		lines.append("Right-click: place there · T close")
	else:
		lines.append("Click: select · Shift+click: add")
		lines.append("Right-click: move · Shift: queue · T close")
	return lines
