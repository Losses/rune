// Minimal math prelude for vertex shaders and lightweight fragment shaders
// (no noise, SDFs, or color transforms).

const float PI = 3.14159265358979;
const float TAU = 6.28318530717959;
const float RV_PI = 3.14159265358979;
const float RV_TAU = 6.28318530717959;

float sat(float x) {
  return clamp(x, 0.0, 1.0);
}

vec2 sat2(vec2 x) {
  return clamp(x, vec2(0.0), vec2(1.0));
}

vec3 sat3(vec3 x) {
  return clamp(x, vec3(0.0), vec3(1.0));
}

vec2 rv_rotate(vec2 p, float a) {
  float c = cos(a);
  float s = sin(a);
  return vec2(c * p.x - s * p.y, s * p.x + c * p.y);
}
