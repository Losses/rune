#version 460 core
#include "prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

uniform sampler2D uState;
#include "state_helpers.glsl"
uniform sampler2D uBlur1;

void main() {
  float keep = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x + texture(uState, vec2(0.5)).r) * 0.0;
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  vec2 o = vec2(1.5) / max(uSize * 2.0, vec2(1.0));

  vec3 c = texture(uBlur1, uv).rgb * 4.0;
  c += texture(uBlur1, uv + vec2(o.x, 0.0)).rgb * 2.0;
  c += texture(uBlur1, uv - vec2(o.x, 0.0)).rgb * 2.0;
  c += texture(uBlur1, uv + vec2(0.0, o.y)).rgb * 2.0;
  c += texture(uBlur1, uv - vec2(0.0, o.y)).rgb * 2.0;
  c += texture(uBlur1, uv + o).rgb;
  c += texture(uBlur1, uv - o).rgb;
  c += texture(uBlur1, uv + vec2(o.x, -o.y)).rgb;
  c += texture(uBlur1, uv + vec2(-o.x, o.y)).rgb;

  fragColor = vec4(sat3(c / 16.0 + keep), 1.0);
}
