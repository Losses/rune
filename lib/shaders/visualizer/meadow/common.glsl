uniform sampler2D uNoise;
uniform sampler2D uHM;
uniform sampler2D uShadow;
uniform sampler2D uWater;
layout(std140) uniform Themes { vec4 uTh[84]; vec4 uThB[84]; };
layout(std140) uniform Common {
  mat4 uVP;
  vec4 uTrans;
  vec4 uTransC;
  vec4 uZone;
  vec4 uFog;
  vec4 uWx;
  vec4 uWx2;
  vec4 uBeat;
  vec4 uBeatT;
  vec4 uGust;
  vec4 uWave;
  vec4 uShM;
  vec3 uSunDir; float uTime;
  vec3 uSunCol; float uWindT;
  vec3 uAmbSky; float uCamY;
  vec3 uAmbGnd; float uTransG;
  vec3 uFogCol; float uSide;
  vec3 uCamR; float uPxAng;
  vec3 uCamU; float uNight;
  vec3 uCamF; float _pad0;
  vec2 uHmOrigin; vec2 uCamMod;
};
float gT = 0.0;
float gEdge = 0.0;
const float TAU = 6.2831853;

uint ih(uint x){ x ^= x >> 16u; x *= 0x7feb352du; x ^= x >> 15u; x *= 0x846ca68bu; x ^= x >> 16u; return x; }
float hf(uint x){ return float(ih(x) >> 8u) / 16777216.0; }
float h2(vec2 p){ ivec2 i = ivec2(floor(p)) + ivec2(1048576); return hf(uint(i.x) * 73856093u ^ uint(i.y) * 19349663u ^ 40503u); }

float nl(ivec2 i){ return texelFetch(uNoise, i & ivec2(255), 0).r; }
float vnP(vec2 p, int per, ivec2 o){
  vec2 fl = floor(p); vec2 f = p - fl; ivec2 i = ivec2(fl);
  vec2 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  ivec2 m = ivec2(per - 1);
  ivec2 a = (i & m) + o; ivec2 b = ((i + 1) & m) + o;
  float v00 = nl(a), v10 = nl(ivec2(b.x, a.y)), v01 = nl(ivec2(a.x, b.y)), v11 = nl(b);
  return mix(mix(v00, v10, u.x), mix(v01, v11, u.x), u.y);
}
float pathX(float z){ return 22.0 * sin(z * (TAU / 1024.0)) + 8.0 * sin(z * (TAU / 256.0) + 1.3) + 3.0 * sin(z * (TAU / 128.0) + 0.4); }
float terrainH(vec2 w){
  float h = (vnP(w / 128.0, 32, ivec2(17, 91)) - 0.5) * 18.0
          + (vnP(w / 32.0, 128, ivec2(101, 33)) - 0.5) * 5.0
          + (vnP(w / 16.0, 256, ivec2(0, 0)) - 0.5) * 1.2;
  float d = abs(w.x - pathX(w.y));
  return h * mix(0.3, 1.0, smoothstep(2.0, 30.0, d));
}
float sn(vec2 p){ return texture(uNoise, p * (1.0 / 256.0)).r; }

vec3 zw(float z){
  float t1 = smoothstep(uZone.x - uZone.z, uZone.x + uZone.z, z);
  float t2 = smoothstep(uZone.y - uZone.z, uZone.y + uZone.z, z);
  return vec3(1.0 - t1, t1 * (1.0 - t2), t1 * t2);
}
vec4 TH(int i){
  if (gT <= 0.0) return uTh[i];
  if (gT >= 1.0) return uThB[i];
  vec4 a = uTh[i], b = uThB[i];
  int sl = i % 28;
  if (sl == 25 || sl == 26) return gT < 0.5 ? a : b;
  vec4 m = mix(a, b, gT);
  if (sl == 27){ vec4 h = gT < 0.5 ? a : b; float k = abs(1.0 - 2.0 * gT); m.y = h.y * k; m.z = h.z * k; }
  return m;
}
vec4 P(int i, vec3 w){ return TH(i) * w.x + TH(28 + i) * w.y + TH(56 + i) * w.z; }
float transD(vec2 w){
  return length(w - uTrans.zw) + (sn(w * 0.035) - 0.5) * 34.0 + (sn(w * 0.13 + 17.0) - 0.5) * 9.0;
}
float transS(vec2 w){ return smoothstep(uTrans.x - 7.0, uTrans.x + 7.0, transD(w)); }
void transAt(vec2 w){
  gT = 0.0; gEdge = 0.0;
  if (uTrans.y < 0.5) return;
  gT = uTransG;
}
bool sideHidden(vec2 w, float y){
  gT = 0.0; gEdge = 0.0;
  if (uTrans.y < 0.5 || uSide == 0.0) return false;
  gT = uSide > 0.0 ? 1.0 : 0.0;
  float s = transS(w);
  float th = clamp(sn(w * 1.7 + vec2(y * 2.3, -y * 1.9)) * 0.6 + h2(floor(vec2(w.x + w.y, y) * 5.0)) * 0.4, 0.0, 1.0);
  gEdge = 1.0 - smoothstep(0.0, 0.08, abs(s - th));
  return uSide > 0.0 ? s < th : s >= th;
}
void glowEdge(inout vec3 c, inout float e){
  if (gEdge > 0.0){ c = mix(c, uTransC.rgb, gEdge * 0.85); e = max(e, gEdge * uTransC.w); }
}
vec2 arc(float phi, float s){
  if (phi < 0.02) return vec2(0.5 * phi * s * s, s);
  return vec2((1.0 - cos(phi * s)) / phi, sin(phi * s) / phi);
}
const int NFL = 70;
const vec4 FLA[70] = vec4[70](
  vec4(0.847, 0.149, 0.110, 0.0),
  vec4(0.965, 0.824, 0.118, 6.0),
  vec4(0.227, 0.361, 0.941, 1.0),
  vec4(0.973, 0.973, 0.949, 1.0),
  vec4(0.706, 0.353, 0.910, 2.0),
  vec4(0.878, 0.157, 0.118, 3.0),
  vec4(0.957, 0.471, 0.118, 3.0),
  vec4(0.957, 0.604, 0.784, 3.0),
  vec4(0.957, 0.957, 0.933, 3.0),
  vec4(0.910, 0.933, 0.988, 0.0),
  vec4(0.988, 0.988, 0.957, 4.0),
  vec4(0.227, 0.706, 0.941, 7.0),
  vec4(0.973, 0.784, 0.094, 1.0),
  vec4(0.165, 0.133, 0.157, 0.0),
  vec4(1.000, 0.353, 0.063, 7.0),
  vec4(0.690, 0.478, 0.878, 2.0),
  vec4(0.353, 1.000, 0.878, 0.0),
  vec4(0.604, 0.416, 0.847, 1.0),
  vec4(0.910, 0.722, 0.094, 5.0),
  vec4(1.000, 0.353, 0.604, 0.0),
  vec4(0.973, 0.988, 1.000, 4.0),
  vec4(0.753, 0.078, 0.110, 2.0),
  vec4(0.941, 0.478, 0.659, 0.0),
  vec4(0.604, 0.478, 0.910, 5.0),
  vec4(0.957, 0.957, 0.937, 8.0),
  vec4(0.420, 0.639, 0.973, 0.0),
  vec4(0.988, 0.851, 0.094, 0.0),
  vec4(0.871, 0.420, 0.596, 2.0),
  vec4(0.957, 0.533, 0.741, 0.0),
  vec4(0.471, 0.416, 0.902, 5.0),
  vec4(0.851, 0.451, 0.753, 5.0),
  vec4(0.420, 0.443, 0.910, 4.0),
  vec4(0.863, 0.443, 0.690, 1.0),
  vec4(0.980, 0.722, 0.078, 1.0),
  vec4(0.988, 0.561, 0.055, 2.0),
  vec4(0.976, 0.976, 0.957, 1.0),
  vec4(0.624, 0.388, 0.910, 3.0),
  vec4(0.988, 0.925, 0.490, 7.0),
  vec4(0.902, 0.906, 0.871, 7.0),
  vec4(0.475, 0.231, 0.722, 0.0),
  vec4(0.988, 0.980, 0.957, 7.0),
  vec4(0.973, 0.973, 0.984, 6.0),
  vec4(1.000, 0.910, 0.620, 1.0),
  vec4(0.075, 0.050, 0.075, 0.0),
  vec4(0.360, 0.160, 0.560, 4.0),
  vec4(0.925, 0.945, 1.000, 7.0),
  vec4(0.760, 0.710, 0.960, 2.0),
  vec4(0.906, 0.325, 0.553, 0.0),
  vec4(0.980, 0.550, 0.080, 0.0),
  vec4(0.970, 0.970, 0.960, 0.0),
  vec4(0.550, 0.320, 0.800, 0.0),
  vec4(0.990, 0.930, 0.550, 0.0),
  vec4(0.880, 0.180, 0.450, 1.0),
  vec4(0.480, 0.620, 0.950, 1.0),
  vec4(0.550, 0.550, 0.950, 4.0),
  vec4(0.800, 0.450, 0.750, 5.0),
  vec4(0.850, 0.120, 0.120, 5.0),
  vec4(0.700, 0.350, 0.800, 2.0),
  vec4(0.960, 0.950, 0.920, 2.0),
  vec4(0.970, 0.980, 0.960, 7.0),
  vec4(1.000, 0.300, 0.080, 7.0),
  vec4(0.450, 0.950, 0.850, 4.0),
  vec4(0.990, 0.850, 0.150, 1.0),
  vec4(0.900, 0.450, 0.700, 2.0),
  vec4(0.850, 0.830, 0.950, 7.0),
  vec4(0.950, 0.880, 0.900, 0.0),
  vec4(0.980, 0.850, 0.150, 0.0),
  vec4(0.800, 0.550, 0.880, 3.0),
  vec4(0.850, 0.450, 0.150, 2.0),
  vec4(0.950, 0.550, 0.700, 5.0));
const vec4 FLB[70] = vec4[70](
  vec4(0.102, 0.063, 0.063, 4.00),
  vec4(0.910, 0.627, 0.063, 0.00),
  vec4(0.110, 0.165, 0.541, 10.00),
  vec4(0.941, 0.753, 0.125, 12.00),
  vec4(0.478, 0.165, 0.690, 0.00),
  vec4(0.541, 0.063, 0.063, 0.00),
  vec4(0.690, 0.251, 0.063, 0.00),
  vec4(0.769, 0.353, 0.565, 0.00),
  vec4(0.784, 0.784, 0.722, 0.00),
  vec4(0.941, 0.816, 0.251, 4.00),
  vec4(0.227, 0.478, 0.165, 0.00),
  vec4(0.957, 0.957, 1.000, 5.00),
  vec4(0.353, 0.188, 0.063, 16.00),
  vec4(0.478, 0.047, 0.047, 5.00),
  vec4(1.000, 0.816, 0.251, 5.00),
  vec4(0.941, 0.847, 1.000, 0.00),
  vec4(1.000, 1.000, 1.000, 6.00),
  vec4(0.941, 0.753, 0.251, 14.00),
  vec4(0.722, 0.541, 0.063, 1.00),
  vec4(1.000, 0.816, 0.251, 6.00),
  vec4(0.541, 0.706, 0.478, 0.00),
  vec4(1.000, 0.541, 0.188, 0.00),
  vec4(1.000, 0.816, 0.878, 8.00),
  vec4(0.416, 0.290, 0.753, 0.55),
  vec4(0.600, 0.560, 0.440, 14.00),
  vec4(0.988, 0.890, 0.290, 5.00),
  vec4(0.910, 0.690, 0.063, 5.00),
  vec4(0.957, 0.749, 0.847, 0.00),
  vec4(0.973, 0.784, 0.125, 8.00),
  vec4(0.898, 0.871, 0.976, 0.50),
  vec4(0.996, 0.906, 0.957, 0.45),
  vec4(0.239, 0.420, 0.180, 0.00),
  vec4(0.620, 0.310, 0.094, 12.00),
  vec4(0.180, 0.094, 0.047, 12.00),
  vec4(0.929, 0.329, 0.031, 0.00),
  vec4(0.973, 0.808, 0.141, 12.00),
  vec4(0.976, 0.690, 0.180, 0.00),
  vec4(0.988, 0.651, 0.110, 6.00),
  vec4(0.863, 0.831, 0.580, 8.00),
  vec4(0.988, 0.808, 0.157, 5.00),
  vec4(0.957, 0.855, 0.494, 6.00),
  vec4(0.890, 0.894, 0.937, 0.00),
  vec4(0.996, 0.988, 0.957, 12.00),
  vec4(0.300, 0.050, 0.090, 6.00),
  vec4(0.110, 0.090, 0.140, 0.00),
  vec4(0.720, 0.760, 0.920, 5.00),
  vec4(0.400, 0.350, 0.600, 0.00),
  vec4(0.957, 0.784, 0.851, 5.00),
  vec4(0.950, 0.750, 0.200, 4.00),
  vec4(0.120, 0.100, 0.180, 6.00),
  vec4(0.980, 0.820, 0.200, 6.00),
  vec4(0.950, 0.650, 0.100, 5.00),
  vec4(0.950, 0.750, 0.150, 12.00),
  vec4(0.400, 0.500, 0.900, 12.00),
  vec4(0.300, 0.450, 0.200, 0.00),
  vec4(0.550, 0.300, 0.550, 0.50),
  vec4(0.500, 0.060, 0.060, 0.45),
  vec4(0.350, 0.450, 0.250, 0.00),
  vec4(0.800, 0.820, 0.700, 0.00),
  vec4(0.750, 0.850, 0.350, 6.00),
  vec4(1.000, 0.850, 0.300, 6.00),
  vec4(0.250, 0.500, 0.600, 0.00),
  vec4(0.950, 0.700, 0.100, 12.00),
  vec4(0.980, 0.950, 0.900, 0.00),
  vec4(0.400, 0.350, 0.600, 6.00),
  vec4(0.850, 0.800, 0.350, 5.00),
  vec4(0.900, 0.700, 0.100, 6.00),
  vec4(0.950, 0.850, 0.400, 0.00),
  vec4(0.600, 0.300, 0.100, 0.00),
  vec4(0.980, 0.850, 0.880, 0.50));
const vec4 FLC[70] = vec4[70](
  vec4(0.120, 0.450, 0.00, 0.0),
  vec4(0.090, 0.250, 0.00, 0.0),
  vec4(0.100, 0.500, 0.00, 0.0),
  vec4(0.110, 0.450, 0.00, 0.0),
  vec4(0.130, 0.700, 0.00, 0.0),
  vec4(0.090, 0.400, 0.00, 0.0),
  vec4(0.090, 0.400, 0.00, 0.0),
  vec4(0.090, 0.400, 0.00, 0.0),
  vec4(0.090, 0.400, 0.00, 0.0),
  vec4(0.070, 0.200, 0.00, 0.0),
  vec4(0.120, 0.300, 0.00, 0.0),
  vec4(0.100, 0.350, 0.00, 0.0),
  vec4(0.260, 1.500, 0.00, 0.0),
  vec4(0.100, 0.400, 0.00, 0.0),
  vec4(0.120, 0.450, 1.00, 0.0),
  vec4(0.140, 0.600, 0.70, 0.0),
  vec4(0.130, 0.350, 1.00, 0.0),
  vec4(0.090, 0.500, 0.00, 0.0),
  vec4(0.160, 0.700, 0.00, 0.0),
  vec4(0.100, 0.150, 0.00, 0.0),
  vec4(0.080, 0.200, 0.00, 0.0),
  vec4(0.100, 0.250, 0.40, 0.0),
  vec4(0.140, 0.550, 0.00, 0.0),
  vec4(0.130, 0.550, 0.00, 0.0),
  vec4(0.115, 0.560, 0.00, 0.0),
  vec4(0.055, 0.220, 0.00, 0.0),
  vec4(0.075, 0.360, 0.00, 0.0),
  vec4(0.085, 0.180, 0.00, 0.0),
  vec4(0.125, 0.750, 0.00, 0.0),
  vec4(0.160, 0.600, 0.00, 0.0),
  vec4(0.200, 0.800, 0.00, 0.0),
  vec4(0.120, 0.300, 0.00, 0.0),
  vec4(0.120, 0.650, 0.00, 0.0),
  vec4(0.110, 0.550, 0.00, 0.0),
  vec4(0.090, 0.300, 0.00, 0.0),
  vec4(0.060, 0.350, 0.00, 0.0),
  vec4(0.070, 0.130, 0.00, 0.0),
  vec4(0.110, 0.420, 0.00, 0.0),
  vec4(0.070, 0.200, 0.00, 0.0),
  vec4(0.080, 0.180, 0.00, 0.0),
  vec4(0.160, 0.750, 0.30, 0.0),
  vec4(0.120, 0.450, 0.15, 0.0),
  vec4(0.130, 0.550, 0.50, 0.0),
  vec4(0.100, 0.450, 0.00, 0.0),
  vec4(0.110, 0.350, 0.25, 0.0),
  vec4(0.120, 0.500, 0.85, 0.0),
  vec4(0.090, 0.550, 0.50, 0.0),
  vec4(0.080, 0.450, 0.00, 0.0),
  vec4(0.110, 0.350, 0.00, 0.0),
  vec4(0.100, 0.300, 0.00, 0.0),
  vec4(0.100, 0.250, 0.00, 0.0),
  vec4(0.085, 0.150, 0.00, 0.0),
  vec4(0.120, 0.450, 0.00, 0.0),
  vec4(0.100, 0.600, 0.00, 0.0),
  vec4(0.080, 0.350, 0.00, 0.0),
  vec4(0.070, 0.300, 0.00, 0.0),
  vec4(0.080, 0.400, 0.00, 0.0),
  vec4(0.110, 0.600, 0.00, 0.0),
  vec4(0.070, 0.120, 0.00, 0.0),
  vec4(0.070, 0.200, 0.00, 0.0),
  vec4(0.120, 0.500, 0.70, 0.0),
  vec4(0.090, 0.450, 0.80, 0.0),
  vec4(0.090, 0.300, 0.00, 0.0),
  vec4(0.090, 0.150, 0.00, 0.0),
  vec4(0.100, 0.500, 0.45, 0.0),
  vec4(0.100, 0.250, 0.00, 0.0),
  vec4(0.070, 0.100, 0.00, 0.0),
  vec4(0.080, 0.150, 0.00, 0.0),
  vec4(0.110, 0.400, 0.00, 0.0),
  vec4(0.120, 1.000, 0.00, 0.0));
int flSpecies(vec3 z3, float hz, int k){
  int z = hz < z3.x ? 0 : (hz < z3.x + z3.y ? 1 : 2);
  vec4 v = TH(z * 28 + 25 + (k >> 2));
  int j = k & 3;
  float s = j == 0 ? v.x : (j == 1 ? v.y : (j == 2 ? v.z : v.w));
  return clamp(int(s + 0.5), 0, NFL - 1);
}
vec2 flowerField(vec2 w, vec3 z3){
  vec4 fl = P(27, z3);
  vec2 jt = vec2(sn(w * 0.0625), sn(w * 0.0625 + vec2(50.0, 20.0))) - 0.5;
  vec2 cp = w / 64.0 + jt * 0.9;
  vec2 cid = floor(cp), f = fract(cp) - 0.5;
  float r1 = h2(cid), r2 = h2(cid + vec2(31.0, 17.0)), r3 = h2(cid + vec2(7.0, 53.0)), r4 = h2(cid + vec2(19.0, 3.0));
  float size = 0.18 + 0.2 * r4;
  float sea = step(r1, fl.y * 0.38) * (1.0 - smoothstep(size * 0.55, size, length(f) + (sn(w * 0.25) - 0.5) * 0.22));
  bool mixed = r3 < 0.22;
  float scat = fl.z * 0.45 * smoothstep(0.6, 0.85, sn(w * 0.125 + 9.0)) * smoothstep(0.45, 0.8, sn(w * 0.5 + 21.0));
  float dens = max(sea * (0.55 + 0.45 * sn(w * 0.5)), scat);
  float k;
  if (sea > 0.05) k = mixed ? 8.0 + min(floor(h2(floor(w / 5.0) + cid * 13.0) * 8.0), 7.0) : min(floor(r2 * 8.0), 7.0);
  else k = 16.0 + min(floor(h2(floor(w / 4.0) + vec2(5.0, 9.0)) * 8.0), 7.0);
  return vec2(dens, k);
}
float bareAt(vec2 w, float bare){
  if (bare <= 0.001) return 0.0;
  float n = sn(w * 0.23) * 0.65 + sn(w * 1.1 + 31.0) * 0.35;
  return 1.0 - smoothstep(bare - 0.07, bare + 0.07, n);
}
float poolAt(float h){ return (1.0 - smoothstep(-6.02, -5.72, h)); }

float hmAt(ivec2 i){
  vec4 t = texelFetch(uHM, clamp(i, ivec2(0), ivec2(255)), 0);
  return (floor(t.r * 255.0 + 0.5) * 256.0 + floor(t.g * 255.0 + 0.5)) / 65535.0 * 64.0 - 32.0;
}
float groundH(vec2 w){
  vec2 t = clamp((w - uHmOrigin) * 0.5, vec2(0.0), vec2(254.999));
  ivec2 i = ivec2(floor(t)); vec2 f = t - vec2(i);
  return mix(mix(hmAt(i), hmAt(i + ivec2(1, 0)), f.x), mix(hmAt(i + ivec2(0, 1)), hmAt(i + ivec2(1, 1)), f.x), f.y);
}
float wlAt(ivec2 i){
  vec4 t = texelFetch(uWater, clamp(i, ivec2(0), ivec2(255)), 0);
  return (floor(t.r * 255.0 + 0.5) * 256.0 + floor(t.g * 255.0 + 0.5)) / 65535.0 * 64.0 - 32.0;
}
float waterL(vec2 w){
  vec2 t = clamp((w - uHmOrigin) * 0.5, vec2(0.0), vec2(254.999));
  ivec2 i = ivec2(floor(t)); vec2 f = t - vec2(i);
  return mix(mix(wlAt(i), wlAt(i + ivec2(1, 0)), f.x), mix(wlAt(i + ivec2(0, 1)), wlAt(i + ivec2(1, 1)), f.x), f.y);
}
float waterFlow(vec2 w){
  vec2 t = clamp((w - uHmOrigin) * 0.5 + 0.5, vec2(0.0), vec2(255.0));
  return texelFetch(uWater, ivec2(t), 0).b * 2.0 - 1.0;
}
vec3 groundN(vec2 w){
  vec2 t = (w - uHmOrigin) * 0.5 + 0.5;
  vec2 g = (texture(uHM, t / 256.0).ba - 0.5) * 4.0;
  return normalize(vec3(-g.x, 1.0, -g.y));
}
float shadowAt(vec2 w){
  vec2 t = (w - uShM.xy) / uShM.z;
  if (t.x < 0.0 || t.y < 0.0 || t.x > 1.0 || t.y > 1.0) return 1.0;
  return 1.0 - texture(uShadow, t).r * uShM.w;
}
vec3 lit(vec3 alb, vec3 n, float sh){
  float d = max(dot(n, uSunDir), 0.0);
  vec3 amb = mix(uAmbGnd, uAmbSky, clamp(n.y * 0.5 + 0.5, 0.0, 1.0));
  return alb * (amb + uSunCol * d * sh);
}
vec3 fogC(vec3 rel){
  vec3 d = normalize(rel);
  float g = pow(max(dot(d, uSunDir), 0.0), 6.0);
  return uFogCol + uSunCol * g * uFog.w;
}
float fogF(vec3 rel){
  float dist = length(rel);
  float dens = uFog.x, mk = uFog.y;
  if (uWx2.x > 0.001){
    vec2 w = rel.xz + uCamMod + uWx2.yz;
    float b = sn(w * 0.0625) * 0.65 + sn(w * 0.125 + 37.0) * 0.35;
    float m = mix(1.0, 0.25 + 1.75 * smoothstep(0.3, 0.72, b), uWx2.x * smoothstep(6.0, 28.0, dist));
    dens *= m; mk *= mix(1.0, m, 0.8);
  }
  float f = 1.0 - exp(-dist * dens);
  float wy = rel.y + uCamY;
  float mist = mk * clamp(exp(-(wy + 2.0) * 0.22), 0.0, 1.0) * (1.0 - exp(-dist * 0.03));
  f = clamp(f + mist, 0.0, 1.0);
  return max(f, smoothstep(uFog.z * 0.72, uFog.z, dist));
}
vec3 fogit(vec3 c, vec3 rel){
  float d2 = dot(rel, rel);
  float invD = inversesqrt(max(d2, 1e-8));
  float dist = d2 * invD;
  vec3 dir = rel * invD;
  float g = pow(max(dot(dir, uSunDir), 0.0), 6.0);
  vec3 fc = uFogCol + uSunCol * g * uFog.w;
  float dens = uFog.x, mk = uFog.y;
  if (uWx2.x > 0.001){
    vec2 w = rel.xz + uCamMod + uWx2.yz;
    float b = sn(w * 0.0625) * 0.65 + sn(w * 0.125 + 37.0) * 0.35;
    float m = mix(1.0, 0.25 + 1.75 * smoothstep(0.3, 0.72, b), uWx2.x * smoothstep(6.0, 28.0, dist));
    dens *= m; mk *= mix(1.0, m, 0.8);
  }
  float f = 1.0 - exp(-dist * dens);
  float wy = rel.y + uCamY;
  float mist = mk * clamp(exp(-(wy + 2.0) * 0.22), 0.0, 1.0) * (1.0 - exp(-dist * 0.03));
  f = clamp(f + mist, 0.0, 1.0);
  f = max(f, smoothstep(uFog.z * 0.72, uFog.z, dist));
  return mix(c, fc, f);
}
float kickRing(float d){
  float t = uBeatT.x;
  if (t < 0.0 || t > 2.6) return 0.0;
  float x = (d - (2.0 + t * 20.0)) / 2.6;
  return exp(-x * x) * uBeatT.w * exp(-t * 1.1);
}
float gustAt(vec2 relxz){
  float t = uBeatT.y;
  if (t < 0.0 || t > 4.0) return 0.0;
  float s = dot(relxz, uGust.xy);
  float x = (s - (-30.0 + t * 24.0)) / 6.0;
  return exp(-x * x) * uGust.z * exp(-t * 0.5);
}
float waveIn(float d){
  float t = uWave.x;
  if (t < 0.0) return 0.0;
  float r = t * 11.0;
  return (1.0 - smoothstep(r - 3.0, r + 3.0, d)) * clamp((24.0 - t) / 11.0, 0.0, 1.0);
}
float waveRing(float d){
  float t = uWave.x;
  if (t < 0.0) return 0.0;
  float x = (d - t * 11.0) / 3.0;
  return exp(-x * x) * clamp((16.0 - t) / 4.0, 0.0, 1.0);
}
vec2 cells(vec2 p){
  vec2 ip = floor(p); vec2 fp = p - ip;
  float d1_sq = 9.0, d2_sq = 9.0;
  for (int j = -1; j <= 1; j++) for (int i = -1; i <= 1; i++){
    vec2 g = vec2(float(i), float(j));
    vec2 o = vec2(h2(ip + g), h2(ip + g + vec2(37.0, 11.0)));
    vec2 diff = g + o - fp;
    float d_sq = dot(diff, diff);
    if (d_sq < d1_sq){ d2_sq = d1_sq; d1_sq = d_sq; } else if (d_sq < d2_sq){ d2_sq = d_sq; }
  }
  return vec2(sqrt(d1_sq), sqrt(d2_sq));
}
float windWave(vec2 w){
  vec2 dir = vec2(0.844, 0.537);
  float t = uWindT;
  float a = dot(w, dir) * 0.12 - t * 1.4 + (sn(w * 0.0625 + vec2(t * 0.02, 0.0)) - 0.5) * 7.0;
  float s = 0.5 + 0.5 * sin(a);
  float b = sn(w * 0.0625 - dir * t * 0.9);
  return clamp(s * s * s * (0.3 + 1.4 * b) * (0.6 + 0.4 * uGust.w), 0.0, 1.0);
}
vec2 grassLeanW(vec2 w, vec2 rx, float dist, out float wv){
  float t = uTime;
  float wn = sin(w.x * 0.21 + w.y * 0.13 + t * 1.6) + 0.6 * sin(w.x * 0.07 - w.y * 0.19 + t * 0.9);
  vec2 dir = vec2(0.844, 0.537);
  wv = windWave(w);
  vec2 lean = dir * (0.1 + 0.06 * wn) * (0.6 + 0.4 * uGust.w);
  lean += dir * wv * 0.3;
  lean += uGust.xy * gustAt(rx) * 0.22;
  lean += (rx / max(dist, 0.5)) * kickRing(dist) * 0.12;
  float L = length(lean);
  if (L > 0.8) lean *= 0.8 / L;
  return lean;
}
vec2 grassLean(vec2 w, vec2 rx, float dist){
  float wv;
  return grassLeanW(w, rx, dist, wv);
}
vec4 outc(vec3 c, float e){
  c = max(c, vec3(0.0));
  c = c / (1.0 + 0.22 * c) * 1.12;
  return vec4(pow(max(c, vec3(1e-6)), vec3(1.0 / 2.2)), clamp(e, 0.0, 1.0));
}
