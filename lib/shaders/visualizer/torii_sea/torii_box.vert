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

layout(location = 0) in vec3 aPos;
layout(location = 1) in vec3 aNormal;
layout(location = 2) in vec4 aRow0;
layout(location = 3) in vec4 aRow1;
layout(location = 4) in vec4 aRow2;
layout(location = 5) in vec4 aGateMeta; // (slot, part, kind, broken)
layout(location = 6) in vec4 aGateBase; // (g_base, unscaled_size, cap_enabled, g_size)
layout(location = 7) in vec4 aCapRow;   // (R0y*hs.x, R1y*hs.y, R2y*hs.z, c_gate.y)

out vec3 vWorldPos;
flat out vec3 vWorldN;
flat out vec4 vGateMeta;
flat out vec4 vGateBase;
out vec2 vCapTest; // (local_n_y, local_p_y)

void main() {
  vec3 worldPos = vec3(
    dot(aRow0.xyz, aPos) + aRow0.w,
    dot(aRow1.xyz, aPos) + aRow1.w,
    dot(aRow2.xyz, aPos) + aRow2.w
  );

  vec3 col0 = vec3(aRow0.x, aRow1.x, aRow2.x);
  vec3 col1 = vec3(aRow0.y, aRow1.y, aRow2.y);
  vec3 col2 = vec3(aRow0.z, aRow1.z, aRow2.z);
  float len0 = max(length(col0), 1e-6);
  float len1 = max(length(col1), 1e-6);
  float len2 = max(length(col2), 1e-6);

  vec3 worldN = normalize(
    (col0 / len0) * aNormal.x +
    (col1 / len1) * aNormal.y +
    (col2 / len2) * aNormal.z
  );

  float gSize = max(aGateBase.w, 1e-4);
  float localNY = dot(aNormal, aCapRow.xyz * (gSize / vec3(len0, len1, len2)));
  float localPY = dot(aPos, aCapRow.xyz) + aCapRow.w;

  vWorldPos = worldPos;
  vWorldN = worldN;
  vGateMeta = aGateMeta;
  vGateBase = aGateBase;
  vCapTest = vec2(localNY, localPY);
  gl_Position = tsProjectWorld(worldPos);
}
