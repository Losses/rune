#version 460 core
precision highp float;
precision highp int;
precision highp sampler2D;

#include <flutter/runtime_effect.glsl>

uniform vec2 uSize;

in vec2 vLocal;
flat in vec3 vSegParams;

out vec4 fragColor;

void main() {
  float halfX = uSize.x * 0.5;
  float px = FlutterFragCoord().x;
  float mask = (vSegParams.z < 0.0) ? ((px < halfX) ? 1.0 : 0.0) : ((px >= halfX) ? 1.0 : 0.0);
  float du = max(max(-vLocal.x, vLocal.x - vSegParams.x), 0.0);
  float d2 = du * du + vLocal.y * vLocal.y;
  float beam = exp(-d2 * vSegParams.y);
  fragColor = vec4(clamp(beam, 0.0, 1.0) * mask, 0.0, 0.0, 1.0);
}
