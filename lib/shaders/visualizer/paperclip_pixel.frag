#version 460 core
#include "prelude.glsl"

// GLSL port of HEAD:visualizer/scenes/paperclip/pixel.wgsl. The port draws
// one pixel per cell, at the size of the 'lo' pass, and the renderer draws the
// picture up to the screen texel for texel (SceneSpec.pixelArt); pixel.wgsl
// drew every pixel of the screen and found its cell.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

#define RV_NO_STATE 1
#include "state_helpers.glsl"
uniform sampler2D uLo;

float bayer4x4(int ix, int iy) {
  int idx = iy * 4 + ix;
  if (idx == 0) return 0.0;
  if (idx == 1) return 8.0;
  if (idx == 2) return 2.0;
  if (idx == 3) return 10.0;
  if (idx == 4) return 12.0;
  if (idx == 5) return 4.0;
  if (idx == 6) return 14.0;
  if (idx == 7) return 6.0;
  if (idx == 8) return 3.0;
  if (idx == 9) return 11.0;
  if (idx == 10) return 1.0;
  if (idx == 11) return 9.0;
  if (idx == 12) return 15.0;
  if (idx == 13) return 7.0;
  if (idx == 14) return 13.0;
  return 5.0;
}

void main() {
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  vec2 cell = floor(FlutterFragCoord().xy);
  vec2 loUv = (cell + 0.5) / max(uSize, vec2(1.0));

  float levelsParam = rvReadParam(28.0);
  float exposureParam = rvReadParam(29.0);

  vec3 c = rvDecodeHdr(textureLod(uLo, loUv, 0.0)) * exp2(exposureParam);
  int ix = int(floor(mod(floor(cell.x) + 0.1, 4.0)));
  int iy = int(floor(mod(floor(cell.y) + 0.1, 4.0)));
  float threshold = (bayer4x4(ix, iy) + 0.5) / 16.0;
  float steps = max(levelsParam - 1.0, 1.0);
  vec3 srgb = rv_linear_to_srgb(sat3(c));
  vec3 q = floor(srgb * steps + threshold) / steps;

  fragColor = vec4(sat3(q + keepUniforms), 1.0);
}
