#version 300 es
// Anime4K-v4.0-3D-Upscale-CNN-x2-(US) - Pass 3: Depth-to-Space 2x + Base Blend
// Source: https://raw.githubusercontent.com/bloc97/anime4k/HEAD/glsl/Upscale/Anime4K_3DGraphics_Upscale_x2_US.glsl
// License: MIT License, Copyright (c) 2019-2021 bloc97
// Runs at output resolution (outW x outH = 2*inW x 2*inH).
// Supports optional top-down host Y-flip via uFlipYHeight (0.0 for offscreen FBOs).
// Requires uInput to be bound with GL_LINEAR filtering to match upstream MAIN_tex bilinear blend.

precision mediump float;
precision highp int;
precision mediump sampler2D;

layout(location = 0) out mediump vec4 fragColor;

uniform highp vec2 uInvOutSize;  // 1.0 / vec2(outW, outH)
uniform highp float uFlipYHeight;
uniform mediump sampler2D uInput;
uniform mediump sampler2D uConv2;

void main() {
  highp vec2 outCoord = vec2(
    gl_FragCoord.x,
    (uFlipYHeight > 0.5) ? (uFlipYHeight - gl_FragCoord.y) : gl_FragCoord.y
  );
  highp ivec2 outPx = ivec2(outCoord);

  // Exact 2x sub-pixel phase via integer bitmask (zero float division or fract).
  mediump float sx = float(outPx.x & 1);
  mediump float sy = float(outPx.y & 1);
  mediump vec4 sel = vec4(
    (1.0 - sx) * (1.0 - sy), // (0, 0) -> r
    sx * (1.0 - sy),         // (1, 0) -> g
    (1.0 - sx) * sy,         // (0, 1) -> b
    sx * sy                  // (1, 1) -> a
  );

  // Exact 1:1 texel fetch for uConv2 (outPx in [0, 2*inSize-1] => outPx>>1 in [0, inSize-1]).
  mediump vec4 feat = texelFetch(uConv2, outPx >> 1, 0);
  mediump float residual = dot(feat, sel);

  // Hardware GL_LINEAR + CLAMP_TO_EDGE base blend on uInput.
  highp vec2 uv = outCoord * uInvOutSize;
  mediump vec4 baseCol = textureLod(uInput, uv, 0.0);

  mediump vec4 outCol = baseCol + vec4(residual);
  if (any(isnan(outCol)) || any(isinf(outCol))) {
    outCol = baseCol;
  }
  fragColor = vec4(clamp(outCol.rgb, 0.0, 1.0), 1.0);
}
