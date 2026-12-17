#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

layout(location = 0) in vec3 aLocalPos;
layout(location = 1) in vec3 aLocalNormal;
layout(location = 2) in vec4 aCenterHalfY;   // (centre.xyz, halfSz.y)
layout(location = 3) in vec4 aHalfXzWhole;   // (halfSz.x, halfSz.z, wholeC.x, wholeC.z)
layout(location = 4) in vec4 aWholeHUv;      // (wholeH.x, wholeH.z, uvOff.x, uvOff.y)
layout(location = 5) in vec4 aAlbedoGirth;   // (albedoBase.rgb, invGirth11)

out vec3 vWorldPos;
flat out vec3 vNormal;
flat out vec3 vWholeC;
flat out vec3 vWholeH;
flat out vec2 vUvOff;
flat out vec4 vAlbedoGirth;

void main() {
  vec3 camPos = grCamPos();
  vec3 centre = aCenterHalfY.xyz;
  vec3 fSign = vec3(
    (camPos.x >= centre.x) ? 1.0 : -1.0,
    (camPos.y >= centre.y) ? 1.0 : -1.0,
    (camPos.z >= centre.z) ? 1.0 : -1.0
  );
  float s = dot(aLocalNormal, fSign);
  vec3 flipAxis = (aLocalNormal.y > 0.5) ? vec3(1.0, s, s) : vec3(s, 1.0, s);
  vec3 halfSz = vec3(aHalfXzWhole.x, aCenterHalfY.w, aHalfXzWhole.y);
  vec3 worldPos = centre + (aLocalPos * flipAxis) * halfSz;
  vWorldPos = worldPos;
  vNormal = aLocalNormal * s;
  vWholeC = vec3(aHalfXzWhole.z, centre.y, aHalfXzWhole.w);
  vWholeH = vec3(aWholeHUv.x, aCenterHalfY.w, aWholeHUv.y);
  vUvOff = aWholeHUv.zw;
  vAlbedoGirth = aAlbedoGirth;
  gl_Position = grProjectWorld(worldPos);
}
