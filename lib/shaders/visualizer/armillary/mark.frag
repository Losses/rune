#version 460 core
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

in vec2 vLocal;
flat in vec4 vColorPlus;
flat in float vRad;

void main() {
  float px1 = 1.0 / max(uSize.y, 1.0);
  float ink;
  if (vColorPlus.w > 0.5) {
    float arm = vRad * 1.7;
    float thin = max(vRad * 0.45, px1 * 0.5);
    float h = (1.0 - smoothstep(thin * 0.5, thin * 0.5 + px1, abs(vLocal.y)))
            * (1.0 - smoothstep(arm, arm + px1, abs(vLocal.x)));
    float w = (1.0 - smoothstep(thin * 0.5, thin * 0.5 + px1, abs(vLocal.x)))
            * (1.0 - smoothstep(arm, arm + px1, abs(vLocal.y)));
    ink = max(h, w) * 0.8;
  } else {
    ink = 1.0 - smoothstep(vRad - px1 * 0.5, vRad + px1 * 0.5, length(vLocal));
  }
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = vec4(vColorPlus.rgb * ink + keepUniforms, 1.0);
}
