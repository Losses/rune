#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;
#ifndef NS_WALL_SIGN_ALPHA
layout(location = 1) out vec4 fragDepth;
#endif

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
uniform sampler2D uState;
uniform sampler2D uGlyphs;
uniform sampler2D uGlyphsA;
#include "../state_helpers.glsl"
#include "rast_common.glsl"
#include "glyphs.glsl"

in vec3 vWorldPos;
flat in vec4 vInfo0;
flat in vec4 vInfo1;
flat in vec4 vInfo2;

void main() {
  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  vec3 dn = rel / max(dist, 1e-5);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;
  float aa = dist * pix / max(abs(dn.x), 0.08);

  float s = vInfo0.x;
  float y = vWorldPos.y;
  vec2 span = vInfo2.xy;
  float width = span.y * UNIT;
  float ub = vWorldPos.z - span.x * UNIT;
  float ab = (s > 0.0) ? (width - ub) : ub;
  vec2 bid = vec2(span.x, s);
  float stDistrict = uHead[3].w;
  float stDark = uHead[3].y;

#ifdef NS_WALL_SIGN_ALPHA
  // Circle / diamond vBigBox (bigShape == 1.0 or 2.0), alpha-blended onto wall.
  float bxX = vInfo1.w;
  float bxY = vInfo1.y;
  vec2 bxZW = vInfo2.zw;
  float bigShape = nsBigShape(bid);
  vec2 q = vec2(ab - bxX, bxY - y) - 0.5 * bxZW;
  float r = 0.5 * bxZW.x;
  float bigSd = (bigShape < 1.5) ? (length(q) - r) : ((abs(q.x) + abs(q.y) - r) * 0.7071);
  float bigCover = smoothstep(aa, -aa, bigSd);
  float ringMask = smoothstep(0.022 + aa, 0.0, abs(bigSd + 0.1));
  float edgeDark = smoothstep(-0.05 - aa, -0.05, bigSd);
  float linset = ((bigShape < 1.5) ? 0.15 : 0.25) * bxZW.x;

  vec3 signCol = nsLettered(
    bid,
    nsNeon(nsH21(bid + 4.7), stDistrict),
    nsBigWord(bid, false),
    nsFaceOf(bid),
    true,
    ab - bxX,
    bxY - y,
    bxZW.x,
    bxZW.y,
    floor(nsH21(bid + 3.6) * 4.0),
    0.0,
    linset,
    aa
  );
  float lglow = nsGlowNow() * (0.8 + 0.35 * nsH21(bid + 2.8)) * nsFlicker(bid);
  signCol *= lglow;
  if (ringMask > 0.0) {
    signCol = mix(signCol, vec3(1.6, 1.55, 1.45) * lglow, ringMask);
  }
  if (edgeDark > 0.0) {
    signCol = mix(signCol, vec3(0.035), edgeDark);
  }
  signCol = mix(signCol * 0.03 + vec3(0.01), signCol, nsSignLit(bid, stDark));
  vec3 col = nsFogged(signCol, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = vec4(rvEncodeHdr(col + keepUniforms).rgb, bigCover);
#else
  float signKind = vInfo1.z;
  vec3 col;
  if (signKind < 0.5) {
    // nsPanel floor strip (kind >= 0.6)
    float n = vInfo1.w;
    float fl = vInfo2.z;
    float u = vWorldPos.z - n * UNIT;
    float fy = (y - 3.1) / STOREY - fl;
    vec2 fid = vec2(n * 7.0 + fl, s * 13.0 + 1.0);
    float along = (s > 0.0) ? (UNIT - u) : u;
    col = nsPanel(fid, along - 0.25, (0.88 - fy) * STOREY, UNIT - 0.5, 0.76 * STOREY, aa, stDistrict, stDark);
    float corner = 0.7 + 0.3 * smoothstep(0.0, 0.4, min(ub, width - ub));
    float under = 0.6 + 0.4 * smoothstep(3.1, 3.7, y);
    col *= (0.3 + 0.7 * rv_band(ub, 0.08, width - 0.08, aa)) * corner * under;
  } else {
    bool isStack = signKind < 1.5;
    vec2 lid;
    float lword;
    float lfr;
    float lx;
    float ly;
    float lw;
    float lh;
    float edgeDark = 0.0;
    if (isStack) {
      float stZ = vInfo1.x;
      float stW = vInfo1.y;
      float sh = stW - stZ;
      float count = max(floor(sh / 1.7), 1.0);
      float seg = sh / count;
      float k = min(floor((stW - y) / seg), count - 1.0);
      float v = (stW - y) - k * seg;
      lid = vec2(span.x * 5.0 + k, s * 3.0 + 41.0);
      lword = (nsH21(lid + 9.9) < 0.3) ? nsBigWord(lid, nsH21(lid + 9.7) < 0.4) : nsWordFor(lid, 4.0);
      lfr = (nsH21(lid + 13.1) < 0.15) ? 2.0 : 1.0;
      lx = ab - vInfo1.w;
      ly = v - 0.05;
      lw = vInfo2.z;
      lh = seg - 0.1;
      edgeDark = 1.0 - rv_band(v, 0.05, seg - 0.05, aa);
    } else {
      // Boxed vBigBox (bigShape == 0.0 or 3.0)
      float bigShape = nsBigShape(bid);
      lid = bid;
      lword = nsBigWord(bid, bigShape > 2.5);
      lfr = (nsH21(bid + 13.1) < 0.3) ? 2.0 : 1.0;
      lx = ab - vInfo1.w;
      ly = vInfo1.y - y;
      lw = vInfo2.z;
      lh = vInfo2.w;
    }
    vec3 signCol = nsLettered(
      lid,
      nsNeon(nsH21(lid + 4.7), stDistrict),
      lword,
      nsFaceOf(lid),
      true,
      lx,
      ly,
      lw,
      lh,
      floor(nsH21(lid + 3.6) * 4.0),
      lfr,
      0.0,
      aa
    );
    float lglow = nsGlowNow() * ((isStack ? 0.75 : 0.8) + (isStack ? 0.4 : 0.35) * nsH21(lid + 2.8)) * nsFlicker(lid);
    signCol *= lglow;
    signCol = mix(signCol * 0.03 + vec3(0.01), signCol, nsSignLit(lid, stDark));
    col = isStack ? mix(signCol, vec3(0.03), edgeDark) : signCol;
  }

  col = nsFogged(col, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
  fragDepth = vec4(nsEncodeLogDepth(dist), 0.0, 0.0, 1.0);
#endif
}
