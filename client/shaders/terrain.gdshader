shader_type spatial;
// The ground. Which surface goes where comes from the map's ground cover
// (a picture of the whole map, from the core): red = forest floor, green =
// bare stony earth, blue = rock, alpha = damp. The rest is grass.
//
// Textures are laid flat over the map. Far off they are mixed with a much
// bigger copy of themselves, and broad patches are lightened and darkened,
// so the repeats don't show.

uniform bool has_cover = false;
uniform sampler2D cover : filter_linear, repeat_disable;
// Width of the map (m), which the cover picture spans.
uniform float map_size = 1024.0;

group_uniforms textures;
uniform sampler2D grass_colour : source_color, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D grass_normal : hint_normal, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D moss_colour : source_color, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D moss_normal : hint_normal, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D leaves_colour : source_color, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D leaves_normal : hint_normal, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D stones_colour : source_color, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D stones_normal : hint_normal, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D rock_colour : source_color, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D rock_normal : hint_normal, filter_linear_mipmap_anisotropic, repeat_enable;
// How much ground one copy of a texture covers (m).
uniform float tile_m = 2.5;

group_uniforms look;
// Each surface's colour is multiplied by these.
uniform vec3 grass_tint : source_color = vec3(0.66, 0.82, 0.50);
uniform vec3 moss_tint : source_color = vec3(0.70, 0.80, 0.56);
uniform vec3 leaves_tint : source_color = vec3(0.82, 0.80, 0.74);
uniform vec3 stones_tint : source_color = vec3(0.92, 0.92, 0.92);
uniform vec3 rock_tint : source_color = vec3(0.95, 0.95, 0.95);
uniform float bumpiness : hint_range(0.0, 2.0) = 1.0;

group_uniforms grid;
// A reference grid painted on the ground, for testing (0 turns it off).
uniform float grid_spacing = 0.0;
uniform float grid_strength : hint_range(0.0, 1.0) = 0.25;
uniform float line_width : hint_range(0.001, 0.2) = 0.03;

varying vec3 world_pos;

void vertex() {
	world_pos = (MODEL_MATRIX * vec4(VERTEX, 1.0)).xyz;
	// The textures' right is east (+x) and their up is north (-z).
	TANGENT = normalize(vec3(1.0, 0.0, 0.0) - NORMAL * NORMAL.x);
	BINORMAL = cross(NORMAL, TANGENT);
}

float hash(vec2 p) {
	vec3 q = fract(vec3(p.xyx) * 0.1031);
	q += dot(q, q.yzx + 33.33);
	return fract((q.x + q.y) * q.z);
}

// Smooth random values, 0..1, about one bump per unit.
float noise(vec2 p) {
	vec2 i = floor(p);
	vec2 f = fract(p);
	vec2 u = f * f * (3.0 - 2.0 * f);
	return mix(mix(hash(i), hash(i + vec2(1.0, 0.0)), u.x),
		mix(hash(i + vec2(0.0, 1.0)), hash(i + vec2(1.0, 1.0)), u.x), u.y);
}

void fragment() {
	vec2 p = world_pos.xz;
	float away = length(VERTEX);
	float patches = noise(p * 0.07);
	float ragged = noise(p * 0.45) * 0.6 + noise(p * 1.7) * 0.4 - 0.5;

	// How much of each surface there is here, with ragged edges.
	vec4 c = vec4(0.0);
	if (has_cover) {
		c = texture(cover, p / map_size + 0.5);
	}
	float forest = smoothstep(0.25, 0.6, c.r + ragged * 0.5);
	float bare = smoothstep(0.3, 0.65, c.g + ragged * 0.5);
	bare = max(bare, smoothstep(0.80, 0.86, patches + ragged * 0.2) * 0.6);
	float rock = smoothstep(0.35, 0.7, c.b + ragged * 0.5);
	float litter = smoothstep(0.42, 0.62, patches + ragged * 0.4);

	float w[5];
	w[4] = rock;
	w[3] = bare * (1.0 - rock);
	float rest = (1.0 - bare) * (1.0 - rock);
	w[1] = rest * forest * (1.0 - litter);
	w[2] = rest * forest * litter;
	w[0] = rest * (1.0 - forest);

	// Where each texture is sampled: close up, and the big far-off copy.
	vec2 uv = p / tile_m;
	vec2 dx = dFdx(uv);
	vec2 dy = dFdy(uv);
	mat2 turn = mat2(vec2(0.15, 0.09), vec2(-0.09, 0.15));
	vec2 far_uv = turn * uv;
	vec2 far_dx = turn * dx;
	vec2 far_dy = turn * dy;
	float far = smoothstep(8.0, 45.0, away) * 0.65;
	bool bumps = away < 70.0;

	vec3 colour = vec3(0.0);
	vec3 bump = vec3(0.0);
	float total = 0.0;
	for (int i = 0; i < 5; i++) {
		if (w[i] < 0.01) {
			continue;
		}
		vec3 t;
		vec3 n = vec3(0.5, 0.5, 1.0);
		if (i == 0) {
			t = mix(textureGrad(grass_colour, uv, dx, dy).rgb, textureGrad(grass_colour, far_uv, far_dx, far_dy).rgb, far) * grass_tint;
			if (bumps) { n = textureGrad(grass_normal, uv, dx, dy).rgb; }
		} else if (i == 1) {
			t = mix(textureGrad(moss_colour, uv, dx, dy).rgb, textureGrad(moss_colour, far_uv, far_dx, far_dy).rgb, far) * moss_tint;
			if (bumps) { n = textureGrad(moss_normal, uv, dx, dy).rgb; }
		} else if (i == 2) {
			t = mix(textureGrad(leaves_colour, uv, dx, dy).rgb, textureGrad(leaves_colour, far_uv, far_dx, far_dy).rgb, far) * leaves_tint;
			if (bumps) { n = textureGrad(leaves_normal, uv, dx, dy).rgb; }
		} else if (i == 3) {
			t = mix(textureGrad(stones_colour, uv, dx, dy).rgb, textureGrad(stones_colour, far_uv, far_dx, far_dy).rgb, far) * stones_tint;
			if (bumps) { n = textureGrad(stones_normal, uv, dx, dy).rgb; }
		} else {
			t = mix(textureGrad(rock_colour, uv, dx, dy).rgb, textureGrad(rock_colour, far_uv, far_dx, far_dy).rgb, far) * rock_tint;
			if (bumps) { n = textureGrad(rock_normal, uv, dx, dy).rgb; }
		}
		// Lighter bits (stones, leaves) show through the other surface first.
		float k = w[i] * (0.25 + dot(t, vec3(0.6, 1.2, 0.4)));
		k *= k;
		colour += t * k;
		bump += n * k;
		total += k;
	}
	colour /= max(total, 0.0001);
	bump /= max(total, 0.0001);

	// Broad light and dark patches, and damp ground.
	colour *= mix(0.78, 1.16, noise(p * 0.021) * 0.65 + noise(p * 0.11) * 0.35);
	colour *= 1.0 - 0.35 * c.a;

	if (grid_spacing > 0.0) {
		vec2 cell = p / grid_spacing;
		vec2 dist = abs(fract(cell - 0.5) - 0.5) / fwidth(cell);
		float line = 1.0 - clamp(min(dist.x, dist.y) - line_width * 10.0, 0.0, 1.0);
		colour *= 1.0 - line * grid_strength;
	}

	ALBEDO = colour;
	ROUGHNESS = mix(0.95, 0.7, c.a * bare);
	SPECULAR = 0.2;
	NORMAL_MAP = bump;
	NORMAL_MAP_DEPTH = bumpiness * (1.0 - smoothstep(40.0, 70.0, away));
}
