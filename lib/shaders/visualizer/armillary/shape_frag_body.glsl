#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

flat in vec4 vPos;
flat in vec4 vN;
flat in vec4 vU;
flat in vec4 vCol;

void main() {
  float px1;
  vec2 pxP = armFragPxP(px1);
  vec3 d = viewRay(pxP);
  float den = dot(d, vN.xyz);
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  if (abs(den) < 1e-3) {
    fragColor = vec4(0.0 + keepUniforms);
    return;
  }
  float tp = dot(vPos.xyz - CAM_POS, vN.xyz) / den;
  if (tp <= 0.0) {
    fragColor = vec4(0.0);
    return;
  }
  vec3 q = CAM_POS + d * tp - vPos.xyz;
  vec3 uAxis = vU.xyz;
  vec3 vAxis = cross(vN.xyz, uAxis);
  vec2 at = vec2(dot(q, uAxis), dot(q, vAxis)) / max(vPos.w, 1e-5);
  float sector = 6.2831853 / max(vN.w, 3.0);
  float a = (fract(rv_atan2(at.y, at.x) / sector) - 0.5) * sector;
  vec2 w = length(at) * vec2(cos(a), sin(a));
  float off = length(vec2(w.x - cos(sector * 0.5), max(abs(w.y) - sin(sector * 0.5), 0.0)));
  float pixel = 1.0 / (CAM_FOCAL * max(uSize.y, 1.0));
  float gap = off * vPos.w / max(tp * pixel, 1e-6) * max(abs(den), 0.3);
  float lit = vU.w;
  float width = 0.6 + 0.5 * lit;
  float ink = (1.0 - smoothstep(width * 0.5, width * 0.5 + 1.0, gap)) * min(width, 1.0)
            + exp(-gap / 2.0) * 0.06;
  fragColor = vec4(vCol.rgb, ink);
}
