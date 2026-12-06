class_name CommandWheel
extends Control
## A radial menu of orders for the selected units, centred on the crosshair.
##
##   Hold Q          open (the point under the crosshair is the target)
##   Move the mouse  highlight an option: inner ring = orders, outer ring =
##                   formations
##   Release Q or    give the highlighted order (nothing highlighted, or the
##   left-click      centre, = no order); hold Shift to queue it after the
##                   units' current orders
##
## Orders none of the selected units can take (a fire mission for the HQ)
## are greyed out.
##   Esc / RMB       close without an order
##
## The mouse is freed while it's open, so the view doesn't turn and the rifle
## doesn't fire.

## Inner ring: (id, label).
const ACTIONS := [["move", "Move here"], ["fire", "Fire here"],
	["take_cover", "Take cover"], ["alert", "Alert"], ["return_fire", "Return fire"],
	["hold_fire", "Hold fire"], ["spacing", ""]]
## Inner-ring actions that set the fire mode.
const FIRE_MODES := ["hold_fire", "return_fire", "alert"]
const FORMATION_LABELS := {
	"single_file": "Single file",
	"file": "File",
	"arrowhead": "Arrowhead",
	"spearhead": "Spearhead",
	"diamond": "Diamond",
	"extended_line": "Extended line",
}

@export var dead_zone := 40.0
@export var inner_radius := 55.0
@export var ring_split := 160.0
@export var outer_radius := 262.0
@export var font_size := 17

var command: CommandInput
var platoon: PlatoonView
## Formation shape names, in ring order (from the sim).
var formations := PackedStringArray()

var _target := Vector3.ZERO
var _facing := 0.0
## Highlighted option: ["action", id] / ["formation", name] / [].
var _hover: Array = []


func setup(cmd: CommandInput, view: PlatoonView, shape_names: PackedStringArray) -> void:
	command = cmd
	platoon = view
	formations = shape_names
	visible = false
	mouse_filter = Control.MOUSE_FILTER_STOP
	set_anchors_preset(Control.PRESET_FULL_RECT)


func is_open() -> bool:
	return visible


## Open at the crosshair, taking the order target from it now.
func open() -> void:
	_target = command.aim_point()
	_facing = command.player.global_rotation.y
	_hover = []
	visible = true
	Input.mouse_mode = Input.MOUSE_MODE_VISIBLE
	# Viewport (not window) pixels, so it lands on the crosshair even when the
	# window is scaled (e.g. Windows display scaling).
	get_viewport().warp_mouse(_centre())
	queue_redraw()


## Close, giving the highlighted order if `execute`.
func close(execute: bool) -> void:
	if not visible:
		return
	visible = false
	Input.mouse_mode = Input.MOUSE_MODE_CAPTURED
	if execute and _has_selection() and _allowed(_hover):
		_execute(_hover, CommandInput.queueing())
	_hover = []


func _input(event: InputEvent) -> void:
	if not visible:
		return
	if event is InputEventMouseMotion:
		_hover = _option_at(event.position)
		queue_redraw()
		get_viewport().set_input_as_handled()
	elif event is InputEventMouseButton and event.pressed:
		if event.button_index == MOUSE_BUTTON_LEFT:
			_hover = _option_at(event.position)
			close(true)
		elif event.button_index == MOUSE_BUTTON_RIGHT:
			close(false)
		get_viewport().set_input_as_handled()
	elif event.is_action_pressed("ui_cancel"):
		close(false)
		get_viewport().set_input_as_handled()


func _execute(option: Array, after: bool) -> void:
	if option.is_empty():
		return
	var current := _current_formation()
	match option:
		["action", "move"]:
			command.order_move_to(_target, _facing, after)
		["action", "fire"]:
			command.order_fire_at_point(_target, after)
		["action", "take_cover"]:
			# The point under the crosshair is where the enemy is.
			command.order_take_cover_from(_target, after)
		["action", "spacing"]:
			command.order_formation(current[0], _other_spacing(current[1]), after)
		["action", var mode] when mode in FIRE_MODES:
			command.order_fire_mode(mode, after)
		["formation", var shape]:
			command.order_formation(shape, current[1], after)


## The sim's name for the order an option gives.
static func _order_of(option: Array) -> String:
	if option.is_empty():
		return ""
	if option[0] == "formation" or option == ["action", "spacing"]:
		return "formation"
	if option[1] in FIRE_MODES:
		return "fire_mode"
	return option[1]


## Can any selected unit take the order this option gives?
func _allowed(option: Array) -> bool:
	if option.is_empty() or not _has_selection():
		return false
	return not (command.split_by_order(_order_of(option))[0] as PackedInt32Array).is_empty()


## Which option is under a screen point.
func _option_at(p: Vector2) -> Array:
	var d := p - _centre()
	var r := d.length()
	if r < dead_zone or not _has_selection():
		return []
	if r < ring_split:
		return ["action", ACTIONS[_segment(d, ACTIONS.size())][0]]
	if formations.is_empty():
		return []
	return ["formation", formations[_segment(d, formations.size())]]


## Index of the ring segment in direction `d`: 0 at the top, then clockwise.
static func _segment(d: Vector2, n: int) -> int:
	var step := TAU / n
	var a := fposmod(atan2(d.y, d.x) + PI / 2.0 + step / 2.0, TAU)
	return int(a / step) % n


## The first selected unit's fire mode.
func _current_fire_mode() -> String:
	for u in platoon.units:
		if command.selected.has(u.id):
			return u.get("fire_mode", "")
	return ""


## [shape, spacing] of the first selected unit.
func _current_formation() -> Array:
	for u in platoon.units:
		if command.selected.has(u.id):
			return [u.get("formation", "arrowhead"), u.get("spacing", "open")]
	return ["arrowhead", "open"]


static func _other_spacing(spacing: String) -> String:
	return "close" if spacing == "open" else "open"


func _has_selection() -> bool:
	return not command.selected.is_empty()


func _centre() -> Vector2:
	return get_viewport_rect().size / 2.0


func _draw() -> void:
	var c := _centre()
	var font := ThemeDB.fallback_font
	var selected := _has_selection()
	var current := _current_formation()

	# Inner ring: orders.
	for i in ACTIONS.size():
		var id: String = ACTIONS[i][0]
		var label: String = ACTIONS[i][1]
		if id == "spacing":
			label = "%s spacing" % _other_spacing(current[1]).capitalize()
		var ok := _allowed(["action", id])
		var lit: bool = _hover == ["action", id] and ok
		var now: bool = ok and id == _current_fire_mode()
		if now:
			label = "● " + label
		_draw_segment(c, inner_radius, ring_split - 6.0, i, ACTIONS.size(), lit, now, ok)
		_draw_label(c, (inner_radius + ring_split - 6.0) / 2.0, i, ACTIONS.size(), label,
			font, ok)

	# Outer ring: formations (the current one marked).
	for i in formations.size():
		var shape := formations[i]
		var ok := _allowed(["formation", shape])
		var lit: bool = _hover == ["formation", shape] and ok
		var now: bool = ok and shape == current[0]
		_draw_segment(c, ring_split, outer_radius, i, formations.size(), lit, now, ok)
		var label: String = FORMATION_LABELS.get(shape, shape)
		_draw_label(c, (ring_split + outer_radius) / 2.0, i, formations.size(),
			("● " + label) if now else label, font, ok)

	# Centre: who the orders go to.
	draw_circle(c, dead_zone - 4.0, Color(0, 0, 0, 0.55))
	var who := command.selection_text() if selected else "No unit selected\n(Ctrl+1-4)"
	var lines := who.split(", ") if selected else who.split("\n")
	var y := c.y + outer_radius + 26.0
	for line in lines:
		_draw_text_centred(font, Vector2(c.x, y), line, font_size, Color.WHITE)
		y += font_size + 4
	_draw_text_centred(font, Vector2(c.x, y + 6.0),
		"Release Q or click to order · hold Shift to queue · Esc / right-click to cancel", font_size - 3,
		Color(0.8, 0.8, 0.8))


func _draw_segment(c: Vector2, r0: float, r1: float, i: int, n: int, lit: bool, current: bool,
		enabled: bool) -> void:
	var step := TAU / n
	var gap := 0.025
	var a0 := -PI / 2.0 + (i - 0.5) * step + gap
	var a1 := -PI / 2.0 + (i + 0.5) * step - gap
	var pts := PackedVector2Array()
	var steps := 24
	for k in steps + 1:
		pts.append(c + Vector2.from_angle(lerpf(a0, a1, float(k) / steps)) * r1)
	for k in range(steps, -1, -1):
		pts.append(c + Vector2.from_angle(lerpf(a0, a1, float(k) / steps)) * r0)
	var fill := Color(0.08, 0.09, 0.08, 0.72)
	if not enabled:
		fill = Color(0.08, 0.08, 0.08, 0.4)
	elif lit:
		fill = Color(0.85, 0.75, 0.35, 0.85)
	elif current:
		fill = Color(0.25, 0.32, 0.22, 0.8)
	draw_colored_polygon(pts, fill)
	pts.append(pts[0])
	draw_polyline(pts, Color(1, 1, 1, 0.25 if enabled else 0.1), 1.5, true)


func _draw_label(c: Vector2, r: float, i: int, n: int, text: String, font: Font,
		enabled: bool) -> void:
	var at := c + Vector2.from_angle(-PI / 2.0 + i * TAU / n) * r
	var col := Color.WHITE if enabled else Color(1, 1, 1, 0.35)
	_draw_text_centred(font, at + Vector2(0, font_size * 0.35), text, font_size, col)


func _draw_text_centred(font: Font, at: Vector2, text: String, size: int, col: Color) -> void:
	var w := font.get_string_size(text, HORIZONTAL_ALIGNMENT_LEFT, -1, size).x
	draw_string_outline(font, at - Vector2(w / 2.0, 0), text, HORIZONTAL_ALIGNMENT_LEFT, -1,
		size, 4, Color.BLACK)
	draw_string(font, at - Vector2(w / 2.0, 0), text, HORIZONTAL_ALIGNMENT_LEFT, -1, size, col)
