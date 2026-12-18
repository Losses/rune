#define RV_NO_STATE 1
#define TS_MARKS_ONLY 1
#include "../prelude_min.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_uniforms.glsl"
#include "../state_finish.glsl"
#include "light_common.glsl"

flat in vec4 vTriAB;
flat in vec4 vTriCZ;
flat in vec4 vAgeZ;
flat in vec4 vNormalPresent;
flat in vec4 vLive;

vec4 triCover(vec2 p, vec2 a, vec2 b, vec2 c, float pix) {
  float area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
  if (abs(area) < 1e-9) {
    return vec4(0.0);
  }
  float w0 = ((b.x - p.x) * (c.y - p.y) - (b.y - p.y) * (c.x - p.x)) / area;
  float w1 = ((c.x - p.x) * (a.y - p.y) - (c.y - p.y) * (a.x - p.x)) / area;
  float w2 = 1.0 - w0 - w1;
  float d0 = w0 * abs(area) / max(length(c - b), 1e-6);
  float d1 = w1 * abs(area) / max(length(a - c), 1e-6);
  float d2 = w2 * abs(area) / max(length(b - a), 1e-6);
  float edge = min(d0, min(d1, d2)) / pix;
  return vec4(sat(edge + 0.5), w0, w1, w2);
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uvInit = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uvInit.x - 0.5, 0.5 - uvInit.y) * vec2(uSize.x * invSize.y, 1.0);
  float pix = invSize.y;

  vec4 cov = triCover(pxP, vTriAB.xy, vTriAB.zw, vTriCZ.xy, pix);
  if (cov.x <= 0.0) {
    discard;
  }
  float invDepth = cov.y / max(vTriCZ.z, 1e-4) + cov.z / max(vTriCZ.w, 1e-4) + cov.w / max(vAgeZ.x, 1e-4);
  float depth = 1.0 / max(invDepth, 1e-6);
  if (depth < 0.3) {
    discard;
  }

  vec3 d = tsViewDir(pxP);
  float age = cov.y * vAgeZ.y + cov.z * vAgeZ.z + cov.w * vAgeZ.w;
  float glowK = rvReadParam(35.0) * mix(1.0, 2.2, LIGHT_NIGHT);
  vec3 spCol = spiritColour();
  vec3 glow = spCol * glowK * (0.35 + 0.65 * pow(max(1.0 - age, 0.0), rvReadParam(34.0) * 3.0)) * (0.7 + 0.3 * vLive.x);
  vec3 col = paperLit(vNormalPresent.xyz, d, glow);
  float alpha = cov.x * vNormalPresent.w * smoothstep(1.5, 3.0, depth);

  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  vec4 outCol = rvFinishScene(col + keepUniforms, uvInit);
  fragColor = vec4(outCol.rgb, alpha);
}
