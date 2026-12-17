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

flat in vec4 vFlakePos;
flat in vec4 vFlakeN;
flat in float vPresent;

float sdTri(vec2 p0, float r) {
  float k = sqrt(3.0);
  vec2 p = vec2(abs(p0.x) - r, p0.y + r / k);
  if (p.x + k * p.y > 0.0) {
    p = vec2(p.x - k * p.y, -k * p.x - p.y) * 0.5;
  }
  p.x -= clamp(p.x, -2.0 * r, 0.0);
  return -length(p) * sign(p.y);
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uvInit = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uvInit.x - 0.5, 0.5 - uvInit.y) * vec2(uSize.x * invSize.y, 1.0);
  float pix = invSize.y;

  vec2 rel = pxP - vFlakePos.xy;
  if (dot(rel, rel) > vFlakeN.w * vFlakeN.w * 1.5) {
    discard;
  }
  vec3 d = tsViewDir(pxP);
  vec2 q = rv_rotate(rel, -vFlakePos.w) / vec2(1.0, max(abs(dot(vFlakeN.xyz, d)), 0.15));
  float dist = sdTri(q, vFlakeN.w * 0.5);
  float cov = sat(-dist / pix + 0.5);
  if (cov <= 0.0) {
    discard;
  }

  vec3 n = (dot(vFlakeN.xyz, d) > 0.0) ? -vFlakeN.xyz : vFlakeN.xyz;
  float glowK = rvReadParam(35.0) * mix(1.0, 2.2, LIGHT_NIGHT);
  vec3 spCol = spiritColour();
  vec3 col = paperLit(n, d, spCol * glowK * 0.3);
  float sp = max(dot(reflect(d, n), LIGHT_SUN), 0.0);
  float sp2 = sp * sp;
  float sp3 = sp2 * sp;
  float sp6 = sp3 * sp3;
  float sp12 = sp6 * sp6;
  float sp15 = sp12 * sp3;
  float sp30 = sp15 * sp15;
  float sp60 = sp30 * sp30;
  col += LIGHT_SUN_COLOUR * sp60 * 2.0;

  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  vec4 outCol = rvFinishScene(col + keepUniforms, uvInit);
  fragColor = vec4(outCol.rgb, cov * vPresent);
}
