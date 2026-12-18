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

#include "../state_helpers.glsl"
#include "rast_common.glsl"

void main() {
  vec3 o = grCamPos();
  vec3 d = grViewDir();
  vec3 col = grHaze(d, grThemeV3(0), grThemeV3(1), grThemeV3(2), grThemeV3(12));

#ifdef RV_GROWTH_MRT
  fragDepth = vec4(grEncodeLogDepth(1000.0), 0.0, 0.0, 1.0);
#endif

  col = grApplyRodGlowAndDust(col, o, d, 1000.0);

  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(col + keepUniforms, uv);
}
