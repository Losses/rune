#version 460 core
#include "prelude.glsl"

// 1:1 GLSL port of HEAD:visualizer/scenes/neon-street/grade.wgsl.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

uniform sampler2D uState;
#include "state_helpers.glsl"
uniform sampler2D uTrail;
uniform sampler2D uStreet;

const int REDS = 0;
const int INK = 1;
const int THEME = 2;
const int GREY = 3;

const float GREY_DIM = 0.6;
const float GREY_TINT = 0.07;
const float GREY_ACCENT = 0.3;

vec3 ramp(float t, vec3 a, vec3 b, vec3 c, vec3 d) {
  float x = sat(t) * 3.0;
  if (x < 1.0) return mix(a, b, x);
  if (x < 2.0) return mix(b, c, x - 1.0);
  return mix(c, d, x - 2.0);
}

vec3 atLightness(vec3 c, float l) {
  return c / max(rv_luma(c), 1e-4) * l;
}

vec3 mappedGrade(
  int kind, vec3 c, float l, float t, float lt,
  vec3 r0, vec3 r1, vec3 r2, vec3 r3,
  float posterizeP, float crushP, float accentP
) {
  vec3 g = vec3(1.0);
  float dim = 1.0;
  if (kind == THEME) {
    g = ramp(t, r0, r1, r2, r3);
  } else if (kind == REDS) {
    g = ramp(t, vec3(0.03, 0.0, 0.006), vec3(0.4, 0.02, 0.035), vec3(1.0, 0.07, 0.06), vec3(1.0, 0.88, 0.86));
  } else if (kind == GREY) {
    g = mix(vec3(1.0), r2 / max(rv_luma(r2), 1e-3), GREY_TINT);
    dim = GREY_DIM;
  }
  vec3 outCol = atLightness(g, lt * dim);
  if (t < 1.0 / max(posterizeP, 2.0)) {
    outCol *= 1.0 - crushP;
  }
  if (kind == INK || kind == GREY) {
    bool themed = (kind == GREY);
    vec3 acc = themed ? (r2 / max(rv_luma(r2), 1e-3) * 0.35) : vec3(1.0, 0.05, 0.04);
    float redness = sat((c.r - max(c.g, c.b)) / max(c.r, 1e-4)) * smoothstep(1.2, 2.5, c.r);
    outCol = mix(outCol, atLightness(acc, max(l, lt * dim)), redness * accentP * (themed ? GREY_ACCENT : 1.0));
  }
  return outCol;
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 coord = FlutterFragCoord().xy;
  vec2 uv = coord * invSize;
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uAccent.x) * 0.0;

  vec3 c = (uTierInfo.x < 0.5)
    ? rvDecodeHdr(texture(uStreet, uv))
    : rvDecodeHdr(texture(uTrail, uv));
  float l = rv_luma(c);

  int paletteP = int(floor(rvReadParam(42.0) + 0.5));
  float paletteKey = rvReadParam(43.0);
  float halftoneP = rvReadParam(47.0);
  float crushP = rvReadParam(48.0);
  float posterizeP = rvReadParam(49.0);
  float accentP = rvReadParam(50.0);
  float coolShadows = rvReadParam(41.0);

  if (paletteP == 0) {
    float shadows = 1.0 - smoothstep(0.0, 0.15, l);
    c *= mix(vec3(1.0), vec3(0.85, 0.9, 1.2), shadows * 0.5 * coolShadows);
    fragColor = rvFinishScene(c + keepUniforms, uv);
    return;
  }

  float t = l / (l + paletteKey);
  if (posterizeP >= 2.0) {
    float n = posterizeP;
    float rise = smoothstep(0.42, 0.58, fract(t * n));
    if (halftoneP > 0.0) {
      float cover = smoothstep(0.3, 0.7, fract(t * n));
      vec2 g = mat2(0.7071, -0.7071, 0.7071, 0.7071) * coord / halftoneP;
      float r = length(fract(g) - 0.5);
      rise = 1.0 - smoothstep(-0.7, 0.7, (r - 0.71 * sqrt(cover)) * halftoneP);
    }
    t = (floor(t * n) + rise) / n;
  }
  float lt = t * paletteKey / max(1.0 - t, 0.02);

  float stColour = rvReadStateF(17.0);
  vec3 r0 = rvReadStateV3(24.0);
  vec3 r1 = rvReadStateV3(28.0);
  vec3 r2 = rvReadStateV3(32.0);
  vec3 r3 = rvReadStateV3(36.0);

  vec3 outCol;
  if (paletteP == 1) {
    outCol = mappedGrade(REDS, c, l, t, lt, r0, r1, r2, r3, posterizeP, crushP, accentP);
  } else if (paletteP == 2) {
    outCol = mappedGrade(INK, c, l, t, lt, r0, r1, r2, r3, posterizeP, crushP, accentP);
  } else if (paletteP == 3) {
    outCol = mappedGrade(THEME, c, l, t, lt, r0, r1, r2, r3, posterizeP, crushP, accentP);
  } else if (stColour < 0.001) {
    outCol = mappedGrade(GREY, c, l, t, lt, r0, r1, r2, r3, posterizeP, crushP, accentP);
  } else if (stColour > 0.999) {
    outCol = mappedGrade(THEME, c, l, t, lt, r0, r1, r2, r3, posterizeP, crushP, accentP);
  } else {
    outCol = mix(
      mappedGrade(GREY, c, l, t, lt, r0, r1, r2, r3, posterizeP, crushP, accentP),
      mappedGrade(THEME, c, l, t, lt, r0, r1, r2, r3, posterizeP, crushP, accentP),
      stColour
    );
  }

  fragColor = rvFinishScene(outCol + keepUniforms, uv);
}
