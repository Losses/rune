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

// erf(x), Abramowitz and Stegun 7.1.26, error below 1.5e-7.
float erf_approx(float x) {
  float s = sign(x);
  float a = abs(x);
  float t = 1.0 / (1.0 + 0.3275911 * a);
  float y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t
      - 0.284496736) * t + 0.254829592) * t * exp(-a * a);
  return s * y;
}

// The share of a standard normal distribution that lies below z.
float phi(float z) {
  return 0.5 + 0.5 * erf_approx(z * 0.70710678118);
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

  float dy = abs(p.y - middle);
  float invBarWidth = 1.0 / barWidth;

  float firstBarF = max(u_bar_window.x, ceil((p.x - reach) * invBarWidth - 0.5));
  float lastBarF = min(u_bar_window.y, floor((p.x + reach) * invBarWidth + 0.5));
  lastBarF = min(lastBarF, count - 1.0);

  float total = 0.0;
  float prevPhiX = 0.0;
  float prevEdgeIdx = -1.0;

  if (firstBarF <= lastBarF) {
    // Bars are organized in 16 runs of 32 (8 vec4 entries each) so chunks
    // outside [firstBarF, lastBarF] are skipped whole without uniform reads.
    for (int run = 0; run < 16; run++) {
      float runFirst = 32.0 * float(run);
      if (runFirst > lastBarF) {
        break;
      }
      if (runFirst + 31.0 < firstBarF) {
        continue;
      }

      for (int entry = 0; entry < 8; entry++) {
        float first = runFirst + 4.0 * float(entry);
        if (first > lastBarF) {
          break;
        }
        if (first + 3.0 < firstBarF) {
          continue;
        }
        vec4 halfHeights = u_half_heights[run * 8 + entry];

        for (int k = 0; k < 4; k++) {
          float i = first + float(k);
          if (i > lastBarF) {
            break;
          }
          if (i < firstBarF) {
            continue;
          }
          float h = halfHeights[k];
          if (h <= 0.0 || dy >= h + reach) {
            continue;
          }
          float left = (i - 0.5) * barWidth;
          float leftPhi = (prevEdgeIdx == i)
              ? prevPhiX
              : phi((left - p.x) * invSigma);
          float rightPhi = phi((left + barWidth - p.x) * invSigma);
          prevPhiX = rightPhi;
          prevEdgeIdx = i + 1.0;

          float across = rightPhi - leftPhi;
          float along = phi((h - dy) * invSigma) - phi((-h - dy) * invSigma);
          total += across * along;
        }
      }
    }
  }

  float alpha = clamp(total * u_color.a, 0.0, 1.0);
  fragColor = vec4(u_color.rgb * alpha, alpha);
}
