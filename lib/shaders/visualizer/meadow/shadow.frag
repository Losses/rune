in vec2 vQ;
in vec4 vL;
in float vZ;
in vec2 vW;
out vec4 oCol;
uniform float uHide;
bool chunkHidden(){
  if (uHide == 0.0) return false;
  ivec2 p = ivec2(gl_FragCoord.xy);
  int x = p.x & 3, y = p.y & 3;
  float b = (float(((x ^ y) & 1) * 8 + (y & 1) * 4 + ((x ^ y) & 2) + ((y >> 1) & 1)) + 0.5) / 16.0;
  return uHide > 0.0 ? b < uHide : 1.0 - b < -uHide;
}
void main(){
  if (chunkHidden() || sideHidden(vW, 0.0)) discard;
  float rad = dot(vQ, vQ);
  float clump = sn(vQ * vL.x * 2.2 + vL.z * 41.0);
  if (rad + (clump - 0.5) * 0.35 > 1.0) discard;
  int kind = int(vL.y + 0.5);
  if (kind == 4) discard;
  vec3 zz = zw(vZ);
  float a = kind >= 17 ? (kind == 24 || kind == 28 ? P(8, zz).a : P(4, zz).a) : kind >= 11 ? P(27, zz).x : (kind >= 5 ? max(P(4, zz).a, P(27, zz).x) : P(4 + kind * 2, zz).a);
  if (clump * 0.9 > a + 0.05) discard;
  oCol = vec4(1.0);
}
