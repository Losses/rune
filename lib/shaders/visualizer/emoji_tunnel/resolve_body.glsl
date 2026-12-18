#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
uniform sampler2D uRest;
uniform sampler2D uEmoji;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

vec3 atLightness(vec3 c, float l) {
  return c / max(rv_luma(c), 1e-4) * l;
}

vec3 rampCol(float t, vec3 r0, vec3 r1, vec3 r2, vec3 r3) {
  float x = sat(t) * 3.0;
  if (x < 1.0) return mix(r0, r1, x);
  if (x < 2.0) return mix(r1, r2, x - 1.0);
  return mix(r2, r3, x - 2.0);
}

vec3 grade(vec3 c, float colour) {
  float l = rv_luma(c);
  vec3 outCol = vec3(0.0);
  if (colour < 0.999) {
    vec3 r2 = stRamp(2);
    vec3 tint = r2 / max(rv_luma(r2), 1e-3);
    outCol = atLightness(mix(vec3(1.0), tint, GREY_TINT), l * GREY_DIM) * (1.0 - colour);
  }
  if (colour > 0.001) {
    outCol += atLightness(rampCol(l / (l + TONE_KEY), stRamp(0), stRamp(1), stRamp(2), stRamp(3)), l) * colour;
  }
  return outCol;
}

void main() {
  ivec2 coord = ivec2(gl_FragCoord.xy);
  vec3 rest = texelFetch(uRest, coord, 0).rgb;
  vec3 emojiCol = texelFetch(uEmoji, coord, 0).rgb;
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(grade(rest, ET_COLOUR) + emojiCol + keepUniforms, uv);
}
