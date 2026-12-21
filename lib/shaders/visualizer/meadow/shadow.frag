in vec2 vQ;
flat in vec2 vRadSeed;
flat in float vAlpha;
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
  if (chunkHidden()) discard;
  float rad = dot(vQ, vQ);
  float clump = sn(vQ * vRadSeed.x * 2.2 + vRadSeed.y * 41.0);
  if (rad + (clump - 0.5) * 0.35 > 1.0) discard;
  if (clump * 0.9 > vAlpha + 0.05) discard;
  oCol = vec4(1.0);
}
