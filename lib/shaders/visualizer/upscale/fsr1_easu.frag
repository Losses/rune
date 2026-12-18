#version 300 es
// AMD FidelityFX Super Resolution 1.0 - EASU (Edge-Adaptive Spatial Upsampling)
// Mobile-optimized GLSL ES 3.00 shader for Rune visualizer-gl (ES 3.00 / 3.10 / Core 3.30).
//
// Reference: https://raw.githubusercontent.com/losses/aliceRun/HEAD/src/utils/shaders/easuPassFragment.glsl
// Conventions:
// - English only, zero CJK characters.
// - No dynamic vec4 indexing, no struct ternaries (ANGLE FXC safe).
// - highp coordinates/uniforms, mediump FP16 color/direction/weight math.
// - Strict NaN guards on all divisions and inversesqrt calls.
// - Optional #define FSR_USE_GATHER selects textureGather (ES 3.10+ / GL 4.0+);
//   default path uses integer texelFetch (ES 3.00 / Core 3.30).

precision highp float;
precision highp int;
precision highp sampler2D;

// Force integer texelFetch path: on Mali-G52 (Panfrost Mesa 22.3.6) it is
// bit-exact (0/255 diff) and faster than textureGather (51 vs 53 clauses,
// 285 vs 292 quadwords, 31.46 vs 32.28 ms at 512x384 -> 1024x768).
#define FSR_NO_GATHER 1

// Auto-enable textureGather on ES 3.10+ / GL 4.00+ unless FSR_NO_GATHER is set.
#if !defined(FSR_NO_GATHER) && !defined(FSR_USE_GATHER)
  #if defined(GL_ES) && (__VERSION__ >= 310)
    #define FSR_USE_GATHER 1
  #elif !defined(GL_ES) && (__VERSION__ >= 400)
    #define FSR_USE_GATHER 1
  #endif
#endif

layout(location = 0) out vec4 fragColor;

// CPU-precomputed EASU constants (see FsrEasuCon documentation in Rust integration notes):
// uCon0: xy = inputViewport / outputSize, zw = 0.5 * inputViewport / outputSize - 0.5
// uCon1: xy = 1.0 / inputSize, zw = vec2(1.0, -1.0) / inputSize
// uCon2: xy = vec2(-1.0, 2.0) / inputSize, zw = vec2(1.0, 2.0) / inputSize
// uCon3: xy = vec2(0.0, 4.0) / inputSize, zw = inputSize - 1.0 (max valid texel coord)
uniform highp vec4 uCon0;
uniform highp vec4 uCon1;
uniform highp vec4 uCon2;
uniform highp vec4 uCon3;
uniform highp float uFlipYHeight;
uniform highp sampler2D uSource;

// Fast approximate luma * 2 (2 FMA/MAD instructions).
// Constant scale factor cancels out in FsrEasuSetF differences and ratios.
mediump float fsrLuma2(mediump vec3 c) {
  return 0.5 * (c.r + c.b) + c.g;
}

// Accumulate directional gradient and edge length for one 3x3 cross neighborhood.
void fsrEasuSet(
    inout mediump vec2 dir,
    inout mediump float len,
    mediump float w,
    mediump float lA,
    mediump float lB,
    mediump float lC,
    mediump float lD,
    mediump float lE
) {
  mediump float lenX = max(abs(lD - lC), abs(lC - lB));
  mediump float dirX = lD - lB;
  dir.x += dirX * w;
  lenX = clamp(abs(dirX) / max(lenX, 1e-4), 0.0, 1.0);
  lenX *= lenX;
  len += lenX * w;

  mediump float lenY = max(abs(lE - lC), abs(lC - lA));
  mediump float dirY = lE - lA;
  dir.y += dirY * w;
  lenY = clamp(abs(dirY) / max(lenY, 1e-4), 0.0, 1.0);
  lenY *= lenY;
  len += lenY * w;
}

// Evaluate one anisotropic clamped Lanczos2 approximation tap.
// dirX and dirY are pre-scaled by len2.x and len2.y once per pixel.
void fsrEasuTap(
    inout mediump vec3 aC,
    inout mediump float aW,
    mediump vec2 off,
    mediump vec2 dirX,
    mediump vec2 dirY,
    mediump float lob,
    mediump float clp,
    mediump vec3 c
) {
  mediump vec2 v = vec2(dot(off, dirX), dot(off, dirY));
  mediump float d2 = min(dot(v, v), clp);
  mediump float wB = 0.4 * d2 - 1.0;
  mediump float wA = lob * d2 - 1.0;
  wB *= wB;
  wA *= wA;
  wB = 1.5625 * wB - 0.5625;
  mediump float w = wB * wA;
  aC += c * w;
  aW += w;
}

void main() {
  highp vec2 frag = vec2(
      gl_FragCoord.x,
      (uFlipYHeight > 0.5) ? (uFlipYHeight - gl_FragCoord.y) : gl_FragCoord.y
  );
  // Output integer pixel position matching AMD FsrEasuCon (con0.zw = 0.5 * scale - 0.5).
  highp vec2 ip = floor(frag);

  // Input pixel coordinate and integer/fractional split.
  highp vec2 pp = ip * uCon0.xy + uCon0.zw;
  highp vec2 fp = floor(pp);
  mediump vec2 sub = vec2(pp - fp);

  // 12-tap kernel layout:
  //      b c
  //    e f g h
  //    i j k l
  //      n o
  mediump vec3 bC, cC, eC, fC, gC, hC, iC, jC, kC, lC, nC, oC;

#ifdef FSR_USE_GATHER
  // ES 3.10+ / GL 4.0+ textureGather path using precomputed uCon1/uCon2/uCon3.xy.
  // Unpack each quad immediately into mediump vec3 to minimize live VGPRs.
  highp vec2 p0 = fp * uCon1.xy + uCon1.zw;
  highp vec2 p1 = p0 + uCon2.xy;
  highp vec2 p2 = p0 + uCon2.zw;
  highp vec2 p3 = p0 + uCon3.xy;

  {
    mediump vec4 gR = textureGather(uSource, p0, 0);
    mediump vec4 gG = textureGather(uSource, p0, 1);
    mediump vec4 gB = textureGather(uSource, p0, 2);
    bC = vec3(gR.x, gG.x, gB.x);
    cC = vec3(gR.y, gG.y, gB.y);
  }
  {
    mediump vec4 gR = textureGather(uSource, p1, 0);
    mediump vec4 gG = textureGather(uSource, p1, 1);
    mediump vec4 gB = textureGather(uSource, p1, 2);
    iC = vec3(gR.x, gG.x, gB.x);
    jC = vec3(gR.y, gG.y, gB.y);
    fC = vec3(gR.z, gG.z, gB.z);
    eC = vec3(gR.w, gG.w, gB.w);
  }
  {
    mediump vec4 gR = textureGather(uSource, p2, 0);
    mediump vec4 gG = textureGather(uSource, p2, 1);
    mediump vec4 gB = textureGather(uSource, p2, 2);
    kC = vec3(gR.x, gG.x, gB.x);
    lC = vec3(gR.y, gG.y, gB.y);
    hC = vec3(gR.z, gG.z, gB.z);
    gC = vec3(gR.w, gG.w, gB.w);
  }
  {
    mediump vec4 gR = textureGather(uSource, p3, 0);
    mediump vec4 gG = textureGather(uSource, p3, 1);
    mediump vec4 gB = textureGather(uSource, p3, 2);
    oC = vec3(gR.z, gG.z, gB.z);
    nC = vec3(gR.w, gG.w, gB.w);
  }
#else
  // Default ES 3.00 / Core 3.30 integer texelFetch path (zero UV math or filter unit overhead).
  ivec2 fpI = ivec2(fp);
  ivec2 maxCoord = ivec2(uCon3.zw);

  bC = texelFetch(uSource, clamp(fpI + ivec2( 0, -1), ivec2(0), maxCoord), 0).rgb;
  cC = texelFetch(uSource, clamp(fpI + ivec2( 1, -1), ivec2(0), maxCoord), 0).rgb;
  eC = texelFetch(uSource, clamp(fpI + ivec2(-1,  0), ivec2(0), maxCoord), 0).rgb;
  fC = texelFetch(uSource, clamp(fpI + ivec2( 0,  0), ivec2(0), maxCoord), 0).rgb;
  gC = texelFetch(uSource, clamp(fpI + ivec2( 1,  0), ivec2(0), maxCoord), 0).rgb;
  hC = texelFetch(uSource, clamp(fpI + ivec2( 2,  0), ivec2(0), maxCoord), 0).rgb;
  iC = texelFetch(uSource, clamp(fpI + ivec2(-1,  1), ivec2(0), maxCoord), 0).rgb;
  jC = texelFetch(uSource, clamp(fpI + ivec2( 0,  1), ivec2(0), maxCoord), 0).rgb;
  kC = texelFetch(uSource, clamp(fpI + ivec2( 1,  1), ivec2(0), maxCoord), 0).rgb;
  lC = texelFetch(uSource, clamp(fpI + ivec2( 2,  1), ivec2(0), maxCoord), 0).rgb;
  nC = texelFetch(uSource, clamp(fpI + ivec2( 0,  2), ivec2(0), maxCoord), 0).rgb;
  oC = texelFetch(uSource, clamp(fpI + ivec2( 1,  2), ivec2(0), maxCoord), 0).rgb;
#endif

  // Accumulate direction and edge length weighted by bilinear subpixel position.
  mediump vec2 dir = vec2(0.0);
  mediump float len = 0.0;
  mediump float oneMinusX = 1.0 - sub.x;
  mediump float oneMinusY = 1.0 - sub.y;

  mediump float fL = fsrLuma2(fC);
  mediump float gL = fsrLuma2(gC);
  mediump float jL = fsrLuma2(jC);
  mediump float kL = fsrLuma2(kC);

  fsrEasuSet(dir, len, oneMinusX * oneMinusY, fsrLuma2(bC), fsrLuma2(eC), fL, gL, jL);
  fsrEasuSet(dir, len, sub.x * oneMinusY,     fsrLuma2(cC), fL, gL, fsrLuma2(hC), kL);
  fsrEasuSet(dir, len, oneMinusX * sub.y,     fL, fsrLuma2(iC), jL, kL, fsrLuma2(nC));
  fsrEasuSet(dir, len, sub.x * sub.y,         gL, jL, kL, fsrLuma2(lC), fsrLuma2(oC));

  // Branchless normalization with NaN-safe inversesqrt and zero-direction cleanup.
  highp float dirR = float(dir.x) * float(dir.x) + float(dir.y) * float(dir.y);
  bool zro = dirR < (1.0 / 32768.0);
  highp float invDirR = inversesqrt(max(dirR, 1e-5));
  invDirR = zro ? 1.0 : invDirR;
  dir.x = zro ? 1.0 : dir.x;
  dir.y = zro ? 0.0 : dir.y;
  dir *= vec2(invDirR);

  // Shape edge length from [0, 2] to [0, 1] squared.
  len = len * 0.5;
  len *= len;

  // Stretch kernel: 1.0 on cardinal axes, sqrt(2.0) on diagonals.
  mediump float maxDir = max(max(abs(dir.x), abs(dir.y)), 1e-4);
  mediump float stretch = dot(dir, dir) / maxDir;

  // Anisotropic kernel scale factors.
  mediump vec2 len2 = vec2(1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len);

  // Pre-multiply rotated basis vectors by len2 once per pixel (saves 24 muls across 12 taps).
  mediump vec2 dirX = dir * len2.x;
  mediump vec2 dirY = vec2(-dir.y, dir.x) * len2.y;

  // Negative lobe strength and distance^2 window clip (reciprocal computed once).
  mediump float lob = 0.5 - 0.29 * len;
  mediump float clp = 1.0 / max(lob, 1e-4);

  // Deringing bounds from the 4 nearest taps (f, g, j, k).
  mediump vec3 min4 = min(min(fC, gC), min(jC, kC));
  mediump vec3 max4 = max(max(fC, gC), max(jC, kC));

  // Precompute shifted tap coordinate axes to avoid repeated subtractions.
  mediump vec4 px = vec4(-1.0, 0.0, 1.0, 2.0) - sub.x;
  mediump vec4 py = vec4(-1.0, 0.0, 1.0, 2.0) - sub.y;

  mediump vec3 aC = vec3(0.0);
  mediump float aW = 0.0;
  fsrEasuTap(aC, aW, vec2(px.y, py.x), dirX, dirY, lob, clp, bC);
  fsrEasuTap(aC, aW, vec2(px.z, py.x), dirX, dirY, lob, clp, cC);
  fsrEasuTap(aC, aW, vec2(px.x, py.z), dirX, dirY, lob, clp, iC);
  fsrEasuTap(aC, aW, vec2(px.y, py.z), dirX, dirY, lob, clp, jC);
  fsrEasuTap(aC, aW, vec2(px.y, py.y), dirX, dirY, lob, clp, fC);
  fsrEasuTap(aC, aW, vec2(px.x, py.y), dirX, dirY, lob, clp, eC);
  fsrEasuTap(aC, aW, vec2(px.z, py.z), dirX, dirY, lob, clp, kC);
  fsrEasuTap(aC, aW, vec2(px.w, py.z), dirX, dirY, lob, clp, lC);
  fsrEasuTap(aC, aW, vec2(px.w, py.y), dirX, dirY, lob, clp, hC);
  fsrEasuTap(aC, aW, vec2(px.z, py.y), dirX, dirY, lob, clp, gC);
  fsrEasuTap(aC, aW, vec2(px.z, py.w), dirX, dirY, lob, clp, oC);
  fsrEasuTap(aC, aW, vec2(px.y, py.w), dirX, dirY, lob, clp, nC);

  // NaN-safe normalize and dering clamp.
  mediump vec3 pix = clamp(aC / max(aW, 1e-4), min4, max4);
  fragColor = vec4(pix, 1.0);
}
