extends Node3D
## Test-map bootstrap. The Rust core owns the mission: which map, which forces
## and where they start, and what they are doing. This script only:
##   - loads the save, or asks the core to start `map_id`
##   - sizes the terrain to the map and puts the player's body at its start
##   - keeps the sim informed about the player.
## The on-screen panels live in the HUD (scripts/hud.gd).

@export var spawn_height_offset: float = 2.0
## Map to start when there is no save (a file in core/data/maps/).
@export var map_id: String = "hill"
## Loaded when the game starts and written when the window is closed.
@export var save_path: String = "user://save.json"
## Also print every sim event to the console. Off by default: console
## printing is slow (about a millisecond a line on Windows) and a battle makes
## many events a tick. Every event is logged to a file anyway (SimBridge's
## `log_events`, user://logs/sim_events.log), cheaply; the dev panel
## (Ctrl+Alt+1) shows the latest one.
@export var print_events := false

@onready var _sim: SimBridge = $SimBridge
@onready var _terrain: Terrain = $Terrain
@onready var _player: Player = $Player
@onready var _view: ViewModel = $Player/Head/Camera/ViewModel
@onready var _platoon: PlatoonView = $Platoon
@onready var _objects: MapObjects = $MapObjects
@onready var _camera: Camera3D = $Player/Head/Camera
@onready var _hud: Hud = $HUD
@onready var _dev_camera: DevCamera = $DevCamera
@onready var _grass: Node3D = $Grass

var _player_dead := false
## Dev mode: bird's-eye camera, and the AI commands the player's platoon.
var _dev_mode := false


func _ready() -> void:
	if print_events:
		_sim.sim_event.connect(_on_sim_event)

	var loaded := _sim.load_game(_os_save_path())
	if loaded and _sim.get_map().is_empty():
		# A save from a map that no longer exists: start a new game instead.
		# (Closing the window will save over it.)
		push_warning("The save's map no longer exists; starting a new game on %s" % map_id)
		_sim.reset()
		loaded = false
	if not loaded and not _sim.start_map(map_id):
		push_error("Could not start map %s" % map_id)
	var map := _sim.get_map()
	_build_world()

	# The player's body is Godot's: put it at the map's start for their platoon,
	# or where the save says it was.
	var start: Vector3 = map.get("player_start", Vector3.ZERO)
	_player.spawn_point = _ground(start.x, start.z) + Vector3.UP * spawn_height_offset
	if loaded:
		_restore_player()
	else:
		_player.respawn()
		_player.global_rotation.y = map.get("player_yaw", 0.0)

	# Soldiers (both sides) are built from the sim's roster.
	_platoon.attach(_sim, _terrain)
	_objects.reset()

	# The player's magazines come from their Rust inventory.
	_view.magazine_source = func() -> int: return _sim.player_reload()
	_view.fired.connect(_on_player_fired)
	_hud.dev_mode_requested.connect(func() -> void: set_dev_mode(not _dev_mode))
	if _sim.is_ai_in_command():
		_sim.take_command()  # a save made in dev mode: start in command


## Each round goes to the sim along the camera's line of sight (where the
## crosshair points). The sim traces it and decides what it hits.
func _on_player_fired(_muzzle: Transform3D) -> void:
	_sim.report_player_rounds(_view.ammo)
	_sim.report_player_shot(_camera.global_position, -_camera.global_basis.z)


## The sim decides when the player dies (one hit kills). While dead, the
## player can't move, look or shoot; Ctrl+Alt+R revives (developer tool).
func _process(_delta: float) -> void:
	_match_player_weapon()
	var dead: bool = _platoon.player_info.get("life", "") == "dead"
	if dead != _player_dead:
		_set_player_dead(dead)


## Dev mode hands the player's platoon to the AI (to finish the current
## objective) and switches to a bird's-eye camera. The player's body is then
## an AI soldier: Godot stops moving it and follows the sim instead. Leaving
## dev mode gives command back where everyone stands.
func set_dev_mode(on: bool) -> void:
	if on == _dev_mode:
		return
	_dev_mode = on
	if on:
		_sim.hand_over_to_ai()
		_dev_camera.enter(_player.global_position, _player.global_rotation.y)
		_set_streaming_focus(_dev_camera)
		Input.mouse_mode = Input.MOUSE_MODE_VISIBLE
	else:
		_sim.take_command()
		_dev_camera.leave()
		_camera.make_current()
		_set_streaming_focus(_player)
		_player.velocity = Vector3.ZERO
		Input.mouse_mode = Input.MOUSE_MODE_CAPTURED
	_update_player_input()
	_hud.set_dev_mode(on)
	_hud.show_kia(_player_dead)


func _set_streaming_focus(focus: Node3D) -> void:
	_terrain.set_focus(focus)
	_grass.focus = focus
	_objects.focus = focus


## The player moves, looks and shoots only when alive and not in dev mode.
func _update_player_input() -> void:
	var on := not _player_dead and not _dev_mode
	_player.set_physics_process(on)
	_player.set_process_unhandled_input(on)
	_view.visible = on
	_view.set_process(on)
	_view.set_process_input(on)
	_view.set_process_unhandled_input(on)


func _set_player_dead(dead: bool) -> void:
	_player_dead = dead
	_update_player_input()
	if dead:
		_player.velocity = Vector3.ZERO
		# Eyes at ground level, looking up a little: lying where you fell.
		_player.get_node("Head").position.y = 0.25
		_player.get_node("Head").rotation.x = 0.25
	else:
		_player.try_set_stance(Player.Stance.STANDING)
		_player.get_node("Head").position.y = 1.65
		_player.get_node("Head").rotation.x = 0.0
	_hud.show_kia(dead)


## Terrain and objects come from the map file, through the core.
func _build_world() -> void:
	if not _terrain.load_map(_sim, _player):
		_terrain.generate()  # a map without terrain: the noise test ground
	# Objects near the player are streamed in by MapObjects; the tactical map
	# shows the whole list.
	_hud.tactical_map.objects = _sim.get_map_objects()
	_hud.tactical_map.area_name = _sim.get_map().get("name", "Map")


func _notification(what: int) -> void:
	# Closing the window saves. (The editor's Stop button kills the game
	# without this notification, so it doesn't save.)
	if what == NOTIFICATION_WM_CLOSE_REQUEST:
		set_dev_mode(false)  # saves are made with the player in command
		_sim.save_game(_os_save_path())


func _ground(x: float, z: float) -> Vector3:
	return Vector3(x, _terrain.get_height_at(x, z), z)


func _os_save_path() -> String:
	return ProjectSettings.globalize_path(save_path)


## Hold the rifle the sim issued the player's soldier (the officer's has a
## 2.5x optic). Weapons without view data keep the current one.
func _match_player_weapon() -> void:
	var id: String = _platoon.player_info.get("weapon_id", "")
	if id == "" or id == _view.data.weapon_id:
		return
	var data := WeaponViewData.for_weapon(id)
	if data:
		_view.equip(data)
		_view.ammo = _platoon.player_info.get("rounds_in_weapon", _view.ammo)


## Godot owns the player's body, so after a load put it where the sim says.
func _restore_player() -> void:
	var s := _sim.get_player_state()
	# The map may have been regenerated since the save: never start underground.
	var at: Vector3 = s.position
	at.y = maxf(at.y, _ground(at.x, at.z).y)
	_player.global_position = at
	_player.global_rotation.y = s.yaw
	_player.velocity = Vector3.ZERO
	_player.try_set_stance(s.stance as Player.Stance)
	_view.ammo = _platoon.player_info.get("rounds_in_weapon", _view.ammo)


func _physics_process(_delta: float) -> void:
	if _dev_mode:
		# The AI is moving the player's soldier: follow the sim.
		var s := _sim.get_player_state()
		_player.global_position = s.position
		_player.global_rotation.y = s.yaw
		return
	# Godot owns player movement; the sim just needs to know the result.
	_sim.report_player(_player.global_position, _player.global_rotation.y,
		_player.velocity, _player.stance, _player.gait)


## Console printout of sim events (only connected when `print_events` is on).
func _on_sim_event(kind: String, data: Dictionary) -> void:
	if kind in ["shot_fired", "reloaded", "out_of_ammo"] and data.get("soldier_id", -1) != _platoon.player_info.get("id", -2):
		return  # too frequent to log for the whole platoon
	print("[sim] %s %s" % [kind, data])


func _unhandled_input(event: InputEvent) -> void:
	if event is InputEventKey and event.pressed and not event.echo:
		match event.physical_keycode:
			KEY_R when event.ctrl_pressed and event.alt_pressed:
				if _player_dead:
					_sim.dev_revive_player()
			KEY_P:
				_sim.paused = not _sim.paused
			KEY_N:
				_sim.step()
