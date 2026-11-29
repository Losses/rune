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

  Hit h = grTrace(o, d, 52, top, topTo, topPrev, sinceBeat, firstLayer, layerCount);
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

  // Single-channel normalized log-depth in R for artifact-free bilinear filtering.
  float normD = sat((log(clamp(depth, 0.5, 1024.0)) - (-0.6931472)) / 7.6246190);
  fragColor = vec4(max(normD, 0.005), 0.0, 0.0 + keepUniforms, 1.0);
}
