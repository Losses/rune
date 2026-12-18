#version 460 core
#define RV_NO_STATE 1
#include "../prelude_min.glsl"

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_uniforms.glsl"
uniform sampler2D uPrevScopeBuf;

out vec4 fragColor;

void main() {
  vec2 uv = FlutterFragCoord().xy / uSize;
  float before = textureLod(uPrevScopeBuf, uv, 0.0).r;
  float decay = exp(-uTimeInfo.y / max(rvReadParam(14.0), 0.01));
  fragColor = vec4(sat(before * decay), 0.0, 0.0, 1.0);
}
