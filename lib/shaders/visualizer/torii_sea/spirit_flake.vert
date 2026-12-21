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

layout(location = 0) in vec2 aCorner;
layout(location = 1) in vec4 aFlakePos; // (f.x, f.y, f.z, f.w)
layout(location = 2) in vec4 aFlakeN;   // (fl.x, fl.y, fl.z, fl.w)
layout(location = 3) in vec4 aMeta;     // (present, 0, 0, 0)

flat out vec4 vFlakePos;
flat out vec4 vFlakeN;
flat out float vPresent;

void main() {
  float pix = 1.0 / max(uSize.y, 1.0);
  float r = aFlakeN.w * 1.25 + pix;
  vec2 cornerPx = aFlakePos.xy + aCorner * r;

  vFlakePos = aFlakePos;
  vFlakeN = aFlakeN;
  vPresent = aMeta.x;
  gl_Position = tsProjectScreenPoint(cornerPx, max(aFlakePos.z, 0.1));
}
