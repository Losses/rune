#define RV_NO_STATE 1
#include "../prelude.glsl"

#ifdef RV_T0
#define ET_LITE 1
#endif
#ifdef RV_T1
#define ET_LITE 1
#endif

layout(location = 0) out vec4 outRest;
layout(location = 1) out vec4 outEmoji;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
uniform sampler2D uEmoji;
#ifndef RV_T0
uniform sampler2D uEmojiSdf;
#endif
#include "../state_helpers.glsl"
#include "rast_common.glsl"

in vec2 vQ;
flat in vec4 vTexA;
flat in vec4 vTexB;
flat in vec4 vShade;
flat in vec4 vTheme;
flat in vec4 vMisc;

// The atlas is straight alpha with bled colour: never divide rgb by a. Every read names its level.
vec4 etEmojiTap(vec2 q, float lod, float inset) {
  vec2 uv = clamp(vec2(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5), vec2(inset), vec2(1.0 - inset));
  return textureLod(uEmoji, vTexA.xy + uv * 0.125, lod);
}

// Cubic fit of the sRGB decode (3 MADs a channel), for the lite tiers and the blur taps.
vec3 etSrgbToLinearFast(vec3 c) {
  return c * (c * (c * 0.305306011 + 0.682171111) + 0.012522878);
}

#ifndef ET_LITE
// Depth of field: centre plus 8 taps on two rings (r, 0.56 r) rotated 45 degrees apart,
// coverage weighted so the bled colour of transparent texels never tints the blur.
vec4 etEmojiDof(vec2 q) {
  float r = vTexB.z;
  mat2 rot45 = mat2(0.70710678, 0.70710678, -0.70710678, 0.70710678);
  vec2 v = vec2(0.93937271, 0.34289781);
  vec4 t0 = etEmojiTap(q, vTexB.x, vTexB.y);
  vec3 col = 0.2 * t0.a * etSrgbToLinearFast(t0.rgb);
  float aSum = 0.2 * t0.a;
  bool outer = true;
  for (int n = 0; n < 8; n++) {
    vec4 t = etEmojiTap(q + v * (outer ? r : 0.56 * r), vTexB.x, vTexB.y);
    col += 0.1 * t.a * etSrgbToLinearFast(t.rgb);
    aSum += 0.1 * t.a;
    v = rot45 * v;
    outer = !outer;
  }
  return vec4((aSum > 1e-4) ? col / aSum : vec3(0.0), aSum);
}
#endif

void main() {
  vec2 q = vQ;
#ifdef ET_LITE
  vec4 tex = etEmojiTap(q, vTexA.z, vTexA.w);
  vec3 albedo = etSrgbToLinearFast(tex.rgb);
  float sharp = vTexB.w;
#else
  vec4 tex;
  vec3 albedo;
  float sharp;
  if (vTexB.z > 0.0) {
    tex = etEmojiDof(q);
    albedo = tex.rgb;
    sharp = 1.0;
  } else {
    tex = etEmojiTap(q, vTexA.z, vTexA.w);
    albedo = rv_srgb_to_linear(tex.rgb);
    sharp = vTexB.w;
  }
#endif
  float a = sat((tex.a - 0.5) * sharp + 0.5);
  float k = a * vMisc.x;
  if (k < 0.004) {
    discard;
  }
  vec3 lit = albedo * vShade.w;
#ifdef RV_T0
  // No SDF on T0: a constant bounce at the dome's mean height (1 - 0.55 * 0.73).
  lit += vTheme.rgb * (vTheme.w * 0.6);
#else
  vec2 suv = clamp(vec2(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5), vec2(0.016), vec2(0.984));
  vec4 s = textureLod(uEmojiSdf, vTexA.xy + suv * 0.125, 0.0);
  vec2 rimN = s.rg * 2.0 - 1.0;
  float band = smoothstep(0.500, 0.531, s.b) * (1.0 - smoothstep(0.555, 0.690, s.b));
  float facing = 0.25 + 0.75 * max(dot(rimN, vShade.xy), 0.0);
  lit += vTheme.rgb * (band * facing * vShade.z + vTheme.w * (1.0 - 0.55 * s.a));
#ifndef ET_LITE
  vec3 domeL = normalize(vec3(-0.35 * vMisc.z, 0.55, 0.75));
  float x = max(dot(normalize(vec3(rimN * 0.55, 1.0)), domeL), 0.0);
  float x2 = x * x;
  float x4 = x2 * x2;
  float x8 = x4 * x4;
  float x16 = x8 * x8;
  lit += vec3(x16 * x2 * vMisc.y);
#endif
#endif
  outRest = vec4(0.0, 0.0, 0.0, k);
  outEmoji = vec4(lit, k);
}
