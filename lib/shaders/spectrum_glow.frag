#version 460
#include <flutter/runtime_effect.glsl>

precision highp float;

// Single-pass analytical Gaussian-blurred spectrum glow.
//
// Evaluates the exact separable 2D Gaussian integral of every active bar
// within 3 standard deviations of the fragment directly onto the target
// canvas, eliminating intermediate offscreen PictureRecorder/toImageSync
// textures and horizontal/vertical resampling.

out vec4 fragColor;

// The bars' half heights, four to an entry: bar 4 * j + k is component k of
// entry j. The player sends 512 bands (playback/src/internal.rs). GLES gives
// each element of a uniform array a slot of four floats and guarantees 224
// slots from version 3.0 on: 512 single floats would not fit, 128 groups of
// four do. The array comes first, where every backend aligns it alike.
uniform vec4 u_half_heights[128];
// Glow RGB (unpremultiplied) and opacity (color.a * glowOpacity).
uniform vec4 u_color;
// x = barWidth, y = count, z = middle, w = invSigma (1 / blurSigma).
uniform vec4 u_params;
// Inclusive uploaded bar index range: x = firstBar, y = lastBar.
uniform vec2 u_bar_window;

// erf(x), Abramowitz and Stegun 7.1.27, error below 5e-4, exp()-free.
float erf_approx(float x) {
  float a = abs(x);
  float p = 1.0 + a * (0.278393 + a * (0.230389 + a * (0.000972 + a * 0.078108)));
  float p2 = p * p;
  float y = 1.0 - 1.0 / (p2 * p2);
  return sign(x) * y;
}

// Vectorized erf(x), Abramowitz and Stegun 7.1.27, evaluated across 4 lanes.
vec4 erf_approx4(vec4 x) {
  vec4 a = abs(x);
  vec4 p = 1.0 + a * (0.278393 + a * (0.230389 + a * (0.000972 + a * 0.078108)));
  vec4 p2 = p * p;
  vec4 y = 1.0 - 1.0 / (p2 * p2);
  return sign(x) * y;
}

void main() {
  // FlutterFragCoord().xy is in the local coordinate space of the canvas
  // drawRect call across Skia and Impeller (ancestor translate, scale, and
  // DPR are already handled by the engine).
  vec2 p = FlutterFragCoord().xy;

  float barWidth = u_params.x;
  float count = u_params.y;
  float middle = u_params.z;
  float invSigma = u_params.w;
  float reach = 3.0 / invSigma;
  float invSigmaSqrt2 = invSigma * 0.70710678118;

  float dy = abs(p.y - middle);
  float invBarWidth = 1.0 / barWidth;

  float firstBarF = max(u_bar_window.x, ceil((p.x - reach) * invBarWidth - 0.5));
  float lastBarF = min(u_bar_window.y, floor((p.x + reach) * invBarWidth + 0.5));
  lastBarF = min(lastBarF, count - 1.0);

  float total = 0.0;
  float prevErfX = 0.0;
  float prevEdgeIdx = -1.0;

  if (firstBarF <= lastBarF) {
    int firstChunk = int(floor(firstBarF * 0.25));
    int lastChunk = int(floor(lastBarF * 0.25));
    int firstRun = firstChunk / 8;
    int lastRun = lastChunk / 8;
    float barWidthInvSigmaSqrt2 = barWidth * invSigmaSqrt2;
    vec4 stepInvSigmaSqrt2 = vec4(1.0, 2.0, 3.0, 4.0) * barWidthInvSigmaSqrt2;
    float minBarHeight = max(0.0, dy - reach);

    // Group chunks into 16 runs of 8 vec4 entries (32 bars) so SkSL keeps
    // constant loop bounds and run * 8 + entry array indices while fragments
    // skip inactive regions in coarse steps instead of walking from chunk 0.
    for (int run = 0; run < 16; run++) {
      if (run < firstRun) {
        continue;
      }
      if (run > lastRun) {
        break;
      }

      for (int entry = 0; entry < 8; entry++) {
        int chunk = run * 8 + entry;
        if (chunk < firstChunk) {
          continue;
        }
        if (chunk > lastChunk) {
          break;
        }

        vec4 h = u_half_heights[run * 8 + entry];
        float maxH = max(max(h.x, h.y), max(h.z, h.w));
        if (maxH <= minBarHeight) {
          continue;
        }

        float first = 4.0 * float(chunk);
        vec4 idx = vec4(first, first + 1.0, first + 2.0, first + 3.0);
        vec4 mask = step(vec4(firstBarF), idx) * step(idx, vec4(lastBarF));
        mask *= step(vec4(dy), h + reach) * vec4(greaterThan(h, vec4(0.0)));
        if (max(max(mask.x, mask.y), max(mask.z, mask.w)) <= 0.0) {
          continue;
        }

        float e0 = ((first - 0.5) * barWidth - p.x) * invSigmaSqrt2;
        float leftErf0 = (prevEdgeIdx == first) ? prevErfX : erf_approx(e0);
        vec4 rightErf = erf_approx4(e0 + stepInvSigmaSqrt2);
        vec4 leftErf = vec4(leftErf0, rightErf.xyz);
        prevErfX = rightErf.w;
        prevEdgeIdx = first + 4.0;

        vec4 across = rightErf - leftErf;
        vec4 along = erf_approx4((h - dy) * invSigmaSqrt2) - erf_approx4((-h - dy) * invSigmaSqrt2);
        total += dot(across * mask, along);
      }
    }
  }

  float alpha = clamp(total * (0.25 * u_color.a), 0.0, 1.0);
  fragColor = vec4(u_color.rgb * alpha, alpha);
}
