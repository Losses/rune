#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude_vert.glsl"

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_uniforms.glsl"
#include "vert_common.glsl"

layout(location = 0) in vec2 aQuadPos;
// (n, s, wall_x, hb)
layout(location = 1) in vec4 aInst0;
// (span.x, span.y, kind, sg.x)
layout(location = 2) in vec4 aInst1;
// (shop_col.rgb, sg.z)
layout(location = 3) in vec4 aInst2;
// (sign_col.rgb, sg.w) — sign_col is zeroed when sg.y <= 0.0
layout(location = 4) in vec4 aInst3;

out vec3 vWorldPos;
flat out vec4 vInfo;
flat out vec3 vSpanKind;
flat out vec3 vShopLight;
flat out vec3 vSignLight;
flat out vec3 vSignSpan;

void main() {
  float n = aInst0.x;
  float s = aInst0.y;
  float wallX = aInst0.z;
  float hb = aInst0.w;
  // s > 0: normal (-1, 0, 0), u along +Z, y along +Y -> (+Z) x (+Y) = (-1, 0, 0) CCW.
  // s < 0: normal (+1, 0, 0), u along -Z, y along +Y -> (-Z) x (+Y) = (+1, 0, 0) CCW.
  float u = (s > 0.0) ? (aQuadPos.x * UNIT) : ((1.0 - aQuadPos.x) * UNIT);
  float y = (aQuadPos.y > 0.5) ? hb : 3.1;
  vec3 worldPos = vec3(s * wallX, y, n * UNIT + u);
  float bright = rvReadInput(16.0) * (1.0 + rvReadInput(17.0));
  vWorldPos = worldPos;
  vInfo = aInst0;
  vSpanKind = aInst1.xyz;
  vShopLight = aInst2.rgb * (0.8 * bright);
  vSignLight = aInst3.rgb * (0.85 * bright);
  vSignSpan = vec3(aInst1.w, aInst2.w, aInst3.w);
  gl_Position = nsProjectWorld(worldPos);
}
