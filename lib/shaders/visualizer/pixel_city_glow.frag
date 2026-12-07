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

const float EMISSIVE_START = 226.0;

vec3 sampleEmissive(vec2 artCoord, float artW, float artH, float texW, float texH, float palRows) {
  float ix = clamp(floor(artCoord.x), 0.0, artW - 1.0);
  float iy = clamp(floor(artCoord.y), 0.0, artH - 1.0);
  float tx = floor(ix / 3.0);
  float lane = ix - tx * 3.0;
  vec2 uv = vec2((tx + 0.5) / texW, (palRows + iy + 0.5) / texH);
  vec3 rgb = floor(texture(uSurface, uv).rgb * 255.0 + 0.5);
  float idx = lane < 0.5 ? rgb.r : (lane < 1.5 ? rgb.g : rgb.b);
  if (idx < EMISSIVE_START) return vec3(0.0);
  float py = floor(idx / texW);
  float px = idx - py * texW;
  return texture(uSurface, vec2((px + 0.5) / texW, (py + 0.5) / texH)).rgb;
}

void main() {
  float keep = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x + texture(uState, vec2(0.5)).r) * 0.0;
  vec4 h0 = uHead[0];
  vec4 h1 = uHead[1];
  float artW = max(h0.x, 1.0);
  float artH = max(h0.y, 1.0);
  float texW = max(h0.z, 1.0);
  float texH = max(h0.w, 1.0);
  float palRows = max(h1.x, 1.0);

  // Blur emissive pixels in unshifted art-pixel space; `post` samples with
  // shifted bilinear UV so glow scrolls smoothly in lockstep with the art.
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  vec2 ac = vec2(uv.x * artW, (1.0 - uv.y) * artH);

  // 9-tap tent blur over emissive pixels (lit windows, neon signs, street lamps).
  vec2 o = vec2(2.5, 2.5);
  vec3 g = sampleEmissive(ac, artW, artH, texW, texH, palRows) * 4.0;
  g += sampleEmissive(ac + vec2(o.x, 0.0), artW, artH, texW, texH, palRows) * 2.0;
  g += sampleEmissive(ac - vec2(o.x, 0.0), artW, artH, texW, texH, palRows) * 2.0;
  g += sampleEmissive(ac + vec2(0.0, o.y), artW, artH, texW, texH, palRows) * 2.0;
  g += sampleEmissive(ac - vec2(0.0, o.y), artW, artH, texW, texH, palRows) * 2.0;
  g += sampleEmissive(ac + o, artW, artH, texW, texH, palRows);
  g += sampleEmissive(ac - o, artW, artH, texW, texH, palRows);
  g += sampleEmissive(ac + vec2(o.x, -o.y), artW, artH, texW, texH, palRows);
  g += sampleEmissive(ac + vec2(-o.x, o.y), artW, artH, texW, texH, palRows);

  fragColor = vec4(sat3(g / 16.0 + keep), 1.0);
}
