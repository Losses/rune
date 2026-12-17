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

vec3 nsStoreys(vec2 id, float k, float u, float y, float hb, vec3 light, float aa) {
  vec3 albedo = nsAlbedoOf(id);
  vec3 c = albedo * light;
  float fl = floor(y / STOREY);
  float fy = y / STOREY - fl;
#ifdef RV_T0
  float relief = 0.0;
#else
  float relief = rvReadParam(44.0);
#endif
  vec3 skyCol = rvReadParam(30.0) * vec3(0.75, 0.85, 1.25) * 3.0;
  float ay = aa / STOREY;
  if (y > hb - 0.6) {
    return c * 0.7 + vec3(0.01) * rv_band(y, hb - 0.12, hb, aa) + skyCol * albedo * relief * rv_band(y, hb - 0.05, hb, aa);
  }
  if (k >= 0.55 && k < 0.75) {
    float mull = rv_band(fract(u / 1.2), 0.04, 0.96, aa / 1.2) * rv_band(fy, 0.08, 0.95, ay);
    float office = step(nsH21(vec2(fl, id.x * 3.0 + id.y)), 0.3);
    vec3 glass = mix(vec3(0.01, 0.014, 0.025), vec3(0.55, 0.65, 0.8) * 0.5, office);
    return mix(c * 0.6, glass, mull);
  }
#ifdef RV_T0
  c *= 0.97;
#else
  c *= 1.0 - 0.2 * smoothstep(0.55, 0.85, rv_value_noise(vec2(u * 2.5 + id.x * 13.0, y * 0.12 + id.y)));
#endif
  c *= 1.0 + 0.25 * relief * rv_band(fy, 0.0, 0.09, ay);
  c += skyCol * albedo * relief * rv_band(fy, 0.075, 0.09, ay);
  c *= 1.0 - 0.45 * relief * rv_band(fy, 0.94, 1.0, ay);
  if (k < 0.55 && k > 0.3) {
    c *= 0.85 + 0.15 * rv_band(fract(u / 0.3), 0.06, 0.94, aa / 0.3) * rv_band(fract(y / 0.15), 0.08, 0.92, aa / 0.15);
  }
  float wi = floor(u / 1.5);
  float win = rv_band(fract(u / 1.5), 0.15, 0.85, aa / 1.5) * rv_band(fy, 0.25, 0.8, ay);
  float on = nsH21(vec2(id.x * 5.0 + wi + id.y * 7.0, fl * 3.0));
#ifdef RV_T0
  float curtain = 0.775;
#else
  float curtain = 0.55 + 0.45 * rv_value_noise(vec2(u * 3.0, fl * 7.0 + id.x));
#endif
  vec3 lamp = ((on > 0.2) ? vec3(0.75, 0.85, 1.0) : vec3(1.0, 0.72, 0.45)) * 0.45 * curtain;
  vec3 glass = (on < 0.3) ? lamp : (vec3(0.006, 0.007, 0.01) + light * 0.1);
  float fu = fract(u / 1.5);
  float sillSpan = rv_band(fu, 0.12, 0.88, aa / 1.5);
  c *= 1.0 + 0.2 * relief * sillSpan * rv_band(fy, 0.2, 0.25, ay);
  c += skyCol * albedo * relief * sillSpan * rv_band(fy, 0.24, 0.25, ay);
  c *= 1.0 - 0.4 * relief * sillSpan * rv_band(fy, 0.15, 0.2, ay);
  float reveal = max(rv_band(fy, 0.72, 0.8, ay) * 0.6, max(rv_band(fu, 0.15, 0.19, aa / 1.5), rv_band(fu, 0.81, 0.85, aa / 1.5)) * 0.35);
  c = mix(c, glass * (1.0 - relief * reveal), win);
  if (k > 0.88) {
    float rail = rv_band(fy, 0.0, 0.22, ay) * (0.6 + 0.4 * rv_band(fract(u / 0.12), 0.0, 0.25, aa / 0.12));
    c = mix(c, vec3(0.5) * light + vec3(0.004), rail * 0.8);
  }
  return c;
}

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
    float fx = along - 0.15;
    float fy = 3.05 - y;
    if (kind == GAMES) {
      float k = floor(along / 0.15);
      vec2 f = vec2(fract(along / 0.15) - 0.5, (fract(t * 2.0) - 0.5) * 2.0);
      float on = step(0.6, fract((k + floor(uTimeInfo.z * 10.0)) / 3.0));
      float bulb = smoothstep(0.35, 0.15, length(f)) * (1.0 - rv_band(t, 0.2, 0.8, 0.0));
      float ink = nsHorizontalWord(FACE_DELA, 10.0, fx, fy - 0.12, UNIT - 0.3, 0.32, aa, 0.0);
      return neon * 0.2 * glow + vec3(3.0, 2.6, 1.8) * bulb * (0.15 + 0.85 * on) * glow + vec3(1.6) * ink * glow;
    }
    if (kind == DRUGSTORE) {
      float ink = nsHorizontalWord(FACE_DELA, 5.0, fx, fy - 0.03, UNIT - 0.3, 0.5, aa, 0.0);
      return mix(vec3(1.0, 0.8, 0.05), vec3(0.9, 0.05, 0.04), ink) * glow;
    }
    if (kind == IZAKAYA || kind == CAFE || kind == BAR) {
      float w;
      float face;
      float style;
      vec3 boardLight;
      if (kind == IZAKAYA) {
        int wi = int(floor(nsRewritten(floor(nsH21(id + 3.3) * 3.99), 4.0, id) + 0.5));
        w = nsIzakayaWord(wi);
        face = FACE_ANTIQUE;
        style = 2.0;
        boardLight = light + shop * 0.08 * exp(-abs(along - 0.5 * UNIT));
      } else if (kind == CAFE) {
        w = (nsRewritten((nsH21(id + 3.3) < 0.5) ? 1.0 : 0.0, 2.0, id) > 0.5) ? 20.0 : 6.0;
        face = FACE_MAGIC;
        style = 2.0;
        boardLight = light + shop * 0.05;
      } else {
        w = 24.0;
        face = nsFaceOf(id);
        style = 1.0;
        boardLight = light;
      }
      vec3 board = nsBoard(id, w, face, style, fx, fy, UNIT - 0.3, 0.55, boardLight, aa, stDistrict);
      if (kind == BAR) {
        return wall * 0.5 + board * lit;
      }
      return board;
    }
    if (kind == BOUTIQUE) {
      return wall * 0.5 + neon * 2.5 * rv_band(y, 2.74, 2.78, aa) * glow * lit;
    }
    if (kind == SHUTTER || kind == VENDING) {
      return wall;
    }
    return nsPanel(id + 0.37, along - 0.15, 3.05 - y, UNIT - 0.3, 0.55, aa, stDistrict, stDark);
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
  float hb = vInfo.w;

  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  vec3 dn = rel / max(dist, 1e-5);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;
  float aa = dist * pix / max(abs(dn.x), 0.08);

  float u = vWorldPos.z - n * UNIT;
  float y = vWorldPos.y;
  float stRow0 = uHead[4].z;
  float stChanges = uHead[3].z;
  float stRingTime = uHead[2].x;
  float stRingGap = uHead[2].y;
  float stScroll = uHead[2].w;
  float stDistrict = uHead[3].w;
  float stDark = uHead[3].y;
  vec4 stHero = uHead[5];

  vec2 id = vec2(n, s);
  vec4 sg = nsSignAt(n, s, stRow0, stHero);
  float nearSign = (sg.y > 0.0) ? (exp(-abs(n * UNIT + u - sg.x) * 0.9) * smoothstep(sg.z - 2.0, sg.z, y) * smoothstep(sg.w + 2.0, sg.w, y)) : 0.0;
  vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) + nsShopLight(n, s, stDistrict) * 0.12 * exp(-max(y - 2.5, 0.0) * 0.45) + nsSignLight(n, s, stDistrict, stDark) * 0.08 * nearSign;
  float along = (s > 0.0) ? (UNIT - u) : u;

  vec3 col;
  if (y < 3.1) {
    float foot = 0.7 + 0.3 * smoothstep(0.0, 0.35, y);
    col = nsShopFront(n, s, u, along, y, light, aa, stDistrict, stDark) * (0.3 + 0.7 * rv_band(u, 0.08, UNIT - 0.08, aa)) * foot;
  } else {
    vec2 span = nsRowSpan(n, s);
    vec2 bid = vec2(span.x, s);
    float width = span.y * UNIT;
    float ub = n * UNIT + u - span.x * UNIT;
    float ab = (s > 0.0) ? (width - ub) : ub;
    float kind = nsFrontKind(n, s);
    col = vec3(0.0);
    float windows = -1.0;
    if (kind < 0.16 && hb > 12.0) {
      float top = min(hb - 1.2, 3.4 + 4.0 * STOREY);
      col = nsAlbedoOf(bid) * light * 0.5;
      if (y > 3.4 && y < top && ab > 0.3 && ab < width - 0.3) {
        col = nsBigScreen(bid, ab - 0.3, top - y, width - 0.6, top - 3.4, aa, stChanges, stRingTime, stRingGap, stScroll, stDistrict, stDark);
      }
    } else if (kind < 0.32) {
      windows = 0.2;
    } else if (kind < 0.47) {
      windows = 0.65;
    } else if (kind < 0.6) {
      windows = 0.95;
    } else {
      float fl = floor((y - 3.1) / STOREY);
      float fy = (y - 3.1) / STOREY - fl;
      vec2 fid = vec2(n * 7.0 + fl, s * 13.0 + 1.0);
#ifndef RV_T0
      if (nsH21(fid) < 0.22 && fl < 3.0 && y < hb - 0.6) {
        col = nsPanel(fid, along - 0.25, (0.88 - fy) * STOREY, UNIT - 0.5, 0.76 * STOREY, aa, stDistrict, stDark);
      } else
#endif
      {
        windows = nsH21(bid + 3.1);
      }
    }
    if (windows >= 0.0) {
      col = nsStoreys(bid, windows, ub, y - 0.1, hb, light, aa);
      if (kind < 0.32) {
        col *= 0.5;
        float k = floor(ub / 0.75);
        float x = fract(ub / 0.75) - 0.5;
        float tube = smoothstep(0.06 + aa, 0.0, abs(x)) * rv_band(y, 3.3, hb - 0.8, aa) * step(0.5, k) * step(k, width / 0.75 - 1.5);
        col += nsNeon(nsH21(vec2(k, span.x) + 5.5), stDistrict) * 3.0 * tube * nsSignLit(bid, stDark);
      } else if (kind >= 0.47 && kind < 0.6) {
        float fy = fract((y - 0.1) / STOREY);
        float ac = rv_band(fract(ub / 1.5), 0.55, 0.85, aa / 1.5) * rv_band(fy, 0.24, 0.4, aa / STOREY)
          * step(nsH21(vec2(floor(ub / 1.5), floor((y - 0.1) / STOREY)) + bid), 0.5);
        col = mix(col, vec3(0.5, 0.5, 0.48) * light * 2.0 + vec3(0.006), ac);
      }
    }
    float corner = 0.7 + 0.3 * smoothstep(0.0, 0.4, min(ub, width - ub));
    float under = 0.6 + 0.4 * smoothstep(3.1, 3.7, y);
    col *= (0.3 + 0.7 * rv_band(ub, 0.08, width - 0.08, aa)) * corner * under;
#ifndef RV_T0
    vec4 st = nsStackOf(n, s);
    vec4 bx = nsBigBoxOf(n, s, st);
    if (bx.z > 0.0 && ab > bx.x && ab < bx.x + bx.z && y < bx.y && y > bx.y - bx.w) {
      vec4 signCol = nsBigFace(bid, ab - bx.x, bx.y - y, bx.zw, aa, stDistrict, stDark);
      col = mix(col, signCol.rgb, signCol.a);
    }
    if (st.y > 0.0 && ab > st.x && ab < st.x + st.y && y > st.z && y < st.w) {
      col = nsStackFace(span.x, s, ab - st.x, st.w - y, st.y, st.w - st.z, aa, stDistrict, stDark);
    }
#endif
  }

  col = nsFogged(col, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
#ifndef RV_T0
  fragDepth = vec4(nsEncodeLogDepth(dist), 0.0, 0.0, 1.0);
#endif
}
