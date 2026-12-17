#version 460 core
#define RV_NO_STATE 1
#define RV_VERTEX_SHADER 1
#include "../prelude_vert.glsl"

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_uniforms.glsl"
#include "vert_common.glsl"

// Static unit hex prism:
// aPos.xz = unit-apothem hex corner direction ((+-1/sqrt(3), +-1) or (+-2/sqrt(3), 0))
// aPos.y  = 0.0 at bottom ring, 1.0 at top ring
// aNormal = (nx, ny_tag, nz) where ny_tag == 0 on sides, +1 on top cap, -1 on bottom cap
layout(location = 0) in vec3 aPos;
layout(location = 1) in vec3 aNormal;
layout(location = 2) in vec4 aGatePosScale; // (g.x, g.base, g.z, g.size)
layout(location = 3) in vec4 aGateRot;      // (cya, sya, cla, sla)
layout(location = 4) in vec4 aPillarShape;  // (cx, rb, rt, y0)
layout(location = 5) in vec4 aPillarTop;    // (y1, slant.x, slant.y, y_bot_clip)
layout(location = 6) in vec4 aGateMeta;     // (slot, part, kind, broken)
layout(location = 7) in vec4 aGateExtra;    // (unscaled_size, y_top_clip, use_top_clip, 0.0)

out vec3 vWorldPos;
flat out vec3 vWorldN;
flat out vec4 vGateMeta;
flat out vec4 vGateBase;
out vec2 vCapTest;

void main() {
  float cx = aPillarShape.x;
  float rb = aPillarShape.y;
  float rt = aPillarShape.z;
  float y0 = aPillarShape.w;
  float y1 = aPillarTop.x;
  vec2 slant = aPillarTop.yz;
  float yBot = aPillarTop.w;

  float lean = (rb - rt) / max(y1 - y0, 1e-3);
  float sDot = slant.x * aPos.x + slant.y * aPos.z;
  float yTopExact = (y1 - sDot * (rb + lean * y0)) / max(1.0 - lean * sDot, 0.05);
  float yTop = (aGateExtra.z > 0.5) ? min(yTopExact, aGateExtra.y) : yTopExact;
  float yUse = mix(yBot, yTop, aPos.y);
  float r = max(rb - lean * (yUse - y0), 0.01);

  vec3 localPos = vec3(cx + aPos.x * r, yUse, aPos.z * r);

  vec3 localN;
  if (aNormal.y > 0.5) {
    localN = (aGateExtra.z > 0.5) ? vec3(0.0, 1.0, 0.0) : normalize(vec3(slant.x, 1.0, slant.y));
  } else if (aNormal.y < -0.5) {
    localN = vec3(0.0, -1.0, 0.0);
  } else {
    float invN = inversesqrt(1.0 + lean * lean);
    localN = vec3(aNormal.x * invN, lean * invN, aNormal.z * invN);
  }

  float cya = aGateRot.x;
  float sya = aGateRot.y;
  float cla = aGateRot.z;
  float sla = aGateRot.w;

  vec3 u = vec3(localPos.x * cla + localPos.y * sla, -localPos.x * sla + localPos.y * cla, localPos.z);
  vec3 worldPos = vec3(u.x * cya + u.z * sya, u.y, -u.x * sya + u.z * cya) * aGatePosScale.w + aGatePosScale.xyz;

  vec3 n1 = vec3(localN.x * cla + localN.y * sla, -localN.x * sla + localN.y * cla, localN.z);
  vec3 worldN = normalize(vec3(n1.x * cya + n1.z * sya, n1.y, -n1.x * sya + n1.z * cya));

  vWorldPos = worldPos;
  vWorldN = worldN;
  vGateMeta = aGateMeta;
  vGateBase = vec4(aGatePosScale.y, aGateExtra.x, 0.0, aGatePosScale.w);
  vCapTest = vec2(0.0, 0.0);
  gl_Position = tsProjectWorld(worldPos);
}
