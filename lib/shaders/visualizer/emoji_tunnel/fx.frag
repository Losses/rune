#version 460 core
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

in vec2 vQ;
flat in float vIsLight;
flat in vec4 vStyle;
flat in vec3 vTintScale;

void main() {
  float r2 = dot(vQ, vQ);
  if (r2 >= 1.0) {
    fragColor = vec4(0.0);
    return;
  }
  vec3 col;
  if (vIsLight > 0.5) {
    float d = sqrt(r2);
    float core = 1.0 - smoothstep(0.14, 0.22, d);
    float glow = exp(-r2 * 9.0);
    col = vTintScale * (core * LIGHT_CORE + glow * LIGHT_GLOW);
  } else {
    // A crisp concave four-point star (sqrt|x| + sqrt|y| < r) with a faint halo, tilted per spark.
    vec2 p = vQ * (1.0 / 0.72);
    vec2 sq = vec2(vStyle.z * p.x - vStyle.w * p.y, vStyle.w * p.x + vStyle.z * p.y);
    float ds = sqrt(abs(sq.x)) + sqrt(abs(sq.y));
    float star = 1.0 - smoothstep(0.52, 0.72, ds);
    float halo = exp(-dot(sq, sq) * 8.0) * 0.28;
    col = mix(vTintScale * 0.9, vec3(vStyle.y), star) * (star * 1.6 + halo);
  }
  fragColor = vec4(col, 1.0);
}
