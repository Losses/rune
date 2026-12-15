#include "prelude.glsl"

// Geometry-only ray-march pass for CRT Wall.
// Encodes the hit plan indices and hit face into an RGBA8 visibility buffer:
//   R = row / 255.0   (0..63)
//   G = col_j / 255.0 (0..4)
//   B = set_j / 255.0 (0..6)
//   A = face / 255.0  (0 = miss, 1 = back wall z=0, 2 = -Z, 3 = +Z,
//                      4 = -X, 5 = +X, 6 = -Y, 7 = +Y)

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

uniform sampler2D uState;
#include "state_helpers.glsl"

#define CW_GEOM_PASS 1
#include "crt_wall_common.glsl"

#ifndef CW_MAX_STEPS
#define CW_MAX_STEPS 24
#endif

vec4 boxHitInv(vec3 ro, vec3 rd, vec3 invRd, vec3 c, vec3 s) {
  vec3 n = invRd * (ro - c);
  vec3 k = abs(invRd) * s;
  vec3 t1 = -n - k;
  vec3 t2 = -n + k;
  float nearT = max(max(t1.x, t1.y), t1.z);
  float farT = min(min(t2.x, t2.y), t2.z);
  if (nearT > farT || farT < 0.0) {
    return vec4(1e9, 0.0, 0.0, -1.0);
  }
  vec3 nrm = -sign(rd) * step(t1.yzx, t1.xyz) * step(t1.zxy, t1.xyz);
  return vec4(max(nearT, 0.0), nrm);
}

int encodeBoxFace(vec3 nrm) {
  if (abs(nrm.z) > 0.5) {
    return (nrm.z < 0.0) ? 2 : 3;
  }
  if (abs(nrm.x) > 0.5) {
    return (nrm.x < 0.0) ? 4 : 5;
  }
  return (nrm.y < 0.0) ? 6 : 7;
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uvInit = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uvInit.x - 0.5, 0.5 - uvInit.y) * vec2(uSize.x * invSize.y, 1.0);
  vec3 rd = cwCameraRay(pxP);

  int steps = int(floor(mix(12.0, 24.0, rvReadCore(24.0)) + 0.5));
  vec3 o = uHead[0].xyz;
  vec3 d = cwSafeDir(rd);
  vec3 invD = 1.0 / d;
  float ta = (-DEEPEST - o.z) * invD.z;
  float tb = -o.z * invD.z;
  float t = max(min(ta, tb), 0.0);
  float tEnd = max(ta, tb);

  int outRow = 0;
  int outCol = 0;
  int outSet = 0;
  int outFace = 0;

  if (tEnd > 0.0) {
    float gaps = rvReadParam(15.0);
    bool hitSet = false;
    for (int k = 0; k < CW_MAX_STEPS; k++) {
      if (k >= steps || t >= tEnd) {
        break;
      }
      vec2 pxy = o.xy + d.xy * (t + 1e-4);
      float b = floor(pxy.x / BAY);
      float lift = bayLift(b);
      float kb = floor((pxy.y - lift) / BLOCK);
      int row;
      Bay bay = plannedBay(b, kb, lift, row);
      Column col = columnIn(bay, b, kb, pxy.x, row);
      float sy0 = col.y0;
      float sy1 = col.y0 + BLOCK;
      if (row >= 0) {
        Pile pile = plannedPile(row, col);
        vec3 centre;
        vec3 halfSz;
        int setJ;
        if (setBoxAt(col, pile, pxy.y, gaps, centre, halfSz, sy0, sy1, setJ)) {
          vec4 h = boxHitInv(o, d, invD, centre, halfSz);
          if (h.x < 1e8) {
            outRow = row;
            outCol = col.j;
            outSet = setJ;
            outFace = encodeBoxFace(h.yzw);
            hitSet = true;
            break;
          }
        }
      }
      float tx = ((d.x > 0.0 ? col.x1 : col.x0) - o.x) * invD.x;
      float ty = ((d.y > 0.0 ? sy1 : sy0) - o.y) * invD.y;
      t = max(min(tx, ty), t + 1e-4);
    }
    if (!hitSet && d.z > 0.0 && t >= tEnd) {
      outFace = 1;
    }
  }

  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = vec4(
    float(outRow) / 255.0 + keepUniforms,
    float(outCol) / 255.0,
    float(outSet) / 255.0,
    float(outFace) / 255.0
  );
}
