#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;
#ifndef RV_T0
layout(location = 1) out vec4 fragDepth;
#endif

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
uniform sampler2D uState;
uniform sampler2D uGlyphs;
uniform sampler2D uGlyphsA;
#include "../state_helpers.glsl"
#include "rast_common.glsl"
#include "glyphs.glsl"

in vec3 vWorldPos;
flat in vec4 vInfo;
flat in float vKind;
flat in vec3 vShopLight;
flat in vec3 vSignLight;
flat in vec3 vSignSpan;

vec3 nsShopFascia(float n, float s, float kind, float along, float y, vec3 shop, vec3 light, float aa, float stDistrict, float stDark) {
  vec2 id = vec2(n, s);
  vec3 wall = nsAlbedoOf(id) * light;
  float glow = nsGlowNow();
  vec3 neon = nsNeon(nsH21(id + 4.7), stDistrict);
  float lit = nsSignLit(id, stDark);
  float t = (y - 2.45) / 0.65;
  float fx = along - 0.15;
  float fy = 3.05 - y;

  float w;
  float face;
  float wordY;
  float wordH;
  if (kind == GAMES) {
    w = 10.0;
    face = FACE_DELA;
    wordY = fy - 0.12;
    wordH = 0.32;
  } else if (kind == DRUGSTORE) {
    w = 5.0;
    face = FACE_DELA;
    wordY = fy - 0.03;
    wordH = 0.5;
  } else {
    wordY = fy - 0.055;
    wordH = 0.44;
    if (kind == IZAKAYA) {
      int wi = int(floor(nsRewritten(floor(nsH21(id + 3.3) * 3.99), 4.0, id) + 0.5));
      w = nsIzakayaWord(wi);
      face = FACE_ANTIQUE;
    } else if (kind == CAFE) {
      w = (nsRewritten((nsH21(id + 3.3) < 0.5) ? 1.0 : 0.0, 2.0, id) > 0.5) ? 20.0 : 6.0;
      face = FACE_MAGIC;
    } else {
      w = 24.0;
      face = nsFaceOf(id);
    }
  }
  float ink = nsHorizontalWord(face, w, fx, wordY, UNIT - 0.3, wordH, aa, 0.0);
  if (kind == GAMES) {
    float k = floor(along / 0.15);
    vec2 f = vec2(fract(along / 0.15) - 0.5, (fract(t * 2.0) - 0.5) * 2.0);
    float on = step(0.6, fract((k + floor(uTimeInfo.z * 10.0)) / 3.0));
    float bulb = smoothstep(0.35, 0.15, length(f)) * (1.0 - rv_band(t, 0.2, 0.8, 0.0));
    return neon * 0.2 * glow + vec3(3.0, 2.6, 1.8) * bulb * (0.15 + 0.85 * on) * glow + vec3(1.6) * ink * glow;
  }
  if (kind == DRUGSTORE) {
    return mix(vec3(1.0, 0.8, 0.05), vec3(0.9, 0.05, 0.04), ink) * glow;
  }
  float edge = min(min(fx, (UNIT - 0.3) - fx), min(fy, 0.55 - fy));
  if (kind == BAR) {
    float boardGlow = glow * (0.75 + 0.4 * nsH21(id + 2.8)) * nsFlicker(id);
    vec3 board = mix(vec3(0.015) + neon * 2.6 * boardGlow * ink, vec3(0.04), smoothstep(0.03 + aa, 0.03, edge));
    return wall * 0.5 + board * lit;
  }
  vec3 boardLight = (kind == IZAKAYA)
    ? (light + shop * 0.08 * exp(-abs(along - 0.5 * UNIT)))
    : (light + shop * 0.05);
  vec3 wood = vec3(0.22, 0.11, 0.05) * (boardLight * 3.0 + vec3(0.01));
  vec3 board = mix(wood, vec3(1.2, 1.1, 0.95) * (0.4 + boardLight * 6.0), ink);
  return mix(board, vec3(0.04), smoothstep(0.03 + aa, 0.03, edge));
}

void main() {
  float n = vInfo.x;
  float s = vInfo.y;

  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  vec3 dn = rel / max(dist, 1e-5);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;
  float aa = dist * pix / max(abs(dn.x), 0.08);

  float u = vWorldPos.z - n * UNIT;
  float y = vWorldPos.y;
  float stDistrict = uHead[3].w;
  float stDark = uHead[3].y;

  float nearSign = exp(-abs(n * UNIT + u - vSignSpan.x) * 0.9)
    * smoothstep(vSignSpan.y - 2.0, vSignSpan.y, y)
    * smoothstep(vSignSpan.z + 2.0, vSignSpan.z, y);
  vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1)
    + vShopLight * 0.12 * exp(-max(y - 2.5, 0.0) * 0.45)
    + vSignLight * 0.08 * nearSign;
  float along = (s > 0.0) ? (UNIT - u) : u;

  vec3 col = nsShopFascia(n, s, vKind, along, y, vShopLight, light, aa, stDistrict, stDark)
    * (0.3 + 0.7 * rv_band(u, 0.08, UNIT - 0.08, aa));

  col = nsFogged(col, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
#ifndef RV_T0
  fragDepth = vec4(nsEncodeLogDepth(dist), 0.0, 0.0, 1.0);
#endif
}
