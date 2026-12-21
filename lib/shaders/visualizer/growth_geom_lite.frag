#version 460 core
#define RV_LITE 1
#include "growth_common.glsl"

// Geometry-only view ray traversal pass for Growth T0/T1.
// Encodes hit integer cell coordinates into an RGBA8 visibility buffer so
// growth_shade_lite.frag can reconstruct exact fp32 hit distance/face in O(1)
// and skip shadow/plate shading on sky-miss pixels.
//   R = (cell.x + 128.0) / 255.0
//   G = (cell.y - grFirstLayer() + 4.0) / 255.0
//   B = (cell.z + 128.0) / 255.0
//   A = 1.0 on hit, 0.0 on miss

void main() {
  Hit h = grTrace(grCamPos(), grViewDir(), 90);
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  if (h.t < 1e8) {
    fragColor = vec4(
      clamp((h.cell.x + 128.0) / 255.0, 0.0, 1.0) + keepUniforms,
      clamp((h.cell.y - grFirstLayer() + 4.0) / 255.0, 0.0, 1.0),
      clamp((h.cell.z + 128.0) / 255.0, 0.0, 1.0),
      1.0
    );
  } else {
    fragColor = vec4(keepUniforms, 0.0, 0.0, 0.0);
  }
}
