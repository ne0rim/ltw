class_name OpticOverlay
extends Control
## The picture inside a magnified optic's lens: the world seen through the
## optic (a texture from the view model's optic camera) clipped to the lens
## circle, a soft dark rim, and a post reticle. A pointed post rises from the
## bottom; its tip is the aim point. Level with the tip, bars to the left are
## lead marks for moving targets (30, 60, 90 km/h) and bars to the right are
## 10-mil steps. Everything outside the lens is left alone: the rifle and the
## world around it stay visible.
##
## The reticle keeps the proportions of the real reticle drawing: the lens
## radius is FIELD_MILS reticle units.

## Field radius in reticle units (mils).
const FIELD_MILS := 38.0

## The magnified view, drawn inside the lens.
var picture: Texture2D
## Lens centre and radius on screen (pixels), set every frame by the view model.
var lens_center := Vector2.ZERO:
	set(v):
		lens_center = v
		queue_redraw()
var lens_radius := 0.0:
	set(v):
		lens_radius = v
		queue_redraw()

@export var reticle_color := Color(0.02, 0.02, 0.02)
## Fill of the aiming post (outlined in reticle_color).
@export var post_color := Color(0.33, 0.33, 0.34)


func _ready() -> void:
	set_anchors_preset(Control.PRESET_FULL_RECT)
	mouse_filter = Control.MOUSE_FILTER_IGNORE


func _draw() -> void:
	var c := lens_center
	var r := lens_radius
	if r < 2.0:
		return
	var u := r / FIELD_MILS              # pixels per mil
	var line := maxf(1.0, u * 0.3)

	# The magnified world, clipped to the lens circle.
	var pts := PackedVector2Array()
	var uvs := PackedVector2Array()
	var n := 64
	for i in n:
		var d := Vector2.from_angle(TAU * i / n)
		pts.append(c + d * r)
		uvs.append(Vector2(0.5, 0.5) + d * 0.5)
	if picture:
		draw_polygon(pts, PackedColorArray([Color.WHITE]), uvs, picture)
	# Soft dark rim inside the lens edge.
	var rim := maxf(2.0, r * 0.12)
	for i in 8:
		var t := float(i) / 8.0
		draw_arc(c, r - t * rim, 0.0, TAU, n, Color(0, 0, 0, 0.6 * (1.0 - t) * (1.0 - t)), rim / 8.0 + 1.0, true)

	# Bars level with the post tip: lead marks left, mil steps right.
	for span: Vector2 in [Vector2(-9.6, 0.0), Vector2(-30.0, -19.6), Vector2(1.0, 10.0), Vector2(20.0, 30.0)]:
		draw_line(c + Vector2(span.x * u, 0.0), c + Vector2(span.y * u, 0.0), reticle_color, line, true)

	# The post: 2 mils wide, a 2.5 mil point, down to the edge of the lens.
	var bottom := sqrt(maxf(r * r - u * u, 0.0))
	var post := PackedVector2Array([
		c, c + Vector2(u, 2.5 * u), c + Vector2(u, bottom), c + Vector2(-u, bottom), c + Vector2(-u, 2.5 * u),
	])
	draw_colored_polygon(post, post_color)
	post.append(c)
	draw_polyline(post, reticle_color, maxf(1.0, line * 0.8), true)
