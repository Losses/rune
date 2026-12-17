#version 460 core
precision highp float;

uniform vec2 uSize;
uniform vec4 uHead[136];

out vec3 vRayDir;
flat out float vPix;

vec2 nsRot2(vec2 p, float a) {
  float c = cos(a);
  float s = sin(a);
  return vec2(c * p.x - s * p.y, s * p.x + c * p.y);
}

void main() {
  vec2 pos = vec2(
    (gl_VertexID == 1) ? 3.0 : -1.0,
    (gl_VertexID == 2) ? 3.0 : -1.0
  );
  float invSizeY = 1.0 / max(uSize.y, 1.0);
  vec2 pxP = vec2(0.5 * pos.x * (uSize.x * invSizeY), -0.5 * pos.y);

  float yaw = uHead[0].w;
  float pitch = uHead[1].x;
  float roll = uHead[1].y;
  float lens = uHead[1].z;

  vec2 p2 = nsRot2(pxP, roll) * lens * 0.72;
  vec3 d = vec3(p2.x, p2.y, 1.0);
  vec2 dyz = nsRot2(d.yz, -pitch);
  d = vec3(d.x, dyz.x, dyz.y);
  vec2 dxz = nsRot2(d.xz, yaw);
  vRayDir = vec3(dxz.x, d.y, dxz.y);
  vPix = lens * 0.72 * invSizeY * 1.2;

  gl_Position = vec4(pos, 1.0, 1.0);
}
