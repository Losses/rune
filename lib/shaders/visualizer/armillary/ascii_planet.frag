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

vec3 turnVec(vec3 v, vec3 a, float t) {
  float c = cos(t);
  float s = sin(t);
  return v * c + cross(a, v) * s + a * dot(a, v) * (1.0 - c);
}

vec4 sphereHit(vec3 o, vec3 d, vec3 c, float r) {
  vec3 oc = o - c;
  float b = dot(oc, d);
  float disc = b * b - dot(oc, oc) + r * r;
  if (disc < 0.0) {
    return MISS;
  }
  float t = -b - sqrt(disc);
  if (t < 0.0) {
    return MISS;
  }
  return vec4(t, normalize(oc + d * t));
}

float asciiGlyph(int idx) {
  if (idx <= 0) return 0.0;
  if (idx == 1) return 2.0;
  if (idx == 2) return 1040.0;
  if (idx == 3) return 448.0;
  if (idx == 4) return 1488.0;
  if (idx == 5) return 3640.0;
  if (idx == 6) return 21157.0;
  if (idx == 7) return 21973.0;
  if (idx == 8) return 24445.0;
  return 31719.0;
}

void main() {
  float px1;
  vec2 at = armFragPxP(px1);

  vec3 o = CAM_POS;
  vec3 camFwd = CAM_FWD;
  vec3 v = CENTRE - o;
  float zc = dot(v, camFwd);
  if (zc < 0.5) {
    fragColor = vec4(0.0);
    return;
  }
  float focal = CAM_FOCAL;
  vec2 s0 = floor(focal * vec2(dot(v, CAM_RIGHT), dot(v, CAM_UP)) / zc / px1 + 0.5) * px1;
  float planetParam = rvReadParam(22.0);
  float textRows = max(rvReadParam(23.0), 1.0);
  float big = planetParam * (0.82 + 0.35 * clamp(uHead[0].x - 1.0, 0.0, 0.8));
  float rs = focal * big / zc;
  vec2 cell = vec2(0.6, 1.0) * 2.0 * (focal * planetParam / zc) / textRows;
  vec2 rel = at - s0;
  float maxR = rs + cell.y * 2.0;
  if (dot(rel, rel) > maxR * maxR) {
    fragColor = vec4(0.0);
    return;
  }
  vec2 relCell = rel / cell;
  vec2 idx = floor(relCell);
  vec2 f = (relCell - idx - vec2(0.12, 0.1)) / vec2(0.76, 0.8);
  if (f.x < 0.0 || f.y < 0.0 || f.x >= 1.0 || f.y >= 1.0) {
    fragColor = vec4(0.0);
    return;
  }
  vec4 hit = sphereHit(o, viewRay(s0 + (idx + 0.5) * cell), CENTRE, big);
  if (hit.x > 1e8) {
    fragColor = vec4(0.0);
    return;
  }
  vec3 n = hit.yzw;
  vec3 lightDir = normalize(-CAM_RIGHT * 0.55 + CAM_UP * 0.6 - camFwd * 0.6);
  vec3 nr = turnVec(n, normalize(vec3(0.35, 1.0, 0.2)), -rvReadInput(15.0));
  vec3 w = abs(nr) / max(abs(nr.x) + abs(nr.y) + abs(nr.z), 1e-5);
  float marks = rv_noise(nr.yz * 2.2 + 1.3) * w.x
              + rv_noise(nr.zx * 2.2 + 4.1) * w.y
              + rv_noise(nr.xy * 2.2 + 7.7) * w.z;
  float lit = 0.24 + 0.76 * max(dot(n, lightDir), 0.0);
  float bright = clamp(lit * (0.75 + 0.6 * marks), 0.0, 0.999);
  float glyph = asciiGlyph(int(floor(bright * 10.0)));
  int gx = int(floor(f.x * 3.0));
  int gy = int(floor((1.0 - f.y) * 5.0));
  int bitIdx = 14 - (gy * 3 + gx);
  float bitVal = mod(floor((glyph + 0.1) / exp2(float(bitIdx))), 2.0);
  float on = step(0.5, bitVal);
  vec3 col = stPalette(0) * on * mix(0.55, 1.0, bright) * 0.5 * rvReadParam(7.0) * LIGHT_ENERGY;
  fragColor = vec4(col, 1.0);
}
