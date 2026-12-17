#define RV_NO_STATE 1
#define TS_MARKS_ONLY 1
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
#include "light_common.glsl"

in vec3 vWorldPos;
flat in vec3 vWorldN;
flat in float vSlotI;

void main() {
  vec3 n = normalize(vWorldN);
  vec3 d = normalize(vWorldPos - uHead[0].xyz);
  vec3 rn = vec3(floor(n.x * 4.0 + 0.5), floor(n.y * 4.0 + 0.5), floor(n.z * 4.0 + 0.5));
  float face = tsHash(vec2(vSlotI * 3.7 + 4.0, dot(rn, vec3(1.0, 7.0, 49.0))));
  float glow = lanternGlow(vSlotI);
  vec3 paper = vec3(0.7, 0.5, 0.34) * (LIGHT_SUN_COLOUR * max(dot(n, LIGHT_SUN), 0.0) * 0.3 + LIGHT_AMBIENT * 0.35);
  vec3 col = paper * (0.9 + 0.2 * face) + LANTERN * glow * 1.4 * (0.6 + 0.4 * max(dot(n, -d), 0.0));

  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  fragColor = rvFinishScene(col + keepUniforms, uv);
}
