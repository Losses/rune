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

vec3 nsShopFront(float n, float s, float u, float along, float y, vec3 light, float aa, float stDistrict, float stDark) {
  vec2 id = vec2(n, s);
  float kind = nsShopKind(n, s);
  vec3 shop = nsShopLight(n, s, stDistrict);
  vec3 wall = nsAlbedoOf(id) * light;
  float glow = nsGlowNow();
  vec3 neon = nsNeon(nsH21(id + 4.7), stDistrict);
  float lit = nsSignLit(id, stDark);
  if (y >= 2.45) {
    float t = (y - 2.45) / 0.65;
    if (kind == KONBINI) {
      float chain = floor(nsH21(id + 1.9) * 3.0);
      vec3 a = (chain == 2.0) ? vec3(0.1, 0.75, 0.3) : ((chain == 1.0) ? vec3(1.0, 0.45, 0.05) : vec3(0.1, 0.35, 1.0));
      vec3 b = (chain == 2.0) ? vec3(0.15, 0.4, 1.0) : vec3(1.0, 0.2, 0.15);
      return mix(mix(a, vec3(1.0), step(0.33, t)), b, step(0.66, t)) * 0.9 * glow;
    }
    if (kind == BOUTIQUE) {
      return wall * 0.5 + neon * 2.5 * rv_band(y, 2.74, 2.78, aa) * glow * lit;
    }
    if (kind == SHUTTER || kind == VENDING) {
      return wall;
    }
    float fx = along - 0.15;
    float fy = 3.05 - y;
    if (kind == GAMES || kind == DRUGSTORE || kind == IZAKAYA || kind == CAFE || kind == BAR) {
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
    return nsPanel(id + 0.37, fx, fy, UNIT - 0.3, 0.55, aa, stDistrict, stDark);
  }

  if (kind == KONBINI) {
    float mull = 1.0 - rv_band(fract(u / 1.5), 0.03, 0.97, aa / 1.5) * rv_band(y, 0.15, 2.4, aa);
    vec3 c = shop * 0.55;
    float goods = rv_band(fract(y / 0.42), 0.12, 0.8, aa / 0.42) * rv_band(fract(u / 0.16), 0.08, 0.92, aa / 0.16)
      * step(nsH21(vec2(floor(u / 0.16) + n * 31.0, floor(y / 0.42) + s * 7.0)), 0.8) * rv_band(y, 0.9, 1.95, aa);
    c = mix(c, nsHsv(nsH21(vec2(floor(u / 0.16) * 0.37 + n, floor(y / 0.42))), 0.35, 1.0) * 0.8, goods * smoothstep(0.08, 0.02, aa));
    float magazines = rv_band(y, 0.35, 0.85, aa) * rv_band(fract(u / 0.22), 0.1, 0.9, aa / 0.22);
    c = mix(c, nsHsv(nsH21(vec2(floor(u / 0.22), n)), 0.6, 1.0) * 0.8, magazines * 0.8);
    c += vec3(2.0) * rv_band(y, 2.25, 2.32, aa);
    return mix(c, vec3(0.05), mull * 0.9);
  }
  if (kind == IZAKAYA) {
    vec3 c = vec3(0.12, 0.06, 0.03) * (light * 2.0 + vec3(0.02));
    float window = rv_band(u, 0.25, 1.2, aa) * rv_band(y, 0.5, 2.1, aa);
    float slat = rv_band(fract(u / 0.09), 0.25, 0.75, aa / 0.09);
    c = mix(c, mix(shop * 0.9, vec3(0.08, 0.04, 0.02), slat), window);
    float doorwayBand = rv_band(u, 1.8, 3.4, aa);
    c = mix(c, shop * 0.6, doorwayBand * rv_band(y, 0.0, 2.3, aa));
    float pf = fract((u - 1.8) / 0.533);
    float noren = doorwayBand * rv_band(y, 1.55, 2.3, aa) * rv_band(pf, 0.04, 0.96, aa / 0.533);
    vec3 cloth = (nsH21(id + 3.7) < 0.5) ? vec3(0.5, 0.05, 0.04) : vec3(0.05, 0.08, 0.3);
    float emblem = smoothstep(0.17 + aa, 0.17 - aa, length(vec2(u - 2.6, y - 1.95)));
    c = mix(c, mix(cloth, vec3(0.85), emblem) * (light * 3.0 + shop * 0.5), noren);
    vec2 lp = vec2((u - 1.45) / 0.2, (y - 1.75) / 0.3);
    float lantern = smoothstep(1.0 + aa * 5.0, 1.0, length(lp));
    return mix(c, vec3(2.4, 0.25, 0.08) * (1.1 - 0.5 * dot(lp, lp)), lantern);
  }
  if (kind == GAMES) {
    float open = rv_band(u, 0.3, UNIT - 0.3, aa) * rv_band(y, 0.0, 2.3, aa);
    float ci = floor(u / 0.45);
    float flk = 0.6 + 0.4 * sin(uTimeInfo.z * (6.0 + 7.0 * nsH21(vec2(ci, n))) + ci);
    float machine = rv_band(fract(u / 0.45), 0.12, 0.88, aa / 0.45) * rv_band(y, 0.4, 1.7, aa);
    vec3 c = mix(wall, shop * 0.3 + nsNeon(nsH21(vec2(ci, n) + 2.0), stDistrict) * 1.4 * machine * flk, open);
    vec2 top = vec2(fract(u / 0.15) - 0.5, (y - 2.38) / 0.15);
    vec2 side = vec2(min(abs(u - 0.18), abs(u - (UNIT - 0.18))) / 0.15, fract(y / 0.15) - 0.5);
    float bulb = max(smoothstep(0.3, 0.1, length(top)) * rv_band(u, 0.15, UNIT - 0.15, 0.0), smoothstep(0.3, 0.1, length(side)) * step(y, 2.38));
    float on = step(0.6, fract((floor(u / 0.15) + floor(y / 0.15) + floor(uTimeInfo.z * 10.0)) / 3.0));
    return c + vec3(3.0, 2.5, 1.6) * bulb * (0.15 + 0.85 * on) * glow;
  }
  if (kind == BOUTIQUE) {
    vec3 c = shop * 0.05;
    for (int ki = 0; ki < 3; ki++) {
      float x = 0.9 + float(ki) * 1.35;
      float coneU = (u - x) / (0.25 + 0.3 * (2.4 - y) / 2.4);
      float cone = exp(-(coneU * coneU));
      c += shop * 0.8 * cone * smoothstep(0.0, 0.5, y);
      float body = rv_sd_round_box(vec2(u - x, y - 1.0), vec2(0.17, 0.75), 0.15);
      float head = length(vec2(u - x, y - 1.95)) - 0.12;
      c = mix(c, vec3(0.9, 0.86, 0.8) * shop * 2.5, smoothstep(aa, -aa, min(body, head)));
    }
    return mix(wall, c, rv_band(u, 0.2, UNIT - 0.2, aa) * rv_band(y, 0.1, 2.4, aa));
  }
  if (kind == DRUGSTORE) {
    vec3 c = shop * 0.6;
    vec2 cell = floor(vec2(u / 0.55, y / 0.45));
    vec2 f = fract(vec2(u / 0.55, y / 0.45));
    float brd = rv_band(f.x, 0.06, 0.94, aa / 0.55) * rv_band(f.y, 0.08, 0.92, aa / 0.45) * step(nsH21(cell + id), 0.6) * rv_band(y, 0.45, 2.3, aa);
    vec3 colour = (nsH21(cell + id + 0.5) < 0.4) ? vec3(1.0, 0.12, 0.1) : vec3(1.0, 0.85, 0.05);
    float price = smoothstep(aa, -aa, rv_sd_box(f - 0.5, vec2(0.25, 0.08)));
    return mix(c, mix(colour, vec3(0.05), price * 0.8), brd);
  }
  if (kind == CAFE) {
    vec3 c = vec3(0.18, 0.1, 0.05) * (light * 2.0 + vec3(0.01));
    vec3 inside = shop * 0.35 * (0.5 + 0.5 * smoothstep(0.3, 2.3, y));
    vec2 lampAt = vec2(0.6 + floor((u - 0.6) / 0.9 + 0.5) * 0.9, 1.95);
    float r = length(vec2(u, y) - lampAt);
    inside += vec3(3.0, 2.0, 1.1) * smoothstep(0.09 + aa, 0.09 - aa, r) + vec3(1.0, 0.6, 0.3) * 0.25 * exp(-r * 3.0);
    inside = mix(inside, vec3(0.02), smoothstep(0.008 + aa, 0.0, abs(u - lampAt.x)) * step(2.0, y));
    float table = rv_band(y, 0.72, 0.78, aa) * rv_band(fract(u / 1.4), 0.2, 0.75, aa / 1.4);
    inside = mix(inside, vec3(0.03, 0.02, 0.015), table);
    return mix(c, inside, rv_band(u, 0.2, UNIT - 0.2, aa) * rv_band(y, 0.3, 2.35, aa));
  }
  if (kind == BAR) {
    vec3 c = vec3(0.02, 0.018, 0.022) + wall * 0.3;
    c = mix(c, shop * 0.8 + neon * 0.1, rv_band(u, 0.5, 1.3, aa) * rv_band(y, 1.2, 1.9, aa));
    float d = rv_sd_box(vec2(u - 2.6, y - 1.1), vec2(0.5, 1.1));
    c = mix(c, shop * 0.15, smoothstep(aa, -aa, d));
    return c + neon * 3.0 * smoothstep(0.035 + aa, 0.0, abs(d - 0.06)) * glow * lit;
  }
  if (kind == VENDING) {
    float mu = fract(u / 0.95);
    float inside = rv_band(mu, 0.05, 0.95, aa / 0.95) * rv_band(y, 0.0, 1.85, aa);
    float rows = rv_band(fract(y * 3.0), 0.2, 0.8, aa * 3.0) * rv_band(y, 0.9, 1.8, aa) * rv_band(mu, 0.15, 0.85, aa / 0.95);
    return mix(wall * 0.5, mix(shop * 0.8, vec3(1.1, 1.05, 0.95), rows), inside);
  }
  float slats = 0.75 + 0.25 * smoothstep(0.3, 0.7, abs(fract(y * 12.0) - 0.5) * 2.0);
  vec3 c = vec3(0.3, 0.3, 0.32) * light * 2.0 * slats;
  float paint = smoothstep(0.35, 0.6, rv_fbm(vec2(u + n * 7.0, y) * 1.3, 3)) * step(y, 1.9);
  return mix(c, nsHsv(nsH21(id + 6.6), 0.7, 0.4) * light * 3.0 + vec3(0.004), paint * 0.6);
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
  float stRow0 = uHead[4].z;
  float stDistrict = uHead[3].w;
  float stDark = uHead[3].y;
  vec4 stHero = uHead[5];

  vec4 sg = nsSignAt(n, s, stRow0, stHero);
  float nearSign = (sg.y > 0.0) ? (exp(-abs(n * UNIT + u - sg.x) * 0.9) * smoothstep(sg.z - 2.0, sg.z, y) * smoothstep(sg.w + 2.0, sg.w, y)) : 0.0;
  vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) + nsShopLight(n, s, stDistrict) * 0.12 * exp(-max(y - 2.5, 0.0) * 0.45) + nsSignLight(n, s, stDistrict, stDark) * 0.08 * nearSign;
  float along = (s > 0.0) ? (UNIT - u) : u;

  float foot = 0.7 + 0.3 * smoothstep(0.0, 0.35, y);
  vec3 col = nsShopFront(n, s, u, along, y, light, aa, stDistrict, stDark) * (0.3 + 0.7 * rv_band(u, 0.08, UNIT - 0.08, aa)) * foot;

  col = nsFogged(col, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
#ifndef RV_T0
  fragDepth = vec4(nsEncodeLogDepth(dist), 0.0, 0.0, 1.0);
#endif
}
