in vec3 vC;
in float vE;
in vec2 vQ;
flat in int vKind;
out vec4 oCol;
float bay(ivec2 p){
  int x = p.x & 3, y = p.y & 3;
  int b = ((x ^ y) & 1) * 8 + (y & 1) * 4 + ((x ^ y) & 2) + ((y >> 1) & 1);
  return (float(b) + 0.5) / 16.0;
}
void main(){
  if (vKind == 0 && bay(ivec2(gl_FragCoord.xy)) > 0.55) discard;
  if ((vKind == 2 || vKind == 3) && abs(vQ.x) + abs(vQ.y) > 1.0) discard;
  if (vKind == 8){
    vec2 p = vec2(abs(vQ.x), vQ.y);
    float fore = length((p - vec2(0.46, 0.26)) / vec2(0.5, 0.44));
    float hind = length((p - vec2(0.34, -0.34)) / vec2(0.36, 0.34));
    float wing = min(fore, hind);
    bool body = p.x < 0.08 && abs(vQ.y + 0.05) < 0.55;
    if (wing > 1.0 && !body) discard;
    vec3 c = vC;
    c = mix(c, c * 0.22, step(0.7, wing));
    c = mix(c, vC * 1.3 + 0.15, step(length(p - vec2(0.62, 0.36)), 0.12));
    if (body) c = vC * 0.12;
    oCol = outc(c, vE);
    return;
  }
  if (vKind == 9 && bay(ivec2(gl_FragCoord.xy)) > 0.45) discard;
  if (vKind == 10 && min(abs(vQ.x), abs(vQ.y)) > 0.34) discard;
  oCol = outc(vC, vE);
}
