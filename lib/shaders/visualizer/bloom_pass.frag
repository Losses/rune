#version 460 core
#include "prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec2 uParams; // x = threshold (0 for pure Kawase blur), y = spread radius
uniform sampler2D uSource;

void main() {
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  vec2 texel = (1.0 / max(uSize, vec2(1.0))) * max(uParams.y, 1.0);

  vec3 c0 = rvDecodeHdr(texture(uSource, uv));
  vec3 c1 = rvDecodeHdr(texture(uSource, sat2(uv + vec2(-texel.x, -texel.y))));
  vec3 c2 = rvDecodeHdr(texture(uSource, sat2(uv + vec2( texel.x, -texel.y))));
  vec3 c3 = rvDecodeHdr(texture(uSource, sat2(uv + vec2(-texel.x,  texel.y))));
  vec3 c4 = rvDecodeHdr(texture(uSource, sat2(uv + vec2( texel.x,  texel.y))));

  vec3 avg = c0 * 0.4 + (c1 + c2 + c3 + c4) * 0.15;

  if (uParams.x > 0.001) {
    float luma = rv_luma(avg);
    float soft = max(luma - uParams.x, 0.0) / max(luma, 0.001);
    avg *= smoothstep(0.0, 0.35, soft);
  }

  fragColor = rvEncodeHdr(avg);
}
