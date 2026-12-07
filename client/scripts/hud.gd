class_name Hud
extends CanvasLayer
## On-screen UI: the crosshair and three panels, each toggled with a key.
##
##   Ctrl+Alt+1  Dev mode  bird's-eye camera, the AI commands your platoon,
##                         dev panel (sim tick, mission, last sim event);
##                         the tactical map becomes the edit-mode map
##   Ctrl+Alt+2  Controls  every key
##   Ctrl+Alt+3  Game      you, your weapon, the platoon and each section
##   T           Tactical map (hides the panels while open)
##   (selection) Orders box, bottom right: the selected units, what they're
##               doing and have queued, and the orders their kind can take
##   Hold Q      Command wheel for the selected units
##
## The compass at the top always shows which way the player faces.

@export var sim: SimBridge
@export var player: Player
@export var platoon: PlatoonView
@export var command: CommandInput
@export var view: ViewModel
@export var terrain: Terrain

## Ctrl+Alt+1 was pressed: main.gd switches dev mode on or off.
signal dev_mode_requested

@onready var crosshair: Control = $Crosshair
@onready var dev_panel: HudPanel = $DevPanel
@onready var controls_panel: HudPanel = $ControlsPanel
@onready var game_panel: HudPanel = $GamePanel
@onready var tactical_map: TacticalMap = $TacticalMap
@onready var compass: Compass = $Compass
@onready var wheel: CommandWheel = $CommandWheel
@onready var orders_panel: HudPanel = $OrdersPanel

## How to give each order the player can give (by the sim's order names), in
## the order they're listed.
const ORDER_HELP := [
	["move", "Move · Ctrl+M at crosshair · wheel (Q) · right-click on map"],
	["fire", "Fire one magazine · Ctrl+F at crosshair · wheel (Q)"],
	["take_cover", "Take cover from the enemy at the crosshair · Ctrl+G · wheel (Q)"],
	["formation", "Formation & spacing · wheel (Q)"],
	["fire_mode", "Fire mode: hold fire · return fire · alert · wheel (Q)"],
]
const KIND_NAMES := {"rifle_section": "rifle section", "platoon_hq": "platoon HQ"}

const CONTROLS := [
	"Move",
	"  WASD move · Space jump",
	"  Ctrl tactical · Shift sprint",
	"  C crouch · X prone",
	"Weapon",
	"  LMB fire · RMB aim",
	"  R reload · B fire mode",
	"  F use (ammo box: refill magazines)",
	"Map",
	"  T tactical map",
	"Command",
	"  Ctrl+1/2/3 select section · Ctrl+4 HQ",
	"  Ctrl+M move here · Ctrl+F fire here",
	"  Ctrl+G take cover from the enemy at the crosshair",
	"  Hold Shift with any order: queue it after current orders",
	"  Hold Q command wheel (orders, formation, spacing)",
	"Sim",
	"  P pause · N step one tick",
	"  Ctrl+Alt+R revive (when killed)",
	"UI",
	"  Ctrl+Alt+1 dev mode (AI commands, bird's-eye camera)",
	"  Ctrl+Alt+2 controls · Ctrl+Alt+3 game",
	"Dev mode camera",
	"  WASD pan · right-drag turn · wheel zoom",
	"  Middle-drag pan · Shift faster · Space find platoon",
	"  Esc free mouse",
	"  T edit map: click select (Shift add, Alt platoon) · right-click place",
]

var _last_sim_event := "(none yet)"
var _dev_mode := false
var _kia: Label
## Panels that were showing before the map opened.
var _panels_before_map: Array[HudPanel] = []


func _ready() -> void:
	_kia = Label.new()
	_kia.text = "KILLED IN ACTION\nCtrl+Alt+R  revive (dev)"
	_kia.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	_kia.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	_kia.set_anchors_preset(Control.PRESET_FULL_RECT)
	_kia.add_theme_font_size_override("font_size", 40)
	_kia.add_theme_color_override("font_color", Color(0.95, 0.25, 0.2))
	_kia.add_theme_color_override("font_outline_color", Color.BLACK)
	_kia.add_theme_constant_override("outline_size", 8)
	_kia.mouse_filter = Control.MOUSE_FILTER_IGNORE
	_kia.visible = false
	add_child(_kia)

	controls_panel.set_lines(PackedStringArray(CONTROLS))
	tactical_map.setup(terrain, platoon, player, command)
	wheel.setup(command, platoon, sim.formation_names())
	sim.sim_event.connect(_on_sim_event)


func _input(event: InputEvent) -> void:
	if event.is_action_pressed("hud_dev", false, true):
		if tactical_map.visible:
			_toggle_map()
		wheel.close(false)
		dev_mode_requested.emit()
		get_viewport().set_input_as_handled()
		return
	if _dev_mode:
		# The map and other panels still toggle; no wheel or orders of our own.
		var map_toggle := event.is_action_pressed("tactical_map", false, true)
		if map_toggle or (tactical_map.visible and event.is_action_pressed("ui_cancel")):
			_toggle_map()
			Input.mouse_mode = Input.MOUSE_MODE_VISIBLE  # the dev camera uses the mouse
			get_viewport().set_input_as_handled()
			return
		for pair in [["hud_controls", controls_panel], ["hud_game", game_panel]]:
			if event.is_action_pressed(pair[0], false, true):
				pair[1].visible = not pair[1].visible
				get_viewport().set_input_as_handled()
		return
	# The wheel opens while Q is held and gives its order when Q is let go.
	if event.is_action_pressed("command_wheel", false, true):
		if not tactical_map.visible and not wheel.is_open() and not _kia.visible:
			wheel.open()
		get_viewport().set_input_as_handled()
		return
	if event.is_action_released("command_wheel", true):
		wheel.close(true)
		get_viewport().set_input_as_handled()
		return
	if wheel.is_open():
		return
	var map_key := event.is_action_pressed("tactical_map", false, true)
	if map_key or (tactical_map.visible and event.is_action_pressed("ui_cancel")):
		_toggle_map()
		get_viewport().set_input_as_handled()
		return
	if tactical_map.visible:
		return  # panels stay hidden while the map is open
	# _input runs before the command keys' _unhandled_input, so Ctrl+Alt+1
	# doesn't also select 1 Section (Ctrl+1).
	for pair in [["hud_controls", controls_panel], ["hud_game", game_panel]]:
		if event.is_action_pressed(pair[0], false, true):
			pair[1].visible = not pair[1].visible
			get_viewport().set_input_as_handled()
			return


func _toggle_map() -> void:
	if tactical_map.visible:
		tactical_map.close()
		for p in _panels_before_map:
			p.visible = true
		_panels_before_map.clear()
	else:
		for p in [dev_panel, controls_panel, game_panel]:
			if p.visible:
				_panels_before_map.append(p)
				p.visible = false
		tactical_map.open()


## Dev mode shows the dev panel and hides what belongs to the first-person view.
func set_dev_mode(on: bool) -> void:
	_dev_mode = on
	dev_panel.visible = on
	tactical_map.edit_mode = on


## Show or hide the "killed in action" message.
func show_kia(on: bool) -> void:
	_kia.visible = on and not _dev_mode


func _process(_delta: float) -> void:
	crosshair.visible = not player.is_aiming and not tactical_map.visible and not wheel.is_open() \
		and not _dev_mode
	compass.visible = not tactical_map.visible and not _dev_mode
	if tactical_map.visible:
		tactical_map.mission = sim.get_mission(platoon.my_platoon_id())
	compass.heading_deg = Compass.heading_from_yaw(player.global_rotation.y)
	if dev_panel.visible:
		dev_panel.set_lines(_dev_lines())
	# Hidden under the wheel (which greys out what isn't allowed itself).
	orders_panel.visible = not command.selected.is_empty() and not _dev_mode \
		and not wheel.is_open()
	if orders_panel.visible:
		orders_panel.set_lines(_order_lines())
	if game_panel.visible:
		game_panel.set_lines(_game_lines())


## The orders box: each selected unit (what it's doing, what's queued), then
## the orders they can take and how to give them.
func _order_lines() -> PackedStringArray:
	var lines := PackedStringArray()
	var chosen: Array = platoon.units.filter(func(u): return command.selected.has(u.id))
	for u in chosen:
		lines.append("[%s] %s · %s" % [u.callsign, u.name, KIND_NAMES.get(u.kind, u.kind)])
		var now := "idle"
		if u.order != "none":
			now = "%s, %.0f m from you" % [u.order, player.global_position.distance_to(u.order_target)]
		lines.append("   now: %s · %s" % [now, PlatoonView.fire_mode_text(u.get("fire_mode", ""))])
		var q: Array = u.get("queue", [])
		if not q.is_empty():
			var steps := PackedStringArray()
			for i in q.size():
				steps.append("%d %s" % [i + 1, q[i].order])
			lines.append("   then: %s" % " · ".join(steps))
	lines.append("")
	var cannot := PackedStringArray()
	for entry in ORDER_HELP:
		var split := command.split_by_order(entry[0])
		var can: PackedInt32Array = split[0]
		var refuse: PackedStringArray = split[1]
		if can.is_empty():
			cannot.append("%s (%s)" % [entry[0], ", ".join(refuse)])
			continue
		var note := "" if refuse.is_empty() else "  (not %s)" % ", ".join(refuse)
		lines.append("%s%s" % [entry[1], note])
	if not cannot.is_empty():
		lines.append("Can't: %s" % "; ".join(cannot))
	lines.append("Hold Shift to queue after current orders")
	return lines


func _dev_lines() -> PackedStringArray:
	var tick := "FPS %d · sim tick %d (%.0f Hz, x%.2f%s)" % [Engine.get_frames_per_second(),
		sim.get_tick(), sim.tick_rate_hz, sim.time_scale, "  PAUSED" if sim.paused else ""]
	var lines := PackedStringArray([
		"DEV MODE · the AI commands your platoon · Ctrl+Alt+1 take command",
		tick,
	])
	lines.append_array(_mission_lines())
	lines.append_array(platoon.unit_status_lines())
	lines.append("Last sim event: %s" % _last_sim_event.left(90))
	return lines


## The player's platoon's mission, one line per objective.
func _mission_lines() -> PackedStringArray:
	var m := sim.get_mission(platoon.my_platoon_id())
	if m.is_empty():
		return PackedStringArray(["No mission"])
	var out := PackedStringArray(["Mission: %s%s" % [m.briefing, "  (COMPLETE)" if m.complete else ""],
		"  %s · %s, %.0f m across" % [m.kind, m.area_name, m.area_radius * 2.0]])
	if m.objectives.is_empty():
		out.append("  (objectives not worked out yet)")
	for o in m.objectives:
		var mark: String = {"done": "[x]", "active": "[>]"}.get(o.state, "[ ]")
		var after := "" if o.after.is_empty() else "  after %s" % ", ".join(o.after)
		out.append("  %s %s (%s)%s" % [mark, o.name, o.task, after])
	return out


func _game_lines() -> PackedStringArray:
	var me := platoon.player_info
	var mags: PackedInt32Array = me.get("magazines", PackedInt32Array())
	var lines := PackedStringArray([
		"%s %s · %s · %s" % [me.get("rank", ""), me.get("name", ""), me.get("role", ""),
			me.get("unit_name", "")],
		"Health %.0f (%s)" % [me.get("health", 0.0), me.get("life", "")],
		"%s  %d/%d  %s · spare mags %d (%d rds)%s%s" % [
			view.data.label(), view.ammo, view.data.magazine_size,
			view.fire_mode().to_upper(), mags.size(), me.get("reserve_rounds", 0),
			"  RELOADING" if view.reloading else "",
			"  NO MAGAZINES" if view.out_of_magazines else ""],
		"",
		"Platoon: %s" % platoon.summary(),
		"Selected: %s" % command.selection_text(),
		"Mission: %s" % sim.get_mission(platoon.my_platoon_id()).get("briefing", "none"),
		"Objective: %s" % _current_objective(),
	])
	if command.last_message != "":
		lines.append("Last order: %s" % command.last_message)
	lines.append("")
	lines.append_array(platoon.unit_status_lines())
	return lines


func _current_objective() -> String:
	var m := sim.get_mission(platoon.my_platoon_id())
	if m.is_empty():
		return "none"
	for state in ["active", "pending"]:
		for o in m.objectives:
			if o.state == state:
				return o.name
	return "mission complete"


func _on_sim_event(kind: String, data: Dictionary) -> void:
	# Shots and reloads come from the whole platoon; only show the player's.
	if kind in ["shot_fired", "reloaded", "out_of_ammo"] \
			and data.get("soldier_id", -1) != platoon.player_info.get("id", -2):
		return
	_last_sim_event = "%s %s" % [kind, data]
	# Our units going to ground under fire, and moving on again.
	if kind in ["taking_cover", "moving_on"] and _is_my_unit(data.get("unit_id", -1)):
		if kind == "taking_cover":
			command.last_message = "%s under fire: taking cover (%d of %d in cover)" % [
				data.callsign, data.in_cover, data.soldiers]
		else:
			command.last_message = "%s moving on" % data.callsign


func _is_my_unit(unit_id: int) -> bool:
	return platoon.my_units().any(func(u: Dictionary) -> bool: return u.id == unit_id)
