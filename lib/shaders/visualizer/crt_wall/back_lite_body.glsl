// Lightweight back-wall fragment body for CRT Wall T0/T1 (RV_LITE) passes.
#define RV_NO_STATE 1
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
#include "lit_common.glsl"

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uv.x - 0.5, 0.5 - uv.y) * vec2(uSize.x * invSize.y, 1.0);
  vec3 rd = cwCameraRay(pxP);

  vec3 outCol = vec3(0.0);
  if (rd.z > 0.0) {
    vec3 o = uHead[0].xyz;
    vec3 hN = vec3(0.0, 0.0, -1.0);
    float hT = max(-o.z / max(rd.z, 1e-6), 0.0);
    vec3 p = o + rd * hT;
    float key = samplePool(p);
    vec3 c = lit(vec3(0.025), hN, rd, key, 0.5, 0.1, 8.0, vec3(0.0)) * 0.5;
    float intoDark = 1.0;
    float view = uHead[1].z;
    if (view > 2.5 && view < 3.5) {
      intoDark = exp(-0.12 * max(hT - 3.0, 0.0));
    }
    outCol = grade(c) * intoDark;
  }

  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(outCol + keepUniforms, uv);
}
