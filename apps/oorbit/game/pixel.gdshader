// Reduces the low-resolution frame to the palette, with a light ordered
// dither so soft gradients survive as pixel art. Runs as a full-screen
// rectangle inside the low-resolution SubViewport, reading what the 3D scene
// and the sky drew there: one pass over ~480x300 pixels, never over the
// upscaled window. The nearest colour comes from a table (palette_lut.gdshader):
// searching all 72 for each pixel was more than half the frame on an
// integrated card.
shader_type canvas_item;

const int MAX_COLORS = 72;
uniform sampler2D screen_texture : hint_screen_texture, filter_nearest;
uniform vec3 palette[MAX_COLORS];
uniform int palette_size = 1;
uniform float dither = 0.035;
uniform sampler2D lut : filter_nearest, repeat_disable;

float bayer4(vec2 p) {
	int x = int(mod(p.x, 4.0));
	int y = int(mod(p.y, 4.0));
	int index = x + y * 4;
	int m[16] = int[16](0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5);
	return float(m[index]) / 16.0 - 0.5;
}

float distance_to(vec3 c, int i) {
	vec3 d = c - palette[i];
	// Weighted distance: the eye is most sensitive to green.
	return dot(d * d, vec3(0.3, 0.59, 0.11));
}

vec3 nearest(vec3 c) {
	if (all(greaterThanEqual(c, vec3(0.0))) && all(lessThan(c, vec3(1.0)))) {
		vec3 cell = floor(c * 64.0);
		vec2 tile = vec2(mod(cell.b, 8.0), floor(cell.b / 8.0));
		ivec3 found = ivec3(texture(lut, (tile * 64.0 + cell.rg + 0.5) / 512.0).rgb * 255.0 + 0.5);
		if (found.b < 255) {
			// On a tie the lower index wins, as in the search below.
			int best = found.r;
			float best_d = distance_to(c, best);
			float d = distance_to(c, found.g);
			if (d < best_d || (d == best_d && found.g < best)) {
				best = found.g;
				best_d = d;
			}
			d = distance_to(c, found.b);
			if (d < best_d || (d == best_d && found.b < best)) {
				best = found.b;
			}
			return palette[best];
		}
	}
	vec3 best = palette[0];
	float best_d = 1e9;
	for (int i = 0; i < MAX_COLORS; i++) {
		if (i >= palette_size) {
			break;
		}
		float dist = distance_to(c, i);
		if (dist < best_d) {
			best_d = dist;
			best = palette[i];
		}
	}
	return best;
}

void fragment() {
	vec3 source = texture(screen_texture, SCREEN_UV).rgb;
	vec3 c = source + vec3(bayer4(floor(FRAGCOORD.xy)) * dither);
	COLOR = vec4(nearest(c), 1.0);
}
