uniform vec2 uOrig;
uniform vec4 uLake[16];
uniform vec4 uLakeLv[16];
uniform float uStrm[256];
layout(location = 0) out vec4 oCol;
layout(location = 1) out vec4 oWater;
float streamX(float z){ return pathX(z) + 19.0 + 5.0 * sin(z * (TAU / 512.0) + 0.7) + 2.5 * sin(z * (TAU / 128.0) + 2.1); }
float streamW(float z){ float on = smoothstep(-0.15, 0.25, sin(z * (TAU / 2048.0) + 0.5) + 0.3); return on * (2.0 + sin(z * (TAU / 1024.0) + 3.0)); }
float streamLv(float z){
  float f = mod(z, 4096.0) / 16.0; float fi = floor(f);
  int i = int(fi) & 255;
  return mix(uStrm[i], uStrm[(i + 1) & 255], f - fi);
}
float carveOne(float h, float rn, float lv, float dep, float bank){
  float o = min(h, lv - dep + dep * rn * rn);
  if (rn > 1.0) o = max(o, lv + 0.15 - bank * max(0.0, rn - 1.15));
  return mix(o, h, smoothstep(1.3, 1.6, rn));
}
float carved(vec2 w, out float wl, out float fl){
  float h = terrainH(w);
  wl = -32.0; fl = 0.0;
  float wz = mod(w.y, 4096.0);
  int c0 = int(floor(wz / 256.0));
  for (int dc = -1; dc <= 1; dc++){
    int c = (c0 + dc + 16) & 15;
    vec4 L = uLake[c];
    if (L.z <= 0.0) continue;
    float dz = wz - L.y; dz -= floor(dz / 4096.0 + 0.5) * 4096.0;
    float rn = length(vec2((w.x - L.x) / L.z, dz / L.w));
    if (rn < 1.6) h = carveOne(h, rn, uLakeLv[c].x, 1.6, 4.0);
    if (rn < 1.15) wl = max(wl, uLakeLv[c].x);
  }
  float sw = streamW(wz);
  if (sw > 0.05){
    float rn = abs(w.x - streamX(wz)) / sw;
    float lv = streamLv(wz);
    if (rn < 1.6) h = carveOne(h, rn, lv, 0.8, 1.5);
    if (rn < 1.15 && lv > wl){ wl = lv; fl = clamp((streamLv(wz - 16.0) - streamLv(wz + 16.0)) * 2.0, -1.0, 1.0); }
  }
  return h;
}
float carvedH(vec2 w){
  float h = terrainH(w);
  float wz = mod(w.y, 4096.0);
  int c0 = int(floor(wz / 256.0));
  for (int dc = -1; dc <= 1; dc++){
    int c = (c0 + dc + 16) & 15;
    vec4 L = uLake[c];
    if (L.z <= 0.0) continue;
    float dz = wz - L.y; dz -= floor(dz / 4096.0 + 0.5) * 4096.0;
    float rn = length(vec2((w.x - L.x) / L.z, dz / L.w));
    if (rn < 1.6) h = carveOne(h, rn, uLakeLv[c].x, 1.6, 4.0);
  }
  float sw = streamW(wz);
  if (sw > 0.05){
    float rn = abs(w.x - streamX(wz)) / sw;
    if (rn < 1.6) h = carveOne(h, rn, streamLv(wz), 0.8, 1.5);
  }
  return h;
}
void main(){
  ivec2 ij = ivec2(gl_FragCoord.xy);
  vec2 w = uOrig + vec2(ij) * 2.0;
  float hx = carvedH(w + vec2(1.0, 0.0)) - carvedH(w - vec2(1.0, 0.0));
  float hz = carvedH(w + vec2(0.0, 1.0)) - carvedH(w - vec2(0.0, 1.0));
  float wl, fl;
  float h = carved(w, wl, fl);
  float v = floor(clamp((h + 32.0) / 64.0, 0.0, 1.0) * 65535.0 + 0.5);
  float hi = floor(v / 256.0);
  oCol = vec4(hi / 255.0, (v - hi * 256.0) / 255.0, clamp(hx / 8.0 + 0.5, 0.0, 1.0), clamp(hz / 8.0 + 0.5, 0.0, 1.0));
  float vw = floor(clamp((wl + 32.0) / 64.0, 0.0, 1.0) * 65535.0 + 0.5);
  float wh = floor(vw / 256.0);
  oWater = vec4(wh / 255.0, (vw - wh * 256.0) / 255.0, fl * 0.5 + 0.5, 1.0);
}
