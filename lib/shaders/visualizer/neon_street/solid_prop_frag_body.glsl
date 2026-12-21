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
flat in vec3 vLocalNorm;
flat in vec4 vMeta;

float nsAxisFromNorm(vec3 n) {
  vec3 a = abs(n);
  if (a.y >= a.x && a.y >= a.z) return 3.0;
  if (a.x >= a.z) return 1.0;
  return 2.0;
}

vec3 nsBikePaint(int idx) {
  if (idx == 0) return vec3(0.75, 0.7, 0.6);
  if (idx == 1) return vec3(0.3, 0.55, 0.48);
  if (idx == 2) return vec3(0.6, 0.07, 0.05);
  return vec3(0.05);
}

#ifndef RV_LITE
vec3 nsVendingBody(int idx) {
  if (idx == 0) return vec3(0.55, 0.05, 0.04);
  if (idx == 1) return vec3(0.75, 0.75, 0.72);
  if (idx == 2) return vec3(0.05, 0.15, 0.45);
  return vec3(0.08, 0.3, 0.12);
}

vec3 nsVendingHue(int idx) {
  if (idx == 0) return vec3(0.9, 0.15, 0.1);
  if (idx == 1) return vec3(0.95, 0.75, 0.1);
  if (idx == 2) return vec3(0.15, 0.4, 0.9);
  if (idx == 3) return vec3(0.2, 0.75, 0.3);
  return vec3(0.9, 0.9, 0.85);
}
#endif

void main() {
  float kind = vMeta.x;
  float p0 = vMeta.y;
  float p1 = vMeta.z;
  float p2 = vMeta.w;

  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  vec3 dn = rel / max(dist, 1e-5);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;
  float aa = dist * pix;
  float face = nsAxisFromNorm(vLocalNorm);

  float stRow0 = uHead[4].z;
  float stM0Base = uHead[4].w;
  float stDistrict = uHead[3].w;
  float stDark = uHead[3].y;
  float stSignal = uHead[4].x;
  vec4 stHero = uHead[5];
  float quality = rvReadCore(24.0);

  bool streetLit = (kind > 0.5 && kind < 1.5) ||
    (kind > 2.5 && kind < 8.5) ||
    (kind > 9.5 && kind < 10.5);
  vec3 street = vec3(0.0);
  if (streetLit) {
    street = nsStreetLight(vec3(vWorldPos.x, 0.0, vWorldPos.z), true, stRow0, stM0Base, stDistrict, stDark, stHero, quality);
  }

  vec3 col = vec3(0.0);
  if (kind < 0.5) {
    // 0: Rooftop torii (p0=r.z, p1=r.w, p2=part)
    float up = (vWorldPos.y - p1) / max(p0, 1e-4);
    vec3 albedo = (p2 > 3.5 && face > 2.5) ? vec3(0.02) : vec3(0.55, 0.06, 0.025);
    float fdim = (face > 2.5) ? 0.6 : ((face < 1.5) ? 1.0 : 0.8);
    vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 4.0 + vec3(0.45, 0.24, 0.12) * exp(-up * 0.9);
    col = albedo * light * fdim;
  } else if (kind < 1.5) {
    // 1: Street torii (p0=piece)
    vec3 albedo = (p0 > 1.5 && face > 2.5) ? vec3(0.02) : vec3(0.55, 0.06, 0.025);
    float fdim = (face > 2.5) ? 0.6 : ((face < 1.5) ? 1.0 : 0.8);
    vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 4.0 + street * 0.3 * exp(-vWorldPos.y * 0.25) + vec3(0.45, 0.24, 0.12) * 0.6 * exp(-vWorldPos.y * 0.5);
    col = albedo * light * fdim;
  } else if (kind < 2.5) {
    // 2: Shop awning (p0=n, p1=s)
    vec2 id = vec2(p0, p1);
    vec3 canvas = mix(nsNeon(nsH21(id + 7.7), stDistrict), vec3(0.9), 0.25);
    float stripe = step(0.5, fract((vWorldPos.z - p0 * UNIT) / 0.45));
    vec3 cloth = mix(canvas, vec3(0.85, 0.82, 0.78), stripe * 0.7);
    vec3 shop = nsShopLight(p0, p1, stDistrict);
    if (face > 2.5) {
      col = (dn.y > 0.0) ? (cloth * shop * 0.6 + cloth * 0.01) : (cloth * 0.03);
    } else {
      col = cloth * (0.04 + 0.3 * rv_luma(shop));
    }
  } else if (kind < 3.5) {
    // 3: Utility pole
    vec3 light = street * 0.5 * exp(-vWorldPos.y * 0.12) + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1);
    vec3 albedo = mix(vec3(0.35, 0.34, 0.32), vec3(0.6, 0.55, 0.4), rv_band(vWorldPos.y, 1.4, 2.2, 0.01) * 0.6);
    col = albedo * light;
  } else if (kind < 4.5) {
    // 4: Traffic signal (p0=s, p1=zp, p2=part)
    float s = p0;
    float zp = p1;
    float part = p2;
    vec3 light = street * 0.3 * exp(-vWorldPos.y * 0.15) + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 3.0;
    bool go = stSignal > 0.5;
    if (part < 0.5) {
      col = vec3(0.32, 0.33, 0.35) * light;
    } else if (part < 1.5) {
      vec3 c = vec3(0.12, 0.13, 0.14) * light;
      if (vWorldPos.z < zp - 0.085) {
        vec2 q = vec2(vWorldPos.x - nsSignalHead(s), vWorldPos.y - 5.15);
        float k = clamp(floor(q.x / 0.4 + 0.5), -1.0, 1.0);
        float r = length(vec2(q.x - 0.4 * k, q.y));
        vec3 lamp = go ? (vec3(0.15, 1.0, 0.75) * 4.5) : vec3(0.01, 0.035, 0.03);
        if (k > 0.5) lamp = (!go) ? vec3(6.0, 0.3, 0.1) : vec3(0.05, 0.004, 0.002);
        else if (k > -0.5) lamp = vec3(0.05, 0.035, 0.0);
        c = mix(c, vec3(0.01), smoothstep(0.17 + aa, 0.17, r));
        c = mix(c, lamp, smoothstep(0.135 + aa, 0.135, r));
      }
      col = c;
    } else if (part < 2.5) {
      col = vec3(0.1, 0.105, 0.11) * light;
    } else if (part < 3.5) {
      vec3 c = vec3(0.06) * light;
      if (abs(vWorldPos.x - (nsSignalPole(s) - s * 0.34)) < 0.01) {
        bool top = vWorldPos.y > 2.65;
        vec2 f = vec2(vWorldPos.z - zp, vWorldPos.y - (top ? 2.83 : 2.47));
        float man = min(length(f - vec2(0.0, 0.1)) - 0.035, rv_sd_box(f + vec2(0.0, 0.03), vec2(0.04, 0.09)));
        vec3 colour = top ? vec3(5.0, 0.3, 0.12) : vec3(0.1, 1.0, 0.75) * 3.5;
        c = mix(c, vec3(0.01), rv_band(f.y, -0.15, 0.15, aa) * rv_band(f.x, -0.15, 0.15, aa));
        c = mix(c, (top == go) ? colour : (colour * 0.015), smoothstep(aa, -aa, man));
      }
      col = c;
    } else {
      if (vWorldPos.z < zp - 0.125) {
        vec2 q = vec2(vWorldPos.x - (nsSignalPole(s) - s * 0.33), vWorldPos.y - 3.825);
        float tri = step(-0.15, q.y) * step(abs(q.x), 0.19 * (0.18 - q.y) / 0.33);
        col = mix(vec3(0.03, 0.12, 0.6), vec3(0.85), tri) * (light * 1.5 + vec3(0.03));
      } else {
        col = vec3(0.3) * light;
      }
    }
  } else if (kind < 5.5) {
    // 5: Hero lamp solid (p0=part: 0=pole/arm, 1=globe)
    if (p0 < 0.5) {
      vec3 light = street * 0.3 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 3.0;
      col = vec3(0.1, 0.13, 0.12) * light;
    } else {
      col = vec3(2.6, 2.25, 1.7) * (0.75 + 0.3 * sat((4.53 - vWorldPos.y) / 0.32));
    }
  } else if (kind < 6.5) {
    // 6: Hero bike solid (p0=n, p1=s, p2=part)
    vec3 light = street * 0.35 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 3.0;
    int pIdx = int(clamp(floor(nsH21(vec2(p0, p1) + 7.7) * 4.0), 0.0, 3.0));
    vec3 paint = nsBikePaint(pIdx);
    if (p2 < 0.5) {
      col = paint * light * 1.2;
    } else if (p2 < 1.5) {
      col = vec3(0.02) * light;
    } else if (p2 < 2.5) {
      vec3 steel = vec3(0.5, 0.52, 0.55) * light;
      float u = p1 * (p1 * (nsWallX(p0, p1) - 0.55) - vWorldPos.x);
      if (u > 0.92 && vWorldPos.y > 0.79) {
        vec2 g = vec2((abs(vWorldPos.z - (p0 * UNIT + 2.25)) > 0.175) ? u : vWorldPos.z, vWorldPos.y) / 0.045;
        float wire = max(rv_band(fract(g.x), 0.0, 0.22, aa / 0.045), rv_band(fract(g.y), 0.0, 0.22, aa / 0.045));
        col = mix(vec3(0.012), steel, max(wire, smoothstep(0.3, 0.6, aa / 0.045)));
      } else {
        col = steel;
      }
    } else if (p2 < 3.5) {
      col = vec3(0.04, 0.03, 0.025) * light;
    } else {
      col = paint * 0.8 * light;
    }
  } else if (kind < 7.5) {
    // 7: Street arch pillars/trim
    vec3 light = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0 + street * 0.2;
    col = vec3(0.12, 0.12, 0.13) * light;
  }
#ifndef RV_LITE
  else if (kind < 8.5) {
    // 8: Vending machine (p0=n, p1=s, p2=k)
    float aaX = dist * pix / max(abs(dn.x), 0.15);
    vec2 id = vec2(p0 * 3.0 + p2, p1);
    vec3 body = nsVendingBody(int(clamp(floor(nsH21(id + 98.3) * 4.0), 0.0, 3.0)));
    vec3 light = street * 0.25 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0;
    float w = nsWallX(p0, p1);
    bool front = abs(vWorldPos.x - p1 * (w - 0.75)) < 0.01;
    if (!front) {
      col = body * light;
    } else {
      float z0 = p0 * UNIT + 0.5 + p2 * 0.95;
      float u = vWorldPos.z - z0;
      vec3 c = body * light;
      float glass = rv_band(u, 0.08, 0.82, aaX) * rv_band(vWorldPos.y, 0.95, 1.75, aaX);
      if (glass > 0.0) {
        float row = floor((vWorldPos.y - 0.95) / 0.27);
        float fy = fract((vWorldPos.y - 0.95) / 0.27);
        float cIdx = floor((u - 0.08) / 0.09);
        float fx = fract((u - 0.08) / 0.09);
        float bottle = rv_band(fx, 0.2, 0.8, aaX / 0.09) * rv_band(fy, 0.12, 0.7, aaX / 0.27);
        vec3 drink = nsVendingHue(int(clamp(floor(nsH21(vec2(cIdx, row) + id) * 5.0), 0.0, 4.0)));
        c = mix(c, mix(vec3(1.1, 1.1, 1.05), drink, bottle), glass);
      }
      c = mix(c, vec3(0.9, 0.5, 0.2) * 1.2, rv_band(u, 0.1, 0.8, aaX) * rv_band(vWorldPos.y, 0.88, 0.92, aaX) * step(0.5, fract(u / 0.09)));
      c = mix(c, vec3(0.01), rv_band(u, 0.15, 0.75, aaX) * rv_band(vWorldPos.y, 0.2, 0.45, aaX));
      col = c;
    }
  } else if (kind < 9.5) {
    // 9: Structural front part (p0=n, p1=s, p2=piece 0..4)
    float aaX = dist * pix / max(abs(dn.x), 0.15);
    vec2 span = nsRowSpan(p0, p1);
    vec2 bid = vec2(span.x, p1);
    vec3 below = nsShopColour(p0, p1, stDistrict) * 0.12 * exp(-max(vWorldPos.y - 2.5, 0.0) * 0.45);
    vec3 ambient = rvReadParam(30.0) * vec3(0.9, 0.95, 1.1);
    vec3 skyCol = rvReadParam(30.0) * vec3(0.75, 0.85, 1.25) * 3.0;
    vec3 light = ambient + below * 0.6 + skyCol * 0.25;
    if (face > 2.5) {
      light = (dn.y < 0.0) ? (ambient + skyCol) : (ambient * 0.5 + below * 1.4);
    }
    if (p2 > 3.5) {
      col = vec3(0.03) * light;
    } else if (p2 > 2.5) {
      col = vec3(0.06, 0.06, 0.07) * light;
    } else if (p2 > 1.5) {
      col = vec3(0.18, 0.2, 0.24) * light;
    } else if (p2 > 0.5) {
      float post = rv_band(fract(vWorldPos.z / 0.9), 0.0, 0.06, aaX / 0.9);
      float rim = 1.0 - rv_band(fract((vWorldPos.y - 3.3) / STOREY) * STOREY, 0.2, 1.05, aaX);
      col = mix(vec3(0.35, 0.38, 0.42), nsAlbedoOf(bid) * 1.2, max(post, rim)) * light;
    } else {
      col = nsAlbedoOf(bid) * 1.15 * light;
    }
  } else if (kind < 10.5) {
    // 10: Shrine (p0=n, p1=s, p2=piece 0..5)
    vec3 light = street * 0.4 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0;
    if (p2 > 4.5) {
      float v = (vWorldPos.y - 1.17) / 0.13;
      float ribs = 0.75 + 0.25 * cos(v * 18.0);
      col = (abs(v) > 0.8) ? vec3(0.02) : (vec3(2.2, 0.35, 0.12) * ribs * (1.1 - 0.5 * v * v));
    } else if (p2 > 3.5) {
      col = ((face > 2.5) ? vec3(0.02) : vec3(0.55, 0.06, 0.025)) * light;
    } else if (p2 > 2.5) {
      col = vec3(0.55, 0.06, 0.025) * light;
    } else if (p2 > 1.5) {
      col = vec3(0.05, 0.05, 0.055) * light;
    } else if (p2 > 0.5) {
      float w = p1 * nsWallX(p0, p1);
      bool front = face < 1.5 && abs(vWorldPos.x - (w - p1 * 0.8)) < 0.02;
      float glow = (front ? 1.0 : 0.0) * smoothstep(0.25, 0.0, abs(vWorldPos.z - (p0 * UNIT + 2.25))) * smoothstep(0.3, 0.0, abs(vWorldPos.y - 0.85));
      col = vec3(0.22, 0.13, 0.07) * light + vec3(1.0, 0.55, 0.2) * 1.5 * glow;
    } else {
      col = vec3(0.32, 0.31, 0.3) * light;
    }
  } else {
    // 11: Banner pole (p0=n, p1=s)
    vec3 light = nsShopColour(p0, p1, stDistrict) * 0.5 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 2.0;
    col = vec3(0.3) * light;
  }
#endif

  col = nsFogged(col, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
#ifndef RV_T0
  fragDepth = vec4(nsEncodeLogDepth(dist), 0.0, 0.0, 1.0);
#endif
}
