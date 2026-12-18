#version 460 core
#define RV_NO_STATE 1
#include "../prelude_min.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_uniforms.glsl"

const float UNIT = 4.5;
const float BLOCK = 9.0;
const float FAR = 180.0;

float nsH21(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

bool nsLanternBlock(float n) {
  return nsH21(vec2(floor(n / BLOCK), 12.1)) < 0.35;
}

void nsCameraRay(vec2 pxP, float invSizeY, vec3 stPos, float yaw, float pitch, float roll, float lens, out vec3 oOut, out vec3 dOut, out float pixOut) {
  vec2 p2 = rv_rotate(pxP, roll) * lens * 0.72;
  vec3 d = vec3(p2.x, p2.y, 1.0);
  vec2 dyz = rv_rotate(d.yz, -pitch);
  d = vec3(d.x, dyz.x, dyz.y);
  vec2 dxz = rv_rotate(d.xz, yaw);
  d = vec3(dxz.x, d.y, dxz.y);
  oOut = stPos;
  dOut = d;
  pixOut = lens * 0.72 * invSizeY * 1.2;
}

flat in vec3 vWire;

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uv.x - 0.5, 0.5 - uv.y) * vec2(uSize.x * invSize.y, 1.0);

  vec3 o;
  vec3 d;
  float pix;
  nsCameraRay(pxP, invSize.y, uHead[0].xyz, uHead[0].w, uHead[1].x, uHead[1].y, uHead[1].z, o, d, pix);
  float len = length(d);

  vec2 dxy = d.xy;
  float dd = dot(dxy, dxy);
  float cover = 0.0;
  if (dd >= 1e-6) {
    float x0 = vWire.x;
    float y0 = vWire.y;
    float t = dot(vec2(x0, y0) - o.xy, dxy) / dd;
    vec3 p = o + d * t;
    float f = fract((p.z - 0.35) / (2.0 * UNIT));
    float w = 2.0 * f - 1.0;
    float y = y0 - 0.5 * (1.0 - w * w);
    t = dot(vec2(x0, y) - o.xy, dxy) / dd;
    p = o + d * t;
    if (t > 0.0 && t <= FAR && !nsLanternBlock(floor(p.z / UNIT))) {
      float footprint = t * len * pix;
      float r = 0.015;
      float limit = r + footprint;
      vec2 dp = p.xy - vec2(x0, y);
      float dist2 = dot(dp, dp);
      if (dist2 < limit * limit) {
        float dist = sqrt(dist2);
        cover = smoothstep(limit, 0.0, dist) * min(2.0 * r / limit, 1.0);
      }
    }
  }

  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  // Blend mode GL_ZERO, GL_ONE_MINUS_SRC_ALPHA multiplies destination by (1 - alpha).
  // Account for rvEncodeHdr's sqrt curve: sqrt(1 - 0.9 * cover).
  float alpha = clamp(1.0 - sqrt(max(1.0 - 0.9 * cover, 0.0)), 0.0, 1.0);
  fragColor = vec4(0.0, 0.0, 0.0, alpha + keepUniforms);
}
