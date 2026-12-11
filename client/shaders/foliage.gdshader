shader_type spatial;
// Trees' needles and undergrowth: flat see-through cards, lit softly as one
// mass (the models' normals point outward), swaying a little in the wind.
render_mode cull_disabled, diffuse_lambert_wrap, specular_disabled;

uniform sampler2D albedo_tex : source_color, filter_linear_mipmap_anisotropic, repeat_disable;
uniform vec4 tint : source_color = vec4(1.0);
// Tree crowns only: the model's height (m); the inside is darkened toward
// the trunk. 0 = not a crown.
uniform float crown_height = 0.0;
// How far the top sways (m), and how high "the top" is on the model (m).
uniform float wind_strength = 0.1;
uniform float wind_height = 14.0;
// How much light comes through from behind.
uniform float see_through : hint_range(0.0, 1.0) = 0.3;

varying float shade;

void vertex() {
	shade = 1.0;
	if (crown_height > 0.0) {
		float reach = max(1.0 - VERTEX.y / crown_height, 0.12) * 1.1;
		shade = mix(0.45, 1.0, clamp(length(VERTEX.xz) / reach, 0.0, 1.0));
	}
	vec3 world = (MODEL_MATRIX * vec4(VERTEX, 1.0)).xyz;
	float bend = pow(clamp(VERTEX.y / wind_height, 0.0, 1.0), 2.0) * wind_strength;
	float phase = world.x * 0.13 + world.z * 0.09;
	vec2 sway = vec2(sin(TIME * 1.1 + phase), cos(TIME * 0.8 + phase * 1.3)) * bend;
	VERTEX.xz += sway / max(length(MODEL_MATRIX[0].xyz), 0.01);
}

void fragment() {
	vec4 t = texture(albedo_tex, UV);
	// Cut-outs thin away with distance as the texture blurs; make up for it.
	vec2 px = fwidth(UV) * vec2(textureSize(albedo_tex, 0));
	float blur = max(0.0, log2(max(max(px.x, px.y), 0.0001)));
	ALBEDO = t.rgb * tint.rgb * shade;
	ALPHA = min(t.a * (1.0 + blur * 0.25), 1.0);
	ALPHA_SCISSOR_THRESHOLD = 0.5;
	ROUGHNESS = 1.0;
	BACKLIGHT = ALBEDO * see_through;
	// Cards face both ways but are lit the same from either side.
	if (!FRONT_FACING) {
		NORMAL = -NORMAL;
	}
}
