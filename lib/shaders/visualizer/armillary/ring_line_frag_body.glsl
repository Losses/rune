#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
uniform sampler2D uState;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

flat in vec4 vRingX;
flat in vec4 vRingY;
flat in vec4 vRingZ;
flat in vec4 vRingCol;

vec2 offCircle(vec3 o, vec3 d, vec3 ax, float r) {
  float den = dot(d, ax);
  if (abs(den) < 1e-5) {
    return vec2(0.0, -1.0);
  }
  float t = dot(CENTRE - o, ax) / den;
  if (t <= 0.0 || t > 100.0) {
    return vec2(0.0, -1.0);
  }
  return vec2(length(o + d * t - CENTRE) - r, t);
}

struct RingAt {
  float offX;
  float k;
  vec2 nodes;
};

RingAt offRing2D(vec2 q2, float hx, float amp, RingAt near) {
  RingAt atRing;
  atRing.k = -1.0;
  atRing.nodes = vec2(0.0);
  if (amp < 0.001) {
    atRing.offX = hx;
    return atRing;
  }
  float at = fract(rv_atan2(q2.y, q2.x) / 6.2831853) * 96.0;
  float k = floor(at);
  vec2 nodes = near.nodes;
  if (abs(k - near.k) > 0.5) {
    nodes = vec2(roundSpectrum(k / 96.0), roundSpectrum((k + 1.0) / 96.0));
  }
  float outVal = mix(nodes.x, nodes.y, at - k);
  atRing.offX = hx - amp * outVal;
  atRing.k = k;
  atRing.nodes = nodes;
  return atRing;
}

void main() {
  float px1;
  vec2 pxP = armFragPxP(px1);
  vec3 d = viewRay(pxP);
  vec3 dx = viewRay(pxP + vec2(px1, 0.0));
  vec3 dy = viewRay(pxP + vec2(0.0, px1));

  vec3 rx = vRingX.xyz;
  vec3 ry = vRingY.xyz;
  vec3 rz = vRingZ.xyz;
  float r = vRingX.w;
  float amp = vRingY.w;

  vec3 o = CAM_POS;
  vec2 hc = offCircle(o, d, rz, r);
  vec2 hr = offCircle(o, dx, rz, r);
  vec2 ha = offCircle(o, dy, rz, r);
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  if (!(hc.y > 0.5 && hr.y > 0.0 && ha.y > 0.0)) {
    fragColor = vec4(0.0 + keepUniforms);
    return;
  }
  float pushed = (amp < 0.001) ? 0.0 : amp;
  float least = max(max(hc.x - pushed * 1.0001, -hc.x), 0.0);
  if (least >= 1.0) {
    fragColor = vec4(0.0);
    return;
  }
  vec3 p = o + d * hc.y - CENTRE;
  vec3 pr = o + dx * hr.y - CENTRE;
  vec3 pa = o + dy * ha.y - CENTRE;
  float sr = length(pr - p);
  float sa = length(pa - p);
  float inner = length(p) - max(sr, sa);
  const float lit = 0.4;
  if (inner > 1e-3) {
    float steep = (1.0 + pushed * 15.3 / inner) * length(vec2(sr, sa));
    float far = (rvReadCore(24.0) > 0.6 ? 8.0 : 4.0) * (2.0 + 2.0 * lit);
    if (least > far * 1.01 * max(steep, 1e-6)) {
      fragColor = vec4(0.0);
      return;
    }
  }
  vec2 qc = vec2(dot(p, rx), dot(p, ry));
  vec2 qr = vec2(dot(pr, rx), dot(pr, ry));
  vec2 qa = vec2(dot(pa, rx), dot(pa, ry));
  float side = clamp(dot(p, -CAM_FWD) / r, -1.0, 1.0);
  RingAt none;
  none.offX = 0.0;
  none.k = -1.0;
  none.nodes = vec2(0.0);
  RingAt here = offRing2D(qc, hc.x, amp, none);
  if (!(abs(here.offX) < 1.0)) {
    fragColor = vec4(0.0);
    return;
  }
  float rightX = offRing2D(qr, hr.x, amp, here).offX;
  float aboveX = offRing2D(qa, ha.x, amp, here).offX;
  float gap = abs(here.offX) / max(length(vec2(rightX - here.offX, aboveX - here.offX)), 1e-6);
  const float width = 1.8;
  float w = max(width, 1.0);
  float ink = (1.0 - smoothstep(w * 0.5, w * 0.5 + 1.0, gap)) * width / w
            + exp(-gap / (2.0 + 2.0 * lit)) * lit * 0.12;
  fragColor = vec4(vRingCol.rgb * mix(0.45, 1.0, side * 0.5 + 0.5), ink);
}
