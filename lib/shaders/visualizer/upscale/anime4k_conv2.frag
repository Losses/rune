#version 300 es
// Anime4K-v4.0-3D-Upscale-CNN-x2-(US) - Pass 2: Conv-4x3x3x4 (ReLU input)
// Source: https://raw.githubusercontent.com/bloc97/anime4k/HEAD/glsl/Upscale/Anime4K_3DGraphics_Upscale_x2_US.glsl
// License: MIT License, Copyright (c) 2019-2021 bloc97
// Weights and math live in anime4k_core.glsl (single source of truth).
// Runs at input resolution (inW x inH).
// Output: 4 signed sub-pixel residual channels (requires RGBA16F).

precision mediump float;
precision highp int;
precision mediump sampler2D;

layout(location = 0) out mediump vec4 fragColor;

uniform highp vec2 uInvSize; // 1.0 / vec2(inW, inH)
uniform mediump sampler2D uConv1;

#define ANIME4K_USE_CONV2 1
#define A4K_CONV2_COORD highp vec2

mediump vec4 a4kFetchConv1(highp vec2 uv, int dx, int dy) {
  return textureLod(uConv1, uv + vec2(float(dx), float(dy)) * uInvSize, 0.0);
}

// @include anime4k_core.glsl

void main() {
  highp vec2 uv = gl_FragCoord.xy * uInvSize;
  fragColor = a4kEvalConv2(uv);
}
