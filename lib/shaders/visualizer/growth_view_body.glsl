#include "growth_common.glsl"

// 1:1 GLSL port of HEAD:visualizer/scenes/growth/view.wgsl (HDR color pass -> lit).

uniform sampler2D uSurface;
uniform sampler2D uSurfaceTone;

vec3 haze(vec3 d, vec3 hazeUp, vec3 hazeDown, vec3 glowCol, vec3 sun) {
  float toward = max(dot(d, sun), 0.0);
  vec3 base = mix(hazeDown, hazeUp, smoothstep(-0.6, 0.4, d.y));
  return base + glowCol * (pow(toward, 4.0) * 0.7 + pow(toward, 40.0) * 0.9);
}

struct Surface {
  vec3 n;
  float open;
  float tone;
};

Surface plateSurface(vec3 p, vec3 d, Hit h, Plate pl) {
  float pSurface = rvReadParam(19.0);
  float pBevel = rvReadParam(20.0);
  vec3 n = h.n;
  vec3 an = abs(n);
  vec3 tu = vec3(0.0, 0.0, 1.0);
  vec3 tv = vec3(0.0, 1.0, 0.0);
  if (an.y > 0.5) {
    tu = vec3(1.0, 0.0, 0.0);
    tv = vec3(0.0, 0.0, 1.0);
  } else if (an.z > 0.5) {
    tu = vec3(1.0, 0.0, 0.0);
  }
  vec2 uv = vec2(dot(p, tu), dot(p, tv)) / CELL.x + vec2(grHash3(pl.key + 21.1), grHash3(pl.key + 22.2));
  vec2 ruv = fract(uv);
  vec3 texRgb = texture(uSurface, ruv).rgb;
  float texTone = texture(uSurfaceTone, ruv).r;
  vec2 bump = (texRgb.xy * 2.0 - 1.0) * pSurface;

  float across = h.t * (grLens() * 0.9 / max(uSize.y, 1.0)) / max(abs(dot(n, d)), 0.15);
  vec3 q = p - pl.wholeC;
  vec3 halfSz = pl.wholeH;
  float r = min(pBevel, 0.45 * min(halfSz.x, min(halfSz.y, halfSz.z)));
  float wide = max(r, across * 1.5);
  float lean = (r > 0.0) ? (r / wide) : 0.0;
  float eu = clamp(1.0 - (dot(halfSz, abs(tu)) - abs(dot(q, tu))) / max(wide, 1e-5), 0.0, 1.0) * lean;
  float ev = clamp(1.0 - (dot(halfSz, abs(tv)) - abs(dot(q, tv))) / max(wide, 1e-5), 0.0, 1.0) * lean;
  float su = sign(dot(q, tu));
  float sv = sign(dot(q, tv));
  vec3 bent = n * sqrt(max(1.0 - eu * eu - ev * ev, 0.0)) + tu * su * eu + tv * sv * ev;
  bent = normalize(bent + (tu * bump.x + tv * bump.y));

  Surface s;
  s.n = bent;
  s.open = mix(1.0, texRgb.z, pSurface);
  s.tone = mix(0.5, texTone, pSurface);
  return s;
}

float sunlit(vec3 p, vec3 n, vec3 sun, float top, float topTo, float topPrev, float sinceBeat, float firstLayer, int layerCount, float quality) {
#ifdef RV_LITE
  float pShadows = rvReadParam(21.0);
  if (pShadows <= 0.0 || dot(n, sun) <= 0.0) {
    return 1.0 - 0.15 * pShadows;
  }
  return 1.0;
#else
  float pShadows = rvReadParam(21.0);
  if (pShadows <= 0.0 || dot(n, sun) <= 0.0) {
    return 1.0;
  }
  int steps = (quality >= 1.0) ? 40 : ((quality >= 0.75) ? 26 : ((quality >= 0.5) ? 18 : ((quality >= 0.25) ? 12 : 8)));
  Hit sh = grTrace(p + n * 0.02, sun, steps, top, topTo, topPrev, sinceBeat, firstLayer, layerCount);
  return 1.0 - pShadows * ((sh.t < 1e8) ? 1.0 : 0.0);
#endif
}

vec3 shadePlate(
  vec3 p,
  vec3 d,
  Hit h,
  float top,
  float topTo,
  float topPrev,
  float sinceBeat,
  float rodVal,
  float firstLayer,
  int layerCount,
  float quality
) {
  vec3 sun = grThemeV3(12);
  float lit = sunlit(p, h.n, sun, top, topTo, topPrev, sinceBeat, firstLayer, layerCount, quality);
  int slot = grTableSlot(h.cell.y, firstLayer, layerCount);
  float rMax = grTableGirth(slot, h.cell.y);
  Plate pl = grPlate(h.cell, grTablePlates(slot, h.cell.y, rMax), topTo, topPrev, sinceBeat);
  Surface s = plateSurface(p, d, h, pl);
  vec3 n = s.n;

  vec3 pale = grThemeV3(3);
  vec3 mid = grThemeV3(4);
  vec3 dark = grThemeV3(5);
  vec3 odd = grThemeV3(6);
  vec3 keyCol = grThemeV3(7);
  vec3 skyUp = grThemeV3(8);
  vec3 skyDown = grThemeV3(9);
  vec3 rodCol = grThemeV3(10);

  vec3 albedo = pale;
  if (pl.shade < -0.5) albedo = dark;
  else if (pl.shade > 0.75) albedo = odd;
  else if (pl.shade > 0.25) albedo = mid;
  albedo *= (0.96 + 0.08 * grHash3(pl.key + 9.9)) * (0.6 + 0.8 * s.tone);

  float r = max(abs(p.x), abs(p.z));
  float open = smoothstep(0.0, grGirthAt(p.y) * 1.1, r);
  float key = max(dot(n, sun), 0.0) * lit;
  vec3 sky = mix(skyDown, skyUp, 0.5 + 0.5 * n.y) * mix(0.35, 0.9, open) * s.open;

  float rr = max(length(p.xz), 0.05);
  float toRod = max(dot(n, vec3(-p.x, 0.0, -p.z) / rr), 0.0);
  vec3 rod = rodCol * rvReadParam(22.0) * (0.4 + 1.6 * rodVal) * toRod / (1.0 + 0.2 * rr * rr) * ((p.y < top + 3.0) ? 1.0 : 0.0);
  float sheen = pow(max(dot(n, normalize(sun - d)), 0.0), 24.0) * 0.08 * lit * s.open;
  return albedo * (keyCol * key + sky + rod) + keyCol * sheen;
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uv.x - 0.5, 0.5 - uv.y) * vec2(uSize.x * invSize.y, 1.0);
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  vec3 o = grCamPos();
  vec3 lookAt = grLook();
  float roll = grRoll();
  float lens = grLens();
  float deep = grDeep();
  float top = grTop();
  float topTo = grTopTo();
  float topPrev = grTopPrev();
  float sinceBeat = grSinceBeat();
  float azimuth = grAzimuth();
  float rodVal = grRod();
  float firstLayer = grFirstLayer();
  int layerCount = grLayerCount();
  float quality = rvReadCore(24.0);

  vec3 f = normalize(lookAt - o);
  vec3 right = vec3(-sin(azimuth), 0.0, cos(azimuth));
  vec3 up = normalize(cross(f, right));
  vec2 p2 = rv_rotate(pxP, roll) * lens * 0.9;
  vec3 d = normalize(f + right * p2.x + up * p2.y);

  vec3 bg = haze(d, grThemeV3(0), grThemeV3(1), grThemeV3(2), grThemeV3(12));
#ifdef RV_LITE
  Hit h = grTrace(o, d, 28, top, topTo, topPrev, sinceBeat, firstLayer, layerCount);
#else
  Hit h = grTrace(o, d, 90, top, topTo, topPrev, sinceBeat, firstLayer, layerCount);
#endif

  vec3 col = bg;
  float depth = 1000.0;
  float pFog = rvReadParam(25.0);
  if (h.t < 1e8) {
    vec3 p = o + d * h.t;
    col = mix(shadePlate(p, d, h, top, topTo, topPrev, sinceBeat, rodVal, firstLayer, layerCount, quality), bg, 1.0 - exp(-h.t * 0.007 * pFog));
    if (deep > 0.0) {
      col = mix(col, bg, smoothstep(0.55, 0.95, (top - p.y) / deep));
    }
    depth = h.t;
  }

  vec3 rodCol = grThemeV3(10);
  float rodWidth = rvReadParam(27.0);
  float rodGlow = rvReadParam(28.0);
  float a = dot(d.xz, d.xz);
  float b = dot(o.xz, d.xz);
  float disc = b * b - a * (dot(o.xz, o.xz) - rodWidth * rodWidth);
  float bright = 0.7 + 1.0 * rodVal;
  if (disc > 0.0 && a > 1e-6) {
    float t = (-b - sqrt(disc)) / a;
    if (t > 0.0 && t < depth) {
      col = rodCol * bright;
      if (deep > 0.0) {
        col = mix(col, bg, smoothstep(0.55, 0.95, (top - (o.y + d.y * t)) / deep));
      }
      depth = t;
    }
  }
  if (a > 1e-6) {
    float tc = max(-b / a, 0.0);
    float gap = length(o.xz + d.xz * tc);
    float seen = (tc < depth) ? 1.0 : 0.0;
    col += rodCol * 0.8 * rodGlow * (0.03 + 0.15 * rodVal) * exp(-gap * 2.5) * seen;
  }

  vec3 dustCol = grThemeV3(11);
  float pDust = rvReadParam(29.0);
#ifdef RV_LITE
  for (int ki = 1; ki <= 2; ki++) {
#else
  for (int ki = 1; ki <= 6; ki++) {
#endif
    float k = float(ki);
    float t = k * k * 0.9 + 1.5;
    if (t > depth) break;
    vec3 q = o + d * t;
    vec3 cell = floor(q / 1.6);
    if (grHash3(cell + 4.3) >= 0.12 * pDust) {
      continue;
    }
    vec3 at = (cell + vec3(grHash3(cell + 0.3), grHash3(cell + 1.3), grHash3(cell + 2.3))) * 1.6;
    float miss = length(cross(at - o, d));
    float sz = 0.012 + 0.02 * grHash3(cell + 3.3);
    if (miss < sz) {
      col = mix(col, dustCol, 0.75);
      depth = t;
    }
  }

  fragColor = rvFinishScene(col + keepUniforms, uv);
}
