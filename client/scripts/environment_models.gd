@tool
extends RefCounted
## Loads the environment models (trees, rocks, logs, undergrowth: made by
## art-source/scripts/blender/build_environment.py) and gives their
## see-through parts the foliage shader. Everything is loaded once and shared.

const TREES := "res://assets/models/environment/trees.glb"
const ROCKS := "res://assets/models/environment/rocks.glb"
const DEADWOOD := "res://assets/models/environment/deadwood.glb"
const UNDERGROWTH := "res://assets/models/environment/undergrowth.glb"
const FOLIAGE_SHADER := preload("res://shaders/foliage.gdshader")
## Height of every tree model (m).
const TREE_HEIGHT_M := 14.0

static var _meshes := {}    # path -> {mesh name: Mesh}
static var _foliage := {}   # Mesh -> ShaderMaterial, or null if it isn't foliage


## A model file's meshes by name; empty if it hasn't been built or imported.
static func meshes(path: String) -> Dictionary:
	if _meshes.has(path):
		return _meshes[path]
	var out := {}
	if not ResourceLoader.exists(path):
		return out  # not remembered: it may be imported later (in the editor)
	var scene: PackedScene = load(path)
	if scene:
		var root := scene.instantiate()
		for m in root.find_children("*", "MeshInstance3D", true, false):
			out[String(m.name)] = (m as MeshInstance3D).mesh
		root.free()
	_meshes[path] = out
	return out


## The foliage material for a mesh with see-through cut-outs; null for a solid
## one (which keeps its own material).
static func foliage(mesh: Mesh) -> ShaderMaterial:
	if _foliage.has(mesh):
		return _foliage[mesh]
	var made: ShaderMaterial = null
	var own := mesh.surface_get_material(0) as BaseMaterial3D
	if own and own.transparency != BaseMaterial3D.TRANSPARENCY_DISABLED:
		made = ShaderMaterial.new()
		made.shader = FOLIAGE_SHADER
		made.set_shader_parameter("albedo_tex", own.albedo_texture)
		match own.resource_name:
			"Needles":
				made.set_shader_parameter("crown_height", TREE_HEIGHT_M)
				made.set_shader_parameter("wind_strength", 0.14)
			"Distant":
				made.set_shader_parameter("wind_strength", 0.0)
			_:
				made.set_shader_parameter("wind_strength", 0.05)
				made.set_shader_parameter("wind_height", 0.5)
	_foliage[mesh] = made
	return made
