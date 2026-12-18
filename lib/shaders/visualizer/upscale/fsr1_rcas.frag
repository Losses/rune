#version 300 es
// AMD FidelityFX Super Resolution 1.0 - RCAS (Robust Contrast-Adaptive Sharpening)
// Mobile-optimized GLSL ES 3.00 shader for Rune visualizer-gl (ES 3.00 / 3.10 / Core 3.30).
//
// Reference: https://raw.githubusercontent.com/losses/aliceRun/HEAD/src/utils/shaders/rcasPassFragment.glsl
// Fixes upstream bug where tap `d` was omitted from mn4 and mx4 ring min/max bounds.
// Conventions:
// - English only, zero CJK characters.
// - No dynamic vec4 indexing, no struct ternaries (ANGLE FXC safe).
// - highp coordinates/uniforms, mediump FP16 color/weight math.
// - Strict NaN guards on all divisions (hitMin, hitMax, denoise, resolve).
// - Uses integer texelFetch (zero UV math or bilinear filter unit overhead).

precision highp float;
precision highp int;
precision highp sampler2D;

#define FSR_RCAS_LIMIT (0.25 - (1.0 / 16.0))
// Uncomment or pass -DFSR_RCAS_DENOISE to enable high-frequency noise suppression.
// #define FSR_RCAS_DENOISE

layout(location = 0) out vec4 fragColor;

// CPU-precomputed RCAS constants:
// uRcasCon.x = exp2(-sharpness) (0.0 stops -> 1.0 max sharpness, 2.0 stops -> 0.25)
// uRcasCon.y = reserved (0.0)
// uRcasCon.zw = vec2(float(width - 1), float(height - 1)) (max valid texel coord)
uniform highp vec4 uRcasCon;
uniform highp float uFlipYHeight;
uniform highp sampler2D uSource;

#ifdef FSR_RCAS_DENOISE
mediump float fsrLuma2(mediump vec3 c) {
  return 0.5 * (c.r + c.b) + c.g;
}
#endif

void main() {
  highp vec2 frag = vec2(
      gl_FragCoord.x,
      (uFlipYHeight > 0.5) ? (uFlipYHeight - gl_FragCoord.y) : gl_FragCoord.y
  );
  ivec2 sp = ivec2(floor(frag));
  ivec2 maxCoord = ivec2(uRcasCon.zw);

  // Minimal 3x3 cross neighborhood:
  //      b
  //    d e f
  //      h
  mediump vec3 b = texelFetch(uSource, clamp(sp + ivec2( 0, -1), ivec2(0), maxCoord), 0).rgb;
  mediump vec3 d = texelFetch(uSource, clamp(sp + ivec2(-1,  0), ivec2(0), maxCoord), 0).rgb;
  mediump vec3 e = texelFetch(uSource, clamp(sp,                 ivec2(0), maxCoord), 0).rgb;
  mediump vec3 f = texelFetch(uSource, clamp(sp + ivec2( 1,  0), ivec2(0), maxCoord), 0).rgb;
  mediump vec3 h = texelFetch(uSource, clamp(sp + ivec2( 0,  1), ivec2(0), maxCoord), 0).rgb;

  // Min and max of full 4-tap ring (fixes upstream missing `d` tap bug).
  mediump vec3 mn4 = min(min(b, d), min(f, h));
  mediump vec3 mx4 = max(max(b, d), max(f, h));

  // NaN-safe ringing limiters.
  // hitMin = mn4 / (4 * mx4), guarded against mx4 == 0.
  // hitMax = (1 - mx4) / (4 * mn4 - 4), guarded against mn4 == 1 while preserving negative sign.
  mediump vec3 hitMin = mn4 / max(4.0 * mx4, vec3(1e-4));
  mediump vec3 hitMax = (vec3(1.0) - mx4) / min(4.0 * mn4 - vec3(4.0), vec3(-1e-4));
  mediump vec3 lobeRGB = max(-hitMin, hitMax);

  mediump float lobe = max(
      -FSR_RCAS_LIMIT,
      min(max(lobeRGB.r, max(lobeRGB.g, lobeRGB.b)), 0.0)
  ) * float(uRcasCon.x);

#ifdef FSR_RCAS_DENOISE
  // High-frequency noise detection (luma * 2 in 2 FMA/MAD).
  mediump float bL = fsrLuma2(b);
  mediump float dL = fsrLuma2(d);
  mediump float eL = fsrLuma2(e);
  mediump float fL = fsrLuma2(f);
  mediump float hL = fsrLuma2(h);

  mediump float nz = 0.25 * (bL + dL + fL + hL) - eL;
  mediump float maxL = max(max(bL, dL), max(eL, max(fL, hL)));
  mediump float minL = min(min(bL, dL), min(eL, min(fL, hL)));
  nz = clamp(abs(nz) / max(maxL - minL, 1e-4), 0.0, 1.0);
  nz = 1.0 - 0.5 * nz;
  lobe *= nz;
#endif

  // Resolve using single scalar reciprocal to avoid 3 component-wise divisions.
  mediump float rcpL = 1.0 / max(4.0 * lobe + 1.0, 1e-4);
  mediump vec3 col = (lobe * (b + d + f + h) + e) * rcpL;
  fragColor = vec4(col, 1.0);
}
