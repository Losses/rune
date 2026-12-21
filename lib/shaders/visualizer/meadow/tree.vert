layout(location = 0) in vec3 aC;
layout(location = 1) in vec3 aO;
layout(location = 2) in vec3 aN;
layout(location = 3) in vec2 aK;
layout(location = 4) in vec4 aB;
uniform vec3 uOff;
out vec3 vRel;
out vec3 vN;
out vec2 vK;
out vec3 vLoc;
out vec4 vB;
vec2 sway(vec4 b, float tip, vec3 rc){
  float ph = b.w;
  vec2 s = vec2(sin(uTime * 1.1 + ph), sin(uTime * 0.83 + ph * 1.7)) * 0.05 * uGust.w;
  s += uGust.xy * gustAt(rc.xz) * 0.35;
  return s * tip * tip * 3.0;
}
void main(){
  vec3 rc = aC + uOff;
  float dist = length(rc);
  float r = length(aO);
  float minr = dist * uPxAng * 0.55;
  vec3 off = r > 1e-4 ? aO * max(1.0, minr / r) : aO;
  vec3 rel = rc + off;
  int kk = int(aK.x + 0.5);
  if (kk == 5){
    rel.y += aK.y * (sin(uTime * 0.9 + aB.w * 3.0 + aC.y * 0.7) * 0.22 + uBeat.x * 0.1);
  } else if (kk < 10) rel.xz += sway(aB, aK.y, rc);
  vRel = rel; vN = aN; vK = aK; vLoc = aC - aB.xyz; vB = vec4(aB.xyz, fract(aB.w * 0.618) * 6.0);
  gl_Position = uVP * vec4(rel, 1.0);
}
