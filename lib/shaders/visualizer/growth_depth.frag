#version 460 core
#include "growth_common.glsl"

// Depth-only opaque pass for Growth DoF (avoids RGBA premultiplied alpha loss).

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uv.x - 0.5, 0.5 - uv.y) * vec2(uSize.x * invSize.y, 1.0);
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  vec3 o = grCamPos();
  vec3 lookAt = grLook();
  float roll = grRoll();
  float lens = grLens();
  float top = grTop();
  float topTo = grTopTo();
  float topPrev = grTopPrev();
  float sinceBeat = grSinceBeat();
  float azimuth = grAzimuth();
  float firstLayer = grFirstLayer();
  int layerCount = grLayerCount();

  vec3 f = normalize(lookAt - o);
  vec3 right = vec3(-sin(azimuth), 0.0, cos(azimuth));
  vec3 up = normalize(cross(f, right));
  vec2 p2 = rv_rotate(pxP, roll) * lens * 0.9;
  vec3 d = normalize(f + right * p2.x + up * p2.y);

  Hit h = grTrace(o, d, 90, top, topTo, topPrev, sinceBeat, firstLayer, layerCount);
  float depth = (h.t < 1e8) ? h.t : 1000.0;

  float rodWidth = rvReadParam(27.0);
  float a = dot(d.xz, d.xz);
  float b = dot(o.xz, d.xz);
  float disc = b * b - a * (dot(o.xz, o.xz) - rodWidth * rodWidth);
  if (disc > 0.0 && a > 1e-6) {
    float t = (-b - sqrt(disc)) / a;
    if (t > 0.0 && t < depth) {
      depth = t;
    }
  }

  float pDust = rvReadParam(29.0);
  for (int ki = 1; ki <= 6; ki++) {
    float k = float(ki);
    float t = k * k * 0.9 + 1.5;
    if (t > depth) break;
    vec3 q = o + d * t;
    vec3 cell = floor(q / 1.6);
    if (grHash3(cell + 4.3) >= 0.12 * pDust) {
      continue;
    }
    vec3 at = (cell + vec3(grHash3(cell + 0.3), grHash3(cell + 1.3), grHash3(cell + 2.3))) * 1.6;
    float miss = length(cross(at - o, d));
    float sz = 0.012 + 0.02 * grHash3(cell + 3.3);
    if (miss < sz) {
      depth = t;
    }
  }

  // Encode depth in [0, 1024] into R:G with A=1.0
  float normD = clamp(depth / 1024.0, 0.0, 1.0);
  float hi = floor(normD * 255.0) / 255.0;
  float lo = clamp((normD * 255.0 - floor(normD * 255.0)), 0.0, 1.0);
  fragColor = vec4(hi, lo, 0.0 + keepUniforms, 1.0);
}
