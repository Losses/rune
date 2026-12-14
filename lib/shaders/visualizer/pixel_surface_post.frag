#version 460 core
#include "prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

// No state texture: this pass reads only uHead and the CPU surface, so
// PixelSurfaceRenderer uploads no uState texture for it.
#define RV_NO_STATE 1
#include "state_helpers.glsl"
uniform sampler2D uSurface;

// The CPU draws the finished frame at art resolution, one texel per art pixel
// with row 0 at the bottom of the screen. This pass only scales it up: every
// screen pixel shows the art pixel under it, after shifting the art by the
// whole screen pixels of its sub-pixel scroll. Every coordinate is floored.
//
// State floats: [0] artW, [1] artH, [2] fracX, [3] fracY, [4] pxScale,
// [5] screenW, [6] screenH (the physical canvas this art was drawn for).
void main() {
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x
      + uFrame[0].x) * 0.0;

  vec4 h0 = uHead[0];
  vec4 h1 = uHead[1];
  vec2 art = max(h0.xy, vec2(1.0));
  float pxScale = max(h1.x, 1.0);

  // This pass runs at the current physical canvas (uSize). While the window is
  // being dragged, uSize is already the new size but the art and its head are
  // still the old frame's (Rust answers a frame or two later). Stretch that
  // stale frame over the whole canvas for those 1-2 frames: centering it would
  // leave margins that clamp fills with smeared edge-pixel stripes. When the
  // matching frame lands, target == uSize and the mapping below is the exact
  // whole-pixel one again, with no fractional scale and no pixel crawl.
  vec2 target = h1.yz;
  if (target.x < 1.0 || target.y < 1.0) target = uSize;

  // Screen pixel, counted from the bottom-left corner.
  vec2 frag = FlutterFragCoord().xy;
  vec2 p = floor(vec2(frag.x, uSize.y - frag.y));
  if (target != uSize) {
    p = floor(p * (target / uSize));
  }
  vec2 off = floor(h0.zw * pxScale);
  // `pxScale` is a whole number, so the half pixel keeps the division off
  // the boundaries without moving them.
  vec2 a = clamp(floor((p + off + 0.5) / pxScale), vec2(0.0), art - 1.0);
  // Use simple 2-arg `texture()` because Flutter's SkSL runtime stage rejects
  // `textureLod()` ("Only simple shader sampling is supported").
  vec3 col = texture(uSurface, (a + 0.5) / art).rgb;

  fragColor = vec4(col + keepUniforms, 1.0);
}
