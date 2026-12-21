#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

uniform vec4 uShadowRowX;
uniform vec4 uShadowRowY;
uniform vec4 uShadowRowZ;
uniform vec4 uShadowSunSign; // (sign(sun.x), sign(sun.y), sign(sun.z), 0.0)

layout(location = 0) in vec3 aLocalPos;
layout(location = 1) in vec3 aLocalNormal;
layout(location = 2) in vec4 aCenterHalfY;   // (centre.xyz, halfSz.y)
layout(location = 3) in vec4 aHalfXzWhole;   // (halfSz.x, halfSz.z, wholeC.x, wholeC.z)

void main() {
  float s = dot(aLocalNormal, uShadowSunSign.xyz);
  vec3 flipAxis = (aLocalNormal.y > 0.5) ? vec3(1.0, s, s) : vec3(s, 1.0, s);
  vec3 halfSz = vec3(aHalfXzWhole.x, aCenterHalfY.w, aHalfXzWhole.y);
  vec4 wp = vec4(aCenterHalfY.xyz + (aLocalPos * flipAxis) * halfSz, 1.0);
  gl_Position = vec4(dot(wp, uShadowRowX), dot(wp, uShadowRowY), dot(wp, uShadowRowZ), 1.0);
}
