#define RV_NO_STATE 1
#ifndef RV_LITE
#define TS_NEEDS_GATES 1
#define TS_NEEDS_SHADOWS 1
#endif
#include "../prelude_min.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_uniforms.glsl"
#include "../state_finish.glsl"
#include "rast_common.glsl"

in vec3 vWorldPos;
flat in vec3 vWorldN;
flat in vec4 vGateMeta; // (slot, part, kind, broken)
flat in vec4 vGateBase; // (g_base, unscaled_size, cap_enabled, g_size)
in vec2 vCapTest;      // (local_n_y, local_p_y)

void main() {
  vec3 p = vWorldPos;
  vec3 n = normalize(vWorldN);
  float slot = vGateMeta.x;
  float part = vGateMeta.y;
  float kind = vGateMeta.z;
  float broken = vGateMeta.w;
  float gBase = vGateBase.x;
  float unscaledSize = max(vGateBase.y, 1e-4);

  if (vGateBase.z > 0.5 && part > 0.5 && part < 1.5 && vCapTest.x > 0.6 && vCapTest.y > 5.9) {
    part = 2.0;
  }

  float water = -1e9;
  bool hasWater = false;
#ifdef TS_WATERLINE_CLIP
  {
#ifdef TS_MARKS_ONLY
    water = seaH(p.xz, uHead[2].w, uHead[3].w);
#else
    Facet wf = facetAt(p.xz, rvReadParam(67.0), uHead[2].w, uHead[3].w, rvReadParam(68.0));
    water = wf.centre.y - (wf.n.x * (p.x - wf.centre.x) + wf.n.z * (p.z - wf.centre.z)) / wf.n.y;
#endif
    hasWater = true;
    if (p.y < water) {
      discard;
    }
  }
#endif

  float i = (slot < 0.0) ? (-1.0 - slot) : slot;
  vec3 rn = vec3(floor(n.x * 4.0 + 0.5), floor(n.y * 4.0 + 0.5), floor(n.z * 4.0 + 0.5));
  float face = tsHash(vec2(i * 3.7 + part, dot(rn, vec3(1.0, 7.0, 49.0))));

  float y = (p.y - gBase) / unscaledSize;
  vec3 albedo;
  if (part > 2.5) {
    albedo = vec3(0.11, 0.105, 0.1);
  } else if (part > 1.5) {
    albedo = vec3(0.025);
  } else if (kind > 1.5) {
    albedo = vec3(0.36, 0.13, 0.09);
  } else if (kind > 0.5) {
    albedo = vec3(0.3, 0.29, 0.27);
  } else {
    albedo = vec3(0.62, 0.07, 0.025);
    if (part < 0.5 && y < 0.9) {
      albedo = vec3(0.03);
    }
  }
  albedo *= 0.96 + 0.08 * face;
  if (broken > 0.5 && part < 2.5) {
    albedo = mix(albedo, vec3(albedo.y) * 0.6 + vec3(0.12, 0.08, 0.06), 0.35) * 0.85;
  }

  if (p.y < 3.0) {
    if (!hasWater) {
#ifdef TS_MARKS_ONLY
      water = seaH(p.xz, uHead[2].w, uHead[3].w);
#else
      Facet wf = facetAt(p.xz, rvReadParam(67.0), uHead[2].w, uHead[3].w, rvReadParam(68.0));
      water = wf.centre.y - (wf.n.x * (p.x - wf.centre.x) + wf.n.z * (p.z - wf.centre.z)) / wf.n.y;
#endif
    }
    bool wet = (p.y - water) < ((broken > 0.5) ? 1.1 : 0.4);
    if (wet) {
      albedo *= 0.45;
    }
  }

#ifdef RV_LITE
  float lit = 1.0;
#else
  float lit = rvLowQuality(rvReadCore(24.0)) ? 1.0 : sunlit(p, n, rvReadParam(65.0), slot);
#endif

  vec3 d = normalize(p - uHead[0].xyz);
  float ao = mix(0.55, 1.0, sat(0.5 + 0.5 * n.y)) * mix(0.7, 1.0, smoothstep(0.0, 3.0, p.y));
  float sun = max(dot(n, LIGHT_SUN), 0.0) * lit;
  vec3 lamp = vec3(0.0);
  if (slot >= 0.0) {
    lamp = LANTERN * lanternGlow(i) * 0.18 * smoothstep(1.5, 4.5, y);
  }
  vec3 spiritsHere = spiritLight(p, n);
  vec3 col = albedo * (LIGHT_SUN_COLOUR * sun + LIGHT_AMBIENT * (0.55 + 0.45 * n.y) * ao + lamp + spiritsHere);
  float gloss = ((kind < 0.5 || kind > 1.5) && part < 2.5) ? 1.0 : 0.0;
  float sp = max(dot(n, normalize(LIGHT_SUN - d)), 0.0);
  float sp2 = sp * sp;
  float sp3 = sp2 * sp;
  float sp6 = sp3 * sp3;
  float sp15 = sp6 * sp6 * sp3;
  float sp30 = sp15 * sp15;
  col += LIGHT_SUN_COLOUR * sp30 * 0.12 * gloss * lit;

  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  fragColor = rvFinishScene(col + keepUniforms, uv);
}
