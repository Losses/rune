#version 300 es
// SceneCnn - Pass 2: Depth-to-Space 2x + Bilinear Base Blend at output resolution (2*inW x 2*inH).
// Supports optional top-down host Y-flip via uFlipYHeight (0.0 for offscreen FBOs).
// Requires uInput to be bound with GL_LINEAR + CLAMP_TO_EDGE filtering.

precision mediump float;
precision highp int;
precision mediump sampler2D;

layout(location = 0) out mediump vec4 fragColor;

uniform highp vec2 uInvOutSize; // 1.0 / vec2(outW, outH)
uniform highp float uFlipYHeight;
uniform mediump sampler2D uInput;
uniform mediump sampler2D uConv1;

void main() {
  highp vec2 outCoord = vec2(
    gl_FragCoord.x,
    (uFlipYHeight > 0.5) ? (uFlipYHeight - gl_FragCoord.y) : gl_FragCoord.y
  );
  highp ivec2 outPx = ivec2(outCoord);

  // Exact 2x sub-pixel phase matching PyTorch PixelShuffle(2):
  // (0,0) -> r, (1,0) -> g, (0,1) -> b, (1,1) -> a.
  mediump float sx = float(outPx.x & 1);
  mediump float sy = float(outPx.y & 1);
  mediump vec4 sel = vec4(
    (1.0 - sx) * (1.0 - sy),
    sx * (1.0 - sy),
    (1.0 - sx) * sy,
    sx * sy
  );

  mediump vec4 feat = texelFetch(uConv1, outPx >> 1, 0);
  mediump float residual = dot(feat, sel);

  highp vec2 uv = outCoord * uInvOutSize;
  mediump vec3 baseRgb = textureLod(uInput, uv, 0.0).rgb;
  mediump vec3 outRgb = baseRgb + vec3(residual);
  if (any(isnan(outRgb)) || any(isinf(outRgb))) {
    outRgb = baseRgb;
  }
  fragColor = vec4(clamp(outRgb, 0.0, 1.0), 1.0);
}
