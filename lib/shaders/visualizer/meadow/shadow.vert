layout(location = 0) in vec3 aC;
layout(location = 1) in vec2 aQ;
layout(location = 2) in vec4 aL;
layout(location = 3) in vec4 aB;
uniform vec3 uOff;
out vec2 vQ;
flat out vec2 vRadSeed;
flat out float vAlpha;
void main(){
  int kind = int(aL.y + 0.5);
  if (kind == 4){
    vQ = vec2(0.0);
    vRadSeed = vec2(0.0);
    vAlpha = -1.0;
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    return;
  }
  vec3 rc = aC + uOff;
  vec3 zz = zw(rc.z);
  float a = kind >= 17 ? (kind == 24 || kind == 28 ? P(8, zz).a : P(4, zz).a)
          : kind >= 11 ? P(27, zz).x
          : (kind >= 5 ? max(P(4, zz).a, P(27, zz).x) : P(4 + kind * 2, zz).a);
  vec2 wm = rc.xz + uCamMod;
  float ly = max(uSunDir.y, 0.3);
  vec2 sp = wm - uSunDir.xz / ly * (aC.y - aB.y);
  vec2 s2 = length(uSunDir.xz) > 1e-3 ? normalize(-uSunDir.xz) : vec2(1.0, 0.0);
  vec2 pp = vec2(-s2.y, s2.x);
  float k = clamp(1.0 / ly, 1.0, 2.4) * 0.75;
  vec2 pos = sp + (s2 * aQ.x * k + pp * aQ.y) * aL.x * 0.95;
  vQ = aQ;
  vRadSeed = vec2(aL.x, aL.z);
  vAlpha = a;
  gl_Position = vec4((pos - uShM.xy) / uShM.z * 2.0 - 1.0, 0.0, 1.0);
}
