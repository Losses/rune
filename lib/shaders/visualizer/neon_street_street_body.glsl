#include "prelude.glsl"
#include "neon_street_hit.glsl"

// 1:1 GLSL port of HEAD:visualizer/scenes/neon-street/{city.wgsl,street.wgsl,glyphs.wgsl}.

#ifndef NS_PASS_GROUND
uniform sampler2D uGlyphs;
uniform sampler2D uGlyphsA;
#endif
#ifdef NS_PASS_ARCH
uniform sampler2D uGround;
#elif !defined(NS_PASS_GROUND)
uniform sampler2D uArch;
#ifdef NS_PASS_PROPS
uniform sampler2D uArchDepth;
#endif
#endif

const float KONBINI = 0.0;
const float IZAKAYA = 1.0;
const float GAMES = 2.0;
const float BOUTIQUE = 3.0;
const float DRUGSTORE = 4.0;
const float CAFE = 5.0;
const float BAR = 6.0;
const float VENDING = 7.0;
const float SHUTTER = 8.0;

const float SIGN_WORDS = 32.0;
const float MORE_FIRST = 41.0;
const float MORE_WORDS = 20.0;
const float BIG_FIRST = 61.0;
const float BIG_WORDS = 30.0;
const float BIG_SINGLE = 24.0;

const float GLYPH_SPREAD = 8.0;
const float GLYPH_CELL = 64.0;
const float GLYPH_BLOCK = 10.0;
const float GLYPH_LONG = 1.0;
const float GLYPH_LONG_V = 150.0;
const vec2 GLYPH_TEX_SIZE = vec2(1024.0, 1280.0);

const float FACE_NOTO = 0.0;
const float FACE_DELA = 1.0;
const float FACE_REGGAE = 2.0;
const float FACE_RAMPART = 3.0;
const float FACE_ROCKNROLL = 4.0;
const float FACE_ANTIQUE = 5.0;
const float FACE_MAGIC = 6.0;
const float FACE_DOT = 7.0;

// ---- Word table lookup (unpacked in neon_street.rs at offset 1384) ----

float stWordLen(float w) {
  int wi = int(clamp(floor(w + 0.5), 0.0, 90.0));
  return rvReadStateF(1384.0 + float(wi) * 5.0 + 4.0);
}

float stWordChar(float w, float ci) {
  int wi = int(clamp(floor(w + 0.5), 0.0, 90.0));
  int cii = int(clamp(floor(ci + 0.5), 0.0, 3.0));
  return rvReadStateF(1384.0 + float(wi) * 5.0 + float(cii));
}

float nsIzakayaWord(int i) {
  if (i == 0) return 2.0;
  if (i == 1) return 8.0;
  if (i == 2) return 7.0;
  return 3.0;
}

vec3 nsBikePaint(int i) {
  if (i == 0) return vec3(0.75, 0.7, 0.6);
  if (i == 1) return vec3(0.3, 0.55, 0.48);
  if (i == 2) return vec3(0.6, 0.07, 0.05);
  return vec3(0.05);
}

vec3 nsVendingBody(int i) {
  if (i == 0) return vec3(0.55, 0.05, 0.04);
  if (i == 1) return vec3(0.75, 0.75, 0.72);
  if (i == 2) return vec3(0.05, 0.15, 0.45);
  return vec3(0.08, 0.3, 0.12);
}

vec3 nsVendingHue(int i) {
  if (i == 0) return vec3(0.9, 0.15, 0.1);
  if (i == 1) return vec3(0.95, 0.75, 0.1);
  if (i == 2) return vec3(0.15, 0.4, 0.9);
  if (i == 3) return vec3(0.2, 0.75, 0.3);
  return vec3(0.9, 0.9, 0.85);
}

vec3 nsBannerCloth(int i) {
  if (i == 0) return vec3(0.6, 0.05, 0.04);
  if (i == 1) return vec3(0.8, 0.78, 0.72);
  if (i == 2) return vec3(0.85, 0.62, 0.05);
  if (i == 3) return vec3(0.04, 0.1, 0.42);
  return vec3(0.03);
}

float nsBannerWord(int i) {
  if (i == 0) return 11.0;
  if (i == 1) return 37.0;
  if (i == 2) return 38.0;
  if (i == 3) return 39.0;
  return 40.0;
}

float nsBoardWord(int i) {
  if (i == 0) return 9.0;
  if (i == 1) return 37.0;
  if (i == 2) return 38.0;
  if (i == 3) return 20.0;
  if (i == 4) return 6.0;
  return 30.0;
}

// ---- Colour & music helpers ----

vec3 nsHsv(float h, float s, float v) {
  vec3 p = abs(fract(vec3(h) + vec3(1.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0);
  return v * mix(vec3(1.0), clamp(p - 1.0, vec3(0.0), vec3(1.0)), s);
}

vec3 nsPalette(float i) {
  // The same eight entries as one nested select instead of a seven-deep
  // else-if ladder. The ladder's boundaries are exact integers, so `>=`
  // reproduces each branch bit for bit; the inliner would otherwise emit the
  // whole ladder once per call site.
  vec3 c22 = (i < 7.0) ? vec3(0.12, 0.33, 1.0) : vec3(1.0, 0.15, 0.42);
  vec3 c6 = (i < 6.0) ? vec3(0.1, 0.78, 0.3) : c22;
  vec3 c5 = (i < 5.0) ? vec3(1.0, 0.33, 0.06) : c6;
  vec3 c4 = (i < 4.0) ? vec3(0.84, 0.93, 1.0) : c5;
  vec3 c3 = (i < 3.0) ? vec3(1.0, 0.84, 0.6) : c4;
  vec3 c2 = (i < 2.0) ? vec3(1.0, 0.68, 0.08) : c3;
  return (i < 1.0) ? vec3(1.0, 0.07, 0.05) : c2;
}

vec3 nsNeon(float k, float stDistrict) {
  float r = fract(k);
  // The district's slot, or else the ring the hash falls in: eight bands as
  // one nested select so the inliner emits selects instead of a branch ladder.
  float ring = (r < 0.9) ? ((r < 0.82) ? ((r < 0.72) ? ((r < 0.62) ? ((r < 0.46) ? ((r < 0.3) ? 0.0 : 1.0) : 2.0) : 3.0) : 4.0) : 5.0) : ((r < 0.97) ? 6.0 : 7.0);
  float i = (fract(r * 7.31) < 0.3) ? ((stDistrict < 0.25) ? 0.0 : ((stDistrict < 0.5) ? 1.0 : ((stDistrict < 0.75) ? 2.0 : 4.0))) : ring;
  vec3 c = nsPalette(i);
  return mix(vec3(rv_luma(c)), c, rvReadParam(28.0));
}

float nsPatternOf(vec2 id, float stChanges) {
  return floor(stChanges * rvReadParam(16.0) + nsH21(id + 0.5) * 5.3);
}

float nsSignLit(vec2 id, float stDark) {
  return step(stDark, nsH21(id * 3.71 + vec2(rvReadInput(6.0) * 1.37, 2.9)));
}

float nsGlowNow() {
  return 0.85 * rvReadInput(16.0) * (1.0 + rvReadInput(17.0));
}

// ---- Table reads ----

float nsShopKind(float n, float s) {
  return floor(nsH21(vec2(n, s) + 8.3) * 9.0);
}

vec4 nsSignAt(float n, float s, float stRow0, vec4 stHero) {
  float i = n - stRow0;
  if (i >= 0.0 && i < float(ROWS)) {
    int idx = int(floor(i)) * 2 + (s > 0.0 ? 1 : 0);
    return uHead[10 + idx];
  }
  if (nsStreetTorii(n, stHero) || nsHeroRow(n, stHero)) {
    return vec4(0.0);
  }
  vec2 id = vec2(n, s);
  float block = floor(n / BLOCK);
  float hb = nsHeightOf(int(s), n);
  bool hero = n - block * BLOCK == 1.0 + floor(nsH21(vec2(block, s) + 5.5) * (BLOCK - 1.0));
  float ss = rvReadParam(20.0);
  if (hero && hb > 9.0 && nsH21(id + 8.8) < min(2.5 * ss, 1.0)) {
    return vec4(n * UNIT + 0.5 + 2.5 * nsH21(id + 3.9), 1.35, 3.2, hb - 0.5);
  }
  float b = nsBusy(n);
  float y0 = 3.4 + 1.4 * nsH21(id + 1.3);
  float y1 = min(y0 + 3.0 + 7.0 * nsH21(id + 2.6) * mix(0.6, 1.0, b), hb - 0.4);
  float on = step(nsH21(id + 0.9), mix(0.4, 0.95, b) * ss) * step(1.6, y1 - y0) * (nsCrossing(n) ? 0.0 : 1.0);
  return vec4(n * UNIT + 0.4 + 3.4 * nsH21(id + 3.9), (0.6 + 0.45 * nsH21(id + 5.2)) * mix(0.9, 1.15, b) * on, y0, y1);
}

float nsWallAt(float n, float s, float stRow0) {
  float i = n - stRow0;
  if (i >= 0.0 && i < float(ROWS)) {
    int idx = int(floor(i)) * 2 + (s > 0.0 ? 1 : 0);
    return uHead[66 + idx].x;
  }
  return nsWallX(n, s);
}

vec3 nsSignColour(float n, float s, float stDistrict, float stDark) {
  vec2 id = vec2(n, s);
  float strength = (nsH21(id + 6.1) > 0.4) ? 2.2 : 1.2;
  return nsNeon(nsH21(id + 4.7), stDistrict) * strength * nsSignLit(id, stDark);
}

vec3 nsSignLight(float n, float s, float stDistrict, float stDark) {
  return nsSignColour(n, s, stDistrict, stDark) * nsGlowNow();
}

vec3 nsShopColour(float n, float s, float stDistrict) {
  if (nsCrossing(n)) return vec3(0.0);
  vec2 id = vec2(n, s);
  float kind = nsShopKind(n, s);
  // GAMES and BAR share the same neon pick.
  vec3 neon = nsNeon(nsH21(id + 5.5), stDistrict);
  vec3 c = vec3(0.0);
  if (kind == KONBINI) c = vec3(0.85, 0.95, 1.0) * 1.1;
  else if (kind == IZAKAYA) c = vec3(1.0, 0.5, 0.2) * 0.8;
  else if (kind == GAMES) c = mix(neon, vec3(1.0), 0.5) * 1.2;
  else if (kind == BOUTIQUE) c = vec3(1.0, 0.85, 0.7) * 0.3;
  else if (kind == DRUGSTORE) c = vec3(1.0, 0.95, 0.7) * 1.2;
  else if (kind == CAFE) c = vec3(1.0, 0.65, 0.35) * 0.55;
  else if (kind == BAR) c = neon * 0.25;
  else if (kind == VENDING) c = mix(vec3(0.9, 0.95, 1.0), vec3(1.0, 0.25, 0.2), step(0.5, nsH21(id + 2.2))) * 0.5;
  return c;
}

vec3 nsShopLight(float n, float s, float stDistrict) {
  return nsShopColour(n, s, stDistrict) * 0.8 * rvReadInput(16.0) * (1.0 + rvReadInput(17.0));
}

float nsStringZ(float m) { return m * 2.0 * UNIT + 2.1; }
bool nsStringOn(float m) {
  float n = floor(nsStringZ(m) / UNIT);
  return !nsCrossing(n) && nsLanternBlock(n) && nsH21(vec2(m, 31.7)) < 0.85;
}
float nsStringY(float m, float x) {
  float x1 = x / HALF;
  return 5.2 + 0.9 * nsH21(vec2(m, 2.3)) - 0.55 * (1.0 - x1 * x1);
}
vec3 nsLanternColour(float m) {
  return (nsH21(vec2(m, 5.9)) < 0.35) ? vec3(1.0, 0.82, 0.58) * 2.2 : vec3(1.0, 0.3, 0.15) * 2.4;
}

vec3 nsLanternLight(vec3 p) {
  vec3 e = vec3(0.0);
  float m0 = floor((p.z - 2.1) / (2.0 * UNIT));
  for (int mi = 0; mi < 2; mi++) {
    float m = m0 + float(mi);
    if (nsStringOn(m) && abs(p.x) < HALF) {
      float h = nsStringY(m, p.x) - 0.24;
      float dz = nsStringZ(m) - p.z;
      e += nsLanternColour(m) * 0.35 * h / (dz * dz + h * h);
    }
  }
  return e;
}

vec3 nsHeroLight(vec3 p, vec4 stHero) {
  if (stHero.w < 0.5 || stHero.x != HERO_LAMP) {
    return vec3(0.0);
  }
  vec3 lp = vec3(nsLampPole(stHero.z) - stHero.z * 0.2, 4.37, stHero.y * UNIT + 2.25);
  vec3 dl = lp - p;
  float d2 = dot(dl, dl) + 0.5;
  return vec3(1.0, 0.85, 0.62) * 2.5 * max(lp.y - p.y, 0.3) / (d2 * sqrt(d2));
}

vec3 nsStreetLight(vec3 p, bool shops, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality) {
  vec3 e = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1);
  float n0 = floor(p.z / UNIT);
  int rows = (quality < 0.5) ? 1 : 2;
  for (int ii = -2; ii <= 2; ii++) {
    if (abs(float(ii)) > float(rows)) continue;
    float n = n0 + float(ii);
    for (int k = 0; k < 2; k++) {
      float s = float(k) * 2.0 - 1.0;
      float wall = nsWallAt(n, s, stRow0);
      vec3 sp = vec3(s * (wall - 0.1), 1.2, n * UNIT + 0.5 * UNIT);
      vec3 ds = sp - p;
      if (shops) {
        float ds2 = dot(ds, ds) + 1.0;
        e += nsShopLight(n, s, stDistrict) * 1.1 * sp.y / (ds2 * sqrt(ds2));
      }
      vec4 sg = nsSignAt(n, s, stRow0, stHero);
      if (sg.y > 0.0) {
        vec3 lp = vec3(s * (wall - 0.12 - 0.5 * sg.y), 0.5 * (sg.z + sg.w), sg.x);
        vec3 dl = lp - p;
        float dl2 = dot(dl, dl) + 0.5;
        e += nsSignLight(n, s, stDistrict, stDark) * (sg.w - sg.z) * 0.6 * lp.y / (dl2 * sqrt(dl2));
      }
    }
  }
  return e + nsLanternLight(p) + nsHeroLight(p, stHero);
}

#ifndef NS_PASS_GROUND
// ---- Glyph lettering ----

float nsGlyphInk(float face, float w, float ci, vec2 g, bool vertical, float aa, float outline) {
  float id = stWordChar(w, ci);
  if (vertical && id == GLYPH_LONG) {
    id = GLYPH_LONG_V;
  }
  int f = int(clamp(floor(face + 0.5), 0.0, 7.0));
  int blockIdx = f / 4;
  int ch = f - blockIdx * 4;
  float col = id - 16.0 * floor(id / 16.0);
  float row = floor(id / 16.0);
  vec2 cell = vec2(col, row + float(blockIdx) * GLYPH_BLOCK);
  vec2 q = clamp(g, vec2(0.02), vec2(0.98));
  vec2 uv = (cell + q) * GLYPH_CELL / GLYPH_TEX_SIZE;
  float d = 0.0;
  if (ch < 3) {
    vec3 rgb = textureLod(uGlyphs, uv, 0.0).rgb;
    d = (ch == 0) ? rgb.r : ((ch == 1) ? rgb.g : rgb.b);
  } else {
    d = textureLod(uGlyphsA, uv, 0.0).r;
  }
  float per = 1.0 / (2.0 * GLYPH_SPREAD);
  float soft = max(aa * GLYPH_CELL * per * 0.7, 0.008);
  float inside = step(0.0, g.x) * step(g.x, 1.0) * step(0.0, g.y) * step(g.y, 1.0);
  if (outline > 0.0) {
    float halfW = outline * GLYPH_CELL * per;
    return smoothstep(halfW + soft, max(halfW - soft, 0.0), abs(d - 0.5)) * inside;
  }
  return smoothstep(0.5 - soft, 0.5 + soft, d) * inside;
}

float nsFaceOf(vec2 id) {
  float r = nsH21(id + 17.3);
  if (r < 0.06) return FACE_NOTO;
  if (r < 0.3) return FACE_DELA;
  if (r < 0.46) return FACE_REGGAE;
  if (r < 0.56) return FACE_RAMPART;
  if (r < 0.7) return FACE_ROCKNROLL;
  if (r < 0.86) return FACE_ANTIQUE;
  if (r < 0.94) return FACE_MAGIC;
  return FACE_DOT;
}

float nsWordFor(vec2 id, float room) {
  vec2 at = id + rvReadInput(4.0) * vec2(17.13, 3.71);
  for (int k = 0; k < 4; k++) {
    float i = floor(nsH21(at + vec2(float(k) * 5.1, 2.2)) * (SIGN_WORDS + MORE_WORDS));
    float w = (i >= SIGN_WORDS) ? (MORE_FIRST + i - SIGN_WORDS) : i;
    if (stWordLen(w) <= room) {
      return w;
    }
  }
  float r = nsH21(at + 9.4);
  return (r < 0.25) ? 27.0 : ((r < 0.6) ? 23.0 : 5.0);
}

float nsRewritten(float base, float n, vec2 id) {
  float stride = 1.0 + floor(nsH21(id + 31.7) * (n - 1.0));
  return mod(base + rvReadInput(4.0) * stride, n);
}

float nsBigWord(vec2 id, bool pair) {
  float n = pair ? (BIG_WORDS - BIG_SINGLE) : BIG_SINGLE;
  float i = nsRewritten(floor(nsH21(id + 25.3) * n), n, id);
  return BIG_FIRST + (pair ? BIG_SINGLE : 0.0) + i;
}

// Word `w` centred along a run of `span` in square cells of `cell`: `along`
// runs with the text and `across` across it. `len` is `stWordLen(w)`, passed in
// so a caller that already has it does not re-read the state texel.
float nsWordLen(float face, float w, float len, float along, float across, float span, float cell, bool vertical, float aa, float outline) {
  float start = 0.5 * (span - len * cell);
  float ci = floor((along - start) / cell);
  float t = (along - start) / cell - ci;
  vec2 g = vertical ? vec2(across / cell, t) : vec2(t, across / cell);
  return nsGlyphInk(face, w, ci, g, vertical, aa / cell, outline) * step(0.0, ci) * step(ci, len - 1.0);
}

float nsWord(float face, float w, float along, float across, float span, float cell, bool vertical, float aa, float outline) {
  return nsWordLen(face, w, stWordLen(w), along, across, span, cell, vertical, aa, outline);
}

float nsVerticalWord(float face, float w, float x, float v, float width, float height, float aa, float outline) {
  return nsWord(face, w, v, x, height, width, true, aa, outline);
}

float nsHorizontalWord(float face, float w, float x, float y, float width, float height, float aa, float outline) {
  return nsWord(face, w, x, y, width, height, false, aa, outline);
}

// `bg` is `nsNeon(nsH21(id + 4.7), stDistrict)`: callers that have already
// picked the sign's neon (nsPanel, nsBoard, nsBoardFace) pass it in instead of
// the inliner evaluating that hash and palette again.
vec3 nsLettered(vec2 id, vec3 bg, float w, float face, bool vertical, float x, float y, float width, float height, float style, float frameMode, float inset, float aa) {
  float small = min(width, height);
  float rim = (frameMode > 0.5) ? (0.05 * small) : 0.0;
  float bulbs = (frameMode > 1.5) ? 0.11 : 0.0;
  float m = rim + bulbs + 0.06 * small + inset;
  float len = stWordLen(w);
  float ink;
  float shadow = 0.0;
#ifndef RV_T0
  float off = (style > 2.5) ? 0.07 : 0.0;
#endif
  // The word, then its drop shadow, through one nsWord call site.
  float cell = vertical ? min(width - 2.0 * m, (height - 2.0 * m) / len) : min(height - 2.0 * m, (width - 2.0 * m) / len);
  float x0 = vertical ? 0.5 * (width - cell) : m;
  float y0 = vertical ? m : 0.5 * (height - cell);
  float span = vertical ? (height - 2.0 * m) : (width - 2.0 * m);
  ink = 0.0;
#ifdef RV_T0
  ink = nsWordLen(face, w, len, vertical ? (y - y0) : (x - x0), vertical ? (x - x0) : (y - y0), span, cell, vertical, aa, 0.0);
#else
  for (int pass = 0; pass < 2; pass++) {
    if (pass == 1 && !(off > 0.0)) {
      break;
    }
    float shift = (pass == 1) ? off * cell : 0.0;
    float wx = x - x0 - shift;
    float wy = y - y0 - shift;
    float v = nsWordLen(face, w, len, vertical ? wy : wx, vertical ? wx : wy, span, cell, vertical, aa, 0.0);
    if (pass == 0) {
      ink = v;
    } else {
      shadow = v;
    }
  }
#endif
  float edge = min(min(x, width - x), min(y, height - y));
  float line = (frameMode > 0.5) ? smoothstep(0.018 + aa, 0.0, abs(edge - rim - bulbs - 0.035)) : 0.0;
  vec3 white = vec3(1.6, 1.55, 1.45);
  vec3 col;
  if (style < 1.0) {
    float across = vertical ? (x / width) : (y / height);
    float centered = 2.0 * across - 1.0;
    vec3 fill = bg * 1.2 * (0.75 + 0.35 * (1.0 - centered * centered));
    col = mix(mix(fill, (rv_luma(bg) > 0.4) ? vec3(0.02) : white, ink), white, line);
  } else if (style < 2.0) {
    col = vec3(0.012) + bg * 2.6 * max(ink, line);
  } else if (style < 3.0) {
    col = mix(vec3(1.25, 1.2, 1.1), bg * 1.3, max(ink, line));
  } else {
    col = mix(mix(bg * 1.1, vec3(0.02), shadow), white, max(ink, line));
  }
  if (bulbs > 0.0 && edge < rim + bulbs) {
    float along = (min(x, width - x) > min(y, height - y)) ? x : y;
    vec2 f = vec2((fract(along / 0.11) - 0.5) * 0.11, edge - rim - 0.055);
    col = vec3(0.03) + vec3(2.6, 2.1, 1.3) * smoothstep(0.032 + aa, 0.016, length(f));
  }
  return mix(col, vec3(0.035), smoothstep(rim * 0.7 + aa, rim * 0.7, edge) * step(0.5, frameMode));
}

float nsFlicker(vec2 id) {
  float failing = step(0.94, nsH21(id + 7.3));
  return mix(1.0, 0.15 + 0.85 * step(0.35, rv_value_noise(vec2(uTimeInfo.z * 9.0, id.x * 7.0 + id.y))), failing);
}

vec3 nsSignFace(float n, float s, vec3 p, float aa, float stRow0, float stChanges, float stScroll, float stDistrict, float stDark, vec4 stHero) {
  vec2 id = vec2(n, s);
  vec4 sg = nsSignAt(n, s, stRow0, stHero);
  float w = sg.y;
  float h = sg.w - sg.z;
  float a = (nsWallX(n, s) - 0.12) - s * p.x;
  float x = (s > 0.0) ? (w - a) : a;
  float v = sg.w - p.y;
  vec3 bg = nsNeon(nsH21(id + 4.7), stDistrict);
  float glow = nsGlowNow() * (0.7 + 0.45 * nsH21(id + 2.8)) * nsFlicker(id);
  float face = nsFaceOf(id);
  float style = nsH21(id + 6.1);
  vec3 col;
  if (style < 0.5 || (style >= 0.66 && style < 0.9)) {
    // One word, or a stack of words, through one nsLettered call site.
    vec2 lid = id;
    float lv = v;
    float lh = h;
    float word;
    float fr;
    // Only the single-word branch keeps lid == id, so only it can reuse `bg`.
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
  return mix(col * 0.03 + vec3(0.01), col, nsSignLit(id, stDark));
}

vec3 nsBoard(vec2 id, float w, float face, float style, float x, float y, float width, float height, vec3 light, float aa, float stDistrict) {
  vec3 bg = nsNeon(nsH21(id + 4.7), stDistrict);
  float glow = nsGlowNow() * (0.75 + 0.4 * nsH21(id + 2.8)) * nsFlicker(id);
  float ink = nsHorizontalWord(face, w, x, y - 0.1 * height, width, height * 0.8, aa, 0.0);
  vec3 col;
  if (style < 0.5) {
    vec3 text = (rv_luma(bg) > 0.4) ? vec3(0.02) : (vec3(1.5) * glow);
    col = mix(bg * 0.95 * glow, text, ink);
  } else if (style < 1.5) {
    col = vec3(0.015) + bg * 2.6 * glow * ink;
  } else {
    vec3 wood = vec3(0.22, 0.11, 0.05) * (light * 3.0 + vec3(0.01));
    col = mix(wood, vec3(1.2, 1.1, 0.95) * (0.4 + light * 6.0), ink);
  }
  float edge = min(min(x, width - x), min(y, height - y));
  return mix(col, vec3(0.04), smoothstep(0.03 + aa, 0.03, edge));
}

vec3 nsPanel(vec2 id, float x, float y, float w, float h, float aa, float stDistrict, float stDark) {
  float glow = nsGlowNow();
  vec3 col;
  if (h > 1.0 && nsH21(id + 2.9) < 0.25) {
    vec3 nc = nsNeon(nsH21(id + 4.7), stDistrict);
    vec3 nc2 = nsNeon(nsH21(id + 8.8), stDistrict);
    float bars = 32.0;
    float b = floor(x / w * bars);
    float level = rvReadSpectrum(0.06 + 0.8 * (b + 0.5) / bars);
    float height = 1.0 - y / h;
    float cell = rv_band(fract(x / w * bars), 0.12, 0.88, aa * bars / w) * rv_band(fract(y / h * 16.0), 0.15, 0.85, aa * 16.0 / h);
    float on = step(height, level * level * 1.2) * cell;
    col = vec3(0.006, 0.006, 0.01) + mix(nc, nc2, height) * 2.4 * on * glow;
  } else {
    float word = (nsH21(id + 9.9) < 0.5) ? nsBigWord(id, nsH21(id + 9.7) < 0.6) : nsWordFor(id, floor(w / (h * 0.6)));
    float fr = (nsH21(id + 13.1) < 0.25) ? 2.0 : 1.0;
    col = nsLettered(id, nsNeon(nsH21(id + 4.7), stDistrict), word, nsFaceOf(id), false, x, y, w, h, floor(nsH21(id + 3.6) * 4.0), fr, 0.0, aa) * glow * (0.75 + 0.4 * nsH21(id + 2.8)) * nsFlicker(id);
  }
  return mix(col * 0.03 + vec3(0.01), col, nsSignLit(id, stDark));
}

vec3 nsBigScreen(vec2 id, float x, float y, float w, float h, float aa, float stChanges, float stRingTime, float stRingGap, float stScroll, float stDistrict, float stDark) {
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

// ---- Buildings & Facades ----

vec3 nsAlbedoOf(vec2 id) {
  float k = nsH21(id + 3.1);
  if (k < 0.3) return vec3(0.3, 0.29, 0.28);
  if (k < 0.55) return vec3(0.42, 0.36, 0.3);
  if (k < 0.75) return vec3(0.08, 0.09, 0.11);
  return vec3(0.4, 0.17, 0.13);
}

#ifndef NS_PASS_PROPS
vec3 nsStoreys(vec2 id, float k, float u, float y, float hb, vec3 light, float aa) {
  vec3 albedo = nsAlbedoOf(id);
  vec3 c = albedo * light;
  float fl = floor(y / STOREY);
  float fy = y / STOREY - fl;
#ifdef RV_T0
  // T0 draws the fronts flat, as a relief of 0 does, and uses the mean of
  // the wall's stains and of the curtains instead of their noise; after the
  // grade's few steps they read the same, at a fifth of the windows' cost.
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
  // The sign's own neon and lit state, shared by every branch below.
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
      // The izakaya's, cafe's and bar's boards, through one nsBoard call site.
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
    // The doorway and the noren share one band of the front.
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
#endif // !NS_PASS_PROPS

vec3 nsStackFace(float b, float s, float x, float y, float width, float height, float aa, float stDistrict, float stDark) {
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

vec4 nsBigFace(vec2 id, float x, float y, vec2 sz, float aa, float stDistrict, float stDark) {
  float shape = nsBigShape(id);
  float style = floor(nsH21(id + 3.6) * 4.0);
  float glow = nsGlowNow() * (0.8 + 0.35 * nsH21(id + 2.8)) * nsFlicker(id);
  float cover = 1.0;
  // A box, or a disc or diamond inset in its sign, through one nsLettered call
  // site.
  bool boxed = shape < 0.5 || shape > 2.5;
  bool disc = shape < 1.5;
  float fr = boxed ? ((nsH21(id + 13.1) < 0.3) ? 2.0 : 1.0) : 0.0;
  float inset = boxed ? 0.0 : (disc ? 0.15 : 0.25) * sz.x;
  vec3 col = nsLettered(id, nsNeon(nsH21(id + 4.7), stDistrict), nsBigWord(id, shape > 2.5), nsFaceOf(id), true, x, y, sz.x, sz.y, style, fr, inset, aa) * glow;
  if (!boxed) {
    vec2 q = vec2(x, y) - 0.5 * sz;
    float r = 0.5 * sz.x;
    float sd = disc ? (length(q) - r) : ((abs(q.x) + abs(q.y) - r) * 0.7071);
    col = mix(col, vec3(1.6, 1.55, 1.45) * glow, smoothstep(0.022 + aa, 0.0, abs(sd + 0.1)));
    col = mix(col, vec3(0.035), smoothstep(-0.05 - aa, -0.05, sd));
    cover = smoothstep(aa, -aa, sd);
  }
  return vec4(mix(col * 0.03 + vec3(0.01), col, nsSignLit(id, stDark)), cover);
}

#ifndef NS_PASS_PROPS
vec3 nsFacade(float n, float s, float u, float y, float aa, float stRow0, float stChanges, float stRingTime, float stRingGap, float stScroll, float stDistrict, float stDark, vec4 stHero) {
  vec2 id = vec2(n, s);
  float hb = nsHeightOf(int(s), n);
  vec4 sg = nsSignAt(n, s, stRow0, stHero);
  float nearSign = (sg.y > 0.0) ? (exp(-abs(n * UNIT + u - sg.x) * 0.9) * smoothstep(sg.z - 2.0, sg.z, y) * smoothstep(sg.w + 2.0, sg.w, y)) : 0.0;
  vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) + nsShopLight(n, s, stDistrict) * 0.12 * exp(-max(y - 2.5, 0.0) * 0.45) + nsSignLight(n, s, stDistrict, stDark) * 0.08 * nearSign;
  float along = (s > 0.0) ? (UNIT - u) : u;
  if (y < 3.1) {
    float foot = 0.7 + 0.3 * smoothstep(0.0, 0.35, y);
    return nsShopFront(n, s, u, along, y, light, aa, stDistrict, stDark) * (0.3 + 0.7 * rv_band(u, 0.08, UNIT - 0.08, aa)) * foot;
  }
  vec2 span = nsRowSpan(n, s);
  vec2 bid = vec2(span.x, s);
  float width = span.y * UNIT;
  float ub = n * UNIT + u - span.x * UNIT;
  float ab = (s > 0.0) ? (width - ub) : ub;
  float kind = nsFrontKind(n, s);
  vec3 c = vec3(0.0);
  // Which floors the front shows: a big screen, a panel, or windows (whose
  // look `windows` picks), drawn through one nsStoreys call site.
  float windows = -1.0;
  if (kind < 0.16 && hb > 12.0) {
    float top = min(hb - 1.2, 3.4 + 4.0 * STOREY);
    c = nsAlbedoOf(bid) * light * 0.5;
    if (y > 3.4 && y < top && ab > 0.3 && ab < width - 0.3) {
      c = nsBigScreen(bid, ab - 0.3, top - y, width - 0.6, top - 3.4, aa, stChanges, stRingTime, stRingGap, stScroll, stDistrict, stDark);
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
    // T0 leaves out the lettered panels on upper floors; those floors show
    // their windows.
    if (nsH21(fid) < 0.22 && fl < 3.0 && y < hb - 0.6) {
      c = nsPanel(fid, along - 0.25, (0.88 - fy) * STOREY, UNIT - 0.5, 0.76 * STOREY, aa, stDistrict, stDark);
    } else
#endif
    {
      windows = nsH21(bid + 3.1);
    }
  }
  if (windows >= 0.0) {
    c = nsStoreys(bid, windows, ub, y - 0.1, hb, light, aa);
    if (kind < 0.32) {
      c *= 0.5;
      float k = floor(ub / 0.75);
      float x = fract(ub / 0.75) - 0.5;
      float tube = smoothstep(0.06 + aa, 0.0, abs(x)) * rv_band(y, 3.3, hb - 0.8, aa) * step(0.5, k) * step(k, width / 0.75 - 1.5);
      c += nsNeon(nsH21(vec2(k, span.x) + 5.5), stDistrict) * 3.0 * tube * nsSignLit(bid, stDark);
    } else if (kind >= 0.47 && kind < 0.6) {
      float fy = fract((y - 0.1) / STOREY);
      float ac = rv_band(fract(ub / 1.5), 0.55, 0.85, aa / 1.5) * rv_band(fy, 0.24, 0.4, aa / STOREY)
        * step(nsH21(vec2(floor(ub / 1.5), floor((y - 0.1) / STOREY)) + bid), 0.5);
      c = mix(c, vec3(0.5, 0.5, 0.48) * light * 2.0 + vec3(0.006), ac);
    }
  }
  float corner = 0.7 + 0.3 * smoothstep(0.0, 0.4, min(ub, width - ub));
  float under = 0.6 + 0.4 * smoothstep(3.1, 3.7, y);
  c *= (0.3 + 0.7 * rv_band(ub, 0.08, width - 0.08, aa)) * corner * under;
#ifndef RV_T0
  // T0 leaves out the big signboards and the stacked signs on the fronts,
  // the costliest objects there to compile and to draw.
  vec4 st = nsStackOf(n, s);
  vec4 bx = nsBigBoxOf(n, s, st);
  if (bx.z > 0.0 && ab > bx.x && ab < bx.x + bx.z && y < bx.y && y > bx.y - bx.w) {
    vec4 sign = nsBigFace(bid, ab - bx.x, bx.y - y, bx.zw, aa, stDistrict, stDark);
    c = mix(c, sign.rgb, sign.a);
  }
  if (st.y > 0.0 && ab > st.x && ab < st.x + st.y && y > st.z && y < st.w) {
    c = nsStackFace(span.x, s, ab - st.x, st.w - y, st.y, st.w - st.z, aa, stDistrict, stDark);
  }
#endif
  return c;
}

vec3 nsRoof(int i, float n, vec2 xz, vec2 sz, float aa) {
  vec2 id = vec2(float(i) * 7.3, n);
  vec3 c = vec3(0.035, 0.035, 0.04);
  float edge = min(min(xz.x, sz.x - xz.x), min(xz.y, sz.y - xz.y));
  c = mix(c, vec3(0.08, 0.08, 0.09), rv_band(edge, 0.0, 0.25, aa));
  vec2 cell = floor(xz / 1.5);
  vec2 f = fract(xz / 1.5) - 0.5;
  float boxOn = step(nsH21(cell + id), 0.18) * step(0.6, edge);
  c = mix(c, vec3(0.12, 0.12, 0.13), boxOn * smoothstep(0.3 + aa, 0.3 - aa, max(abs(f.x), abs(f.y))));
  float beacon = step(nsH21(id + 4.4), 0.3) * smoothstep(0.25 + aa, 0.0, length(xz - vec2(0.4)));
  float period = 0.9 + 0.3 * nsH21(id + 6.6);
  float rise = 0.5 - 0.5 * cos(6.2832 * fract(uTimeInfo.z / period + nsH21(id + 5.5)));
  c += vec3(5.0, 0.4, 0.25) * beacon * (0.3 + 1.7 * rise * rise);
  return c;
}

vec3 nsCityWall(int i, float n, vec3 p, float kind, float aa) {
  float hb = nsHeightOf(i, n);
  vec2 id = vec2(float(i) * 7.3, (i > 1 || i < -1) ? floor(n * 0.5) : n);
  float u = (kind < 1.5) ? p.z : abs(p.x);
  vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) + vec3(0.025, 0.018, 0.012) * exp(-p.y * 0.08);
  return nsStoreys(id, nsH21(id + 3.1), u, p.y, hb, light, aa);
}
#endif // !NS_PASS_PROPS

// ---- Detail object faces ----
#ifndef NS_PASS_ARCH

vec3 nsSignalFace(float part, float s, float zp, vec3 p, float aa, float stSignal, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality, vec3 street) {
  vec3 light = street * 0.3 * exp(-p.y * 0.15) + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 3.0;
  bool go = stSignal > 0.5;
  if (part < 0.5) return vec3(0.32, 0.33, 0.35) * light;
  if (part < 1.5) {
    vec3 c = vec3(0.12, 0.13, 0.14) * light;
    if (p.z < zp - 0.085) {
      vec2 q = vec2(p.x - nsSignalHead(s), p.y - 5.15);
      float k = clamp(floor(q.x / 0.4 + 0.5), -1.0, 1.0);
      float r = length(vec2(q.x - 0.4 * k, q.y));
      vec3 lamp = go ? (vec3(0.15, 1.0, 0.75) * 4.5) : vec3(0.01, 0.035, 0.03);
      if (k > 0.5) lamp = (!go) ? vec3(6.0, 0.3, 0.1) : vec3(0.05, 0.004, 0.002);
      else if (k > -0.5) lamp = vec3(0.05, 0.035, 0.0);
      c = mix(c, vec3(0.01), smoothstep(0.17 + aa, 0.17, r));
      c = mix(c, lamp, smoothstep(0.135 + aa, 0.135, r));
    }
    return c;
  }
  if (part < 2.5) return vec3(0.1, 0.105, 0.11) * light;
  if (part < 3.5) {
    vec3 c = vec3(0.06) * light;
    if (abs(p.x - (nsSignalPole(s) - s * 0.34)) < 0.01) {
      bool top = p.y > 2.65;
      vec2 f = vec2(p.z - zp, p.y - (top ? 2.83 : 2.47));
      float man = min(length(f - vec2(0.0, 0.1)) - 0.035, rv_sd_box(f + vec2(0.0, 0.03), vec2(0.04, 0.09)));
      vec3 colour = top ? vec3(5.0, 0.3, 0.12) : vec3(0.1, 1.0, 0.75) * 3.5;
      c = mix(c, vec3(0.01), rv_band(f.y, -0.15, 0.15, aa) * rv_band(f.x, -0.15, 0.15, aa));
      c = mix(c, (top == go) ? colour : (colour * 0.015), smoothstep(aa, -aa, man));
    }
    return c;
  }
  if (p.z < zp - 0.125) {
    vec2 q = vec2(p.x - (nsSignalPole(s) - s * 0.33), p.y - 3.825);
    float tri = step(-0.15, q.y) * step(abs(q.x), 0.19 * (0.18 - q.y) / 0.33);
    return mix(vec3(0.03, 0.12, 0.6), vec3(0.85), tri) * (light * 1.5 + vec3(0.03));
  }
  return vec3(0.3) * light;
}

vec3 nsLampFace(float part, float s, float zp, vec3 p, float aa, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality, vec3 street) {
  vec3 light = street * 0.3 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 3.0;
  if (part < 0.5) return vec3(0.1, 0.13, 0.12) * light;
  if (part < 1.5) return vec3(2.6, 2.25, 1.7) * (0.75 + 0.3 * sat((4.53 - p.y) / 0.32));
  float a = s * (nsLampPole(s) - p.x);
  float ink = nsVerticalWord(FACE_DELA, 32.0, a - 0.16, 3.85 - p.y, 0.28, 1.2, aa, 0.0);
  return mix(vec3(0.55, 0.05, 0.04), vec3(0.9, 0.88, 0.82), ink) * (light * 2.0 + vec3(0.25, 0.2, 0.15));
}

vec3 nsMamachariFace(float part, float n, float s, vec3 p, float aa, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality, vec3 street) {
  vec3 light = street * 0.35 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 3.0;
  int pIdx = int(clamp(floor(nsH21(vec2(n, s) + 7.7) * 4.0), 0.0, 3.0));
  vec3 paint = nsBikePaint(pIdx);
  if (part < 0.5) return paint * light * 1.2;
  if (part < 1.5) return vec3(0.02) * light;
  if (part < 2.5) {
    vec3 steel = vec3(0.5, 0.52, 0.55) * light;
    float u = s * (s * (nsWallX(n, s) - 0.55) - p.x);
    if (u > 0.92 && p.y > 0.79) {
      vec2 g = vec2((abs(p.z - (n * UNIT + 2.25)) > 0.175) ? u : p.z, p.y) / 0.045;
      float wire = max(rv_band(fract(g.x), 0.0, 0.22, aa / 0.045), rv_band(fract(g.y), 0.0, 0.22, aa / 0.045));
      return mix(vec3(0.012), steel, max(wire, smoothstep(0.3, 0.6, aa / 0.045)));
    }
    return steel;
  }
  if (part < 3.5) return vec3(0.04, 0.03, 0.025) * light;
  return paint * 0.8 * light;
}

vec3 nsHeroFace(float n, float s, float part, vec3 p, float aa, float stSignal, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality, vec3 street) {
  float kind = stHero.x;
  if (kind == HERO_BIKE) return nsMamachariFace(part, n, s, p, aa, stRow0, stDistrict, stDark, stHero, quality, street);
  if (kind == HERO_SIGNAL) return nsSignalFace(part, s, n * UNIT + 1.2, p, aa, stSignal, stRow0, stDistrict, stDark, stHero, quality, street);
  return nsLampFace(part, s, n * UNIT + 2.25, p, aa, stRow0, stDistrict, stDark, stHero, quality, street);
}

vec3 nsPoleFace(vec3 p, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality, vec3 street) {
  vec3 light = street * 0.5 * exp(-p.y * 0.12) + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1);
  vec3 albedo = mix(vec3(0.35, 0.34, 0.32), vec3(0.6, 0.55, 0.4), rv_band(p.y, 1.4, 2.2, 0.01) * 0.6);
  return albedo * light;
}

vec3 nsPersonFace(float m, float k, vec3 p, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality, vec3 street) {
  vec2 id = vec2(m, k * 3.3);
  float pace = (k < 0.5) ? 1.25 : ((k < 1.5) ? -1.15 : 0.95);
  float wx = pace * uTimeInfo.z;
  float x = (nsH21(id + 4.4) * 2.0 - 1.0) * (ROAD - 0.3);
  float z = (m + nsH21(id + 3.3)) * UNIT + wx;
  float h = 1.55 + 0.3 * nsH21(id + 5.5);
  float ph = abs(wx) * 2.6 + nsH21(id) * 6.28;
  vec2 id2 = vec2(m, k);
  vec2 q = vec2(p.x - x, p.y);
  float sd = nsFigure(q, h, ph, nsH21(id2 + 9.1));
  vec3 clothes = mix(vec3(0.02, 0.02, 0.024), vec3(0.07, 0.055, 0.045), nsH21(id2 + 8.8));
  vec3 light = street * 0.3 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1);
  float rim = smoothstep(-0.025, 0.0, sd) * smoothstep(0.6, 1.4, q.y);
  float _unusedZ = z;
  return clothes * light + light * rim * 0.25 + _unusedZ * 0.0;
}

vec3 nsAwningFace(float n, float s, vec3 p, float axis, vec3 d, float stDistrict) {
  vec2 id = vec2(n, s);
  vec3 canvas = mix(nsNeon(nsH21(id + 7.7), stDistrict), vec3(0.9), 0.25);
  float stripe = step(0.5, fract((p.z - n * UNIT) / 0.45));
  vec3 cloth = mix(canvas, vec3(0.85, 0.82, 0.78), stripe * 0.7);
  vec3 shop = nsShopLight(n, s, stDistrict);
  if (axis > 2.5) {
    return (d.y > 0.0) ? (cloth * shop * 0.6 + cloth * 0.01) : (cloth * 0.03);
  }
  return cloth * (0.04 + 0.3 * rv_luma(shop));
}

vec3 nsFrontPartFace(float n, float s, float part, vec3 p, vec3 dn, float aa, float stDistrict, float stDark) {
  float piece = floor(part + 1e-3);
  float face = floor(fract(part) * 10.0 + 0.5);
  vec2 span = nsRowSpan(n, s);
  vec2 bid = vec2(span.x, s);
  vec3 below = nsShopColour(n, s, stDistrict) * 0.12 * exp(-max(p.y - 2.5, 0.0) * 0.45);
  vec3 ambient = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1);
  vec3 skyCol = rvReadParam(30.0) * vec3(0.75, 0.85, 1.25) * 3.0;
  vec3 light = ambient + below * 0.6 + skyCol * 0.25;
  if (face > 2.5) {
    light = (dn.y < 0.0) ? (ambient + skyCol) : (ambient * 0.5 + below * 1.4);
  }
  if (piece > 3.5) {
    bool big = face > 5.5;
    float depth = big ? 0.22 : 0.3;
    float w = nsWallX(n, s);
    if (!(abs(face - (big ? 6.0 : 1.0)) < 0.5 && abs(s * p.x - (w - depth)) < 0.02)) {
      return vec3(0.03) * light;
    }
    float width = span.y * UNIT;
    float ub = p.z - bid.x * UNIT;
    float ab = (s > 0.0) ? (width - ub) : ub;
    vec4 st = nsStackOf(n, s);
    if (big) {
      vec4 bx = nsBigBoxOf(n, s, st);
      return nsBigFace(bid, ab - bx.x, bx.y - p.y, bx.zw, aa, stDistrict, stDark).rgb;
    }
    return nsStackFace(bid.x, s, ab - st.x, st.w - p.y, st.y, st.w - st.z, aa, stDistrict, stDark);
  }
  if (piece > 2.5) return vec3(0.06, 0.06, 0.07) * light;
  if (piece > 1.5) return vec3(0.18, 0.2, 0.24) * light;
  if (piece > 0.5) {
    float post = rv_band(fract(p.z / 0.9), 0.0, 0.06, aa / 0.9);
    float rim = 1.0 - rv_band(fract((p.y - 3.3) / STOREY) * STOREY, 0.2, 1.05, aa);
    return mix(vec3(0.35, 0.38, 0.42), nsAlbedoOf(bid) * 1.2, max(post, rim)) * light;
  }
  return nsAlbedoOf(bid) * 1.15 * light;
}

vec3 nsVendingFace(float n, float s, float k, vec3 p, float aa, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality, vec3 street) {
  vec2 id = vec2(n * 3.0 + k, s);
  vec3 body = nsVendingBody(int(clamp(floor(nsH21(id + 98.3) * 4.0), 0.0, 3.0)));
  vec3 light = street * 0.25 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0;
  float w = nsWallX(n, s);
  bool front = abs(p.x - s * (w - 0.75)) < 0.01;
  if (!front) return body * light;
  float z0 = n * UNIT + 0.5 + k * 0.95;
  float u = p.z - z0;
  vec3 c = body * light;
  float glass = rv_band(u, 0.08, 0.82, aa) * rv_band(p.y, 0.95, 1.75, aa);
  if (glass > 0.0) {
    float row = floor((p.y - 0.95) / 0.27);
    float fy = fract((p.y - 0.95) / 0.27);
    float col = floor((u - 0.08) / 0.09);
    float fx = fract((u - 0.08) / 0.09);
    float bottle = rv_band(fx, 0.2, 0.8, aa / 0.09) * rv_band(fy, 0.12, 0.7, aa / 0.27);
    vec3 drink = nsVendingHue(int(clamp(floor(nsH21(vec2(col, row) + id) * 5.0), 0.0, 4.0)));
    c = mix(c, mix(vec3(1.1, 1.1, 1.05), drink, bottle), glass);
  }
  c = mix(c, vec3(0.9, 0.5, 0.2) * 1.2, rv_band(u, 0.1, 0.8, aa) * rv_band(p.y, 0.88, 0.92, aa) * step(0.5, fract(u / 0.09)));
  c = mix(c, vec3(0.01), rv_band(u, 0.15, 0.75, aa) * rv_band(p.y, 0.2, 0.45, aa));
  return c;
}

vec3 nsBannerFace(float n, float s, float j, float a, vec3 p, float aa, bool pole, float stSway, float stDistrict) {
  vec3 light = nsShopColour(n, s, stDistrict) * 0.5 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0;
  if (pole) return vec3(0.3) * light;
  vec2 id = vec2(n * 2.0 + j, s);
  int pick = int(clamp(floor(nsH21(id + 4.1) * 5.0), 0.0, 4.0));
  vec3 cloth = nsBannerCloth(pick);
  vec3 ink = (pick == 1 || pick == 2) ? vec3(0.05, 0.03, 0.03) : vec3(0.95, 0.93, 0.88);
  int wIdx = int(floor(nsRewritten(floor(nsH21(id + 5.7) * 5.0), 5.0, id) + 0.5));
  float w = nsBannerWord(wIdx);
  float x = (s > 0.0) ? (0.43 - a) : (a - 0.05);
  float letters = nsVerticalWord(FACE_NOTO, w, x, 1.95 - p.y, 0.38, 1.3, aa, 0.0);
  float flap = 0.85 + 0.15 * sin(a * 18.0 - uTimeInfo.z * 4.0 + j * 2.0) * (0.3 + 2.0 * abs(stSway));
  return mix(cloth, ink, letters) * light * flap;
}

vec3 nsShrineFace(float n, float s, float part, vec3 p, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality, vec3 street) {
  vec3 light = street * 0.4 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0;
  float piece = floor(part);
  float face = floor(fract(part) * 10.0 + 0.5);
  if (piece > 4.5) {
    float v = (p.y - 1.17) / 0.13;
    float ribs = 0.75 + 0.25 * cos(v * 18.0);
    return (abs(v) > 0.8) ? vec3(0.02) : (vec3(2.2, 0.35, 0.12) * ribs * (1.1 - 0.5 * v * v));
  }
  if (piece > 3.5) return ((face > 2.5) ? vec3(0.02) : vec3(0.55, 0.06, 0.025)) * light;
  if (piece > 2.5) return vec3(0.55, 0.06, 0.025) * light;
  if (piece > 1.5) return vec3(0.05, 0.05, 0.055) * light;
  if (piece > 0.5) {
    float w = s * nsWallX(n, s);
    bool front = face < 1.5 && abs(p.x - (w - s * 0.8)) < 0.02;
    float glow = (front ? 1.0 : 0.0) * smoothstep(0.25, 0.0, abs(p.z - (n * UNIT + 2.25))) * smoothstep(0.3, 0.0, abs(p.y - 0.85));
    return vec3(0.22, 0.13, 0.07) * light + vec3(1.0, 0.55, 0.2) * 1.5 * glow;
  }
  return vec3(0.32, 0.31, 0.3) * light;
}

vec3 nsArchFace(float n, float part, vec3 p, float aa, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality, vec3 street) {
  vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0 + street * 0.2;
  if (part < 0.5 || part > 1.5) return vec3(0.12, 0.12, 0.13) * light;
  float z0 = n * UNIT + 0.4;
  vec3 c = vec3(0.5, 0.03, 0.03) * (light + vec3(0.08, 0.01, 0.01));
  float bulbRow = min(abs(p.y - 5.7), abs(p.y - 6.9));
  float bulb = smoothstep(0.05 + aa, 0.03, length(vec2(fract(p.x / 0.3 + 0.5) - 0.5, bulbRow / 0.3) * 0.3));
  c += vec3(1.0, 0.75, 0.4) * 3.0 * bulb;
  if (p.z < z0 + 0.02) {
    float name = 33.0 + floor(nsH21(vec2(floor(n / BLOCK), 62.7)) * 4.0);
    float h = 0.8;
    float ln = stWordLen(name);
    float left = -0.5 * (ln + 3.0) * h;
    float v = 6.7 - p.y;
    float firstW = nsHorizontalWord(FACE_NOTO, name, p.x - left, v, ln * h, h, aa, 0.0);
    float secondW = nsHorizontalWord(FACE_NOTO, 32.0, p.x - left - ln * h, v, 3.0 * h, h, aa, 0.0);
    c = mix(c, vec3(1.6, 1.5, 1.4), max(firstW, secondW));
  }
  return c;
}

vec3 nsStreetToriiFace(float piece, float face, vec3 p, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality, vec3 street) {
  vec3 albedo = (piece > 1.5 && face > 2.5) ? vec3(0.02) : vec3(0.55, 0.06, 0.025);
  float dim = (face > 2.5) ? 0.6 : ((face < 1.5) ? 1.0 : 0.8);
  vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 4.0 + street * 0.3 * exp(-p.y * 0.25) + vec3(0.45, 0.24, 0.12) * 0.6 * exp(-p.y * 0.5);
  return albedo * light * dim;
}

vec3 nsBoardFace(float n, float s, vec3 p, float aa, float stDistrict, float stDark) {
  vec2 id = vec2(n, s);
  vec3 light = nsShopColour(n, s, stDistrict) * 0.6 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0;
  vec4 b = nsBoardOf(n, s);
  float hz = nsBoardDepth(b);
  float x = p.x - (b.x - b.z);
  bool front = abs(abs(p.z - b.y) - hz) < 0.01;
  if (hz > 0.15) {
    if (p.z > b.y - hz + 0.01) return vec3(0.2, 0.13, 0.07) * light;
    float frameBand = 1.0 - rv_band(x, 0.04, 0.44, aa) * rv_band(p.y, 0.1, b.w - 0.04, aa);
    int wi = int(floor(nsRewritten(floor(nsH21(id + 94.3) * 6.0), 6.0, id) + 0.5));
    float w = nsBoardWord(wi);
    float chalk = nsVerticalWord(FACE_MAGIC, w, x - 0.08, b.w - 0.08 - p.y, 0.32, 0.5, aa, 0.0);
    float menu = rv_band(p.y, 0.16, 0.34, aa) * rv_band(fract((p.y - 0.16) / 0.06), 0.4, 0.6, aa / 0.06) * rv_band(x, 0.1, 0.38, aa);
    vec3 c = mix(vec3(0.03, 0.05, 0.04), vec3(0.85, 0.85, 0.8), max(chalk, menu * 0.6) * 0.9);
    c = mix(c, vec3(0.25, 0.15, 0.08), frameBand);
    return c * light;
  }
  float glow = nsGlowNow() * (0.8 + 0.3 * nsH21(id + 2.8));
  if (p.y > b.w - 0.01 || p.y < 0.1) return vec3(0.03) * light;
  if (!front) return nsNeon(nsH21(id + 4.7), stDistrict) * 0.35 * glow;
  float word = (nsH21(id + 9.9) < 0.45) ? nsBigWord(id, nsH21(id + 9.7) < 0.5) : nsWordFor(id, 4.0);
  float fr = (nsH21(id + 13.1) < 0.2) ? 2.0 : 1.0;
  vec3 col = nsLettered(id, nsNeon(nsH21(id + 4.7), stDistrict), word, nsFaceOf(id), true, x, b.w - p.y, 2.0 * b.z, b.w - 0.1, floor(nsH21(id + 3.6) * 4.0), fr, 0.0, aa) * glow;
  return mix(col * 0.03 + vec3(0.01), col, nsSignLit(id, stDark));
}

vec3 nsBikeFace(float n, float s, float k, vec3 p, float stRow0, float stDistrict, float stDark, vec4 stHero, float quality, vec3 street) {
  vec3 light = street * 0.3 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1);
  vec3 paint = (nsH21(vec2(n * 3.0 + k, s) + 7.7) < 0.3) ? vec3(0.35, 0.06, 0.05) : vec3(0.3, 0.3, 0.32);
  return paint * light * 0.8;
}
#endif // !NS_PASS_ARCH
#endif

// ---- Sky, fog, wires, strings & wet ground ----

#if !defined(NS_PASS_ARCH) && !defined(NS_PASS_PROPS)
vec3 nsSky(vec3 d, float quality) {
  float up = d.y;
  vec3 c = mix(vec3(0.06, 0.047, 0.038), vec3(0.007, 0.009, 0.016), smoothstep(-0.02, 0.5, up));
  if (up < 0.0 || up >= 0.6) return c;
  vec2 q = d.xz / max(up, 0.05);
  int octaves = (quality < 0.25) ? 2 : ((quality < 0.75) ? 3 : 4);
  float cloud = smoothstep(-0.1, 0.5, rv_fbm(q * 0.25 + vec2(uTimeInfo.z * 0.01, 0.0), octaves));
  c += vec3(0.05, 0.04, 0.032) * cloud * smoothstep(0.6, 0.05, up) * step(0.0, up);
  return c;
}
#endif

vec3 nsFogged(vec3 c, float dist, vec3 d) {
  vec3 haze = mix(vec3(0.055, 0.045, 0.04), vec3(0.02, 0.022, 0.03), smoothstep(0.0, 0.4, d.y));
  return mix(c, haze, 1.0 - exp(-dist * 0.012 * rvReadParam(40.0)));
}

#if !defined(NS_PASS_GROUND) && !defined(NS_PASS_ARCH)
float nsWires(vec3 o, vec3 d, float tmax, float pix) {
  float len = length(d);
  vec2 dxy = d.xy;
  float dd = dot(dxy, dxy);
  if (dd < 1e-6) return 0.0;
  // Every wire hangs at 7.1 or higher. A ray that stays further below them
  // than a wire's radius plus its widest footprint misses them all.
  float highest = max(o.y, o.y + d.y * tmax);
  if (7.1 - highest > 0.015 + tmax * len * pix + 0.01) return 0.0;
  float cover = 0.0;
  for (int ki = 0; ki < 6; ki++) {
    float k = float(ki);
    float s = (ki < 3) ? 1.0 : -1.0;
    float j = k - 3.0 * floor(k / 3.0);
    float x0 = nsPoleX(s) + s * (0.35 * j - 0.35);
    float y0 = 7.6 + 0.45 * j;
    float t = dot(vec2(x0, y0) - o.xy, dxy) / dd;
    vec3 p = o + d * t;
    float f = fract((p.z - 0.35) / (2.0 * UNIT));
    // The catenary's sag: `w * w` rather than `pow(x, 2.0)`, whose base is
    // negative for f < 0.5, where pow is undefined.
    float w = 2.0 * f - 1.0;
    float y = y0 - 0.5 * (1.0 - w * w);
    t = dot(vec2(x0, y) - o.xy, dxy) / dd;
    p = o + d * t;
    if (t <= 0.0 || t > tmax) continue;
    float footprint = t * len * pix;
    float r = 0.015;
    float dist = length(p.xy - vec2(x0, y));
    if (dist >= r + footprint || nsLanternBlock(floor(p.z / UNIT))) continue;
    cover = max(cover, smoothstep(r + footprint, 0.0, dist) * min(2.0 * r / (r + footprint), 1.0));
  }
  return cover;
}

vec4 nsStrings(vec3 o, vec3 d, float tmax, float pix, float stSway) {
  if (d.z < 1e-3) return vec4(0.0);
  float len = length(d);
  // Every string's wire runs between 4.65 and 6.1 (nsStringY over the
  // street). A ray that stays further from that band than the widest reach
  // the loop below tests against meets no string.
  float widest = 0.6 + 1.4 * tmax * len * pix + 0.01;
  float lowest = min(o.y, o.y + d.y * tmax);
  float highest = max(o.y, o.y + d.y * tmax);
  if (4.65 - highest > widest || lowest - 6.1 > widest) return vec4(0.0);
  float m0 = floor((o.z - 2.1) / (2.0 * UNIT));
  if ((nsStringZ(m0 + 1.0) - o.z) / d.z > tmax) return vec4(0.0);
  for (int ii = 0; ii < 12; ii++) {
    float m = m0 + float(ii);
    float t = (nsStringZ(m) - o.z) / d.z;
    if (t > tmax) break;
    if (t <= 0.0) continue;
    vec3 p = o + d * t;
    float footprint = t * len * pix;
    float reach = 0.6 + 1.4 * footprint;
    bool steep = abs(d.y) >= 1.4 * len * pix;
    if (steep && ((d.y > 0.0 && p.y - 6.1 >= reach) || (d.y < 0.0 && 4.65 - p.y >= reach))) break;
    if (!nsStringOn(m) || abs(p.x) > HALF) continue;
    float wireY = nsStringY(m, p.x);
    if (abs(p.y - wireY) >= reach) continue;
    float wire = smoothstep(0.012 + footprint, 0.0, abs(p.y - wireY)) * min(0.012 / (0.012 + footprint), 1.0) * 2.0;
    float k = floor(p.x / 0.72 + 0.5);
    float a = stSway * mix(0.7, 1.15, nsH21(vec2(m, k) + 6.1));
    vec2 top = vec2(k * 0.72, nsStringY(m, k * 0.72));
    vec2 c = top + vec2(sin(a), -cos(a)) * 0.24;
    vec2 q = vec2(cos(a) * (p.x - c.x) + sin(a) * (p.y - c.y), -sin(a) * (p.x - c.x) + cos(a) * (p.y - c.y)) / vec2(0.15, 0.21);
    float r = length(q);
    float aa = footprint / 0.15;
    float lantern = smoothstep(1.0 + aa, 1.0 - aa, r) * step(abs(k * 0.72), HALF - 0.4);
    if (lantern > 0.0 || wire > 0.0) {
      vec3 colour = nsLanternColour(m) * (1.3 - 0.6 * r * r) * (0.75 + 0.25 * cos(q.y * 9.0));
      return vec4(colour * lantern, max(lantern, min(wire, 1.0) * 0.9));
    }
  }
  return vec4(0.0);
}
#endif // !NS_PASS_GROUND && !NS_PASS_ARCH

#if !defined(NS_PASS_ARCH) && !defined(NS_PASS_PROPS)
vec4 nsPaving(vec3 p, float n, float aa) {
  float ax = abs(p.x);
  float far = smoothstep(0.01, 0.06, aa);
  if (ax > ROAD && ax < ROAD + 0.24) {
    float slot = rv_band(fract(p.z / 0.035), 0.25, 0.75, aa / 0.035);
    float fr = 1.0 - rv_band(ax, ROAD + 0.025, ROAD + 0.215, aa);
    vec3 steel = mix(vec3(0.11, 0.105, 0.1), vec3(0.012), slot * (1.0 - far) * 0.85);
    return vec4(mix(steel, vec3(0.2, 0.19, 0.18), fr), 0.0);
  }
  if (p.x > 1.55 && p.x < 1.85) {
    float tile = smoothstep(0.004, 0.01 + aa, min(abs(fract(p.z / 0.3) - 0.5), 0.5 - abs(p.x - 1.7) / 0.3) * 0.3);
    bool warn = nsCrossing(n + 1.0) && p.z > (n + 1.0) * UNIT - 0.9;
    float bump;
    if (warn) {
      vec2 q = fract(vec2(p.x - 1.55, p.z) / 0.06) - 0.5;
      bump = smoothstep(0.32, 0.22, length(q));
    } else {
      bump = rv_band(fract((p.x - 1.55) / 0.075), 0.3, 0.7, aa / 0.075);
    }
    vec3 yellow = vec3(0.62, 0.45, 0.04) * (0.85 + 0.25 * bump * (1.0 - far));
    return vec4(mix(vec3(0.08, 0.06, 0.02), yellow, mix(tile, 1.0, far)), 0.0);
  }
  if (nsH21(vec2(n, 3.3)) < 0.4) {
    vec2 c = vec2((nsH21(vec2(n, 4.4)) - 0.5) * 2.4, n * UNIT + 1.0 + 2.5 * nsH21(vec2(n, 5.5)));
    float r = length(p.xz - c);
    if (r < 0.33) {
      vec2 q = (p.xz - c) / 0.05;
      float grip = step(0.5, fract(q.x + 0.5 * floor(q.y))) * rv_band(r, 0.0, 0.25, aa);
      float ring = rv_band(r, 0.26, 0.3, aa);
      vec3 iron = vec3(0.1, 0.095, 0.09) * (1.0 + 0.6 * grip * (1.0 - far)) + vec3(0.08) * ring;
      return vec4(mix(vec3(0.03), iron, smoothstep(0.33, 0.32 - aa, r)), 0.0);
    }
  }
  float row = floor(p.x / 0.1);
  float shift = 0.5 * step(0.25, fract(row * 0.5));
  float zz = p.z / 0.2 + shift;
  float bi = floor(zz);
  vec2 f = vec2(fract(zz) * 0.2, (p.x / 0.1 - row) * 0.1);
  float joint = smoothstep(0.003, 0.009 + aa, min(min(f.x, 0.2 - f.x), min(f.y, 0.1 - f.y)));
  vec2 c = vec2((row + 0.5) * 0.1, (bi + 0.5 - shift) * 0.2);
  float hv = nsH21(vec2(bi, row));
  vec3 block = vec3(0.24, 0.215, 0.19) * (0.94 + 0.1 * hv);
  if (ax > ROAD) {
    vec2 t = abs(fract(p.xz / 0.3) - 0.5) * 0.3;
    float m = smoothstep(0.0, 0.01 + aa, 0.15 - max(t.x, t.y));
    vec3 tile = vec3(0.15, 0.145, 0.14) * (0.95 + 0.1 * nsH21(floor(p.xz / 0.3)));
    return vec4(mix(mix(vec3(0.05), tile, m), tile * 0.9, far), 0.0);
  }
  float zb = c.y - 2.0 * UNIT * floor(c.y / (2.0 * UNIT));
  if (zb < 1.4) {
    float d = abs(c.x) / 1.3 + abs(zb - 0.7) / 0.7;
    block = vec3(0.4, 0.37, 0.32) * (0.96 + 0.06 * hv);
    if (d < 1.0 && d > 0.55) block = vec3(0.3, 0.14, 0.1);
    else if (d <= 0.3) block = vec3(0.46, 0.34, 0.13);
  }
  vec3 col = mix(vec3(0.05, 0.045, 0.04), block, joint);
  return vec4(mix(col, block * 0.88, far), hv + row * 0.37);
}

vec3 nsShopSpill(vec3 p, float stDistrict, float stRow0) {
  vec3 e = vec3(0.0);
  float n0 = floor(p.z / UNIT);
  for (int ii = -1; ii <= 1; ii++) {
    float n = n0 + float(ii);
    for (int k = 0; k < 2; k++) {
      float s = float(k) * 2.0 - 1.0;
      float dx = nsWallAt(n, s, stRow0) - s * p.x;
      if (dx < 0.0) continue;
      float outD = max(max(n * UNIT + 0.3 - p.z, p.z - (n * UNIT + UNIT - 0.3)), 0.0);
      float side = 1.0 - smoothstep(0.0, 0.2 + 0.6 * dx, outD);
      if (side > 1e-4) {
        e += nsShopColour(n, s, stDistrict) * side / (1.0 + 0.3 * dx * dx);
      }
    }
  }
  return e;
}

vec3 nsGroundLight(vec3 p, float stDistrict, vec4 stHero, float stRow0) {
  return rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) + nsShopSpill(p, stDistrict, stRow0) * rvReadParam(37.0) + nsLanternLight(p) * 0.5 + nsHeroLight(p, stHero);
}

struct Blur {
  vec3 o;
  vec3 r;
  float across;
  float up;
};

float nsFacingZ(Blur b, float plane, float x0, float x1, float y0, float y1) {
  float t = (plane - b.o.z) / b.r.z;
  if (t <= 0.05) return 0.0;
  vec3 h = b.o + b.r * t;
  vec2 miss = vec2(h.x - clamp(h.x, min(x0, x1), max(x0, x1)), h.y - clamp(h.y, y0, y1)) / t;
  float cover = min(abs(x1 - x0) / t / (1.8 * b.across), 1.0);
  vec2 q = miss / vec2(b.across, b.up);
  return exp(-dot(q, q)) * cover;
}

float nsFacingX(Blur b, float plane, float z0, float z1, float y0, float y1) {
  float t = (plane - b.o.x) / b.r.x;
  if (t <= 0.05) return 0.0;
  vec3 h = b.o + b.r * t;
  vec2 miss = vec2(h.z - clamp(h.z, z0, z1), h.y - clamp(h.y, y0, y1)) / t;
  vec2 q = miss / vec2(b.across, b.up);
  return exp(-dot(q, q));
}

vec3 nsStreetSheen(vec3 p, vec3 v, vec3 n, float rough, float stRow0, float stDistrict, float stDark, vec4 stHero) {
  Blur b;
  b.o = p;
  b.r = reflect(-v, n);
  b.across = 0.006 + 0.09 * rough;
  b.up = 0.02 + 0.7 * rough;
  if (b.r.y <= 0.0) return vec3(0.0);
  vec3 e = vec3(0.0);
  float z0 = p.z - UNIT;
  float z1 = p.z + b.r.z / max(b.r.y, 0.04) * 14.0 + UNIT;
  float zMin = min(z0, z1);
  float zMax = max(z0, z1);
  float first = floor(zMin / UNIT);
#ifdef RV_T0
  float last = min(floor(zMax / UNIT), first + 5.0);
  for (int nni = 0; nni < 6; nni++) {
#else
  float last = min(floor(zMax / UNIT), first + 11.0);
  for (int nni = 0; nni < 12; nni++) {
#endif
    float nn = first + float(nni);
    if (nn > last) break;
    if (nsCrossing(nn)) continue;
    float mid = nn * UNIT + 0.5 * UNIT;
    float fade = sat((mid - zMin) / UNIT + 0.5) * sat((zMax - mid) / UNIT + 0.5);
    vec3 row = vec3(0.0);
    for (int k = 0; k < 2; k++) {
      float s = float(k) * 2.0 - 1.0;
      float w = nsWallAt(nn, s, stRow0);
      float window = nsFacingX(b, s * w, nn * UNIT + 0.3, nn * UNIT + UNIT - 0.3, 0.2, 2.4);
      if (window > 1e-4) {
        row += nsShopColour(nn, s, stDistrict) * 0.8 * window;
      }
      vec4 sg = nsSignAt(nn, s, stRow0, stHero);
      if (sg.y > 0.0) {
        float x0 = s * (w - 0.12);
        float seen = nsFacingZ(b, sg.x, x0, x0 - s * sg.y, sg.z, sg.w);
        if (seen > 1e-4) {
          row += nsSignColour(nn, s, stDistrict, stDark) * 0.8 * seen;
        }
      }
    }
    e += row * fade;
  }
  float m0 = floor((zMin - 2.1) / (2.0 * UNIT));
#ifdef RV_T0
  for (int mi = 0; mi < 4; mi++) {
#else
  for (int mi = 0; mi < 7; mi++) {
#endif
    float m = m0 + float(mi);
    float sz = nsStringZ(m);
    if (sz >= zMax + UNIT) break;
    if (nsStringOn(m)) {
      float y = nsStringY(m, 0.0) - 0.24;
      float seen = nsFacingZ(b, sz, -HALF, HALF, y - 0.25, y + 0.25);
      if (seen > 1e-4) {
        e += nsLanternColour(m) * 0.45 * seen;
      }
    }
  }
  float f1 = max(1.0 - max(dot(n, v), 0.0), 1e-6);
  float f2 = f1 * f1;
  float fresnel = 0.02 + 0.98 * (f2 * f2 * f1);
  return e * fresnel;
}

void nsGround(vec3 p, float aa, vec4 stHero, out vec3 albedoOut, out vec3 infoOut) {
  float ax = abs(p.x);
  float n = floor(p.z / UNIT);
  vec3 albedo;
  vec2 tilt = vec2(0.0);
  if (!nsCrossing(n) && ax < nsWallX(n, (p.x > 0.0) ? 1.0 : -1.0)) {
    vec4 b = nsPaving(p, n, aa);
    albedo = b.rgb;
    if (nsHeroRow(n, stHero) && stHero.x == HERO_SIGNAL && ax < ROAD) {
      albedo = mix(albedo, vec3(0.55), rv_band(fract(p.x / 0.9), 0.0, 0.5, aa / 0.9) * rv_band(p.z - n * UNIT, 1.7, 4.1, aa));
    }
    tilt = (vec2(nsH21(vec2(b.w, 1.3)), nsH21(vec2(b.w, 7.1))) - 0.5) * 0.06 * (1.0 - smoothstep(0.01, 0.05, aa)) * step(0.001, b.w);
  } else {
    albedo = vec3(0.045, 0.045, 0.05);
    float zl = p.z - n * UNIT;
    if (ax < HALF) {
      float stripe = rv_band(fract(p.x / 0.9), 0.0, 0.5, aa / 0.9) * rv_band(zl, 0.7, 3.8, aa);
      albedo = mix(albedo, vec3(0.55), stripe);
    } else {
      albedo = mix(albedo, vec3(0.5, 0.42, 0.1), rv_band(zl, 2.2, 2.3, aa) * step(0.5, fract(p.x / 3.0)));
    }
  }
  float puddlesP = rvReadParam(35.0);
  float puddle = 0.0;
  if (puddlesP > 0.0) {
#ifdef RV_T0
    puddle = smoothstep(0.08, 0.2, rv_fbm(p.xz * 0.3 + vec2(3.1, 7.7), 2) + puddlesP * 0.25 - 0.2);
#else
    puddle = smoothstep(0.08, 0.2, rv_fbm(p.xz * 0.3 + vec2(3.1, 7.7), 4) + puddlesP * 0.25 - 0.2);
#endif
    tilt = mix(tilt, vec2(rv_noise(p.xz * 6.0 + uTimeInfo.z * 0.7), rv_noise(p.zx * 6.0 - uTimeInfo.z * 0.6)) * 0.008, puddle);
  }
  albedo *= 1.0 - 0.6 * puddle;
  float wet = mix(0.35 * rvReadParam(34.0), 0.8, puddle);
  albedoOut = albedo;
  infoOut = vec3(tilt, wet);
}
#endif // !NS_PASS_ARCH && !NS_PASS_PROPS

#if !defined(NS_PASS_GROUND) && !defined(NS_PASS_ARCH)
vec3 nsSceneShade(
  vec3 d, vec3 dn, vec3 p, float dist, float pix, vec4 things, Hit hit,
  float stRow0, float stChanges, float stRingTime, float stRingGap, float stSway, float stScroll, float stDistrict, float stDark, float stSignal, vec4 stHero, float quality
) {
  // The street light on the ground below the hit, which the heroes, street
  // torii, vending machines, bikes, arches, shrines, people, poles and signals
  // are lit by, is worked out once here so nsStreetLight is inlined once.
  bool streetLit = things.y > 16.5 ||
    (things.y > 14.5 && things.y <= 15.5) ||
    (things.y > 11.5 && things.y <= 13.5) ||
    (things.y > 8.5 && things.y <= 10.5) ||
    (things.y > 4.5 && things.y <= 5.5);
  // Props that nsHitStreet leaves out on T0/T1 are never hit there.
  bool props = !rvLowQuality(quality);
  vec3 street = vec3(0.0);
  if (streetLit) {
    street = nsStreetLight(vec3(p.x, 0.0, p.z), true, stRow0, stDistrict, stDark, stHero, quality);
  }
  if (things.y > 18.5) {
    return nsHeroFace(things.z, things.w, floor((things.y - 19.0) * 100.0 + 0.5), p, dist * pix, stSignal, stRow0, stDistrict, stDark, stHero, quality, street);
  }
  if (things.y > 17.5) {
    return nsStreetToriiFace(floor((things.y - 18.0) * 10.0 + 0.5), things.w, p, stRow0, stDistrict, stDark, stHero, quality, street);
  }
  if (props && things.y > 16.5) {
    return nsVendingFace(floor(things.z), things.w, floor(fract(things.z) * 5.0 + 0.5), p, dist * pix / max(abs(dn.x), 0.15), stRow0, stDistrict, stDark, stHero, quality, street);
  }
  if (props && things.y > 15.5) {
    return nsFrontPartFace(things.z, things.w, (things.y - 16.0) * 10.0, p, dn, dist * pix / max(abs(dn.x), 0.15), stDistrict, stDark);
  }
  if (props && things.y > 14.5) {
    return nsBikeFace(floor(things.z), things.w, floor(fract(things.z) * 5.0 + 0.5), p, stRow0, stDistrict, stDark, stHero, quality, street);
  }
  if (props && things.y > 13.5) {
    return nsBoardFace(things.z, things.w, p, dist * pix / max(abs(dn.z), 0.2), stDistrict, stDark);
  }
  if (things.y > 12.5) {
    return nsArchFace(things.z, (things.y - 13.0) * 10.0, p, dist * pix / max(abs(dn.z), 0.2), stRow0, stDistrict, stDark, stHero, quality, street);
  }
  if (props && things.y > 11.5) {
    return nsShrineFace(things.z, things.w, (things.y - 12.0) * 10.0, p, stRow0, stDistrict, stDark, stHero, quality, street);
  }
  if (props && things.y > 10.5) {
    float j = floor(fract(things.z) * 2.0 + 1e-3);
    float a = (fract(things.z) - 0.5 * j) * 5.0;
    return nsBannerFace(floor(things.z), things.w, j, a, p, dist * pix / max(abs(dn.z), 0.2), things.y > 11.25, stSway, stDistrict);
  }
  if (props && things.y > 9.5) {
    return nsPersonFace(things.z, things.w, p, stRow0, stDistrict, stDark, stHero, quality, street);
  }
  if (things.y > 8.5) {
    return nsPoleFace(p, stRow0, stDistrict, stDark, stHero, quality, street);
  }
  if (things.y > 5.5) {
    return nsAwningFace(things.z, things.w, p, things.y - 5.0, dn, stDistrict);
  }
  if (things.y > 4.5) {
    return nsSignalFace(floor((things.y - 5.0) * 100.0 + 0.5), things.w, things.z * UNIT + 0.25, p, dist * pix, stSignal, stRow0, stDistrict, stDark, stHero, quality, street);
  }
  if (things.y > 3.5) {
    return nsSignFace(things.z, things.w, p, dist * pix / max(abs(dn.z), 0.2), stRow0, stChanges, stScroll, stDistrict, stDark, stHero);
  }
#ifdef NS_PASS_PROPS
  return vec3(0.0);
#else
  if (hit.part > 1.5) {
    vec4 r = nsToriiOf(hit.i, hit.n);
    float up = (p.y - r.w) / max(r.z, 1e-4);
    vec3 albedo = (hit.part > 3.5 && hit.kind > 2.5) ? vec3(0.02) : vec3(0.55, 0.06, 0.025);
    float face = (hit.kind > 2.5) ? 0.6 : ((hit.kind < 1.5) ? 1.0 : 0.8);
    vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 4.0 + vec3(0.45, 0.24, 0.12) * exp(-up * 0.9);
    return albedo * light * face;
  }
  if (hit.part > 0.5) {
    float s = float(hit.i);
    if (hit.kind < 1.5 && ((s > 0.0) == (d.x > 0.0))) {
      vec2 bb = nsBillboardOf(hit.n, s);
      vec2 span = nsRowSpan(hit.n, s);
      float z0 = span.x * UNIT + 0.4;
      float w = span.y * UNIT - 0.8;
      float along = (s > 0.0) ? (w - (p.z - z0)) : (p.z - z0);
      return nsBigScreen(vec2(span.x, s) + 0.71, along, bb.y - p.y, w, bb.y - bb.x, dist * pix / max(abs(dn.x), 0.08), stChanges, stRingTime, stRingGap, stScroll, stDistrict, stDark);
    }
    return vec3(0.015, 0.015, 0.018);
  }
  if (hit.kind > 2.5) {
    vec2 sp = nsColumnSpan(hit.i);
    vec2 xz = vec2(p.x - sp.x, p.z - hit.n * UNIT);
    return nsRoof(hit.i, hit.n, xz, vec2(COL, UNIT), dist * pix / max(abs(dn.y), 0.1));
  }
  bool facesStreet = hit.kind < 1.5 && (hit.i == 1 || hit.i == -1) && ((hit.i > 0) == (d.x > 0.0));
  float grazing = (hit.kind < 1.5) ? abs(dn.x) : abs(dn.z);
  float aa = dist * pix / max(grazing, 0.08);
  if (facesStreet) {
    return nsFacade(hit.n, float(hit.i), p.z - hit.n * UNIT, p.y, aa, stRow0, stChanges, stRingTime, stRingGap, stScroll, stDistrict, stDark, stHero);
  }
  return nsCityWall(hit.i, hit.n, p, hit.kind, aa);
#endif
}
#endif // !NS_PASS_GROUND && !NS_PASS_ARCH

#ifdef NS_PASS_ARCH
vec3 nsArchShade(
  vec3 d, vec3 dn, vec3 p, float dist, float pix, Hit hit,
  float stRow0, float stChanges, float stRingTime, float stRingGap, float stScroll, float stDistrict, float stDark, vec4 stHero
) {
  if (hit.part > 1.5) {
    vec4 r = nsToriiOf(hit.i, hit.n);
    float up = (p.y - r.w) / max(r.z, 1e-4);
    vec3 albedo = (hit.part > 3.5 && hit.kind > 2.5) ? vec3(0.02) : vec3(0.55, 0.06, 0.025);
    float face = (hit.kind > 2.5) ? 0.6 : ((hit.kind < 1.5) ? 1.0 : 0.8);
    vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 4.0 + vec3(0.45, 0.24, 0.12) * exp(-up * 0.9);
    return albedo * light * face;
  }
  if (hit.part > 0.5) {
    float s = float(hit.i);
    if (hit.kind < 1.5 && ((s > 0.0) == (d.x > 0.0))) {
      vec2 bb = nsBillboardOf(hit.n, s);
      vec2 span = nsRowSpan(hit.n, s);
      float z0 = span.x * UNIT + 0.4;
      float w = span.y * UNIT - 0.8;
      float along = (s > 0.0) ? (w - (p.z - z0)) : (p.z - z0);
      return nsBigScreen(vec2(span.x, s) + 0.71, along, bb.y - p.y, w, bb.y - bb.x, dist * pix / max(abs(dn.x), 0.08), stChanges, stRingTime, stRingGap, stScroll, stDistrict, stDark);
    }
    return vec3(0.015, 0.015, 0.018);
  }
  if (hit.kind > 2.5) {
    vec2 sp = nsColumnSpan(hit.i);
    vec2 xz = vec2(p.x - sp.x, p.z - hit.n * UNIT);
    return nsRoof(hit.i, hit.n, xz, vec2(COL, UNIT), dist * pix / max(abs(dn.y), 0.1));
  }
  bool facesStreet = hit.kind < 1.5 && (hit.i == 1 || hit.i == -1) && ((hit.i > 0) == (d.x > 0.0));
  float grazing = (hit.kind < 1.5) ? abs(dn.x) : abs(dn.z);
  float aa = dist * pix / max(grazing, 0.08);
  if (facesStreet) {
    return nsFacade(hit.n, float(hit.i), p.z - hit.n * UNIT, p.y, aa, stRow0, stChanges, stRingTime, stRingGap, stScroll, stDistrict, stDark, stHero);
  }
  return nsCityWall(hit.i, hit.n, p, hit.kind, aa);
}
#endif // NS_PASS_ARCH

#if !defined(NS_PASS_GROUND) && !defined(NS_PASS_ARCH) && !defined(NS_PASS_PROPS)
vec4 nsScene(
  vec3 o, vec3 d, float pix, float tmax, vec4 met,
  float stRow0, float stChanges, float stRingTime, float stRingGap, float stSway, float stScroll, float stDistrict, float stDark, float stSignal, vec4 stHero, float quality
) {
  float len = length(d);
  vec3 dn = d / len;
  Hit hit;
  hit.t = met.x;
  hit.kind = 0.0;
  hit.i = 0;
  hit.n = 0.0;
  hit.part = 0.0;
  vec4 things = met;
  if (met.y > 99.5) {
    float code = met.y - 100.0;
    hit.part = floor(code * 0.1);
    hit.kind = code - 10.0 * hit.part;
    hit.i = int(floor(met.z + 0.5));
    hit.n = met.w;
    things = vec4(met.x, 0.0, 0.0, 0.0);
  }
  bool found = things.y > 0.5 || hit.kind > 0.5;
  if (!found) {
    return vec4(nsSky(dn, quality), (tmax < FAR) ? tmax : FAR);
  }
  float t = things.x;
  vec3 p = o + d * t;
  float dist = t * len;
  vec3 col = nsSceneShade(d, dn, p, dist, pix, things, hit, stRow0, stChanges, stRingTime, stRingGap, stSway, stScroll, stDistrict, stDark, stSignal, stHero, quality);
  return vec4(nsFogged(col, dist, dn), t);
}
#endif

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 coord = FlutterFragCoord().xy;
  vec2 uv = coord * invSize;
  vec2 pxP = vec2(uv.x - 0.5, 0.5 - uv.y) * vec2(uSize.x * invSize.y, 1.0);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  vec4 s0 = uHead[0];
  vec4 s1 = uHead[1];
  vec4 s2 = uHead[2];
  vec4 s3 = uHead[3];
  vec4 s4 = uHead[4];
  vec4 stHero = uHead[5];
  float quality = rvReadCore(24.0);

  vec3 o;
  vec3 d;
  float pix;
  nsCameraRay(pxP, invSize.y, s0.xyz, s0.w, s1.x, s1.y, s1.z, o, d, pix);

  int ix = int(floor(mod(coord.x, 4.0)));
  int iy = int(floor(mod(coord.y, 4.0)));
  float dither = (nsBayer4x4(ix, iy) + 0.5) / 16.0;

  float tg = (d.y < 0.0) ? (-o.y / d.y) : FAR;
  float gridSteps = floor(mix(40.0, 72.0, quality) + 0.5);
  float streetSteps = floor(mix(16.0, 28.0, quality) + 0.5);
  float len = length(d);
  vec3 dn = d / len;
  float archMax = min(tg, FAR);

#ifdef NS_PASS_GROUND
  // Pass 0 (wet ground + sheen + fog for downward rays, sky for upward rays).
  // Leaves out nsTrace, buildings, billboards, torii, and street props so
  // street_arch can composite hits over this buffer losslessly.
  vec3 col;
  if (d.y < 0.0 && tg <= FAR) {
    vec3 p = o + d * tg;
    float dist = tg * len;
    float down = -d.y / len;
    vec3 gAlb;
    vec3 gInfo;
    nsGround(p, dist * pix / max(down, 0.04), stHero, gAlb, gInfo);
    float puddle = smoothstep(0.4, 0.8, gInfo.z);
    vec3 gloss = vec3(0.0);
    if (puddle > 0.0) {
      float rough = rvReadParam(39.0) * (1.0 - 0.6 * puddle);
      vec3 normal = normalize(vec3(gInfo.x, 1.0, gInfo.y));
      gloss = nsStreetSheen(p, -dn, normal, rough, s4.z, s3.w, s3.y, stHero) * puddle * gInfo.z * rvReadParam(36.0);
    }
    col = gAlb * nsGroundLight(p, s3.w, stHero, s4.z) * (1.0 - rvReadParam(38.0) * gInfo.z) + gloss;
    col = nsFogged(col, dist, dn);
  } else {
    col = nsSky(dn, quality);
  }
  fragColor = rvEncodeHdr(col + keepUniforms);
#elif defined(NS_PASS_ARCH)
  // Pass 1 (buildings, billboards, roofs, and rooftop torii composited over uGround).
  // Outputs HDR color to attachment 0 and 24-bit packed archHit.t to attachment 1
  // so NS_PASS_PROPS skips re-running nsTrace.
  Hit archHit = nsTrace(o, d, gridSteps, archMax);
  if (archHit.kind > 0.5 && !(d.y < 0.0 && tg <= archHit.t)) {
    vec3 p = o + d * archHit.t;
    float dist = archHit.t * len;
    vec3 col = nsArchShade(d, dn, p, dist, pix, archHit, s4.z, s3.z, s2.x, s2.y, s2.w, s3.w, s3.y, stHero);
    col = nsFogged(col, dist, dn);
    fragColor = rvEncodeHdr(col + keepUniforms);
  } else {
    fragColor = textureLod(uGround, uv, 0.0) + vec4(keepUniforms);
  }
  fragDepth = nsPackArchT(archHit.t);
#elif defined(NS_PASS_PROPS)
  // Pass 2 (street props, overhead lanterns, and wires composited over uArch).
  // Reads precomputed archHit.t from uArchDepth (no second nsTrace) and outputs
  // final combined log-depth to attachment 1 (eliminating neon_street_depth.frag).
  float archT = nsUnpackArchT(textureLod(uArchDepth, uv, 0.0));
  vec4 things = nsHitStreet(o, d, archT, streetSteps, pix, dither, s4.z, s2.z, stHero, quality, uTimeInfo.z);
  vec3 col;
  float tmax;
  bool propHit = things.y > 0.5 && !(d.y < 0.0 && tg <= things.x);
  if (propHit) {
    tmax = things.x;
    vec3 p = o + d * tmax;
    float dist = tmax * len;
    Hit emptyHit;
    emptyHit.t = tmax;
    emptyHit.kind = 0.0;
    emptyHit.i = 0;
    emptyHit.n = 0.0;
    emptyHit.part = 0.0;
    col = nsSceneShade(d, dn, p, dist, pix, things, emptyHit, s4.z, s3.z, s2.x, s2.y, s2.z, s2.w, s3.w, s3.y, s4.x, stHero, quality);
    col = nsFogged(col, dist, dn);
  } else {
    tmax = (d.y < 0.0 && tg <= archT) ? tg : archT;
    col = rvDecodeHdr(textureLod(uArch, uv, 0.0));
  }
  vec4 lanterns = nsStrings(o, d, tmax, pix, s2.z);
  col = mix(col, lanterns.rgb + vec3(0.01, 0.008, 0.012), lanterns.a);
  col *= 1.0 - 0.9 * nsWires(o, d, tmax, pix);
  fragColor = rvEncodeHdr(col + keepUniforms);
  fragDepth = vec4(nsEncodeLogDepth(tmax * len), 0.0, 0.0, 1.0);
#else
  // Single-pass T0 path (keeps T0 within its 2-pass budget).
  keepUniforms += textureLod(uArch, vec2(0.0), 0.0).r * 0.0;
  vec4 met = nsFind(o, d, pix, gridSteps, streetSteps, archMax, dither, s4.z, s2.z, stHero, quality, uTimeInfo.z);
  vec4 hit = nsScene(o, d, pix, archMax, met, s4.z, s3.z, s2.x, s2.y, s2.z, s2.w, s3.w, s3.y, s4.x, stHero, quality);
  vec3 col = hit.rgb;
  float tmax = hit.w;

  if (d.y < 0.0 && tg <= hit.w) {
    tmax = tg;
    vec3 p = o + d * tg;
    float dist = tg * len;
    float down = -d.y / len;
    vec3 gAlb;
    vec3 gInfo;
    nsGround(p, dist * pix / max(down, 0.04), stHero, gAlb, gInfo);
    float puddle = smoothstep(0.4, 0.8, gInfo.z);
    vec3 gloss = vec3(0.0);
    if (puddle > 0.0) {
      float rough = rvReadParam(39.0) * (1.0 - 0.6 * puddle);
      vec3 normal = normalize(vec3(gInfo.x, 1.0, gInfo.y));
      gloss = nsStreetSheen(p, -dn, normal, rough, s4.z, s3.w, s3.y, stHero) * puddle * gInfo.z * rvReadParam(36.0);
    }
    col = gAlb * nsGroundLight(p, s3.w, stHero, s4.z) * (1.0 - rvReadParam(38.0) * gInfo.z) + gloss;
    col = nsFogged(col, dist, dn);
  }

  vec4 lanterns = nsStrings(o, d, tmax, pix, s2.z);
  col = mix(col, lanterns.rgb + vec3(0.01, 0.008, 0.012), lanterns.a);
#ifndef RV_T0
  // T0 leaves out the overhead wires: lines thinner than a pixel at its
  // size, which cost about a ninth of the frame on the Mali-G52.
  col *= 1.0 - 0.9 * nsWires(o, d, tmax, pix);
#endif
  fragColor = rvEncodeHdr(col + keepUniforms);
#endif
}
