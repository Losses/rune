#version 460 core
#include "prelude.glsl"

// Static backdrop pass for Bellamy: sky gradient, grass + grass grain, far
// hill, and near hill. Cached in an RGBA8 FBO whenever (width, height,
// uHead[BLK_CANVAS]) is unchanged.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

#define RV_NO_STATE 1
#include "state_helpers.glsl"

#include "bellamy_blocks.glsl"
#include "bellamy_shapes.glsl"

const vec3 SKY_TOP = vec3(0.99, 0.88, 0.75);
const vec3 SKY_BOT = vec3(0.99, 0.94, 0.85);
const vec3 GRASS_TOP = vec3(0.95, 0.62, 0.36);
const vec3 GRASS_BOT = vec3(0.89, 0.47, 0.31);

void main() {
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  vec4 canvas = uHead[BLK_CANVAS];
  float W = canvas.x;
  float H = canvas.y;
  float night = canvas.z;
  float dusk = canvas.w;
  vec2 P = (FlutterFragCoord().xy / uSize - 0.5) * vec2(W, H);
  float aa = H / max(uSize.y, 1.0);
  float halfH = 0.5 * H;

  vec3 skyTop = mix(SKY_TOP, vec3(0.11, 0.13, 0.26), night);
  vec3 skyBot = mix(SKY_BOT, vec3(0.18, 0.21, 0.38), night);
  skyBot = mix(skyBot, vec3(0.96, 0.58, 0.42), dusk * 0.65);
  vec3 grassTop = mix(GRASS_TOP, GRASS_TOP * 0.48 + vec3(0.0, 0.08, 0.08), night);
  vec3 grassBot = mix(GRASS_BOT, GRASS_BOT * 0.42 + vec3(0.0, 0.05, 0.06), night);
  float gy = clamp(P.y / halfH, 0.0, 1.0);

  vec3 col;
  if (P.y < 0.0) {
    col = mix(skyTop, skyBot, clamp((P.y + halfH) / halfH, 0.0, 1.0));
  } else {
    col = mix(grassTop, grassBot, gy);
    float g = step(0.45, bHash(floor(P * 1.8)));
    col = mix(col, grassBot * 0.92, gy * g * 0.25);
  }
  if (P.y > -10.0) {
    float yBack = -4.2 - 3.2 * sin(P.x * 0.020 + 0.8) - 1.6 * cos(P.x * 0.042);
    float dBack = yBack - P.y;
    float g = step(0.42, bHash(floor(P * 2.0)));
    if (dBack < aa) {
      vec3 backCol = mix(vec3(0.97, 0.72, 0.48), vec3(0.28, 0.24, 0.38), night);
      vec3 bShade = mix(backCol, backCol * 1.10, smoothstep(-5.5, 0.0, dBack) * g * 0.65);
      col = mix(col, bShade, bFill(dBack, aa));
    }
    float yFront = 1.8 * sin(P.x * 0.017 - 0.4) + 1.0 * sin(P.x * 0.048);
    float dFront = yFront - P.y;
    if (dFront < aa) {
      vec3 frontCol = mix(grassTop, grassBot, gy);
      frontCol = mix(frontCol, grassTop * 1.12, smoothstep(-5.5, 0.0, dFront) * g * 0.65);
      col = mix(col, frontCol, bFill(dFront, aa));
    }
  }

  // Scale by 1/1.04 so sunlit hill highlights (> 1.0 before final sat3) fit
  // unclamped in RGBA8 with zero saturation loss.
  fragColor = vec4(sat3((col + keepUniforms) * (1.0 / 1.04)), 1.0);
}
