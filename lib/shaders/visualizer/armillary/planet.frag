#version 460 core
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

void main() {
  float keepUniforms = (uSize.x + uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = vec4(stPalette(5) + keepUniforms, 1.0);
}
