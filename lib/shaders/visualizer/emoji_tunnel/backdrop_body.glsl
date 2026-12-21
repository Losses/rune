#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
uniform sampler2D uNoise;
#include "../state_helpers.glsl"
#include "../noise_tex.glsl"
#include "rast_common.glsl"

float etHash(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

void main() {
  float pixel;
  vec2 pxP = etFragPxP(pixel);
  float focal = ET_FOCAL;
  vec3 d = normalize(CAM_FWD * focal + CAM_RIGHT * pxP.x + CAM_UP * pxP.y);
  vec3 o = CAM_POS;
  float phase = ET_PHASE;

  float ahead = max(d.z, 0.0);
  vec3 c = mix(stCol(0), stCol(1), smoothstep(0.0, 1.0, d.z));
  float inputEnergy = rvReadInput(4.0);
  float pCore = rvReadParam(17.0);
  float pLines = rvReadParam(18.0);
  float pGlints = rvReadParam(20.0);
  float pClouds = rvReadParam(21.0);
  float pFocal = max(rvReadParam(26.0), 0.1);

  float core = pCore * mix(0.75, 1.25, inputEnergy);
  float zf = focal / pFocal;
  float zoom = zf * zf;
  c += stCol(2) * core * (pow(ahead, 1500.0 * zoom) * 8.0 + pow(ahead, 150.0 * zoom) * 1.0 + pow(ahead, 14.0 * zoom) * 0.15);
  c += stCol(3) * core * pow(ahead, 8.0 * zoom) * 0.04;
  vec2 roundDir = normalize(d.xy + vec2(1e-6, 0.0));
  float rBase = 0.5 + 0.5 * rvLiteNoise(roundDir * 5.0 + vec2(phase * 0.05, 0.0));
  float rBase2 = rBase * rBase;
  float rays = rBase2 * rBase2 * rBase2;
  c += stCol(4) * core * rays * pow(ahead, 30.0 * zoom) * 1.5;

  float a = dot(d.xy, d.xy);
  if (a >= 1e-8) {
    float invA = 1.0 / a;
    float b = dot(o.xy, d.xy);
    float oo = dot(o.xy, o.xy);
    float b2 = b * b;

    // The wall light pulse at a structural boundary: outward from the core (ET_RING_S > 0) or
    // inward into it (ET_RING_S < 0). The CPU writes 0 otherwise, so this frame-uniform branch
    // costs nothing between boundaries. No beat signal is read here.
    float ringS = ET_RING_S;
    float ringE = abs(ringS);
    if (ringE > 0.004) {
      float wallR = rvReadParam(16.0) + 1.0;
      float tR = (-b + sqrt(max(b2 - a * (oo - wallR * wallR), 0.0))) * invA;
      vec3 pR = o + d * tR;
      float dz = pR.z - ET_RING_Z;
      float sigma = (ringS > 0.0) ? (0.48 + tR * 0.095) : (0.68 + tR * 0.125);
      float invSig = 1.0 / sigma;
      float ringBand = exp(-0.5 * dz * dz * invSig * invSig);
      vec2 wispP = pR.xy * 0.55 + vec2(pR.z * 0.08, -pR.z * 0.06);
#ifdef RV_T0
      float wispN = 0.5 * rvLiteNoise(wispP);
#else
      float wispN = rvLiteFbm(wispP, 2);
#endif
      float wisp = smoothstep(0.0, 0.45, wispN + 0.18);
      float ringFade = exp(-tR * 0.016) * smoothstep(3.0, 8.0, tR);
      float ringGain = (ringS > 0.0) ? 0.26 : 0.22;
      c += stCol(5) * ringBand * wisp * ringFade * ringE * mix(0.72, 1.0, ET_COLOUR) * ringGain;
    }

    float radius = 4.5;
#ifdef RV_T0
    for (int wi = 0; wi < 2; wi++) {
#else
    for (int wi = 0; wi < 3; wi++) {
#endif
      float w = float(wi);
      float lines = 40.0 + 40.0 * w;
      float t = (-b + sqrt(max(b2 - a * (oo - radius * radius), 0.0))) * invA;
      vec3 p = o + d * t;
      float cell = (rv_atan2(p.y, p.x) / 6.2831853 + 0.5) * lines;
      float idx = floor(cell);
      vec2 key = vec2(idx, w * 7.0);
      if (etHash(key + 0.1) < pLines) {
        float shift = (etHash(key + 0.2) - 0.5) * 0.6;
        float across = abs(fract(cell) - 0.5 - shift) * 6.2831853 * radius / lines;
        float foot = max(t * pixel, 1e-5);
        float width = 0.012;
        float wide = max(width, foot);
        float cover = clamp((wide * 0.5 - across) / foot + 0.5, 0.0, 1.0) * width / wide;
        float len = mix(3.0, 25.0, etHash(key + 0.3));
        float seg = fract((p.z + etHash(key + 0.4) * len) / len);
        float dash = smoothstep(0.0, 0.08, seg) * (1.0 - smoothstep(0.55, 0.65, seg));
        float fade = exp(-t * 0.015) * smoothstep(1.0, 5.0, t);
        c += stCol(5) * cover * dash * fade * 0.5;
      }
      radius *= 1.8;
    }

    for (int wi = 0; wi < 2; wi++) {
      float w = float(wi);
      float gRadius = 2.4 + 2.6 * w;
      float t = (-b + sqrt(max(b2 - a * (oo - gRadius * gRadius), 0.0))) * invA;
      vec3 p = o + d * t;
      float around = (rv_atan2(p.y, p.x) / 6.2831853 + 0.5) * 70.0;
      float along = p.z / 1.3;
      vec2 cell = floor(vec2(around, along));
      vec2 key = cell + vec2(w * 131.0, 0.0);
      if (etHash(key + 0.5) < pGlints) {
        vec2 at = cell + 0.5 + (vec2(etHash(key + 0.6), etHash(key + 0.7)) - 0.5) * 0.6;
        vec2 off = (vec2(around, along) - at) * vec2(6.2831853 * gRadius / 70.0, 1.3);
        float foot = t * pixel;
        float sz = 0.035;
        float wide = max(sz, foot);
        float glow = smoothstep(wide, 0.0, length(off)) * (sz / wide) * (sz / wide);
        float hc = etHash(key + 0.8);
        vec3 tint = (hc > 0.85) ? stCol(9) : ((hc > 0.7) ? stCol(8) : ((hc > 0.4) ? stCol(7) : stCol(6)));
        c += tint * glow * 1.8 * smoothstep(12.0, 40.0, t);
      }
    }

    float radiusHaze = 13.0;
    float th = (-b + sqrt(max(b2 - a * (oo - radiusHaze * radiusHaze), 0.0))) * invA;
    vec3 ph = o + d * th;
#ifdef RV_T0
    float nh = rvLiteFbm(vec2(ph.x * 0.07 + ph.z * 0.015, ph.y * 0.07 - ph.z * 0.01), 2);
#else
    float nh = rvLiteFbm(vec2(ph.x * 0.07 + ph.z * 0.015, ph.y * 0.07 - ph.z * 0.01), 3);
#endif
    c += stCol(10) * smoothstep(0.1, 0.5, nh) * 0.22 * pClouds * exp(-th * 0.012);
  }

  fragColor = vec4(c, 1.0);
}
