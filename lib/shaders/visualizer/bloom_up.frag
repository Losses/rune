#version 460 core
#include "prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec2 uParams; // x = upsample spread, y = blend weight for coarser mip
uniform sampler2D uHigher;
uniform sampler2D uLower;

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  vec2 h = invSize * max(uParams.x, 1.0);

  vec3 sum = vec3(0.0);
  sum += rvDecodeHdr(textureLod(uHigher, sat2(uv + vec2(-2.0 * h.x, 0.0)), 0.0)) * (1.0 / 12.0);
  sum += rvDecodeHdr(textureLod(uHigher, sat2(uv + vec2( 2.0 * h.x, 0.0)), 0.0)) * (1.0 / 12.0);
  sum += rvDecodeHdr(textureLod(uHigher, sat2(uv + vec2(0.0, -2.0 * h.y)), 0.0)) * (1.0 / 12.0);
  sum += rvDecodeHdr(textureLod(uHigher, sat2(uv + vec2(0.0,  2.0 * h.y)), 0.0)) * (1.0 / 12.0);
  sum += rvDecodeHdr(textureLod(uHigher, sat2(uv + vec2(-h.x, -h.y)), 0.0)) * (2.0 / 12.0);
  sum += rvDecodeHdr(textureLod(uHigher, sat2(uv + vec2( h.x, -h.y)), 0.0)) * (2.0 / 12.0);
  sum += rvDecodeHdr(textureLod(uHigher, sat2(uv + vec2(-h.x,  h.y)), 0.0)) * (2.0 / 12.0);
  sum += rvDecodeHdr(textureLod(uHigher, sat2(uv + vec2( h.x,  h.y)), 0.0)) * (2.0 / 12.0);

  vec3 lower = rvDecodeHdr(textureLod(uLower, uv, 0.0));
  fragColor = rvEncodeHdr(lower + sum * uParams.y);
}
