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

uniform sampler2D uState;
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

  vec3 centreCol = rvDecodeHdr(texture(uLit, uv));
  float depthSample = decodeDepth(texture(uDepth, uv));
  float pDof = rvReadParam(26.0);
  float focus = max(rvReadStateF(10.0), 2.0);
  float quality = rvReadCore(24.0);

  if (uTierInfo.x < 1.5 || pDof <= 0.0 || depthSample < 0.001) {
    fragColor = rvEncodeHdr(centreCol + keepUniforms);
    return;
  }

  float own = blurOf(depthSample, focus, pDof);
  if (own < 0.5) {
    fragColor = rvEncodeHdr(centreCol + keepUniforms);
    return;
  }

  vec3 sum = centreCol;
  float weight = 1.0;
  int taps = (quality >= 1.0) ? 24 : ((quality >= 0.75) ? 16 : ((quality >= 0.5) ? 12 : 8));
  float ftaps = float(taps);
  vec2 turn = vec2(cos(2.39996), sin(2.39996));
  vec2 dir = vec2(1.0, 0.0);

  for (int i = 0; i < 24; i++) {
    if (i >= taps) break;
    float r = sqrt((float(i) + 0.5) / ftaps) * own;
    vec2 at = sat2(uv + dir * r * invSize);
    vec3 sCol = rvDecodeHdr(texture(uLit, at));
    float sDepth = decodeDepth(texture(uDepth, at));
    float w = smoothstep(r - 1.5, r, max(blurOf(sDepth, focus, pDof), own * 0.5));
    sum += sCol * w;
    weight += w;
    dir = vec2(dir.x * turn.x - dir.y * turn.y, dir.x * turn.y + dir.y * turn.x);
  }

  fragColor = rvEncodeHdr(sum / weight + keepUniforms);
}
