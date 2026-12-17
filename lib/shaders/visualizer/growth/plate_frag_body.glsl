#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;
#ifdef RV_GROWTH_MRT
layout(location = 1) out vec4 fragDepth;
#endif

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

uniform vec4 uShadowRowX;
uniform vec4 uShadowRowY;
uniform vec4 uShadowRowZ;
uniform vec4 uShadowBias;

uniform sampler2D uSurface;
uniform sampler2D uSurfaceTone;
uniform sampler2D uShadowMap;

#include "../state_helpers.glsl"
#include "rast_common.glsl"

in vec3 vWorldPos;
flat in vec3 vNormal;
flat in vec3 vWholeC;
flat in vec3 vWholeH;
flat in vec2 vUvOff;
flat in vec4 vAlbedoGirth;

struct Surface {
  vec3 n;
  float open;
  float tone;
};

Surface plateSurface(vec3 p, vec3 d, float t, vec3 n) {
  float pSurface = rvReadParam(19.0);
  float pBevel = rvReadParam(20.0);
  vec3 an = abs(n);
  vec3 tu = vec3(0.0, 0.0, 1.0);
  vec3 tv = vec3(0.0, 1.0, 0.0);
  if (an.y > 0.5) {
    tu = vec3(1.0, 0.0, 0.0);
    tv = vec3(0.0, 0.0, 1.0);
  } else if (an.z > 0.5) {
    tu = vec3(1.0, 0.0, 0.0);
  }
  vec2 uv = vec2(dot(p, tu), dot(p, tv)) / CELL.x + vUvOff;
  vec2 ruv = fract(uv);
  vec3 texRgb = textureLod(uSurface, ruv, 0.0).rgb;
  float texTone = textureLod(uSurfaceTone, ruv, 0.0).r;
  vec2 bump = (texRgb.xy * 2.0 - 1.0) * pSurface;

  float across = t * (grLens() * 0.9 / max(uSize.y, 1.0)) / max(abs(dot(n, d)), 0.15);
  vec3 q = p - vWholeC;
  vec3 halfSz = vWholeH;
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

void main() {
  vec3 o = grCamPos();
  vec3 p = vWorldPos;
  vec3 toP = p - o;
  float t = length(toP);
  vec3 d = toP / max(t, 1e-6);
  vec3 hn = vNormal;
  vec3 sun = grThemeV3(12);

  float lit = 1.0;
  float pShadow = rvReadParam(21.0);
  float ndotlGeom = dot(hn, sun);
  if (pShadow > 0.0 && ndotlGeom > 0.0) {
    vec4 sp = vec4(p + hn * 0.02, 1.0);
    vec3 sUv = vec3(dot(sp, uShadowRowX), dot(sp, uShadowRowY), dot(sp, uShadowRowZ)) * 0.5 + 0.5;
    if (sUv.x >= 0.0 && sUv.x <= 1.0 && sUv.y >= 0.0 && sUv.y <= 1.0 && sUv.z >= 0.0 && sUv.z <= 1.0) {
      float sDepth = textureLod(uShadowMap, sUv.xy, 0.0).r;
      float bias = uShadowBias.x + uShadowBias.y * (1.0 - ndotlGeom);
      if (sDepth < sUv.z - bias) {
        lit = 1.0 - pShadow;
      }
    }
  }

  Surface s = plateSurface(p, d, t, hn);
  vec3 n = s.n;

  vec3 keyCol = grThemeV3(7);
  vec3 skyUp = grThemeV3(8);
  vec3 skyDown = grThemeV3(9);
  vec3 rodCol = grThemeV3(10);

  vec3 albedo = vAlbedoGirth.rgb * (0.6 + 0.8 * s.tone);
  float r = max(abs(p.x), abs(p.z));
  float open = smoothstep(0.0, 1.0, r * vAlbedoGirth.w);
  float key = max(dot(n, sun), 0.0) * lit;
  vec3 sky = mix(skyDown, skyUp, 0.5 + 0.5 * n.y) * mix(0.35, 0.9, open) * s.open;

  float rr = max(length(p.xz), 0.05);
  float toRod = max(dot(n, vec3(-p.x, 0.0, -p.z) / rr), 0.0);
  float top = grTop();
  vec3 rod = rodCol * rvReadParam(22.0) * (0.4 + 1.6 * grRod()) * toRod / (1.0 + 0.2 * rr * rr) * ((p.y < top + 3.0) ? 1.0 : 0.0);
  float nh = max(dot(n, normalize(sun - d)), 0.0);
  float nh2 = nh * nh;
  float nh4 = nh2 * nh2;
  float nh8 = nh4 * nh4;
  float sheen = (nh8 * nh8 * nh8) * 0.08 * lit * s.open;
  vec3 shaded = albedo * (keyCol * key + sky + rod) + keyCol * sheen;

  vec3 bg = grHaze(d, grThemeV3(0), grThemeV3(1), grThemeV3(2), sun);
  float pFog = rvReadParam(25.0);
  vec3 col = mix(shaded, bg, 1.0 - exp(-t * 0.007 * pFog));
  float deep = grDeep();
  if (deep > 0.0) {
    col = mix(col, bg, smoothstep(0.55, 0.95, (top - p.y) / deep));
  }

#ifdef RV_GROWTH_MRT
  fragDepth = vec4(grEncodeLogDepth(t), 0.0, 0.0, 1.0);
#endif

  col = grApplyRodGlowAndDust(col, o, d, t);

  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(col + keepUniforms, uv);
}
