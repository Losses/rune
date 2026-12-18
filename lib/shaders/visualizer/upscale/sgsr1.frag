#version 300 es

// ============================================================================
// Snapdragon Game Super Resolution (SGSR) v1 - Single-Pass Mobile Upscaler
// Adapted from Qualcomm Innovation Center, Inc. sgsr1_shader_mobile.frag
// SPDX-License-Identifier: BSD-3-Clause
//
// Rune visualizer-gl compatibility:
//   - Starts with #version 300 es (compatible with preprocess_raw_glsl_es300
//     and preprocess_fragment_shader for GLES 3.00 / 3.10 / Core 3.30).
//   - Uses layout(location = 0) out vec4 fragColor.
//   - Supports uFlipYHeight Y-flip convention for external FBO 0 (ANGLE D3D11).
//   - Zero varyings required (works with fullscreen_vertex_shader gl_VertexID).
//   - Zero dynamic vec4 indexing and zero struct ternaries (ANGLE FXC safe).
//   - NaN-safe denominators on both variance and Lanczos2 weight normalization.
//   - Automatic or explicit #ifdef SGSR_NO_GATHER texelFetch fallback for
//     core GLES 3.00 and desktop GL 3.30 without textureGather extensions.
// ============================================================================

precision mediump float;
precision highp int;

// Operation modes:
//   1 -> RGBA (green channel luma proxy, default)
//   3 -> RGBY (alpha channel luma)
//   4 -> LERP (single-tap bilinear passthrough)
#ifndef SGSR_OPERATION_MODE
#define SGSR_OPERATION_MODE 1
#endif

// Optional edge-direction weighting mode (enabled in sgsr1_edge.frag).
// #define SGSR_EDGE_DIR 1
//
// Optional exact-2x specialization (injected by UpscalerPipeline when
// out_w == 2 * in_w && out_h == 2 * in_h):
// #define UPSCALE_FIXED_2X 1

// Flat-region early-out threshold (upstream default: 8.0 / 255.0).
#ifndef SGSR_EDGE_THRESHOLD
#define SGSR_EDGE_THRESHOLD (8.0 / 255.0)
#endif

// Auto-enable texelFetch fallback when textureGather is unavailable in core.
// Callers may also pass -DSGSR_NO_GATHER to force the fallback explicitly.
#if !defined(SGSR_NO_GATHER)
  #if defined(GL_ES) && (__VERSION__ < 310)
    #define SGSR_NO_GATHER 1
  #elif !defined(GL_ES) && (__VERSION__ < 400)
    #define SGSR_NO_GATHER 1
  #endif
#endif

uniform highp vec4 uViewportInfo; // (1.0 / inW, 1.0 / inH, inW, inH)
uniform highp vec2 uInvOutSize;   // (1.0 / outW, 1.0 / outH)
uniform highp float uFlipYHeight; // > 0.5 flips gl_FragCoord.y top-down
uniform mediump float uSharpness; // edge sharpness scale (default: 2.0)
uniform mediump sampler2D uTex;   // low-res input texture (linear filtering)

layout(location = 0) out vec4 fragColor;

// Compile-time channel selector (avoids dynamic vec4 indexing on ANGLE FXC).
mediump float sgsrSelectComp(mediump vec4 c) {
#if SGSR_OPERATION_MODE == 3
    return c.a;
#else
    return c.g;
#endif
}

// Vectorized 4-tap fast Lanczos2 window: w(x) = (x * (x - 4) - (x - 4)) * (x - 4)^2.
mediump vec4 sgsrFastLanczos2_4(mediump vec4 x) {
    mediump vec4 wA = x - 4.0;
    mediump vec4 wB = x * wA - wA;
    wA *= wA;
    return wB * wA;
}

#if defined(SGSR_EDGE_DIR)
// Directional 4-tap weight accumulator using precomputed squared distances (d2).
mediump vec2 sgsrWeightY4(
    mediump vec4 dx,
    mediump vec4 dy,
    mediump vec4 d2,
    mediump vec4 c,
    mediump float std,
    mediump vec2 dir
) {
    mediump vec4 edgeDis = dx * dir.y + dy * dir.x;
    mediump vec4 x = d2 + (edgeDis * edgeDis) * (clamp(c * c * std, 0.0, 1.0) * 0.7 - 1.0);
    mediump vec4 w = sgsrFastLanczos2_4(x);
    return vec2(dot(w, vec4(1.0)), dot(w, c));
}

// Compute unit edge direction vector from the inner left/right 2x2 quads.
mediump vec2 sgsrEdgeDirection(mediump vec4 left, mediump vec4 right) {
    mediump float rxLz = right.x - left.z;
    mediump float rwLy = right.w - left.y;
    mediump vec2 delta = vec2(rxLz + rwLy, rxLz - rwLy);
    mediump float lengthInv = inversesqrt(dot(delta, delta) + 3.075740e-05);
    return delta * lengthInv;
}
#else
// Standard 4-tap weight accumulator using precomputed scaled squared distances (d2 * 0.55).
mediump vec2 sgsrWeightY4(mediump vec4 scaledD2, mediump vec4 c, mediump float std) {
    mediump vec4 x = scaledD2 + clamp(abs(c) * std, 0.0, 1.0);
    mediump vec4 w = sgsrFastLanczos2_4(x);
    return vec2(dot(w, vec4(1.0)), dot(w, c));
}
#endif

#if defined(SGSR_NO_GATHER)
mediump float sgsrFetchComp(highp ivec2 p, highp ivec2 maxCoord) {
    highp ivec2 clamped = clamp(p, ivec2(0), maxCoord);
    return sgsrSelectComp(texelFetch(uTex, clamped, 0));
}
#else
mediump vec4 sgsrGatherComp(highp vec2 coord) {
#if SGSR_OPERATION_MODE == 3
    return textureGather(uTex, coord, 3);
#else
    return textureGather(uTex, coord, 1);
#endif
}
#endif

void main() {
    highp vec2 fragPx = vec2(
        gl_FragCoord.x,
        (uFlipYHeight > 0.5) ? (uFlipYHeight - gl_FragCoord.y) : gl_FragCoord.y
    );
    highp vec2 uv = fragPx * uInvOutSize;

    mediump vec4 color;
#if SGSR_OPERATION_MODE == 1
    color.rgb = textureLod(uTex, uv, 0.0).rgb;
    color.a = 1.0;
#else
    color = textureLod(uTex, uv, 0.0);
#endif

#if SGSR_OPERATION_MODE != 4
    highp vec2 invSize = uViewportInfo.xy;
#if defined(UPSCALE_FIXED_2X)
    // Exact 2x specialization (out_w == 2 * in_w, out_h == 2 * in_h):
    // Since uInvOutSize * inSize == 0.5, imgCoord = fragPx * 0.5 + (-0.5, 0.5)
    // runs in parallel with uv = fragPx * uInvOutSize without reading inSize.
    // Its fractional part pl = imgCoord - floor(imgCoord) is strictly in {0.25, 0.75}.
    highp vec2 imgCoord = fragPx * 0.5 + vec2(-0.5, 0.5);
    highp vec2 imgCoordPixel = floor(imgCoord);
    mediump vec2 pl = vec2(imgCoord - imgCoordPixel);
#else
    highp vec2 inSize = uViewportInfo.zw;
    highp vec2 imgCoord = uv * inSize + vec2(-0.5, 0.5);
    highp vec2 imgCoordPixel = floor(imgCoord);
    mediump vec2 pl = vec2(imgCoord - imgCoordPixel);
#endif

    mediump float centerComp = sgsrSelectComp(color);

#if defined(SGSR_NO_GATHER)
    highp ivec2 px = ivec2(imgCoordPixel);
    highp ivec2 maxCoord = ivec2(uViewportInfo.zw) - ivec2(1);
    mediump vec4 left = vec4(
        sgsrFetchComp(px + ivec2(-1,  0), maxCoord),
        sgsrFetchComp(px + ivec2( 0,  0), maxCoord),
        sgsrFetchComp(px + ivec2( 0, -1), maxCoord),
        sgsrFetchComp(px + ivec2(-1, -1), maxCoord)
    );
#else
    highp vec2 coord = imgCoordPixel * invSize;
    mediump vec4 left = sgsrGatherComp(coord);
#endif

    mediump float edgeVote =
        abs(left.z - left.y) +
        abs(centerComp - left.y) +
        abs(centerComp - left.z);

    if (edgeVote > SGSR_EDGE_THRESHOLD) {
#if defined(SGSR_NO_GATHER)
        mediump vec4 right = vec4(
            sgsrFetchComp(px + ivec2(1,  0), maxCoord),
            sgsrFetchComp(px + ivec2(2,  0), maxCoord),
            sgsrFetchComp(px + ivec2(2, -1), maxCoord),
            sgsrFetchComp(px + ivec2(1, -1), maxCoord)
        );
        mediump vec4 upDown = vec4(
            sgsrFetchComp(px + ivec2(0, -2), maxCoord),
            sgsrFetchComp(px + ivec2(1, -2), maxCoord),
            sgsrFetchComp(px + ivec2(1,  1), maxCoord),
            sgsrFetchComp(px + ivec2(0,  1), maxCoord)
        );
#else
        highp vec2 gatherCoord = coord + vec2(invSize.x, 0.0);
        mediump vec4 right = sgsrGatherComp(gatherCoord + vec2(invSize.x, 0.0));
        mediump vec4 upDown;
        upDown.xy = sgsrGatherComp(gatherCoord + vec2(0.0, -invSize.y)).wz;
        upDown.zw = sgsrGatherComp(gatherCoord + vec2(0.0,  invSize.y)).yx;
#endif

        mediump float mean = (left.y + left.z + right.x + right.w) * 0.25;
        left -= vec4(mean);
        right -= vec4(mean);
        upDown -= vec4(mean);
        mediump float centerDelta = centerComp - mean;

        // Vectorized L1 norm with NaN-safe denominator guard.
        mediump vec4 absSum = abs(left) + abs(right) + abs(upDown);
        mediump float sum = max(dot(absSum, vec4(1.0)), 1e-5);

#if defined(UPSCALE_FIXED_2X) && !defined(SGSR_EDGE_DIR)
        mediump float std = 2.181818 / sum;

        // At exact 2x, pl is strictly in {0.25, 0.75}, so 0.55 * (vec4(-2,-1,0,1) + pl)^2
        // only ever takes two exact mirrored constant vectors (kD2 and kD2.wzyx).
        const mediump vec4 kD2 = vec4(0.859375, 0.034375, 0.309375, 1.684375);
        mediump vec4 dxs = (pl.x > 0.5) ? kD2 : kD2.wzyx;
        mediump vec4 dys = (pl.y > 0.5) ? kD2 : kD2.wzyx;

        mediump vec2 aWY = sgsrWeightY4(dxs.zyyz + dys.wwxx, upDown, std);
        aWY += sgsrWeightY4(dxs.wzzw + dys.yyzz, left, std);
        aWY += sgsrWeightY4(dxs.yxxy + dys.yyzz, right, std);
#else
        // Precompute reusable 1D offsets: x=(pl-2, pl-1, pl, pl+1), y=(pl-2, pl-1, pl, pl+1).
        mediump vec4 dx = vec4(-2.0, -1.0, 0.0, 1.0) + pl.x;
        mediump vec4 dy = vec4(-2.0, -1.0, 0.0, 1.0) + pl.y;

#if defined(SGSR_EDGE_DIR)
        mediump float sumMean = 1.014185e+01 / sum;
        mediump float std = sumMean * sumMean;
        mediump vec2 dir = sgsrEdgeDirection(left, right);

        mediump vec4 dxs = dx * dx;
        mediump vec4 dys = dy * dy;

        mediump vec2 aWY = sgsrWeightY4(dx.zyyz, dy.wwxx, dxs.zyyz + dys.wwxx, upDown, std, dir);
        aWY += sgsrWeightY4(dx.wzzw, dy.yyzz, dxs.wzzw + dys.yyzz, left, std, dir);
        aWY += sgsrWeightY4(dx.yxxy, dy.yyzz, dxs.yxxy + dys.yyzz, right, std, dir);
#else
        mediump float std = 2.181818 / sum;

        // Hoist the constant 0.55 distance scale into the 1D squared offset vectors.
        mediump vec4 dxs = dx * dx * 0.55;
        mediump vec4 dys = dy * dy * 0.55;

        mediump vec2 aWY = sgsrWeightY4(dxs.zyyz + dys.wwxx, upDown, std);
        aWY += sgsrWeightY4(dxs.wzzw + dys.yyzz, left, std);
        aWY += sgsrWeightY4(dxs.yxxy + dys.yyzz, right, std);
#endif
#endif

        // Guard against near-zero total weight (negative Lanczos2 sidelobes).
        mediump float finalY = (abs(aWY.x) > 1e-5) ? (aWY.y / aWY.x) : centerDelta;

        mediump float maxY = max(max(left.y, left.z), max(right.x, right.w));
        mediump float minY = min(min(left.y, left.z), min(right.x, right.w));
        mediump float deltaY = clamp(uSharpness * finalY, minY, maxY) - centerDelta;

        // Smooth high-contrast edges and apply clamped delta to RGB.
        deltaY = clamp(deltaY, -23.0 / 255.0, 23.0 / 255.0);
        color.rgb = clamp(color.rgb + deltaY, 0.0, 1.0);
    }
#endif

    fragColor = vec4(color.rgb, 1.0);
}
