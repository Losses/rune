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
//
// Lyrics of City Craft lie above the art in the same texture, one tile a line, as premultiplied
// colour in the pixels of their font: [7] tiles, [8] texture width, [9] height, [10] texels per
// font pixel, [11] font pixels of margin, then twelve floats a tile (`attach` in the scene's
// lyrics.rs): [0..1] where it is in the art, [2..3] its size in texels, [4..7] font pixels per art
// pixel (two rows of a matrix), [8] its first row in the texture.
vec4 lyricTile(vec2 art, vec4 place, vec4 into, float row) {
  vec2 q = art - place.xy;
  vec2 font = vec2(dot(into.xy, q), dot(into.zw, q));
  vec2 t = floor((font + uHead[2].w) * uHead[2].z);
  if (t.x < 0.0 || t.y < 0.0 || t.x >= place.z || t.y >= place.w) return vec4(0.0);
  return texture(uSurface, (vec2(t.x, row + t.y) + 0.5) / uHead[2].xy);
}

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
  float tiles = h1.w;
  vec2 sheet = tiles > 0.5 ? uHead[2].xy : art;
  vec3 col = texture(uSurface, (a + 0.5) / sheet).rgb;
  for (int i = 0; i < 4; i++) {
    if (float(i) + 0.5 > tiles) break;
    vec4 place = uHead[3 + 3 * i];
    vec4 into = uHead[4 + 3 * i];
    float row = uHead[5 + 3 * i].x;
    // Four points of the pixel, as a font pixel is seldom a whole number of screen pixels.
    vec2 at = p + off;
    vec4 lyric = 0.25 * (lyricTile((at + vec2(0.25, 0.25)) / pxScale, place, into, row)
        + lyricTile((at + vec2(0.75, 0.25)) / pxScale, place, into, row)
        + lyricTile((at + vec2(0.25, 0.75)) / pxScale, place, into, row)
        + lyricTile((at + vec2(0.75, 0.75)) / pxScale, place, into, row));
    col = col * (1.0 - lyric.a) + lyric.rgb;
  }

  fragColor = vec4(col + keepUniforms, 1.0);
}
