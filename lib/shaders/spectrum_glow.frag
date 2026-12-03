#version 460
#include <flutter/runtime_effect.glsl>

precision highp float;

// The second of the two passes of the spectrum's glow: the columns that
// spectrum_bars.frag blurred up and down, blurred across by a Gaussian of
// u_sigma columns, in the glow's colour.
//
// The first pass shared each bar between neighbouring columns by a tent, which
// spreads it as much as a Gaussian of 1 / sqrt(6) columns does; u_sigma leaves
// that out, so that the two together spread each bar as far as the glow's
// blur.
//
// The Gaussian's weights come worked out (SpectrumGlow in fft_visualize.dart),
// and each read but the middle one takes two neighbouring columns at once:
// read with bilinear filtering between them, at the point their weights
// balance, a column pair gives their weighted sum. The blur reads 2 * reach
// columns on each side in reach + 1 reads instead of 2 * reach + 1.

out vec4 fragColor;

// Read 0 is the column itself, read i the pair i on either side: where to
// read it, in columns from the middle, and its weight, which is the pair's
// and already takes the sum of all the weights out. Read i is component
// i % 4 of entry i / 4. The arrays come first, where every backend aligns
// them alike.
uniform vec4 u_offset[10];
uniform vec4 u_weight[10];
// The glow's colour, premultiplied, with its opacity.
uniform vec4 u_color;
// The size in pixels of the image of the first pass, which this pass draws
// at its own size.
uniform vec2 u_size;
// The pairs of columns on each side, at most 36.
uniform float u_pairs;

// Read with bilinear filtering.
uniform sampler2D u_columns;

void main() {
  vec2 p = FlutterFragCoord().xy;
  // The image is clamped at its edges, where the columns are 3 deviations
  // from the bars and hold nothing.
  float sum = u_weight[0][0] * texture(u_columns, p / u_size).a;
  for (int i = 1; i < 37; i++) {
    if (float(i) > u_pairs) {
      break;
    }
    float o = u_offset[i / 4][i - 4 * (i / 4)];
    float w = u_weight[i / 4][i - 4 * (i / 4)];
    sum += w * (texture(u_columns, vec2(p.x + o, p.y) / u_size).a +
        texture(u_columns, vec2(p.x - o, p.y) / u_size).a);
  }
  fragColor = u_color * sum;
}
