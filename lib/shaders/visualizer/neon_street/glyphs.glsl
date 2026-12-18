// Glyph lettering, boards, panels, big screens, stack signs, and big signboards
// shared ONLY by glyph-bearing Neon Street fragment shaders.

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

float stWordLen(float w) {
  int wi = int(clamp(floor(w + 0.5), 0.0, 90.0));
  vec4 v = rvReadStateV4Aligned(1384 + wi * 4);
  return dot(step(v, vec4(254.5)), vec4(1.0));
}

float stWordChar(float w, float ci) {
  int wi = int(clamp(floor(w + 0.5), 0.0, 90.0));
  int cii = int(clamp(floor(ci + 0.5), 0.0, 3.0));
  vec4 v = rvReadStateV4Aligned(1384 + wi * 4);
  return (cii == 0) ? v.x : ((cii == 1) ? v.y : ((cii == 2) ? v.z : v.w));
}

float nsIzakayaWord(int i) {
  if (i == 0) return 2.0;
  if (i == 1) return 8.0;
  if (i == 2) return 7.0;
  return 3.0;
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

vec3 nsLettered(vec2 id, vec3 bg, float w, float face, bool vertical, float x, float y, float width, float height, float style, float frameMode, float inset, float aa) {
  float small = min(width, height);
  float rim = (frameMode > 0.5) ? (0.05 * small) : 0.0;
  float bulbs = (frameMode > 1.5) ? 0.11 : 0.0;
  float m = rim + bulbs + 0.06 * small + inset;
  float len = stWordLen(w);
  float ink;
  float shadow = 0.0;
  float off = (style > 2.5) ? 0.07 : 0.0;
  float cell = vertical ? min(width - 2.0 * m, (height - 2.0 * m) / len) : min(height - 2.0 * m, (width - 2.0 * m) / len);
  float x0 = vertical ? 0.5 * (width - cell) : m;
  float y0 = vertical ? m : 0.5 * (height - cell);
  float span = vertical ? (height - 2.0 * m) : (width - 2.0 * m);
  ink = 0.0;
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
