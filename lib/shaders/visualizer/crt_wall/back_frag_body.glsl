#ifdef RV_LITE
#define RV_NO_STATE 1
#endif
#include "../prelude_min.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

#ifndef RV_NO_STATE
uniform sampler2D uState;
#endif
#include "../state_helpers.glsl"
#include "../crt_wall_common.glsl"
#include "rast_common.glsl"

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
#ifdef RV_LITE
    float key = samplePool(p);
#else
    float key = keylit(p, hN, 2, vec4(0.0)) * samplePool(p);
#endif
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
