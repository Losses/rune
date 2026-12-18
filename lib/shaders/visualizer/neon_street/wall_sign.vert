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
// (s, wall_x, z0, z1)
layout(location = 1) in vec4 aInst0;
// (y0, y1, sign_kind, param0)
//   sign_kind 0 = nsPanel (param0 = n)
//   sign_kind 1 = vStack  (param0 = st.x)
//   sign_kind 2 = vBigBox boxed (param0 = bx.x)
//   sign_kind 3 = vBigBox circle/diamond (param0 = bx.x)
layout(location = 2) in vec4 aInst1;
// (span.x, span.y, param1, param2)
//   sign_kind 0 = nsPanel (param1 = fl, param2 = 0.0)
//   sign_kind 1 = vStack  (param1 = st.y, param2 = 0.0)
//   sign_kind 2/3 = vBigBox (param1 = bx.z, param2 = bx.w)
layout(location = 3) in vec4 aInst2;

out vec3 vWorldPos;
flat out vec4 vInfo0;
flat out vec4 vInfo1;
flat out vec4 vInfo2;

void main() {
  float s = aInst0.x;
  float wallX = aInst0.y;
  float z0 = aInst0.z;
  float z1 = aInst0.w;
  float y0 = aInst1.x;
  float y1 = aInst1.y;
  // s > 0: normal (-1, 0, 0), u along +Z, y along +Y -> (+Z) x (+Y) = (-1, 0, 0) CCW.
  // s < 0: normal (+1, 0, 0), u along -Z, y along +Y -> (-Z) x (+Y) = (+1, 0, 0) CCW.
  float z = (s > 0.0) ? mix(z0, z1, aQuadPos.x) : mix(z1, z0, aQuadPos.x);
  float y = mix(y0, y1, aQuadPos.y);
  vec3 worldPos = vec3(s * wallX, y, z);
  vWorldPos = worldPos;
  vInfo0 = aInst0;
  vInfo1 = aInst1;
  vInfo2 = aInst2;
  vec4 clip = nsProjectWorld(worldPos);
  // Tiny depth bias (~16 ULPs of 24-bit depth) so coplanar wall signs always
  // pass GL_LEQUAL against facade_upper without z-fighting or poking through
  // 3D front sign casings / projecting signs.
  clip.z -= 2e-6 * clip.w;
  gl_Position = clip;
}
