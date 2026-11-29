class_name MergedModel
extends RefCounted
## Turns a model made of many small meshes (a rifle is 80: pins, swivels,
## sights...) into one mesh with one surface per material, so each copy costs
## a draw call or two instead of dozens. Markers whose names start with
## "socket_" (the muzzle, for tracers) are kept, in the same places.
##
## Use it for copies seen from a distance (other soldiers' rifles). Moving
## parts and the model's own animations are lost: keep the original where
## they matter (the rifle in the player's hands).
##
## The merged mesh gets distance LODs (like an imported model). It is built
## once per source scene and shared.

static var _cache := {}  # PackedScene -> PackedScene


## The merged version of `scene` (made on first use).
static func of(scene: PackedScene) -> PackedScene:
	if _cache.has(scene):
		return _cache[scene]
	var source: Node3D = scene.instantiate()
	var by_material := {}  # Material (or null) -> SurfaceTool
	var order: Array = []
	for m in source.find_children("*", "MeshInstance3D", true, false):
		var mi := m as MeshInstance3D
		if not mi.mesh or not mi.visible:
			continue
		var xf := _relative(mi, source)
		for s in mi.mesh.get_surface_count():
			var mat: Material = mi.material_override
			if not mat:
				mat = mi.get_surface_override_material(s)
			if not mat:
				mat = mi.mesh.surface_get_material(s)
			if not by_material.has(mat):
				var st := SurfaceTool.new()
				st.begin(Mesh.PRIMITIVE_TRIANGLES)
				by_material[mat] = st
				order.append(mat)
			(by_material[mat] as SurfaceTool).append_from(mi.mesh, s, xf)
	# Through an ImporterMesh so it gets distance LODs like imported models:
	# far away, a rifle needs a few hundred triangles, not tens of thousands.
	var importer := ImporterMesh.new()
	for mat in order:
		var st: SurfaceTool = by_material[mat]
		importer.add_surface(Mesh.PRIMITIVE_TRIANGLES, st.commit_to_arrays(), [], {}, mat)
	importer.generate_lods(25.0, 60.0, [])
	var merged := importer.get_mesh()

	var root := Node3D.new()
	root.name = source.name
	var view := MeshInstance3D.new()
	view.name = "Merged"
	view.mesh = merged
	root.add_child(view)
	view.owner = root
	for n in source.find_children("socket_*", "Node3D", true, false):
		var marker := Node3D.new()
		marker.name = n.name
		marker.transform = _relative(n, source)
		root.add_child(marker)
		marker.owner = root
	source.free()

	var packed := PackedScene.new()
	packed.pack(root)
	root.free()
	_cache[scene] = packed
	return packed


## `node`'s transform relative to `root` (one of its ancestors).
static func _relative(node: Node3D, root: Node) -> Transform3D:
	var xf := node.transform
	var p := node.get_parent()
	while p and p != root:
		if p is Node3D:
			xf = (p as Node3D).transform * xf
		p = p.get_parent()
	return xf
