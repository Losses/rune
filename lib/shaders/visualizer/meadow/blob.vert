layout(location = 0) in vec3 aC;
layout(location = 1) in vec2 aQ;
layout(location = 2) in vec4 aL;
layout(location = 3) in vec4 aB;
layout(location = 4) in vec4 aG;
uniform vec3 uOff;
uniform vec3 uLod;
out vec3 vRel;
out vec2 vQ;
out vec4 vL;
out vec3 vCtr;
out vec4 vG;
out float vLodT;
void main(){
  vec3 rc = aC + uOff;
  vLodT = smoothstep(uLod.y, uLod.z, length(aB.xz + uOff.xz));
  float ph = aB.w;
  vec2 s = vec2(sin(uTime * 1.1 + ph), sin(uTime * 0.83 + ph * 1.7)) * 0.05 * uGust.w + uGust.xy * gustAt(rc.xz) * 0.35;
  float hgt = clamp((aC.y - aB.y) / 8.0, 0.0, 1.0);
  rc.xz += s * hgt * hgt * 3.0;
  vec3 gc = aG.xyz + uOff;
  float hg = clamp((aG.y - aB.y) / 8.0, 0.0, 1.0);
  gc.xz += s * hg * hg * 3.0;
  vG = vec4(gc, aG.w);
  float r = aL.x * (1.0 + 0.04 * uBeat.x);
  vec3 rel = rc + (uCamR * aQ.x + uCamU * aQ.y) * r * 1.32;
  vRel = rel; vQ = aQ * 1.32; vL = aL; vCtr = rc;
  gl_Position = uVP * vec4(rel, 1.0);
}
