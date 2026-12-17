#version 460 core
#define RV_LITE 1
#include "growth_common.glsl"

// Shading + shadow pass for Growth T0/T1 consuming the RGBA8 cell G-Buffer
// produced by growth_geom_lite.frag.

uniform sampler2D uSurface;
uniform sampler2D uSurfaceTone;
uniform sampler2D uGeom;

vec3 haze(vec3 d, vec3 hazeUp, vec3 hazeDown, vec3 glowCol, vec3 sun) {
  float toward = max(dot(d, sun), 0.0);
  float t2 = toward * toward;
  float t4 = t2 * t2;
  float t8 = t4 * t4;
  float t16 = t8 * t8;
  float t40 = (t16 * t16) * t8;
  vec3 base = mix(hazeDown, hazeUp, smoothstep(-0.6, 0.4, d.y));
  return base + glowCol * (t4 * 0.7 + t40 * 0.9);
}

struct Surface {
  vec3 n;
  float open;
  float tone;
};

Surface plateSurface(vec3 p, vec3 d, Hit h, Plate pl) {
  float pSurface = rvReadParam(19.0);
  float pBevel = rvReadParam(20.0);
  vec3 n = grFaceNormal(h.face);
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
  vec3 texRgb = textureLod(uSurface, ruv, 0.0).rgb;
  float texTone = textureLod(uSurfaceTone, ruv, 0.0).r;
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

int sunSteps(float quality) {
  return (quality >= 1.0) ? 40 : ((quality >= 0.75) ? 26 : ((quality >= 0.5) ? 18 : ((quality >= 0.25) ? 12 : 8)));
}

vec3 shadePlate(vec3 p, vec3 d, Hit h, float lit) {
  vec3 sun = grThemeV3(12);
  int slot = grTableSlot(h.cell.y);
  float rMax = grTableGirth(slot, h.cell.y);
  Plate pl = grPlate(h.cell, slot, rMax);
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
  vec3 rod = rodCol * rvReadParam(22.0) * (0.4 + 1.6 * grRod()) * toRod / (1.0 + 0.2 * rr * rr) * ((p.y < grTop() + 3.0) ? 1.0 : 0.0);
  float nh = max(dot(n, normalize(sun - d)), 0.0);
  float nh2 = nh * nh;
  float nh4 = nh2 * nh2;
  float nh8 = nh4 * nh4;
  float sheen = (nh8 * nh8 * nh8) * 0.08 * lit * s.open;
  return albedo * (keyCol * key + sky + rod) + keyCol * sheen;
}

void main() {
  vec4 g = texelFetch(uGeom, ivec2(gl_FragCoord.xy), 0);
  float lit = 1.0;
  Hit h;
  h.t = 1e9;
  h.face = 2.0;
  h.cell = vec3(0.0);
  if (g.a > 0.5) {
    vec3 cell = vec3(
      floor(g.r * 255.0 + 0.5) - 128.0,
      grFirstLayer() + floor(g.g * 255.0 + 0.5) - 4.0,
      floor(g.b * 255.0 + 0.5) - 128.0
    );
    int slot = grTableSlot(cell.y);
    vec4 layerHdr = grTableHeader(slot, cell.y);
    PlateBox pb = grPlateBox(cell, slot, layerHdr);
    if (pb.on > 0.5) {
      vec3 o0 = grCamPos();
      vec3 d0 = grViewDir();
      vec3 sd = vec3(
        abs(d0.x) < 1e-6 ? 1e-6 : d0.x,
        abs(d0.y) < 1e-6 ? 1e-6 : d0.y,
        abs(d0.z) < 1e-6 ? 1e-6 : d0.z
      );
      vec2 b = grBoxHitInv(o0, 1.0 / sd, pb.centre, pb.halfSz);
      if (b.x < 1e8) {
        h.t = b.x;
        h.face = b.y;
        h.cell = cell;
        float pShadow = rvReadParam(21.0);
        vec3 sun = grThemeV3(12);
        vec3 hn = grFaceNormal(h.face);
        if (pShadow > 0.0 && dot(hn, sun) > 0.0) {
          if (grTraceShadow(o0 + d0 * h.t + hn * 0.02, sun, sunSteps(rvReadCore(24.0)))) {
            lit = 1.0 - pShadow;
          }
        }
      }
    }
  }

  vec3 o = grCamPos();
  vec3 d = grViewDir();
  float deep = grDeep();
  float top = grTop();
  float rodVal = grRod();

  vec3 bg = haze(d, grThemeV3(0), grThemeV3(1), grThemeV3(2), grThemeV3(12));
  vec3 col = bg;
  float depth = 1000.0;
  float pFog = rvReadParam(25.0);
  if (h.t < 1e8) {
    vec3 p = o + d * h.t;
    col = mix(shadePlate(p, d, h, lit), bg, 1.0 - exp(-h.t * 0.007 * pFog));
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
  for (int ki = 1; ki <= 6; ki++) {
    float k = float(ki);
    float t = k * k * 0.9 + 1.5;
    if (t > depth) break;
    vec3 q = o + d * t;
    vec3 cell = floor(q / 1.6);
    if (grHash3(cell + 4.3) >= 0.12 * pDust) {
      continue;
    }
    vec3 at = (cell + vec3(grHash3(cell + 0.3), grHash3(cell + 1.3), grHash3(cell + 2.3))) * 1.6;
    vec3 cr = cross(at - o, d);
    float sz = 0.012 + 0.02 * grHash3(cell + 3.3);
    if (dot(cr, cr) < sz * sz) {
      col = mix(col, dustCol, 0.75);
      depth = t;
    }
  }

  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(col + keepUniforms, uv);
}
