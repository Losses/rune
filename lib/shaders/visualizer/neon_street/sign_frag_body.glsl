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
flat in vec4 vMeta;

void main() {
  float n = vMeta.x;
  float s = vMeta.y;
  float wallX = vMeta.z;

  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  vec3 dn = rel / max(dist, 1e-5);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;
  float aa = dist * pix / max(abs(dn.z), 0.2);

  float stRow0 = uHead[4].z;
  float stChanges = uHead[3].z;
  float stScroll = uHead[2].w;
  float stDistrict = uHead[3].w;
  float stDark = uHead[3].y;
  vec4 stHero = uHead[5];

  vec2 id = vec2(n, s);
  vec4 sg = nsSignAt(n, s, stRow0, stHero);
  float w = sg.y;
  float h = sg.w - sg.z;
  float a = (wallX - 0.12) - s * vWorldPos.x;
  float x = (s > 0.0) ? (w - a) : a;
  float v = sg.w - vWorldPos.y;
  vec3 bg = nsNeon(nsH21(id + 4.7), stDistrict);
  float glow = nsGlowNow() * (0.7 + 0.45 * nsH21(id + 2.8)) * nsFlicker(id);
  float face = nsFaceOf(id);
  float style = nsH21(id + 6.1);
  vec3 col;
  if (style < 0.5 || (style >= 0.66 && style < 0.9)) {
    vec2 lid = id;
    float lv = v;
    float lh = h;
    float word;
    float fr;
    bool reuseBg = style < 0.5;
    if (reuseBg) {
      word = (nsH21(id + 9.9) < 0.4) ? nsBigWord(id, nsH21(id + 9.7) < 0.5) : nsWordFor(id, 4.0);
      fr = (nsH21(id + 13.1) < 0.2) ? 2.0 : 1.0;
    } else {
      float count = max(floor(h / 1.3), 1.0);
      float seg = h / count;
      float si = min(floor(v / seg), count - 1.0);
      lid = id + vec2(si * 3.1, 7.7);
      lv = v - si * seg;
      lh = seg;
      word = (nsH21(lid + 9.9) < 0.3) ? nsBigWord(lid, false) : nsWordFor(lid, 4.0);
      face = nsFaceOf(lid);
      fr = 1.0;
    }
    vec3 lidBg = bg;
    if (!reuseBg) {
      lidBg = nsNeon(nsH21(lid + 4.7), stDistrict);
    }
    col = nsLettered(lid, lidBg, word, face, true, x, lv, w, lh, floor(nsH21(lid + 3.6) * 4.0), fr, 0.0, aa) * glow;
    if (style >= 0.5) {
      col *= 0.85 + 0.3 * nsH21(lid + 1.0);
    }
  } else if (style < 0.66) {
    float m = 0.08 * w;
    float cell = min(w - 2.0 * m, (h - 2.0 * m) / 2.0);
    float word = nsWordFor(id, floor((h - 2.0 * m) / max(cell, 1e-3)));
    float tube = nsVerticalWord(face, word, x - m, v - m, cell, h - 2.0 * m, aa, 0.045);
    float edge = min(min(x, w - x), min(v, h - v));
    float border = smoothstep(0.025 + aa, 0.0, abs(edge - m * 0.45));
    col = vec3(0.012, 0.011, 0.012) + bg * glow * 3.0 * max(tube, border);
  } else {
    float pitch = 0.075;
    vec2 dotId = floor(vec2(x, v) / pitch);
    vec2 f = fract(vec2(x, v) / pitch) - 0.5;
    float pattern = nsPatternOf(id, stChanges);
    float on = step(0.5, fract((dotId.y + dotId.x * 0.7) / 6.0 - stScroll * 0.5 + pattern * 0.13));
    float led = mix(smoothstep(0.42, 0.25, length(f)), 0.45, smoothstep(0.3, 1.0, aa / pitch));
    col = vec3(0.01) + vec3(1.0, 0.45, 0.06) * 2.6 * glow * on * led;
  }
  col = mix(col * 0.03 + vec3(0.01), col, nsSignLit(id, stDark));

  col = nsFogged(col, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
#ifndef RV_T0
  fragDepth = vec4(nsEncodeLogDepth(dist), 0.0, 0.0, 1.0);
#endif
}
