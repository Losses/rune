#version 460 core
#include "prelude.glsl"
#include "neon_street_hit.glsl"

// 16-bit log-depth pass for ink outline edge detection on T1..T3.

const float LOG_DEPTH_MIN = -2.9957323; // log(0.05)
const float LOG_DEPTH_MAX = 5.5214609;  // log(250.0)

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 coord = FlutterFragCoord().xy;
  vec2 uv = coord * invSize;
  vec2 pxP = vec2(uv.x - 0.5, 0.5 - uv.y) * vec2(uSize.x * invSize.y, 1.0);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  vec4 s0 = rvReadStateV4(0.0);
  vec4 s1 = rvReadStateV4(4.0);
  vec4 s2 = rvReadStateV4(8.0);
  vec4 s4 = rvReadStateV4(16.0);
  vec4 stHero = rvReadStateV4(20.0);
  float quality = rvReadCore(24.0);

  vec3 o;
  vec3 d;
  float pix;
  nsCameraRay(pxP, invSize.y, s0.xyz, s0.w, s1.x, s1.y, s1.z, o, d, pix);

  int ix = int(floor(mod(coord.x, 4.0)));
  int iy = int(floor(mod(coord.y, 4.0)));
  float dither = (nsBayer4x4(ix, iy) + 0.5) / 16.0;

  float tg = (d.y < 0.0) ? (-o.y / d.y) : FAR;
  float gridSteps = floor(mix(40.0, 72.0, quality) + 0.5);
  float streetSteps = floor(mix(16.0, 28.0, quality) + 0.5);
  vec4 met = nsFind(o, d, pix, gridSteps, streetSteps, min(tg, FAR), dither, s4.z, s2.z, stHero, quality, uTimeInfo.z);
  float tmax = (d.y < 0.0 && tg <= met.x) ? tg : met.x;
  float depth = tmax * length(d);

  float norm = sat((log(max(depth, 0.05)) - LOG_DEPTH_MIN) / (LOG_DEPTH_MAX - LOG_DEPTH_MIN));
  float q = floor(norm * 65535.0 + 0.5);
  float hi = floor(q / 256.0) / 255.0;
  float lo = (q - floor(q / 256.0) * 256.0) / 255.0;
  fragColor = vec4(hi + keepUniforms, lo, 0.0, 1.0);
}
