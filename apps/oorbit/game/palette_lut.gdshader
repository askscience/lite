// Which palette colours can be the nearest one for each cell of a 64x64x64
// grid of colours, laid out as 8x8 tiles of 64x64 (red across, green down, blue
// by tile). Drawn once for each palette, so that pixel.gdshader compares three
// colours for a pixel instead of the whole palette, with the very same result.
//
// Red, green and blue are the colours that can win somewhere in the cell, the
// nearest to its middle first; with fewer than three the first is repeated.
// Blue is 255 when more than three can: there the whole palette is searched.
shader_type canvas_item;
render_mode unshaded, blend_disabled;

const int MAX_COLORS = 72;
uniform vec3 palette[MAX_COLORS];
uniform int palette_size = 1;

void fragment() {
	vec2 at = floor(UV * 512.0);
	vec2 tile = floor(at / 64.0);
	vec3 c = (vec3(at - tile * 64.0, tile.x + tile.y * 8.0) + 0.5) / 64.0;
	float d1 = 1e9;
	float d2 = 1e9;
	float d3 = 1e9;
	float d4 = 1e9;
	int i1 = 0;
	int i2 = 0;
	int i3 = 0;
	for (int i = 0; i < MAX_COLORS; i++) {
		if (i >= palette_size) {
			break;
		}
		vec3 d = c - palette[i];
		float dist = dot(d * d, vec3(0.3, 0.59, 0.11));
		if (dist < d1) {
			d4 = d3;
			d3 = d2;
			i3 = i2;
			d2 = d1;
			i2 = i1;
			d1 = dist;
			i1 = i;
		} else if (dist < d2) {
			d4 = d3;
			d3 = d2;
			i3 = i2;
			d2 = dist;
			i2 = i;
		} else if (dist < d3) {
			d4 = d3;
			d3 = dist;
			i3 = i;
		} else if (dist < d4) {
			d4 = dist;
		}
	}
	// The cell's far corner is this far from its middle (the weights add up to
	// 1): no colour farther by twice that can win anywhere in the cell.
	float near = sqrt(d1) + 2.0 * (0.5 / 64.0) + 1e-4;
	if (sqrt(d2) > near) {
		i2 = i1;
	}
	if (sqrt(d3) > near) {
		i3 = i1;
	}
	if (sqrt(d4) <= near) {
		i3 = 255;
	}
	COLOR = vec4(vec3(float(i1), float(i2), float(i3)) / 255.0, 1.0);
}
