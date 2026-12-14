#version 460 core
#include "prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec2 uParams; // x = threshold (0 for pure Kawase blur), y = spread radius
uniform sampler2D uSource;

vec3 karisTap(vec3 c, float thresh) {
  float luma = rv_luma(c);
  float soft = max(luma - thresh, 0.0) / max(luma, 0.001);
  return c * smoothstep(0.0, 0.35, soft);
}

void main() {
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  vec2 texel = (1.0 / max(uSize, vec2(1.0))) * max(uParams.y, 1.0);

  vec3 c0 = rvDecodeHdr(textureLod(uSource, uv, 0.0));
  vec3 c1 = rvDecodeHdr(textureLod(uSource, sat2(uv + vec2(-texel.x, -texel.y)), 0.0));
  vec3 c2 = rvDecodeHdr(textureLod(uSource, sat2(uv + vec2( texel.x, -texel.y)), 0.0));
  vec3 c3 = rvDecodeHdr(textureLod(uSource, sat2(uv + vec2(-texel.x,  texel.y)), 0.0));
  vec3 c4 = rvDecodeHdr(textureLod(uSource, sat2(uv + vec2( texel.x,  texel.y)), 0.0));

  vec3 avg;
  if (uParams.x > 0.001) {
    vec3 t0 = karisTap(c0, uParams.x);
    vec3 t1 = karisTap(c1, uParams.x);
    vec3 t2 = karisTap(c2, uParams.x);
    vec3 t3 = karisTap(c3, uParams.x);
    vec3 t4 = karisTap(c4, uParams.x);
    float w0 = 0.5 / (1.0 + rv_luma(t0));
    float w1 = 0.125 / (1.0 + rv_luma(t1));
    float w2 = 0.125 / (1.0 + rv_luma(t2));
    float w3 = 0.125 / (1.0 + rv_luma(t3));
    float w4 = 0.125 / (1.0 + rv_luma(t4));
    avg = (t0 * w0 + t1 * w1 + t2 * w2 + t3 * w3 + t4 * w4) / max(w0 + w1 + w2 + w3 + w4, 1e-4);
  } else {
    avg = c0 * 0.5 + (c1 + c2 + c3 + c4) * 0.125;
  }

  fragColor = rvEncodeHdr(avg);
}
