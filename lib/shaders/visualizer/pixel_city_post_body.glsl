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
uniform sampler2D uBlur1;
uniform sampler2D uBlur2;
uniform sampler2D uGlow1;

const float EMISSIVE_START = 226.0;

float sampleIndex(vec2 artCoord, float artW, float artH, float texW, float texH, float palRows) {
  float ix = clamp(floor(artCoord.x), 0.0, artW - 1.0);
  float iy = clamp(floor(artCoord.y), 0.0, artH - 1.0);
  float tx = floor(ix / 3.0);
  float lane = ix - tx * 3.0;
  vec2 uv = vec2((tx + 0.5) / texW, (palRows + iy + 0.5) / texH);
  vec3 rgb = floor(texture(uSurface, uv).rgb * 255.0 + 0.5);
  if (lane < 0.5) return rgb.r;
  if (lane < 1.5) return rgb.g;
  return rgb.b;
}

vec3 lookupPalette(float idx, float texW, float texH) {
  float py = floor(idx / texW);
  float px = idx - py * texW;
  return texture(uSurface, vec2((px + 0.5) / texW, (py + 0.5) / texH)).rgb;
}

void main() {
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x
      + texture(uState, vec2(0.5)).r
      + texture(uBlur1, vec2(0.5)).r
      + texture(uBlur2, vec2(0.5)).r
      + texture(uGlow1, vec2(0.5)).r) * 0.0;

  vec4 h0 = uHead[0];
  vec4 h1 = uHead[1];
  vec4 h2 = uHead[2];
  float artW = max(h0.x, 1.0);
  float artH = max(h0.y, 1.0);
  float texW = max(h0.z, 1.0);
  float texH = max(h0.w, 1.0);
  float palRows = max(h1.x, 1.0);
  float fracX = h1.y;
  float fracY = h1.z;
  float pxScale = max(h1.w, 1.0);
  float night = sat(h2.x);
  float dusk = sat(h2.y);
  float dawn = sat(h2.z);

  vec2 frag = FlutterFragCoord().xy;
  vec2 uv = frag / max(uSize, vec2(1.0));
  vec2 p = vec2(frag.x, max(uSize.y - frag.y, 0.0));
  vec2 off = floor(vec2(fracX, fracY) * pxScale);
  vec2 artCoord = (p + off) / pxScale;

  float idx = sampleIndex(artCoord, artW, artH, texW, texH, palRows);
  vec3 col = lookupPalette(idx, texW, texH);

  // Subtle horizon haze toward the top of the screen, tinted by time of day.
  float topHaze = smoothstep(0.45, 0.0, uv.y) * (0.10 + 0.08 * dusk + 0.06 * dawn + 0.08 * night);
  vec3 hazeCol = vec3(0.76, 0.85, 0.94);
  hazeCol = mix(hazeCol, vec3(0.95, 0.56, 0.38), dusk);
  hazeCol = mix(hazeCol, vec3(0.94, 0.68, 0.72), dawn);
  hazeCol = mix(hazeCol, vec3(0.11, 0.14, 0.26), night);
  if (idx < EMISSIVE_START) {
    col = mix(col, hazeCol, topHaze);
  }

#ifndef RV_LITE
  // 1:1 miniature tilt-shift depth of field from `post` (lines 7416-7430):
  // sample unshifted art-space blur/glow buffers at the shifted bilinear art UV
  // so blurred edges scroll in lockstep with the sharp center (zero sub-pixel jitter).
  vec2 blurUv = clamp(
    vec2(artCoord.x / artW, 1.0 - artCoord.y / artH),
    vec2(0.001),
    vec2(0.999)
  );
  vec3 b1 = texture(uBlur1, blurUv).rgb;
  vec3 b2 = texture(uBlur2, blurUv).rgb;
  float t = smoothstep(0.12, 0.47, abs(uv.y - 0.48));
  col = t < 0.5 ? mix(col, b1, t * 2.0) : mix(b1, b2, t * 2.0 - 1.0);

  // Soft glow round lit windows, neon and lamps.
  vec3 g1 = texture(uGlow1, blurUv).rgb;
  col += g1 * 1.15 * (0.35 + 0.65 * night);

  // Miniature look: a little more colour and contrast + vignette.
  float lum = dot(col, vec3(0.299, 0.587, 0.114));
  col = sat3(mix(vec3(lum), col, 1.12) * 1.03 - 0.015);
  vec2 v = uv - vec2(0.5);
  col *= 1.0 - 0.30 * dot(v, v) * (1.0 + 0.4 * night);
#endif

  fragColor = vec4(sat3(col + keepUniforms), 1.0);
}
