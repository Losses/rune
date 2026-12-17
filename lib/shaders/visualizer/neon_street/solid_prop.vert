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

layout(location = 0) in vec3 aLocalPos;
layout(location = 1) in vec3 aLocalNorm;
// (origin.xyz, kind)
layout(location = 2) in vec4 aOriginKind;
// (ex.xyz, p0)
layout(location = 3) in vec4 aExParam0;
// (ey.xyz, p1)
layout(location = 4) in vec4 aEyParam1;
// (ez.xyz, p2)
layout(location = 5) in vec4 aEzParam2;

out vec3 vWorldPos;
flat out vec3 vLocalNorm;
// (kind, p0, p1, p2)
flat out vec4 vMeta;

void main() {
  vec3 worldPos = aOriginKind.xyz
    + aLocalPos.x * aExParam0.xyz
    + aLocalPos.y * aEyParam1.xyz
    + aLocalPos.z * aEzParam2.xyz;
  vWorldPos = worldPos;
  vLocalNorm = aLocalNorm;
  vMeta = vec4(aOriginKind.w, aExParam0.w, aEyParam1.w, aEzParam2.w);
  gl_Position = nsProjectWorld(worldPos);
}
