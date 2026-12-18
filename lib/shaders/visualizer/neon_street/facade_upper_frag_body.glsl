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
#ifndef RV_T0
uniform sampler2D uGlyphs;
uniform sampler2D uGlyphsA;
#endif
#include "../state_helpers.glsl"
#include "rast_common.glsl"
#ifndef RV_T0
#include "glyphs.glsl"
#endif

in vec3 vWorldPos;
flat in vec4 vInfo;
flat in vec4 vStack;
flat in vec4 vBigBox;
flat in vec4 vSpanKind;

vec3 nsBigScreenUpper(vec2 id, float x, float y, float w, float h, float aa, float stChanges, float stRingTime, float stRingGap, float stScroll, float stDistrict, float stDark) {
  float mode = floor(nsH21(id + vec2(floor(stChanges / 16.0), 4.2)) * 3.0);
  vec2 uv = vec2(x / w, y / h);
  vec3 nc = nsNeon(nsH21(id + 4.7), stDistrict);
  vec3 nc2 = nsNeon(nsH21(id + 8.8), stDistrict);
  vec3 c;
  if (mode < 1.0) {
    float bars = 24.0;
    float b = floor(uv.x * bars);
    float level = rvReadSpectrum(0.05 + 0.8 * (b + 0.5) / bars);
    float up = 1.0 - uv.y;
    c = mix(nc, nc2, up) * step(up, level * level * 1.3) * rv_band(fract(uv.x * bars), 0.1, 0.9, aa * bars / w);
  } else if (mode < 2.0) {
    float r = length((uv - 0.5) * vec2(w / h, 1.0));
    float since = uTimeInfo.x - stRingTime;
    float audible = rvReadInput(14.0);
    float ring = (exp(-abs(r - since * 1.2) * 18.0) + 0.5 * exp(-abs(r - (since + stRingGap) * 1.2) * 18.0)) * audible;
    c = mix(nc, nc2, smoothstep(0.0, 0.8, r)) * ring + nc2 * 0.05;
  } else {
    float band = fract(uv.x * 3.0 + uv.y * 1.5 - stScroll * 0.25);
    c = mix(nc, nc2, step(0.5, band)) * (0.3 + 0.7 * smoothstep(0.5, 0.0, abs(band - 0.5)));
  }
  float cell = 0.1;
  float px = rv_band(fract(x / cell), 0.1, 0.9, aa / cell) * rv_band(fract(y / cell), 0.1, 0.9, aa / cell);
  float pixels = mix(px, 0.8, smoothstep(0.3, 1.0, aa / cell));
  return vec3(0.004) + c * 1.8 * nsGlowNow() * pixels * nsSignLit(id, stDark);
}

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
#if defined(RV_T0) || defined(RV_T1)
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
#if defined(RV_T0) || defined(RV_T1)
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

float nsFacadeAa() {
  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  float dnx = rel.x / max(dist, 1e-5);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;
  return dist * pix / max(abs(dnx), 0.08);
}

void main() {
  float aa = nsFacadeAa();
  float y = vWorldPos.y;
  vec2 span = vSpanKind.xy;
  float width = span.y * UNIT;
  float ub = vWorldPos.z - span.x * UNIT;
  float ab = (vInfo.y > 0.0) ? (width - ub) : ub;

  vec3 col = vec3(0.0);
  {
    float n = vInfo.x;
    float s = vInfo.y;
    float hb = vInfo.w;
    float u = vWorldPos.z - n * UNIT;
    vec2 bid = vec2(span.x, s);
    float stDistrict = uHead[3].w;
    float stDark = uHead[3].y;
    vec4 sg = nsSignAt(n, s, uHead[4].z, uHead[5]);
    float nearSign = (sg.y > 0.0) ? (exp(-abs(vWorldPos.z - sg.x) * 0.9) * smoothstep(sg.z - 2.0, sg.z, y) * smoothstep(sg.w + 2.0, sg.w, y)) : 0.0;
    vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) + nsShopLight(n, s, stDistrict) * 0.12 * exp(-max(y - 2.5, 0.0) * 0.45) + nsSignLight(n, s, stDistrict, stDark) * 0.08 * nearSign;
    float kind = vSpanKind.z;
    float windows = -1.0;
    if (kind < 0.16 && hb > 12.0) {
      float top = min(hb - 1.2, 3.4 + 4.0 * STOREY);
      col = nsAlbedoOf(bid) * light * 0.5;
      if (y > 3.4 && y < top && ab > 0.3 && ab < width - 0.3) {
        col = nsBigScreenUpper(bid, ab - 0.3, top - y, width - 0.6, top - 3.4, aa, uHead[3].z, uHead[2].x, uHead[2].y, uHead[2].w, stDistrict, stDark);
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
        float along = (s > 0.0) ? (UNIT - u) : u;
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
  }

#ifndef RV_T0
  {
    vec4 st = vStack;
    bool inStack = st.y > 0.0 && ab > st.x && ab < st.x + st.y && y > st.z && y < st.w;
    bool inBig = false;
    vec4 bx = vBigBox;
    float bigShape = 0.0;
    float bigCover = 1.0;
    float ringMask = 0.0;
    float edgeDark = 0.0;
    vec2 bid = vec2(span.x, vInfo.y);
    if (!inStack) {
      if (bx.z > 0.0 && ab > bx.x && ab < bx.x + bx.z && y < bx.y && y > bx.y - bx.w) {
        bigShape = nsBigShape(bid);
        bool bigBoxed = bigShape < 0.5 || bigShape > 2.5;
        if (bigBoxed) {
          inBig = true;
        } else {
          vec2 q = vec2(ab - bx.x, bx.y - y) - 0.5 * bx.zw;
          float r = 0.5 * bx.z;
          float bigSd = (bigShape < 1.5) ? (length(q) - r) : ((abs(q.x) + abs(q.y) - r) * 0.7071);
          bigCover = smoothstep(aa, -aa, bigSd);
          inBig = bigCover > 0.0;
          ringMask = smoothstep(0.022 + aa, 0.0, abs(bigSd + 0.1));
          edgeDark = smoothstep(-0.05 - aa, -0.05, bigSd);
        }
      }
    }
    if (inStack || inBig) {
      vec2 lid;
      float lword;
      float lfr;
      float lx;
      float ly;
      float lw;
      float lh;
      float linset;
      if (inStack) {
        float sh = st.w - st.z;
        float count = max(floor(sh / 1.7), 1.0);
        float seg = sh / count;
        float k = min(floor((st.w - y) / seg), count - 1.0);
        float v = (st.w - y) - k * seg;
        lid = vec2(span.x * 5.0 + k, vInfo.y * 3.0 + 41.0);
        lword = (nsH21(lid + 9.9) < 0.3) ? nsBigWord(lid, nsH21(lid + 9.7) < 0.4) : nsWordFor(lid, 4.0);
        lfr = (nsH21(lid + 13.1) < 0.15) ? 2.0 : 1.0;
        lx = ab - st.x;
        ly = v - 0.05;
        lw = st.y;
        lh = seg - 0.1;
        linset = 0.0;
        edgeDark = 1.0 - rv_band(v, 0.05, seg - 0.05, aa);
      } else {
        bool bigBoxed = bigShape < 0.5 || bigShape > 2.5;
        lid = bid;
        lword = nsBigWord(bid, bigShape > 2.5);
        lfr = bigBoxed ? ((nsH21(bid + 13.1) < 0.3) ? 2.0 : 1.0) : 0.0;
        lx = ab - bx.x;
        ly = bx.y - y;
        lw = bx.z;
        lh = bx.w;
        linset = bigBoxed ? 0.0 : ((bigShape < 1.5) ? 0.15 : 0.25) * bx.z;
      }
      vec3 signCol = nsLettered(lid, nsNeon(nsH21(lid + 4.7), uHead[3].w), lword, nsFaceOf(lid), true, lx, ly, lw, lh, floor(nsH21(lid + 3.6) * 4.0), lfr, linset, aa);
      float lglow = nsGlowNow() * ((inStack ? 0.75 : 0.8) + (inStack ? 0.4 : 0.35) * nsH21(lid + 2.8)) * nsFlicker(lid);
      signCol *= lglow;
      if (inStack) {
        signCol = mix(signCol * 0.03 + vec3(0.01), signCol, nsSignLit(lid, uHead[3].y));
        col = mix(signCol, vec3(0.03), edgeDark);
      } else {
        if (ringMask > 0.0) {
          signCol = mix(signCol, vec3(1.6, 1.55, 1.45) * lglow, ringMask);
        }
        if (edgeDark > 0.0) {
          signCol = mix(signCol, vec3(0.035), edgeDark);
        }
        signCol = mix(signCol * 0.03 + vec3(0.01), signCol, nsSignLit(lid, uHead[3].y));
        col = (bigCover >= 1.0) ? signCol : mix(col, signCol, bigCover);
      }
    }
  }
#endif

  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  vec3 dn = rel / max(dist, 1e-5);
  col = nsFogged(col, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
#ifndef RV_T0
  fragDepth = vec4(nsEncodeLogDepth(dist), 0.0, 0.0, 1.0);
#endif
}
