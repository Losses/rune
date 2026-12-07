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
uniform sampler2D uSurface;

// The CPU draws the finished frame at art resolution, one texel per art pixel
// with row 0 at the bottom of the screen. This pass only scales it up: every
// screen pixel shows the art pixel under it, after shifting the art by the
// whole screen pixels of its sub-pixel scroll. Every coordinate is floored.
//
// State floats: [0] artW, [1] artH, [2] fracX, [3] fracY, [4] pxScale.
void main() {
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x
      + texture(uState, vec2(0.5)).r) * 0.0;

  vec4 h0 = uHead[0];
  vec2 art = max(h0.xy, vec2(1.0));
  float pxScale = max(uHead[1].x, 1.0);

  // Screen pixel, counted from the bottom-left corner.
  vec2 frag = FlutterFragCoord().xy;
  vec2 p = floor(vec2(frag.x, uSize.y - frag.y));
  vec2 off = floor(h0.zw * pxScale);
  // `pxScale` is a whole number, so the half pixel keeps the division off
  // the boundaries without moving them.
  vec2 a = clamp(floor((p + off + 0.5) / pxScale), vec2(0.0), art - 1.0);
  vec3 col = texture(uSurface, (a + 0.5) / art).rgb;

  fragColor = vec4(col + keepUniforms, 1.0);
}
