// Minimal fragment prelude for lightweight rasterized passes:
// highp defaults, FlutterFragCoord shim, basic math, luma, AgX, and HDR encode.
precision highp float;
precision highp int;
precision highp sampler2D;

#include <flutter/runtime_effect.glsl>
#include "prelude_vert.glsl"

float rv_luma(vec3 c) {
  return dot(c, vec3(0.2126, 0.7152, 0.0722));
}

// Faithful AgX display transform + Wrensch agxLook (matching HEAD post.wgsl).
vec3 rv_agx(vec3 c, float contrast, float saturation) {
  mat3 inset = mat3(
    0.842479062253094, 0.0423282422610123, 0.0423756549057051,
    0.0784335999999992, 0.878468636469772, 0.0784336,
    0.0792237451477643, 0.0791661274605434, 0.879142973793104
  );
  mat3 outset = mat3(
    1.19687900512017, -0.0528968517574562, -0.0529716355144438,
    -0.0980208811401368, 1.15190312990417, -0.0980434501171241,
    -0.0990297440797205, -0.0989611768448433, 1.15107367264116
  );
  float minEv = -12.47393;
  float maxEv = 4.026069;
  vec3 x = inset * max(c, vec3(0.0));
  x = clamp(log2(max(x, vec3(1e-10))), vec3(minEv), vec3(maxEv));
  x = (x - minEv) / (maxEv - minEv);
  vec3 x2 = x * x;
  vec3 x4 = x2 * x2;
  x = 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232;
  float l = rv_luma(x);
  x = pow(max(x, vec3(1e-12)), vec3(contrast));
  x = vec3(l) + saturation * (x - vec3(l));
  return clamp(outset * x, vec3(0.0), vec3(1.0));
}

// Reinhard-sqrt HDR compression for opaque RGBA8 intermediate buffers.
vec4 rvEncodeHdr(vec3 c) {
  vec3 x = max(c, vec3(0.0));
  return vec4(sqrt(x / (x + vec3(1.0))), 1.0);
}
