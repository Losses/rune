#version 460 core
#include "prelude.glsl"

// 1:1 GLSL port of HEAD:visualizer/scenes/growth/dof.wgsl.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

#define RV_NO_STATE 1
#include "state_helpers.glsl"
uniform sampler2D uLit;
uniform sampler2D uDepth;

float decodeDepth(vec4 px) {
  if (px.r <= 0.001) {
    return 0.0;
  }
  return exp(mix(-0.6931472, 6.9314718, px.r));
}

float blurOf(float depth, float focus, float pDof) {
  return clamp(pDof * abs(depth - focus) / max(depth, 0.5), 0.0, 1.0) * 14.0;
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  vec3 centreCol = rvDecodeHdr(textureLod(uLit, uv, 0.0));
  float depthSample = decodeDepth(textureLod(uDepth, uv, 0.0));
  float pDof = rvReadParam(26.0);
  float focus = max(uHead[2].z, 2.0);
  float quality = rvReadCore(24.0);

  vec3 result = centreCol;
  if (uTierInfo.x >= 1.5 && pDof > 0.0 && depthSample >= 0.001) {
    float own = blurOf(depthSample, focus, pDof);
    if (own >= 0.5) {
      vec3 sum = centreCol;
      float weight = 1.0;
      int taps = (quality >= 1.0) ? 24 : ((quality >= 0.75) ? 16 : ((quality >= 0.5) ? 12 : 8));
      float invTaps = 1.0 / float(taps);
      const vec2 TURN = vec2(-0.7373667, 0.6754927);
      float ownHalf = own * 0.5;
      vec2 dir = vec2(1.0, 0.0);

      for (int i = 0; i < 24; i++) {
        if (i >= taps) break;
        float r = sqrt((float(i) + 0.5) * invTaps) * own;
        vec2 at = sat2(uv + dir * r * invSize);
        vec3 sCol = rvDecodeHdr(textureLod(uLit, at, 0.0));
        float sDepth = decodeDepth(textureLod(uDepth, at, 0.0));
        float w = smoothstep(r - 1.5, r, max(blurOf(sDepth, focus, pDof), ownHalf));
        sum += sCol * w;
        weight += w;
        dir = vec2(dir.x * TURN.x - dir.y * TURN.y, dir.x * TURN.y + dir.y * TURN.x);
      }
      result = sum / weight;
    }
  }

  fragColor = rvEncodeHdr(result + keepUniforms);
}
