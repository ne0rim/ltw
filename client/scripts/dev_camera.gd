class_name DevCamera
extends Node3D
## Bird's-eye camera for dev mode. This node sits on the ground at the point
## the camera looks at (so it can be the streaming focus for terrain, grass
## and objects); the camera orbits above it.
##
##   WASD / arrows   pan (Shift = faster)
##   Right-drag      turn and tilt
##   Middle-drag     pan
##   Mouse wheel     zoom
##   Space           centre on your platoon

@export var terrain: Terrain
@export var platoon: PlatoonView
## Pan speed, as a fraction of the camera's distance per second.
@export var pan_speed := 0.8
@export var fast_multiplier := 3.0
@export var start_distance := 160.0
@export var min_distance := 12.0
@export var max_distance := 1500.0
@export var zoom_step := 1.15
@export_range(-89.0, -5.0) var start_pitch_deg := -55.0
@export_range(-89.0, -5.0) var min_pitch_deg := -89.0
@export_range(-89.0, -5.0) var max_pitch_deg := -8.0
@export var rotate_sensitivity := 0.005

var camera: Camera3D
var active := false

var _yaw := 0.0
var _pitch := 0.0
var _distance := 0.0


func _ready() -> void:
	camera = Camera3D.new()
	camera.far = 5000.0
	add_child(camera)
	set_process(false)


## Switch to this camera, looking at `focus` from behind `yaw`.
func enter(focus: Vector3, yaw: float) -> void:
	_yaw = yaw
	_pitch = deg_to_rad(start_pitch_deg)
	_distance = start_distance
	_move_focus_to(focus)
	active = true
	set_process(true)
	camera.make_current()
	_apply()


## Stop responding. (Whoever takes over makes their own camera current.)
func leave() -> void:
	active = false
	set_process(false)


## Look at the middle of the player's side.
func centre_on_platoon() -> void:
	var sum := Vector3.ZERO
	var n := 0
	for s in platoon.soldiers:
		if s.side == platoon.my_side and s.life != "dead":
			sum += s.position
			n += 1
	if n > 0:
		_move_focus_to(sum / n)
		_apply()


func _process(delta: float) -> void:
	var input := Input.get_vector("move_left", "move_right", "move_forward", "move_back")
	input += Input.get_vector("ui_left", "ui_right", "ui_up", "ui_down")
	if input == Vector2.ZERO:
		return
	var speed := _distance * pan_speed * (fast_multiplier if Input.is_key_pressed(KEY_SHIFT) else 1.0)
	_pan(input.limit_length(1.0) * speed * delta)


func _unhandled_input(event: InputEvent) -> void:
	if not active:
		return
	if event is InputEventMouseButton and event.pressed:
		match event.button_index:
			MOUSE_BUTTON_WHEEL_UP:
				_distance = maxf(min_distance, _distance / zoom_step)
			MOUSE_BUTTON_WHEEL_DOWN:
				_distance = minf(max_distance, _distance * zoom_step)
			_:
				return
		_apply()
		get_viewport().set_input_as_handled()
	elif event is InputEventMouseMotion:
		if event.button_mask & MOUSE_BUTTON_MASK_RIGHT:
			_yaw -= event.relative.x * rotate_sensitivity
			_pitch = clampf(_pitch - event.relative.y * rotate_sensitivity,
				deg_to_rad(min_pitch_deg), deg_to_rad(max_pitch_deg))
			_apply()
			get_viewport().set_input_as_handled()
		elif event.button_mask & MOUSE_BUTTON_MASK_MIDDLE:
			# Drag the ground: the view follows the mouse.
			_pan(Vector2(-event.relative.x, -event.relative.y) * _distance * 0.0015)
			get_viewport().set_input_as_handled()
	elif event is InputEventKey and event.pressed and not event.echo \
			and event.physical_keycode == KEY_SPACE:
		centre_on_platoon()
		get_viewport().set_input_as_handled()


## Move the focus by (right, back) metres in the camera's frame.
func _pan(by: Vector2) -> void:
	var right := Vector3(cos(_yaw), 0.0, -sin(_yaw))
	var back := Vector3(sin(_yaw), 0.0, cos(_yaw))
	_move_focus_to(global_position + right * by.x + back * by.y)
	_apply()


func _move_focus_to(p: Vector3) -> void:
	var y := terrain.get_height_at(p.x, p.z) if terrain else p.y
	global_position = Vector3(p.x, y, p.z)


func _apply() -> void:
	var back := Vector3(sin(_yaw), 0.0, cos(_yaw))
	var offset := back * cos(_pitch) * _distance + Vector3.UP * -sin(_pitch) * _distance
	camera.global_position = global_position + offset
	camera.look_at(global_position, Vector3.UP)
