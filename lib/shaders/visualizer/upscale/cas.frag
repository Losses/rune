#version 300 es
precision mediump float;
precision highp int;
precision mediump sampler2D;

// Single-pass arbitrary-scale upscaling + Contrast-Adaptive Sharpening (CAS/RCAS).
//
// Uniform interface contract:
//   uSrcTex      : source texture (GL_LINEAR recommended for arbitrary scaling).
//   uParams      : vec4(invInW, invInH, sharpness, reserved).
//                  invInW/H = 1.0 / input width and height.
//                  sharpness in [0.0, 1.0] (0.0 skips neighbor taps completely).
//   uInvOutSize  : vec2(1.0 / outW, 1.0 / outH) reciprocal output dimensions.
//   uFlipYHeight : float(outH) when rendering top-down into FBO 0 (ANGLE D3D11),
//                  else 0.0.
//
// Compile-time toggles:
//   CAS_NO_DENOISE   : Disable gentle high-frequency noise damping floor.
//   CAS_NEAREST_BASE : Snap the center base sample to the nearest input texel.
//
// Compatibility notes (documents/visualizer-performance.md):
//   - Compatible with GLES 3.00 and GL 3.30 Core via preprocess_raw_glsl_es300.
//   - mediump (FP16) for all color/weight math; highp strictly for coordinates.
//   - Denominator guards use >= 1e-4 (above FP16 min normal 6.1035e-5) to
//     prevent NaN and FP16 flush-to-zero on mobile GPUs (Mali/Adreno).
//   - Zero dynamic vec4 indexing, zero struct ternaries (ANGLE FXC safe).

layout(location = 0) out mediump vec4 fragColor;

uniform sampler2D uSrcTex;
uniform highp vec4 uParams;
uniform highp vec2 uInvOutSize;
uniform highp float uFlipYHeight;

// Fast approximate luma (green-weighted, no Rec.709 constants).
mediump float casFastLuma(mediump vec3 c) {
  return c.g * 0.5 + (c.r + c.b) * 0.25;
}

void main() {
  highp vec2 fragCoord = vec2(
    gl_FragCoord.x,
    (uFlipYHeight > 0.5) ? (uFlipYHeight - gl_FragCoord.y) : gl_FragCoord.y
  );
  highp vec2 uv = fragCoord * uInvOutSize;
  highp vec2 invIn = uParams.xy;

#ifdef CAS_NEAREST_BASE
  highp vec2 inSize = vec2(1.0) / max(invIn, vec2(1e-5));
  highp vec2 baseUv = (floor(uv * inSize) + vec2(0.5)) * invIn;
#else
  highp vec2 baseUv = uv;
#endif

  // Center tap only on RGB; alpha is a dead channel for opaque upscaling.
  // Hardware CLAMP_TO_EDGE on uSrcTex handles [0.5/inSize, 1 - 0.5/inSize] clamping.
  mediump vec3 c = max(textureLod(uSrcTex, baseUv, 0.0).rgb, vec3(0.0));
  mediump float sharpness = clamp(uParams.z, 0.0, 1.0);

  // Early-out eliminates 4 redundant texture taps when sharpening is disabled.
  if (sharpness <= 0.001) {
    fragColor = vec4(clamp(c, 0.0, 1.0), 1.0);
    return;
  }

  // 4-neighbor cross taps spaced by exact source-texel footprint for
  // scale-invariant contrast detection (1:1, 1.33x, 1.5x, 2.0x, etc.).
  mediump vec3 n = max(textureLod(uSrcTex, uv + vec2(0.0, -invIn.y), 0.0).rgb, vec3(0.0));
  mediump vec3 s = max(textureLod(uSrcTex, uv + vec2(0.0,  invIn.y), 0.0).rgb, vec3(0.0));
  mediump vec3 w = max(textureLod(uSrcTex, uv + vec2(-invIn.x, 0.0), 0.0).rgb, vec3(0.0));
  mediump vec3 e = max(textureLod(uSrcTex, uv + vec2( invIn.x, 0.0), 0.0).rgb, vec3(0.0));

  // Branch-free cross min/max bounds (RGB only, zero dead channels).
  mediump vec3 mn = min(c, min(min(n, s), min(w, e)));
  mediump vec3 mx = max(c, max(max(n, s), max(w, e)));

  // Scale-invariant contrast-adaptive sharpening lobe with FP16-safe NaN guards.
  // Reciprocal precomputation avoids 3 per-channel vector divisions.
  mediump vec3 rcpMax = vec3(1.0) / max(4.0 * mx, vec3(1e-4));
  mediump vec3 rcpInvMin = vec3(1.0) / max(4.0 * (vec3(1.0) - mn), vec3(1e-4));
  mediump vec3 hitMin = mn * rcpMax;
  mediump vec3 hitMax = (vec3(1.0) - mx) * rcpInvMin;
  mediump vec3 lobe = max(-hitMin, -hitMax);

  // Peak lobe follows AMD FidelityFX RCAS limit (-3/16 = -0.1875).
  mediump float peak = mix(-0.02, -0.1875, sharpness);
  mediump float maxLobe = max(max(lobe.r, lobe.g), lobe.b);
  mediump vec3 crossSum = (n + s) + (w + e);

#ifdef CAS_NO_DENOISE
  mediump float wLobe = clamp(maxLobe, peak, 0.0) * sharpness;
#else
  // Gentle high-frequency noise attenuation based on linear fast luma of crossSum.
  mediump float lC = casFastLuma(c);
  mediump float lAvg = 0.25 * casFastLuma(crossSum);
  mediump float lMax = max(casFastLuma(mx), 1e-4);
  mediump float nz = clamp(abs(lC - lAvg) / lMax, 0.0, 1.0);
  mediump float noiseAtten = 1.0 - 0.5 * nz;
  mediump float wLobe = clamp(maxLobe, peak, 0.0) * sharpness * noiseAtten;
#endif

  // FMA-friendly resolve using one scalar reciprocal instead of 3 divisions.
  mediump float rcpWeight = 1.0 / max(1.0 + 4.0 * wLobe, 1e-4);
  mediump vec3 sharpened = (crossSum * wLobe + c) * rcpWeight;

  fragColor = vec4(clamp(sharpened, 0.0, 1.0), 1.0);
}
