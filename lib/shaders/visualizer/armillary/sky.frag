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

float armHash(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

vec3 starsLayer(vec3 d, float pixel, float cells, float share, float bright) {
  vec3 a = abs(d);
  float face = 0.0;
  vec2 uv = d.yz / max(a.x, 1e-6);
  if (a.y >= a.x && a.y >= a.z) {
    face = 1.0;
    uv = d.zx / max(a.y, 1e-6);
  } else if (a.z >= a.x) {
    face = 2.0;
    uv = d.xy / max(a.z, 1e-6);
  }
  float major = (face > 1.5) ? d.z : ((face > 0.5) ? d.y : d.x);
  face += (major < 0.0) ? 3.0 : 0.0;
  vec2 q = uv * cells;
  vec2 cell = floor(q);
  vec2 key = cell + vec2(face * 1013.0, cells);
  if (armHash(key) > share) {
    return vec3(0.0);
  }
  vec2 at = cell + 0.2 + 0.6 * vec2(armHash(key + 0.1), armHash(key + 0.2));
  vec2 diff = q - at;
  float scale = 2.0 / cells;
  float off2 = dot(diff, diff) * (scale * scale);
  float sz = max(pixel * 1.3, 0.0002);
  float sz2 = sz * sz;
  if (off2 > 36.0 * sz2) {
    return vec3(0.0);
  }
  float glow = exp(-off2 / sz2) * 0.3 * pixel * pixel / sz2;
  vec3 tint = mix(stPalette(6), stPalette(7), armHash(key + 0.4));
  float twinkle = 0.92 + 0.08 * sin(uTimeInfo.z * mix(0.3, 0.8, armHash(key + 0.5)) + armHash(key + 0.6) * 6.28);
  float h7 = armHash(key + 0.7);
  float h7_2 = h7 * h7;
  return tint * glow * bright * mix(0.25, 1.0, h7_2 * h7_2) * twinkle;
}

void main() {
  float px1;
  vec2 pxP = armFragPxP(px1);
  vec3 d = viewRay(pxP);
  float pixel = 1.0 / (CAM_FOCAL * max(uSize.y, 1.0));
  float keep = 0.45;
  vec3 c = stPalette(5);
  c += starsLayer(d, pixel, 90.0, 0.2 * keep, 2.2) * keep;
  c += starsLayer(d, pixel, 260.0, 0.12 * keep, 0.7) * 0.35 * keep;
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = vec4(c + keepUniforms, 1.0);
}
