#version 300 es
precision mediump float;
precision highp int;
precision mediump sampler2D;

// Minimal single-tap sharp-bilinear pixel-art upscaler.
// Keeps pixel interiors razor-sharp while softly anti-aliasing only the
// 1-output-pixel band across texel boundaries at non-integer scale factors.
// Ideal for pixel-art scenes (e.g., paperclip, retro-pixel modes) and low-end
// mobile GPUs where ALU and texture bandwidth are strictly constrained.
//
// Uniform interface contract:
//   uSrcTex       : source texture (GL_LINEAR + CLAMP_TO_EDGE required).
//   uParams       : vec4(invInW, invInH, sharpness, reserved).
//   uViewportInfo : vec4(inW / outW, inH / outH, max(outW / inW, 1.0), max(outH / inH, 1.0)).
//                   CPU-precomputed scale ratios eliminate all per-pixel divisions.
//   uFlipYHeight  : float(outH) when rendering top-down into FBO 0 (ANGLE D3D11),
//                   else 0.0.

layout(location = 0) out mediump vec4 fragColor;

uniform sampler2D uSrcTex;
uniform highp vec4 uParams;
uniform highp vec4 uViewportInfo;
uniform highp float uFlipYHeight;

void main() {
  highp vec2 invIn = uParams.xy;
  highp vec2 fragCoord = vec2(
    gl_FragCoord.x,
    (uFlipYHeight > 0.5) ? (uFlipYHeight - gl_FragCoord.y) : gl_FragCoord.y
  );

  // Compute source texel coordinate directly via CPU-precomputed (inSize / outSize).
  highp vec2 texel = fragCoord * uViewportInfo.xy;

  // Remap sub-texel offset so only a 1-output-pixel band around each texel
  // boundary interpolates bilinearly; texel interiors sample exact centers.
  highp vec2 scale = uViewportInfo.zw;
  highp vec2 edge = floor(texel + vec2(0.5));
  highp vec2 offset = clamp((texel - edge) * scale, vec2(-0.5), vec2(0.5));

  highp vec2 sampleUv = (edge + offset) * invIn;

  // Single texture tap, RGB only (dead alpha dropped for opaque upscaling).
  mediump vec3 col = clamp(textureLod(uSrcTex, sampleUv, 0.0).rgb, 0.0, 1.0);
  fragColor = vec4(col, 1.0);
}
