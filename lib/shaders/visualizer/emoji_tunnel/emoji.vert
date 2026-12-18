#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) in vec2 aPos;
layout(location = 1) in vec4 aInstPos;
layout(location = 2) in vec4 aInstRx;
layout(location = 3) in vec4 aInstRy;
layout(location = 4) in vec4 aInstRz;

uniform vec2 uSize;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

// Must match visualizer-gl scenes/emoji_tunnel.rs HERO_FLAG and EMOJI_ATLAS_MAX_LOD.
const float ET_HERO_FLAG = 2.0;
const float ET_MAX_LOD = 3.0;

out vec2 vQ;          // print-space card coordinate in [-1, 1]^2 (x mirrored on the back side)
flat out vec4 vTexA;  // (cell origin / 8, lod, inset)
flat out vec4 vTexB;  // (dof tap lod, dof tap inset, dof radius (0 = in focus), sharpen slope)
flat out vec4 vShade; // (to-core direction in print space, rim gain, albedo gain)
flat out vec4 vTheme; // (rim theme rgb, bounce gain)
flat out vec4 vMisc;  // (fade, dome gain, back-side flip (+1 / -1), 0)

float etInset(float lod) {
  // Half a texel of the coarser mip level that trilinear filtering reads, in cell uv
  // (256 px cells: exp2(L) / 512).
  return max(0.002, exp2(ceil(lod)) / 512.0);
}

void main() {
  float sz = max(aInstPos.w, 1e-4);
  vec3 worldPos = aInstPos.xyz + (aInstRx.xyz * aPos.x + aInstRy.xyz * aPos.y) * sz;
  gl_Position = etProjectWorld(worldPos);

  bool isHero = aInstRy.w >= 1.5;
  float pop = clamp(aInstRy.w - (isHero ? ET_HERO_FLAG : 0.0), 0.0, 1.0);
  float zc = aInstRx.w;
  vec3 toCard = aInstPos.xyz - CAM_POS;
  float dist = length(toCard);
  // Seen from behind (the ray runs against rz): read the print mirrored so it never shows
  // reversed. The card is a plane, so this is exact per instance.
  float flip = (dot(toCard, aInstRz.xyz) < 0.0) ? -1.0 : 1.0;
  vQ = vec2(aPos.x * flip, aPos.y);

  float pixel = 1.0 / (ET_FOCAL * max(uSize.y, 1.0));
  // A tilted card is foreshortened: more texels fall under one pixel, so widen the footprint.
  float cosView = abs(dot(toCard / max(dist, 1e-4), aInstRz.xyz));
  float foot = clamp(zc * pixel / (sz * max(cosView, 0.25)), 0.0, 0.25);
  float texPerPx = foot * 128.0;
  float lod = clamp(log2(max(texPerPx, 1.0)), 0.0, ET_MAX_LOD);

  float heroZc = ET_FOCUS_ZC;
  float nearCoc = (1.0 - smoothstep(2.0, 5.4, zc)) * 0.048;
  float blur = isHero ? 0.0
    : ((heroZc > 0.0) ? max(nearCoc, smoothstep(heroZc + 1.5, heroZc + 22.0, zc) * 0.052)
                      : max(nearCoc, smoothstep(26.0, 68.0, zc) * 0.044));
  float dofR = (blur >= 0.004) ? min(blur, 0.068) : 0.0;
  float tapLod = clamp(log2(max(max(foot, 0.5 * dofR) * 128.0, 1.0)), 0.0, ET_MAX_LOD);
  // Magnified edges stay crisp: slope > 1 only below 0.75 texels a pixel, so a = 0 is never lifted.
  float sharpK = (texPerPx < 0.75) ? min(2.5, 0.75 / max(texPerPx, 1e-4)) : 1.0;

  float kf = floor(aInstRz.w + 0.5);
  vec2 cell = vec2(mod(kf, 8.0), floor(kf / 8.0));
  vTexA = vec4(cell * 0.125, lod, etInset(lod));
  vTexB = vec4(tapLod, etInset(tapLod), dofR, sharpK);

  vec3 toCoreW = normalize(vec3(-aInstPos.x, -aInstPos.y, 24.0));
  vec2 toCoreL = normalize(vec2(dot(toCoreW, aInstRx.xyz), dot(toCoreW, aInstRy.xyz)) + vec2(1e-5, 0.0));
  float rimFade = 1.0 - smoothstep(6.0, 12.0, texPerPx);
  float rimK = rimFade * (0.75 / (1.0 + 0.12 * length(aInstPos.xy)) + 0.90 * pop);
  vShade = vec4(toCoreL * vec2(flip, 1.0), rimK, 0.86 + 0.16 * pop);
  vec3 rimTheme = mix(vec3(0.52, 0.84, 1.0), mix(vec3(0.70, 0.92, 1.0), stRamp(2) * 1.35, 0.65), ET_COLOUR);
  vTheme = vec4(rimTheme, 0.03 + 0.06 * ET_COLOUR);

  float nearFade = isHero ? 1.0 : smoothstep(1.2, 2.2, zc);
  float farFade = 1.0 - smoothstep(55.0, 95.0, dist);
  float graze = smoothstep(0.05, 0.20, cosView);
  vMisc = vec4(nearFade * farFade * graze, 0.05 + 0.08 * pop, flip, 0.0);
}
