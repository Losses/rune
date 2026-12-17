#define RV_NO_STATE 1
#define TS_MARKS_ONLY 1
#include "../prelude.glsl"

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

// Bounded-octave fBm matching rv_fbm(p, octaves) 1:1 while avoiding Bifrost
// unrolling dead octaves beyond the tier's maximum (2 on T0, 3 on T1, 5 on T2+).
float skyFbm(vec2 p, int octaves) {
#ifdef RV_T0
  const int MAX_OCT = 2;
#elif defined(RV_LITE)
  const int MAX_OCT = 3;
#else
  const int MAX_OCT = 5;
#endif
  float sum = 0.0;
  float amp = 0.5;
  vec2 q = p;
  for (int i = 0; i < MAX_OCT; i++) {
    if (i >= octaves) break;
    sum += amp * rv_noise(q);
    q = q * 2.03 + vec2(17.1, 9.3);
    amp *= 0.5;
  }
  return sum;
}

vec3 sky(vec3 d) {
  float quality = rvReadCore(24.0);
  float up = max(d.y, 0.0);
  vec3 c = mix(LIGHT_HORIZON, LIGHT_ZENITH, pow(up, 0.55));
  c = mix(c, LIGHT_HORIZON * 0.8, smoothstep(0.0, -0.05, d.y));
  float s = max(dot(d, LIGHT_SKY_SUN), 0.0);
  float s2 = s * s;
  float s3 = s2 * s;
  float s4 = s2 * s2;
  float s8 = s4 * s4;
  float s16 = s8 * s8;
  float s32 = s16 * s16;
  float s64 = s32 * s32;
  c += LIGHT_SKY_COLOUR * (smoothstep(0.9993, 0.9997, s) * 6.0 * LIGHT_DISC + s64 * 0.35 + (s3 * s3) * 0.08);
  if (d.y > 0.01) {
    vec2 uv = d.xz / (d.y + 0.08) * 0.7 + vec2(uTimeInfo.z * 0.004, 0.0);
    int dropOct = int(clamp(floor((1.0 - quality) * 4.0 + 0.5), 0.0, 3.0));
    float n = skyFbm(uv * 1.3, 5 - dropOct);
    float cover = smoothstep(0.35 - 0.55 * LIGHT_CLOUDS, 0.6, n + 0.25);
    vec3 lit = mix(LIGHT_HORIZON * 0.9, LIGHT_SKY_COLOUR * 0.35 + LIGHT_HORIZON * 0.5, s3);
    c = mix(c, lit * (0.75 + 0.35 * n), cover * smoothstep(0.01, 0.15, d.y) * min(LIGHT_CLOUDS + 0.3, 1.0));
  }
  if (LIGHT_NIGHT > 0.0 && d.y > 0.0) {
    vec2 g = floor(d.xz / (d.y + 0.3) * 180.0);
    float star = step(0.997, tsHash(g)) * LIGHT_NIGHT * smoothstep(0.05, 0.3, d.y);
    c += vec3(0.8, 0.85, 1.0) * star * 0.6;
  }
  if (d.y > -0.002 && d.y < 0.06) {
    float az = rv_atan2(d.x, d.z);
    float stacks = rvReadParam(63.0);
    float big = max(rv_noise(vec2(az * 3.0, 0.5)) - 0.12, 0.0);
    float small = max(rv_noise(vec2(az * 11.0, 2.5)) - 0.3, 0.0);
    float h = big * 0.09 * stacks * 2.0 + small * 0.05 * stacks * 2.0;
    float edge = h + 0.004 * rv_noise(vec2(az * 90.0, 4.0));
    if (d.y < edge) {
      vec3 rock = vec3(0.05, 0.05, 0.055) * (LIGHT_AMBIENT + LIGHT_SUN_COLOUR * 0.15);
      c = mix(rock, LIGHT_HORIZON, 0.55);
    }
  }
  return c;
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uvInit = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uvInit.x - 0.5, 0.5 - uvInit.y) * vec2(uSize.x * invSize.y, 1.0);
  vec3 d = tsViewDir(pxP);
  vec3 col = sky(d);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(col + keepUniforms, uvInit);
}
