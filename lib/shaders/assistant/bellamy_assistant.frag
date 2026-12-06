#version 460 core
#include "../visualizer/prelude.glsl"

// The agent window draws Bellamy alone on a transparent background: the same
// sheep the visualizer scene draws (bellamy_sheep.glsl), with the coverage of
// its fills as premultiplied alpha. The CPU lays the pose out from the
// character runtime's frame signal (lib/widgets/agent/agent_bellamy.dart), the
// same blocks the scene's state writes (visualizer/src/scene/builtin_states/bellamy.rs).

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uHead[64];
uniform float uScale;

#include "../visualizer/bellamy_blocks.glsl"
#include "../visualizer/bellamy_shapes.glsl"
#include "../visualizer/bellamy_sheep.glsl"

void main() {
  // The sheep's canvas in the original's pixels: wide enough for HeadCircle
  // (headX up to +35 with right ear reaching ~+65) and tall enough for a bounce
  // or a sleep.
  vec2 P = (FlutterFragCoord().xy - 0.5 * uSize) / uScale;
  float aa = 1.0 / max(uScale, 0.001);
  float grain = bGrain(P);
  float cover = 0.0;
  vec3 col = bSheepCovered(vec3(0.0), P, aa, grain, vec3(0.0), cover);
  fragColor = vec4(col, cover);
}