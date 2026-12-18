#version 460 core
#define RV_NO_STATE 1
#define RV_VERTEX_SHADER 1
#include "../prelude_vert.glsl"

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_uniforms.glsl"
#include "vert_common.glsl"

layout(location = 0) in vec2 aVertId;
layout(location = 1) in vec4 aCellXZ; // (x00, z00, facetSize, 0)
layout(location = 2) in vec4 aCellH;  // (h00, h10, h01, h11)

out vec3 vWorldPos;
flat out vec3 vFacN;

void main() {
  int id = int(aVertId.x + 0.5);
  float s = aCellXZ.z;
  float e01x = 0.5 * s;
  float e01z = s * 0.8660254;
  vec3 c00 = vec3(aCellXZ.x, aCellH.x, aCellXZ.y);
  vec3 c10 = vec3(aCellXZ.x + s, aCellH.y, aCellXZ.y);
  vec3 c01 = vec3(aCellXZ.x + e01x, aCellH.z, aCellXZ.y + e01z);
  vec3 c11 = vec3(aCellXZ.x + s + e01x, aCellH.w, aCellXZ.y + e01z);

  vec3 worldPos;
  vec3 facN;
  if (id < 3) {
    // Triangle 0: (c00, c01, c10) — CCW in NDC (+Y upward normal)
    worldPos = (id == 0) ? c00 : ((id == 1) ? c01 : c10);
    facN = normalize(cross(c01 - c00, c10 - c00));
  } else {
    // Triangle 1: (c11, c10, c01) — CCW in NDC (+Y upward normal)
    worldPos = (id == 3) ? c11 : ((id == 4) ? c10 : c01);
    facN = normalize(cross(c10 - c11, c01 - c11));
  }
  if (facN.y < 0.0) {
    facN = -facN;
  }

  vWorldPos = worldPos;
  vFacN = facN;
  gl_Position = tsProjectWorld(worldPos);
}
