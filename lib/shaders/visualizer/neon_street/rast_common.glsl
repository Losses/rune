// Shared constants, camera projection, procedural city/street helpers,
// and lighting tables for hardware-rasterized Neon Street passes.

const float HALF = 3.6;
const float UNIT = 4.5;
const float COL = 9.0;
const float STOREY = 3.2;
const float BLOCK = 9.0;
const float FAR = 180.0;
const float ROAD = 2.9;
const int ROWS = 28;
const float STREET_TORII = 2.2;

const float HERO_TORII = 0.0;
const float HERO_BIKE = 1.0;
const float HERO_SIGNAL = 2.0;
const float HERO_LAMP = 3.0;

const float KONBINI = 0.0;
const float IZAKAYA = 1.0;
const float GAMES = 2.0;
const float BOUTIQUE = 3.0;
const float DRUGSTORE = 4.0;
const float CAFE = 5.0;
const float BAR = 6.0;
const float VENDING = 7.0;
const float SHUTTER = 8.0;

const float LOG_DEPTH_MIN = -2.9957323; // log(0.05)
const float LOG_DEPTH_MAX = 5.5214609;  // log(250.0)

const float NS_Z_NEAR = 0.05;
const float NS_Z_FAR = 180.0;
const float NS_PROJ_A = (NS_Z_FAR + NS_Z_NEAR) / (NS_Z_FAR - NS_Z_NEAR);
const float NS_PROJ_B = -2.0 * NS_Z_FAR * NS_Z_NEAR / (NS_Z_FAR - NS_Z_NEAR);

float nsEncodeLogDepth(float depth) {
  return sat((log(max(depth, 0.05)) - LOG_DEPTH_MIN) / (LOG_DEPTH_MAX - LOG_DEPTH_MIN));
}

float nsLampPole(float s) { return s * (HALF - 0.4); }
float nsPoleX(float s) { return s * (HALF - 0.3); }
float nsSignalPole(float s) { return s * (HALF - 0.35); }
float nsSignalHead(float s) { return s * (HALF - 2.75); }

#ifdef RV_VERTEX_SHADER
// Exact algebraic inverse of nsCameraRay(pxP) with row 0 = top (ndc.y = -1).
vec4 nsProjectWorld(vec3 worldPos) {
  vec3 v = worldPos - uHead[0].xyz;
  float yaw = uHead[0].w;
  float pitch = uHead[1].x;
  float roll = uHead[1].y;
  float lens = max(uHead[1].z, 1e-4);

  vec2 vxz = rv_rotate(v.xz, -yaw);
  v = vec3(vxz.x, v.y, vxz.y);
  vec2 vyz = rv_rotate(v.yz, pitch);
  v = vec3(v.x, vyz.x, vyz.y);

  float zCam = v.z;
  vec2 q = rv_rotate(v.xy, -roll);

  float scale = lens * 0.72;
  float aspect = uSize.x / max(uSize.y, 1.0);
  float clipX = 2.0 * q.x / (scale * aspect);
  float clipY = -2.0 * q.y / scale;
  float clipZ = NS_PROJ_A * zCam + NS_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}
#endif

float nsH21(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

bool nsCrossing(float n) {
  return (n - BLOCK * floor(n / BLOCK)) < 0.5;
}

bool nsHeroRow(float n, vec4 stHero) {
  return stHero.w > 0.5 && n == stHero.y;
}

float nsBusy(float n) {
  return nsH21(vec2(floor(n / BLOCK), 77.7));
}

bool nsLanternBlock(float n) {
  return nsH21(vec2(floor(n / BLOCK), 12.1)) < 0.35;
}

bool nsMerged(float k, float s) {
  return nsH21(vec2(k, s * 5.3 + 2.0)) < 0.4 && !nsCrossing(2.0 * k) && !nsCrossing(2.0 * k + 1.0);
}

float nsFirstRow(float n, float s) {
  float k = floor(n * 0.5);
  return nsMerged(k, s) ? (2.0 * k) : n;
}

vec2 nsRowSpan(float n, float s) {
  float k = floor(n * 0.5);
  bool merged = nsMerged(k, s);
  return merged ? vec2(2.0 * k, 2.0) : vec2(n, 1.0);
}

float nsInsetOf(float n, float s) {
  float h = nsH21(vec2(nsFirstRow(n, s), s * 2.1 + 21.1));
  return (h < 0.4) ? (0.5 + 1.6 * fract(h * 7.3)) : 0.0;
}

float nsWallX(float n, float s) {
  return HALF + nsInsetOf(n, s);
}

float nsFrontKind(float n, float s) {
  return nsH21(vec2(nsFirstRow(n, s), s) + 12.7);
}

float nsHeightOf(int i, float n) {
  if (i == 0 || nsCrossing(n)) {
    return 0.0;
  }
  float s = (i > 0) ? 1.0 : -1.0;
  if (i == 1 || i == -1) {
    float h = nsH21(vec2(nsFirstRow(n, s), s * 3.7 + 11.0));
    float floors = (h > 0.88) ? (10.0 + floor(fract(h * 13.0) * 6.0)) : (2.0 + floor(h * 7.5));
    return STOREY * floors + 3.0;
  }
  float h = nsH21(vec2(floor(n * 0.5) * 1.3 + float(i) * 17.1, 4.7));
  if (h < 0.06) {
    return 0.0;
  }
  return STOREY * (3.0 + floor(h * h * 16.0)) + 3.0;
}

bool nsArchOn(float n) {
  float archesP = rvReadParam(24.0);
  float b = floor(n / BLOCK);
  return n - b * BLOCK > 0.5 && n - b * BLOCK < 1.5 && nsH21(vec2(b, 61.1)) < archesP;
}

bool nsPoleOn(float n, vec4 stHero) {
  return !nsHeroRow(n, stHero) && !nsLanternBlock(n) && !nsCrossing(n) && fract(n * 0.5) < 0.25;
}

bool nsStreetTorii(float n, vec4 stHero) {
  if (nsHeroRow(n, stHero)) {
    return stHero.x == HERO_TORII;
  }
  return nsH21(vec2(n, 64.3)) < rvReadParam(21.0) && !nsCrossing(n) && !nsArchOn(n) && !nsPoleOn(n, stHero);
}

vec2 nsColumnSpan(int i) {
  if (i == 0) {
    return vec2(-HALF, HALF);
  }
  float a = HALF + (abs(float(i)) - 1.0) * COL;
  return (i > 0) ? vec2(a, a + COL) : vec2(-a - COL, -a);
}

vec4 nsStackOf(float n, float s) {
  vec2 span = nsRowSpan(n, s);
  vec2 id = vec2(span.x, s);
  float hb = nsHeightOf(int(s), n);
  float width = span.y * UNIT;
  bool on = nsH21(id + 51.7) < mix(0.45, 0.85, nsBusy(n)) && hb > 12.0 && nsFrontKind(n, s) >= 0.16;
  float w = 0.8 + 0.5 * nsH21(id + 52.3);
  float start = (nsH21(id + 53.9) < 0.5) ? 0.3 : (width - 0.3 - w);
  float top = min(hb - 0.8, 3.5 + STOREY * (2.0 + floor(nsH21(id + 54.1) * 4.0)));
  return on ? vec4(start, w, 3.5, top) : vec4(0.0);
}

float nsBigShape(vec2 id) {
  return floor(nsH21(id + 63.7) * 4.0);
}

vec4 nsBigBoxOf(float n, float s, vec4 st) {
  vec2 span = nsRowSpan(n, s);
  vec2 id = vec2(span.x, s);
  float hb = nsHeightOf(int(s), n);
  float width = span.y * UNIT;
  vec2 freeSpan = vec2(0.2, width - 0.2);
  if (st.y > 0.0) {
    freeSpan = (st.x > 0.5 * width) ? vec2(0.2, st.x - 0.3) : vec2(st.x + st.y + 0.3, width - 0.2);
  }
  float sz = min(1.5 + 0.7 * nsH21(id + 62.9), freeSpan.y - freeSpan.x);
  float h = (nsBigShape(id) > 2.5) ? 1.85 * sz : sz;
  bool on = nsH21(id + 61.3) < 0.55 && nsFrontKind(n, s) >= 0.16 && sz >= 1.1 && hb > 4.6 + h;
  return on ? vec4(0.5 * (freeSpan.x + freeSpan.y - sz), 3.6 + h, sz, h) : vec4(0.0);
}

vec4 nsBoardOf(float n, float s) {
  vec2 id = vec2(n, s);
  float zc = n * UNIT + 1.2 + 2.0 * nsH21(id + 93.1);
  if (nsH21(id + 93.9) < 0.45) {
    return vec4(s * (HALF - 0.55), zc, 0.24, 0.92);
  }
  return vec4(s * (HALF - 0.5), zc, 0.19 + 0.05 * nsH21(id + 94.7), 1.0 + 0.5 * nsH21(id + 95.3));
}

float nsBoardDepth(vec4 b) {
  return (b.z > 0.235) ? 0.17 : 0.13;
}

vec3 nsHsv(float h, float s, float v) {
  vec3 p = abs(fract(vec3(h) + vec3(1.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0);
  return v * mix(vec3(1.0), clamp(p - 1.0, vec3(0.0), vec3(1.0)), s);
}

vec3 nsPalette(float i) {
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
vec3 nsLanternColour(float m) {
  return (nsH21(vec2(m, 5.9)) < 0.35) ? vec3(1.0, 0.82, 0.58) * 2.2 : vec3(1.0, 0.3, 0.15) * 2.4;
}

#ifndef RV_NO_STATE
vec4 nsShopWallCached(float n, float s, float stRow0, float stDistrict) {
  float i = n - (stRow0 - 2.0);
  if (i >= 0.0 && i < 48.0) {
    int idx = int(floor(i + 0.5)) * 2 + ((s > 0.0) ? 1 : 0);
    return rvReadStateV4Aligned(1748 + idx * 4);
  }
  return vec4(nsShopColour(n, s, stDistrict), nsWallX(n, s));
}

vec3 nsSignColCached(float n, float s, float stRow0, float stDistrict, float stDark) {
  float i = n - (stRow0 - 2.0);
  if (i >= 0.0 && i < 48.0) {
    int idx = int(floor(i + 0.5)) * 2 + ((s > 0.0) ? 1 : 0);
    return rvReadStateV4Aligned(2132 + idx * 4).rgb;
  }
  return nsSignColour(n, s, stDistrict, stDark);
}

vec4 nsSignGeomCached(float n, float s, float stRow0, vec4 stHero) {
  float i = n - (stRow0 - 2.0);
  if (i >= 0.0 && i < 48.0) {
    int idx = int(floor(i + 0.5)) * 2 + ((s > 0.0) ? 1 : 0);
    return rvReadStateV4Aligned(2516 + idx * 4);
  }
  return nsSignAt(n, s, stRow0, stHero);
}

vec4 nsStringCached(float m, float stM0Base) {
  float j = m - stM0Base;
  if (j >= 0.0 && j < 28.0) {
    int idx = int(floor(j + 0.5));
    return rvReadStateV4Aligned(2900 + idx * 4);
  }
  if (!nsStringOn(m)) {
    return vec4(0.0, 0.0, 0.0, -1.0);
  }
  return vec4(nsLanternColour(m), 5.2 + 0.9 * nsH21(vec2(m, 2.3)));
}

vec3 nsLanternLight(vec3 p, float stM0Base) {
  vec3 e = vec3(0.0);
  if (abs(p.x) >= HALF) return e;
  float m0 = floor((p.z - 2.1) / (2.0 * UNIT));
  float x1 = p.x / HALF;
  float sag = 0.55 * (1.0 - x1 * x1) + 0.24;
  for (int mi = 0; mi < 2; mi++) {
    float m = m0 + float(mi);
    vec4 st = nsStringCached(m, stM0Base);
    if (st.w >= 0.0) {
      float h = st.w - sag;
      float dz = nsStringZ(m) - p.z;
      e += st.rgb * 0.35 * h / (dz * dz + h * h);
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
  float inv = inversesqrt(dot(dl, dl) + 0.5);
  return vec3(1.0, 0.85, 0.62) * (2.5 * max(lp.y - p.y, 0.3) * inv * inv * inv);
}

vec3 nsStreetLight(vec3 p, bool shops, float stRow0, float stM0Base, float stDistrict, float stDark, vec4 stHero, float quality) {
  vec3 e = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1);
  float n0 = floor(p.z / UNIT);
  int rows = (quality < 0.5) ? 1 : 2;
  float bright = rvReadInput(16.0) * (1.0 + rvReadInput(17.0));
  float shopGain = 0.8 * bright;
  float signGain = 0.85 * bright;
  for (int ii = -2; ii <= 2; ii++) {
    if (abs(float(ii)) > float(rows)) continue;
    float n = n0 + float(ii);
    for (int k = 0; k < 2; k++) {
      float s = float(k) * 2.0 - 1.0;
      vec4 sw = nsShopWallCached(n, s, stRow0, stDistrict);
      float wall = sw.w;
      vec3 sp = vec3(s * (wall - 0.1), 1.2, n * UNIT + 0.5 * UNIT);
      vec3 ds = sp - p;
      if (shops) {
        float inv = inversesqrt(dot(ds, ds) + 1.0);
        e += sw.rgb * (shopGain * 1.1 * sp.y * inv * inv * inv);
      }
      vec4 sg = nsSignGeomCached(n, s, stRow0, stHero);
      if (sg.y > 0.0) {
        vec3 lp = vec3(s * (wall - 0.12 - 0.5 * sg.y), 0.5 * (sg.z + sg.w), sg.x);
        vec3 dl = lp - p;
        float inv = inversesqrt(dot(dl, dl) + 0.5);
        e += nsSignColCached(n, s, stRow0, stDistrict, stDark) * (signGain * (sg.w - sg.z) * 0.6 * lp.y * inv * inv * inv);
      }
    }
  }
  return e + nsLanternLight(p, stM0Base) + nsHeroLight(p, stHero);
}
#endif

vec3 nsAlbedoOf(vec2 id) {
  float k = nsH21(id + 3.1);
  if (k < 0.3) return vec3(0.3, 0.29, 0.28);
  if (k < 0.55) return vec3(0.42, 0.36, 0.3);
  if (k < 0.75) return vec3(0.08, 0.09, 0.11);
  return vec3(0.4, 0.17, 0.13);
}

vec3 nsFogged(vec3 c, float dist, vec3 d) {
  vec3 haze = mix(vec3(0.055, 0.045, 0.04), vec3(0.02, 0.022, 0.03), smoothstep(0.0, 0.4, d.y));
  return mix(c, haze, 1.0 - exp(-dist * 0.012 * rvReadParam(40.0)));
}

float nsBayer4x4(int ix, int iy) {
  int idx = iy * 4 + ix;
  if (idx == 0) return 0.0;
  if (idx == 1) return 8.0;
  if (idx == 2) return 2.0;
  if (idx == 3) return 10.0;
  if (idx == 4) return 12.0;
  if (idx == 5) return 4.0;
  if (idx == 6) return 14.0;
  if (idx == 7) return 6.0;
  if (idx == 8) return 3.0;
  if (idx == 9) return 11.0;
  if (idx == 10) return 1.0;
  if (idx == 11) return 9.0;
  if (idx == 12) return 15.0;
  if (idx == 13) return 7.0;
  if (idx == 14) return 13.0;
  return 5.0;
}

void nsCameraRay(vec2 pxP, float invSizeY, vec3 stPos, float yaw, float pitch, float roll, float lens, out vec3 oOut, out vec3 dOut, out float pixOut) {
  vec2 p2 = rv_rotate(pxP, roll) * lens * 0.72;
  vec3 d = vec3(p2.x, p2.y, 1.0);
  vec2 dyz = rv_rotate(d.yz, -pitch);
  d = vec3(d.x, dyz.x, dyz.y);
  vec2 dxz = rv_rotate(d.xz, yaw);
  d = vec3(dxz.x, d.y, dxz.y);
  oOut = stPos;
  dOut = d;
  pixOut = lens * 0.72 * invSizeY * 1.2;
}
