layout(location = 0) in vec3 aC;
layout(location = 1) in vec2 aQ;
layout(location = 2) in vec4 aL;
layout(location = 3) in vec4 aB;
uniform vec3 uOff;
out vec2 vQ;
out vec4 vL;
out float vZ;
out vec2 vW;
void main(){
  vec3 rc = aC + uOff;
  vec2 wm = rc.xz + uCamMod;
  float ly = max(uSunDir.y, 0.3);
  vec2 sp = wm - uSunDir.xz / ly * (aC.y - aB.y);
  vec2 s2 = length(uSunDir.xz) > 1e-3 ? normalize(-uSunDir.xz) : vec2(1.0, 0.0);
  vec2 pp = vec2(-s2.y, s2.x);
  float k = clamp(1.0 / ly, 1.0, 2.4) * 0.75;
  vec2 pos = sp + (s2 * aQ.x * k + pp * aQ.y) * aL.x * 0.95;
  vQ = aQ; vL = aL; vZ = rc.z; vW = wm;
  gl_Position = vec4((pos - uShM.xy) / uShM.z * 2.0 - 1.0, 0.0, 1.0);
}
