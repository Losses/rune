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
in float vLocalU;
flat in vec4 vMeta;

#ifndef RV_LITE
vec3 nsBannerCloth(int idx) {
  if (idx == 0) return vec3(0.6, 0.05, 0.04);
  if (idx == 1) return vec3(0.8, 0.78, 0.72);
  if (idx == 2) return vec3(0.85, 0.62, 0.05);
  if (idx == 3) return vec3(0.04, 0.1, 0.42);
  return vec3(0.03);
}

vec3 nsStackFaceProp(float b, float s, float x, float y, float width, float height, float aa, float stDistrict, float stDark) {
  float count = max(floor(height / 1.7), 1.0);
  float seg = height / count;
  float k = min(floor(y / seg), count - 1.0);
  float v = y - k * seg;
  vec2 tid = vec2(b * 5.0 + k, s * 3.0 + 41.0);
  float word = (nsH21(tid + 9.9) < 0.3) ? nsBigWord(tid, nsH21(tid + 9.7) < 0.4) : nsWordFor(tid, 4.0);
  float fr = (nsH21(tid + 13.1) < 0.15) ? 2.0 : 1.0;
  vec3 col = nsLettered(tid, nsNeon(nsH21(tid + 4.7), stDistrict), word, nsFaceOf(tid), true, x, v - 0.05, width, seg - 0.1, floor(nsH21(tid + 3.6) * 4.0), fr, 0.0, aa);
  col *= nsGlowNow() * (0.75 + 0.4 * nsH21(tid + 2.8)) * nsFlicker(tid);
  col = mix(col * 0.03 + vec3(0.01), col, nsSignLit(tid, stDark));
  return mix(col, vec3(0.03), 1.0 - rv_band(v, 0.05, seg - 0.05, aa));
}

vec3 nsBigFaceProp(vec2 id, float x, float y, vec2 sz, float aa, float stDistrict, float stDark) {
  float shape = nsBigShape(id);
  float style = floor(nsH21(id + 3.6) * 4.0);
  float glow = nsGlowNow() * (0.8 + 0.35 * nsH21(id + 2.8)) * nsFlicker(id);
  float fr = (nsH21(id + 13.1) < 0.3) ? 2.0 : 1.0;
  vec3 col = nsLettered(id, nsNeon(nsH21(id + 4.7), stDistrict), nsBigWord(id, shape > 2.5), nsFaceOf(id), true, x, y, sz.x, sz.y, style, fr, 0.0, aa) * glow;
  return mix(col * 0.03 + vec3(0.01), col, nsSignLit(id, stDark));
}
#endif

void main() {
  float kind = vMeta.x;
  float p0 = vMeta.y;
  float p1 = vMeta.z;
  float p2 = vMeta.w;

  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  vec3 dn = rel / max(dist, 1e-5);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;

  float stRow0 = uHead[4].z;
  float stM0Base = uHead[4].w;
  float stSway = uHead[2].z;
  float stDistrict = uHead[3].w;
  float stDark = uHead[3].y;
  vec4 stHero = uHead[5];
  float quality = rvReadCore(24.0);

  vec3 col = vec3(0.0);
  if (kind < 0.5) {
    // 0: Street arch fascia (p0=n)
    float aa = dist * pix / max(abs(dn.z), 0.2);
    vec3 street = nsStreetLight(vec3(vWorldPos.x, 0.0, vWorldPos.z), true, stRow0, stM0Base, stDistrict, stDark, stHero, quality);
    vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0 + street * 0.2;
    float z0 = p0 * UNIT + 0.4;
    vec3 c = vec3(0.5, 0.03, 0.03) * (light + vec3(0.08, 0.01, 0.01));
    float bulbRow = min(abs(vWorldPos.y - 5.7), abs(vWorldPos.y - 6.9));
    float bulb = smoothstep(0.05 + aa, 0.03, length(vec2(fract(vWorldPos.x / 0.3 + 0.5) - 0.5, bulbRow / 0.3) * 0.3));
    c += vec3(1.0, 0.75, 0.4) * 3.0 * bulb;
    if (vWorldPos.z < z0 + 0.02) {
      float name = 33.0 + floor(nsH21(vec2(floor(p0 / BLOCK), 62.7)) * 4.0);
      float h = 0.8;
      float ln = stWordLen(name);
      float left = -0.5 * (ln + 3.0) * h;
      float v = 6.7 - vWorldPos.y;
      float firstW = nsHorizontalWord(FACE_NOTO, name, vWorldPos.x - left, v, ln * h, h, aa, 0.0);
      float secondW = nsHorizontalWord(FACE_NOTO, 32.0, vWorldPos.x - left - ln * h, v, 3.0 * h, h, aa, 0.0);
      c = mix(c, vec3(1.6, 1.5, 1.4), max(firstW, secondW));
    }
    col = c;
  } else if (kind < 1.5) {
    // 1: Hero lamp banner (p0=s)
    float aa = dist * pix;
    vec3 street = nsStreetLight(vec3(vWorldPos.x, 0.0, vWorldPos.z), true, stRow0, stM0Base, stDistrict, stDark, stHero, quality);
    vec3 light = street * 0.3 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 3.0;
    float a = p0 * (nsLampPole(p0) - vWorldPos.x);
    float ink = nsVerticalWord(FACE_DELA, 32.0, a - 0.16, 3.85 - vWorldPos.y, 0.28, 1.2, aa, 0.0);
    col = mix(vec3(0.55, 0.05, 0.04), vec3(0.9, 0.88, 0.82), ink) * (light * 2.0 + vec3(0.25, 0.2, 0.15));
  }
#ifndef RV_LITE
  else if (kind < 2.5) {
    // 2: Standing board (p0=n, p1=s)
    float aa = dist * pix / max(abs(dn.z), 0.2);
    vec2 id = vec2(p0, p1);
    vec3 light = nsShopColour(p0, p1, stDistrict) * 0.6 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0;
    vec4 b = nsBoardOf(p0, p1);
    float hz = nsBoardDepth(b);
    float x = vWorldPos.x - (b.x - b.z);
    bool front = abs(abs(vWorldPos.z - b.y) - hz) < 0.01;
    if (hz > 0.15) {
      if (vWorldPos.z > b.y - hz + 0.01) {
        col = vec3(0.2, 0.13, 0.07) * light;
      } else {
        float frameBand = 1.0 - rv_band(x, 0.04, 0.44, aa) * rv_band(vWorldPos.y, 0.1, b.w - 0.04, aa);
        int wi = int(floor(nsRewritten(floor(nsH21(id + 94.3) * 6.0), 6.0, id) + 0.5));
        float w = nsBoardWord(wi);
        float chalk = nsVerticalWord(FACE_MAGIC, w, x - 0.08, b.w - 0.08 - vWorldPos.y, 0.32, 0.5, aa, 0.0);
        float menu = rv_band(vWorldPos.y, 0.16, 0.34, aa) * rv_band(fract((vWorldPos.y - 0.16) / 0.06), 0.4, 0.6, aa / 0.06) * rv_band(x, 0.1, 0.38, aa);
        vec3 c = mix(vec3(0.03, 0.05, 0.04), vec3(0.85, 0.85, 0.8), max(chalk, menu * 0.6) * 0.9);
        c = mix(c, vec3(0.25, 0.15, 0.08), frameBand);
        col = c * light;
      }
    } else {
      float glow = nsGlowNow() * (0.8 + 0.3 * nsH21(id + 2.8));
      if (vWorldPos.y > b.w - 0.01 || vWorldPos.y < 0.1) {
        col = vec3(0.03) * light;
      } else if (!front) {
        col = nsNeon(nsH21(id + 4.7), stDistrict) * 0.35 * glow;
      } else {
        float word = (nsH21(id + 9.9) < 0.45) ? nsBigWord(id, nsH21(id + 9.7) < 0.5) : nsWordFor(id, 4.0);
        float fr = (nsH21(id + 13.1) < 0.2) ? 2.0 : 1.0;
        vec3 c = nsLettered(id, nsNeon(nsH21(id + 4.7), stDistrict), word, nsFaceOf(id), true, x, b.w - vWorldPos.y, 2.0 * b.z, b.w - 0.1, floor(nsH21(id + 3.6) * 4.0), fr, 0.0, aa) * glow;
        col = mix(c * 0.03 + vec3(0.01), c, nsSignLit(id, stDark));
      }
    }
  } else if (kind < 3.5) {
    // 3: Swaying banner cloth (p0=n, p1=s, p2=j)
    float aa = dist * pix / max(abs(dn.z), 0.2);
    vec3 light = nsShopColour(p0, p1, stDistrict) * 0.5 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0;
    float a = 0.03 + 0.45 * vLocalU;
    vec2 id = vec2(p0 * 2.0 + p2, p1);
    int pick = int(clamp(floor(nsH21(id + 4.1) * 5.0), 0.0, 4.0));
    vec3 cloth = nsBannerCloth(pick);
    vec3 ink = (pick == 1 || pick == 2) ? vec3(0.05, 0.03, 0.03) : vec3(0.95, 0.93, 0.88);
    int wIdx = int(floor(nsRewritten(floor(nsH21(id + 5.7) * 5.0), 5.0, id) + 0.5));
    float word = nsBannerWord(wIdx);
    float x = (p1 > 0.0) ? (0.43 - a) : (a - 0.05);
    float letters = nsVerticalWord(FACE_NOTO, word, x, 1.95 - vWorldPos.y, 0.38, 1.3, aa, 0.0);
    float flap = 0.85 + 0.15 * sin(a * 18.0 - uTimeInfo.z * 4.0 + p2 * 2.0) * (0.3 + 2.0 * abs(stSway));
    col = mix(cloth, ink, letters) * light * flap;
  } else {
    // 4: Front stack sign face, 5: Front big sign face (p0=n, p1=s)
    float aa = dist * pix / max(abs(dn.x), 0.15);
    vec2 span = nsRowSpan(p0, p1);
    vec2 bid = vec2(span.x, p1);
    float width = span.y * UNIT;
    float ub = vWorldPos.z - bid.x * UNIT;
    float ab = (p1 > 0.0) ? (width - ub) : ub;
    vec4 st = nsStackOf(p0, p1);
    if (kind > 4.5) {
      vec4 bx = nsBigBoxOf(p0, p1, st);
      col = nsBigFaceProp(bid, ab - bx.x, bx.y - vWorldPos.y, bx.zw, aa, stDistrict, stDark);
    } else {
      col = nsStackFaceProp(bid.x, p1, ab - st.x, st.w - vWorldPos.y, st.y, st.w - st.z, aa, stDistrict, stDark);
    }
  }
#endif

  col = nsFogged(col, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
#ifndef RV_T0
  fragDepth = vec4(nsEncodeLogDepth(dist), 0.0, 0.0, 1.0);
#endif
}
