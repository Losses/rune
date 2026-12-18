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
#include "../state_helpers.glsl"
#include "rast_common.glsl"

in vec3 vWorldPos;
flat in vec4 vMeta;

vec3 nsStoreysCity(vec2 id, float k, float u, float y, float hb, vec3 light, float aa) {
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

void main() {
  int i = int(floor(vMeta.x + 0.5));
  float n = vMeta.y;
  float kind = vMeta.z;

  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  vec3 dn = rel / max(dist, 1e-5);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;

  vec3 col;
  if (kind > 2.5) {
    vec2 sp = nsColumnSpan(i);
    vec2 xz = vec2(vWorldPos.x - sp.x, vWorldPos.z - n * UNIT);
    col = nsRoof(i, n, xz, vec2(COL, UNIT), dist * pix / max(abs(dn.y), 0.1));
  } else {
    float grazing = (kind < 1.5) ? abs(dn.x) : abs(dn.z);
    float aa = dist * pix / max(grazing, 0.08);
    float hb = vMeta.w;
    vec2 id = vec2(float(i) * 7.3, (i > 1 || i < -1) ? floor(n * 0.5) : n);
    float u = (kind < 1.5) ? vWorldPos.z : abs(vWorldPos.x);
    vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) + vec3(0.025, 0.018, 0.012) * exp(-vWorldPos.y * 0.08);
    col = nsStoreysCity(id, nsH21(id + 3.1), u, vWorldPos.y, hb, light, aa);
  }

  col = nsFogged(col, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
#ifndef RV_T0
  fragDepth = vec4(nsEncodeLogDepth(dist), 0.0, 0.0, 1.0);
#endif
}
