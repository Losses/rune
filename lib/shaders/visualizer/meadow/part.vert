in vec2 aQ;
uniform vec4 uPK;
uniform vec4 uPK2;
uniform vec4 uPV;
uniform vec3 uPOff;
uniform vec3 uPC0;
uniform vec3 uPC1;
uniform float uPI;
uniform vec3 uPCam;
out vec3 vC;
out float vE;
out vec2 vQ;
flat out int vKind;
void main(){
  int id = gl_InstanceID;
  int kind = int(uPK.x + 0.5);
  uint s = uint(id) * 7919u + uint(kind) * 104729u;
  vec4 h = vec4(hf(s + 1u), hf(s + 2u), hf(s + 3u), hf(s + 4u));
  vec3 box = vec3(uPK.y, uPK.z, uPK.y);
  vec3 p = h.xyz * box + uPOff;
  vec3 anchor = vec3(uCamMod.x, uCamY + uPK2.x, uCamMod.y);
  vec3 rel = mod(p - anchor + box * 0.5, box) - box * 0.5;
  rel.y += uPK2.x;
  float sw = uPV.w;
  rel.x += sin(uTime * (0.7 + h.w * 1.6) + h.x * TAU) * sw;
  rel.z += cos(uTime * (0.6 + h.w * 1.3) + h.y * TAU) * sw;
  float g = uPI;
  vec2 pw = rel.xz + uCamMod;
  if (kind == 11){
    float st = uTrans.y > 0.5 ? transS(pw) : -1.0;
    g *= 1.0 - smoothstep(0.15, 0.45, abs(st - 0.5));
  }
  if (uPK2.z >= 0.0){
    transAt(pw);
    vec4 tv = P(int(uPK2.z + 0.5), zw(rel.z));
    int cpn = int(uPK2.w + 0.5);
    g *= cpn == 0 ? tv.x : cpn == 1 ? tv.y : cpn == 2 ? tv.z : tv.w;
  }
  float dist = length(rel);
  if (h.w > g || dist > box.x * 0.5){ gl_Position = vec4(2.0, 2.0, 2.0, 1.0); vC = vec3(0.0); vE = 0.0; vQ = vec2(0.0); vKind = kind; return; }
  float sz = uPK.w * (0.6 + 0.8 * fract(h.w * 17.0));
  float pxs = dist * uPxAng;
  vec3 up = uCamU, rt = uCamR;
  vec2 q = aQ;
  if (kind == 0 || kind == 9){
    vec3 v = normalize(uPV.xyz - uPCam);
    up = v; rt = normalize(cross(v, normalize(rel) + vec3(0.0, 1e-3, 0.0)));
    rel += up * aQ.y * uPK.w + rt * aQ.x * max(0.012, pxs * 0.5);
  } else {
    if (kind == 2 || kind == 3) q.x *= cos(uTime * (2.0 + h.x * 3.0) + h.y * 20.0);
    float hs = max(sz, pxs * (kind == 8 ? 1.6 : 0.9));
    if (kind == 8){
      float fl = sin(uTime * (13.0 + h.x * 5.0) + h.y * 40.0);
      rel.x += sin(uTime * 0.7 + h.z * 20.0) * 0.9 + sin(uTime * 1.9 + h.x * 9.0) * 0.25;
      rel.z += cos(uTime * 0.6 + h.w * 20.0) * 0.9;
      rel.y += sin(uTime * 2.3 + h.z * 30.0) * 0.3 + fl * 0.04;
      vec2 vel = vec2(cos(uTime * 0.7 + h.z * 20.0) * 0.63 + cos(uTime * 1.9 + h.x * 9.0) * 0.475,
                      -sin(uTime * 0.6 + h.w * 20.0) * 0.54) + uPV.xz;
      vec3 fwd = vec3(vel.x, 0.0, vel.y) / max(length(vel), 1e-3);
      vec3 sd = vec3(-fwd.z, 0.0, fwd.x);
      float wa = mix(-0.25, 1.3, 0.5 + 0.5 * fl);
      vec3 body = normalize(fwd + vec3(0.0, 0.2, 0.0));
      rel += (sd * (q.x * cos(wa)) + vec3(0.0, abs(q.x) * sin(wa), 0.0) + body * q.y) * hs;
    } else rel += (rt * q.x + up * q.y) * hs;
  }
  vec3 col = kind == 8 ? (h.y < 0.5 ? uPC0 : uPC1) : mix(uPC0, uPC1, h.y);
  float e = 0.0;
  if (uPK2.y > 0.5){
    float blink = kind == 7 ? pow(0.5 + 0.5 * sin(uTime * 2.0 + h.x * 40.0), 4.0) * (1.0 + uBeat.y) : (0.7 + 0.6 * uBeat.y);
    e = blink; vC = col * (0.4 + 1.6 * blink);
  } else {
    vC = col * (uAmbSky * 1.1 + uSunCol * 0.6);
  }
  vC = fogit(vC, rel);
  vE = e; vQ = aQ; vKind = kind;
  gl_Position = uVP * vec4(rel, 1.0);
}
