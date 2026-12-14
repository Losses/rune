#include "prelude.glsl"

// Bellamy draws a dancing sheep on a hill, the stage around it and a sky that
// follows the time of day in a flat motion-graphics style. Everything moves on
// the CPU (visualizer/src/scene/builtin_states/bellamy.rs), and this pass only
// draws. It draws each object only where the object is on and inside its own box,
// and it reads the objects from the blocks of `uHead` (bellamy_blocks.glsl). The
// picture is final sRGB (the scene bypasses tone mapping and bloom).

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

#define RV_NO_STATE 1
#include "state_helpers.glsl"

#include "bellamy_blocks.glsl"
#include "bellamy_shapes.glsl"
#include "bellamy_sheep.glsl"

const vec3 SKY_TOP = vec3(0.99, 0.88, 0.75);
const vec3 SKY_BOT = vec3(0.99, 0.94, 0.85);
const vec3 GRASS_TOP = vec3(0.95, 0.62, 0.36);
const vec3 GRASS_BOT = vec3(0.89, 0.47, 0.31);
const vec3 WOOL_WHITE = vec3(1.0, 250.0 / 255.0, 235.0 / 255.0);
const vec3 BALL_LIGHT = vec3(-0.45112924, -0.55138018, 0.70175659);

// Input indices (scene.toml).
const float IN_ENERGY = 1.0;
const float IN_TREBLE = 6.0;

// A cloud: a flat-bottomed base and three puffs.
float bCloud(vec2 p) {
  float dBase = bRoundBox(p - vec2(2.0, 2.8), vec2(18.5, 4.2), 4.0);
  float d1 = bCircle(p - vec2(-8.5, 1.2), 6.2);
  float d2 = bCircle(p - vec2(0.5, -1.8), 8.2);
  float d3 = bCircle(p - vec2(9.8, 0.4), 6.6);
  return min(min(dBase, d1), min(d2, d3));
}

// The airship's fin: one convex trapezoid whose slope meets the hull's.
float bTrapezoid(vec2 p, float hx, float hyLeft, float hyRight) {
  float dx = 2.0 * hx;
  float dy = hyRight - hyLeft;
  vec2 n = vec2(-dy, dx) / max(length(vec2(dx, dy)), 0.001);
  float hyMid = 0.5 * (hyLeft + hyRight);
  float dSlope = (abs(p.y) - hyMid) * n.y + p.x * n.x;
  float dX = abs(p.x) - hx;
  vec2 q = max(vec2(dX, dSlope), 0.0);
  return length(q) + min(max(dX, dSlope), 0.0);
}

vec3 bBallColour(float sec) {
  if (sec > 4.5) return vec3(0.52, 0.30, 0.82);
  if (sec > 3.5) return vec3(0.24, 0.48, 0.94);
  if (sec > 2.5) return vec3(0.18, 0.80, 0.90);
  if (sec > 1.5) return vec3(0.22, 0.80, 0.40);
  if (sec > 0.5) return vec3(0.99, 0.82, 0.18);
  return vec3(0.96, 0.28, 0.22);
}

void main() {
  // The standard uniforms stay in the layout though this pass reads few.
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  vec4 canvas = uHead[BLK_CANVAS];
  float W = canvas.x;
  float H = canvas.y;
  float night = canvas.z;
  float dusk = canvas.w;
  float tick = uHead[BLK_CLOCK].x;
  vec2 P = (FlutterFragCoord().xy / uSize - 0.5) * vec2(W, H);
  float aa = H / max(uSize.y, 1.0);
  float halfH = 0.5 * H;
  float leftE = -0.5 * W;
  float rightE = 0.5 * W;
  float grain = bGrain(P);
  // The original measured quarters, sixths and eighths of the canvas in whole
  // pixels.
  float hPx = floor(H + 0.5);
  float q3 = floor(hPx / 8.0) - halfH;

  // ---- Sky and ground ----
  vec3 skyTop = mix(SKY_TOP, vec3(0.11, 0.13, 0.26), night);
  vec3 skyBot = mix(SKY_BOT, vec3(0.18, 0.21, 0.38), night);
  skyBot = mix(skyBot, vec3(0.96, 0.58, 0.42), dusk * 0.65);
  vec3 grassTop = mix(GRASS_TOP, GRASS_TOP * 0.48 + vec3(0.0, 0.08, 0.08), night);
  vec3 grassBot = mix(GRASS_BOT, GRASS_BOT * 0.42 + vec3(0.0, 0.05, 0.06), night);
  float gy = clamp(P.y / halfH, 0.0, 1.0);

  vec3 col;
  if (P.y < 0.0) {
    col = mix(skyTop, skyBot, clamp((P.y + halfH) / halfH, 0.0, 1.0));
    if (night > 0.02) {
      for (int i = 0; i < 16; i++) {
        vec4 star = uHead[BLK_STARS + i];
        vec2 d = P - star.xy;
        if (star.z > 0.5 && abs(d.x) < 1.5 && abs(d.y) < 1.5) {
          float breath = 0.94 + 0.06 * sin(tick * 0.008 + star.w);
          col = mix(col, vec3(1.0, 0.98, 0.88), bFill(bCircle(d, 0.92 * breath), aa) * night);
        }
      }
    }
  } else {
    col = mix(grassTop, grassBot, gy);
    float g = step(0.45, bHash(floor(P * 1.8)));
    col = mix(col, grassBot * 0.92, gy * g * 0.25);
  }
  // The far hill and the near one: the grain lights their tops.
  if (P.y > -10.0) {
    float yBack = -4.2 - 3.2 * sin(P.x * 0.020 + 0.8) - 1.6 * cos(P.x * 0.042);
    float dBack = yBack - P.y;
    float g = step(0.42, bHash(floor(P * 2.0)));
    if (dBack < aa) {
      vec3 backCol = mix(vec3(0.97, 0.72, 0.48), vec3(0.28, 0.24, 0.38), night);
      vec3 bShade = mix(backCol, backCol * 1.10, smoothstep(-5.5, 0.0, dBack) * g * 0.65);
      col = mix(col, bShade, bFill(dBack, aa));
    }
    float yFront = 1.8 * sin(P.x * 0.017 - 0.4) + 1.0 * sin(P.x * 0.048);
    float dFront = yFront - P.y;
    if (dFront < aa) {
      vec3 frontCol = mix(grassTop, grassBot, gy);
      frontCol = mix(frontCol, grassTop * 1.12, smoothstep(-5.5, 0.0, dFront) * g * 0.65);
      col = mix(col, frontCol, bFill(dFront, aa));
    }
  }

  // ---- The walk's spot on the grass ----
  vec4 walk = uHead[BLK_WALK];
  float spotMask = 0.0;
  if (walk.x > 0.5) {
    vec2 r = vec2(walk.x, max(walk.x / 3.0, 1.0));
    vec2 d = P - vec2(0.0, 30.0);
    if (abs(d.x) < r.x + 1.0 && abs(d.y) < r.y + 1.0) {
      spotMask = 1.0 - smoothstep(-aa * 1.5, aa * 1.5, bEllipse(d, r));
      col = mix(col, mix(col, vec3(0.95, 1.0, 0.72), 0.46), spotMask);
    }
  }

  // ---- The floor lights under the mirror ball (each block holds two) ----
  float lights = uHead[BLK_LIGHTS].x;
  if (lights > 0.001 && P.y > -2.0) {
    for (int i = 0; i < 20; i++) {
      vec4 l = uHead[BLK_LIGHT_SPOTS + i / 2];
      vec2 d = P - (i - 2 * (i / 2) == 0 ? l.xy : l.zw);
      if (abs(d.x) < 7.0 && abs(d.y) < 5.0) {
        float hue = mod(float(i / 2) + (i - 2 * (i / 2) == 0 ? 0.0 : 3.0), 7.0);
        vec3 c = 0.55 + 0.45 * cos(hue * 0.95 + vec3(0.0, 2.1, 4.2));
        col = mix(col, mix(col, c, 0.68), bFill(bEllipse(d, vec2(6.0, 3.8)), aa) * lights);
      }
    }
  }

  // ---- The moon and the satellite ----
  vec4 moonSat = uHead[BLK_MOON_SAT];
  if (moonSat.x > 0.5) {
    vec2 d = P - vec2(rightE - 40.0, moonSat.y);
    if (abs(d.x) < 17.0 && abs(d.y) < 17.0) {
      float dCrescent = max(bCircle(d, 15.0), -bCircle(d - vec2(-8.0, -3.0), 12.0));
      col = bPaint(col, dCrescent, vec3(1.0, 0.92, 0.35), aa, grain);
    }
  }
  vec4 satMet = uHead[BLK_SAT_METEOR];
  if (moonSat.z > 0.5) {
    vec2 q = P - vec2(moonSat.w, satMet.x);
    if (abs(q.x) < 14.0 && abs(q.y) < 14.0) {
      float c45 = 0.70710678;
      float u = (q.x - q.y) * c45;
      float v = (q.x + q.y) * c45;
      float dStrut = min(bSegment(q, vec2(-6.0, 6.0), vec2(6.0, -6.0), 0.65),
                         bSegment(q, vec2(0.0), vec2(5.2, 5.2), 0.70));
      col = bSolid(col, dStrut, B_INK, aa);
      float dPanels = min(bRoundBox(vec2(u - 7.2, v), vec2(3.4, 2.1), 0.4),
                          bRoundBox(vec2(u + 7.2, v), vec2(3.4, 2.1), 0.4));
      col = bPaint(col, dPanels, vec3(0.28, 0.54, 0.78), aa, grain);
      col = bPaint(col, bCircle(q, 3.6), vec3(0.82, 0.85, 0.90), aa, grain);
      vec3 beacon = mix(vec3(0.55, 0.12, 0.12), vec3(1.0, 0.22, 0.16), clamp(satMet.y * 1.4, 0.25, 1.0));
      col = bSolid(col, bCircle(q - vec2(5.5, 5.5), 1.65), beacon, aa);
    }
  }

  // ---- A meteor ----
  if (satMet.z > 0.5 && P.y < 0.0) {
    vec4 m = uHead[BLK_METEOR];
    col = bSolid(col, bSegment(P, m.xy, m.zw, 0.9), vec3(1.0, 0.98, 0.75), aa);
    col = bSolid(col, bCircle(P - m.zw, 1.8), vec3(1.0, 0.95, 0.4), aa);
  }

  // ---- Clouds with warm or dusky bellies ----
  vec3 cloudBase = mix(vec3(1.0, 0.995, 0.98), vec3(0.42, 0.45, 0.56), night);
  vec3 cloudUnder = mix(vec3(0.96, 0.82, 0.68), vec3(0.30, 0.28, 0.42), night);
  for (int i = 0; i < 3; i++) {
    vec4 c = uHead[BLK_CLOUDS + i];
    vec2 cP = P - c.yz;
    if (c.x > 0.5 && abs(cP.x) < 28.0 && abs(cP.y) < 16.0) {
      float d = bCloud(cP);
      if (d < aa) {
        float belly = smoothstep(1.0, 5.5, cP.y);
        float g = step(1.0 - belly * 0.85, bHash(floor(P * 2.2)));
        col = mix(col, mix(cloudBase, cloudUnder, g * 0.82), bFill(d, aa));
      }
    }
  }

  // ---- The airship and its equaliser ----
  vec4 ship = uHead[BLK_AIRSHIP];
  if (ship.x > 0.5) {
    float cx = ship.y;
    float y0 = ship.z;
    if (P.x > cx - 6.0 && P.x < cx + 32.0 && P.y > y0 - 11.0 && P.y < y0 + 15.0) {
      float dFin = bTrapezoid(P - vec2(cx + 0.5, y0), 4.5, 4.4, 6.8);
      float dGon = bRoundBox(P - vec2(cx + 15.0, y0 + 9.2), vec2(3.8, 2.4), 0.8);
      col = bPaint(col, min(dFin, dGon), vec3(0.92, 0.34, 0.20), aa, grain);
      float dHull = bEllipse(P - vec2(cx + 15.0, y0), vec2(15.5, 9.2));
      col = bPaint(col, dHull, P.y > y0 + 2.5 ? vec3(0.84, 0.88, 0.92) : vec3(0.97, 0.97, 0.95), aa, grain);
      vec2 eqC = vec2(cx + 15.5, y0);
      if (abs(P.x - eqC.x) < 7.0 && abs(P.y - eqC.y) < 6.0) {
        col = bSolid(col, bRoundBox(P - eqC, vec2(5.8, 4.6), 1.0), vec3(0.11, 0.12, 0.14), aa);
        // Find the bar and the segment this pixel is in. The bars start at x + 12.2
        // and stand 2.2 apart; the segments start at y0 + 3.2 and climb 1 apart.
        float bar = floor((P.x - (cx + 12.2) + 1.1) / 2.2);
        float seg = floor((y0 + 3.2 + 0.5) - P.y);
        if (bar > -0.5 && bar < 3.5 && seg > -0.5 && seg < 6.5) {
          vec4 eq = uHead[BLK_EQ];
          float level = bar < 0.5 ? eq.x : (bar < 1.5 ? eq.y : (bar < 2.5 ? eq.z : eq.w));
          if (seg < clamp(floor(level / 16.0), 0.0, 7.0)) {
            vec3 sCol = seg < 1.5 ? vec3(0.15, 0.92, 0.35) : (seg < 4.5 ? vec3(1.0, 0.85, 0.15) : vec3(1.0, 0.25, 0.2));
            float dSeg = bBox(P - vec2(cx + 12.2 + bar * 2.2, y0 + 3.2 - seg), vec2(0.75, 0.38));
            col = bSolid(col, dSeg, sCol, aa * 0.6);
          }
        }
      }
    }
  }

  // ---- The mole's tunnel: an arch of earth stands every ten pixels ----
  vec4 tunnel = uHead[BLK_TUNNEL];
  float base = floor(hPx * 5.0 / 6.0) - halfH;
  if (tunnel.x > 0.5 && P.y > base - 14.0 && P.y < base + 6.0) {
    float lo = tunnel.y;
    float hi = tunnel.z;
    if (hi > lo + 0.5) {
      float xMin = lo - 6.0;
      float xMax = hi + 2.0;
      float dTrough = bRoundBox(P - vec2(0.5 * (xMin + xMax), base + 1.2), vec2(0.5 * max(xMax - xMin, 1.0), 1.6), 1.4);
      col = mix(col, grassBot * 0.58, bFill(dTrough, aa) * 0.42);
      float rowIdx = floor((rightE - P.x) / 10.0);
      float dUnion = 1e5;
      float nearestY = 10.0;
      for (int k = -1; k <= 1; k++) {
        float mX = rightE - (rowIdx + float(k)) * 10.0;
        if (mX > lo && mX <= hi) {
          vec2 q = P - vec2(mX - 1.0, base + 0.2);
          // -18/512 of a turn.
          float dClod = max(bPhaseEll(q, 6.5, 6.8, -0.21910124, 0.97570213), q.y - 0.5);
          dUnion = min(dUnion, dClod);
          if (dClod < 0.5) nearestY = min(nearestY, q.y);
        }
      }
      if (dUnion < aa) {
        float crest = smoothstep(0.0, -5.8, nearestY);
        vec3 baseEarth = mix(vec3(0.82, 0.42, 0.22), vec3(0.96, 0.68, 0.34), spotMask * 0.78);
        vec3 rimEarth = mix(vec3(0.95, 0.62, 0.35), vec3(1.00, 0.88, 0.58), spotMask * 0.88);
        float g = step(1.0 - crest * 0.85, bHash(floor(P * 2.3)));
        col = mix(col, mix(baseEarth, rimEarth, g * 0.85), bFill(dUnion, aa));
      }
    }
  }

  // ---- The background sheep and the microphone ----
  if (walk.z > 0.5) {
    vec4 w = uHead[BLK_WALKERS];
    for (int i = 0; i < 2; i++) {
      float cx = i == 0 ? w.x : w.z;
      float py = i == 0 ? w.y : w.w;
      float eyeDX = float(i);
      float bodyY = -py;
      if (P.x > cx - 15.0 && P.x < cx + 12.0 && P.y > bodyY - 21.0 && P.y < bodyY + 1.5) {
        float legShift = py > 0.5 ? 1.2 : 0.0;
        float dLegs = min(min(bSegment(P, vec2(cx - 4.0, bodyY - 8.0), vec2(cx - 4.5 - legShift, bodyY), 0.75),
                              bSegment(P, vec2(cx - 1.8, bodyY - 8.0), vec2(cx - 1.5 + legShift, bodyY), 0.75)),
                          min(bSegment(P, vec2(cx + 1.8, bodyY - 8.0), vec2(cx + 1.5 - legShift, bodyY), 0.75),
                              bSegment(P, vec2(cx + 4.0, bodyY - 8.0), vec2(cx + 4.5 + legShift, bodyY), 0.75)));
        col = bSolid(col, dLegs, B_INK, aa);
        vec2 bc = vec2(cx, bodyY - 10.0);
        float dWool = bEllipse(P - bc, vec2(8.0, 6.0));
        dWool = min(dWool, bCircle(P - (bc + vec2(-4.5, -3.2)), 3.5));
        dWool = min(dWool, bCircle(P - (bc + vec2(0.0, -4.2)), 3.8));
        dWool = min(dWool, bCircle(P - (bc + vec2(4.5, -3.2)), 3.5));
        dWool = min(dWool, bCircle(P - (bc + vec2(-4.5, 2.8)), 3.4));
        dWool = min(dWool, bCircle(P - (bc + vec2(0.0, 3.6)), 3.6));
        dWool = min(dWool, bCircle(P - (bc + vec2(4.5, 2.8)), 3.4));
        dWool = min(dWool, bCircle(P - (bc + vec2(8.2, -0.5)), 2.2));
        col = bPaint(col, dWool, WOOL_WHITE, aa, grain);
        vec2 hc = vec2(cx - 7.0 + eyeDX * 0.25, bodyY - 10.0);
        float earLift = clamp(py * 0.95 - eyeDX * 0.6, -1.2, 3.2);
        float dHead = min(bEllipse(P - hc, vec2(4.0, 5.0)),
                          min(bSegment(P, vec2(hc.x + 1.5, bodyY - 13.5), vec2(hc.x + 6.2, bodyY - 9.2 - earLift), 1.15),
                              bSegment(P, vec2(hc.x - 1.5, bodyY - 13.5), vec2(hc.x - 6.5, bodyY - 10.2 - earLift), 1.15)));
        col = bSolid(col, dHead, B_INK, aa);
        vec2 e1 = hc + vec2(-1.4, -1.0);
        vec2 e2 = hc + vec2(1.2, -1.0);
        col = bSolid(col, min(bCircle(P - e1, 1.05), bCircle(P - e2, 1.05)), vec3(1.0), aa);
        col = bSolid(col, min(bCircle(P - (e1 + vec2(-0.25, 0.0)), 0.5), bCircle(P - (e2 + vec2(-0.25, 0.0)), 0.5)), B_INK, aa);
      }
    }
    float micH = walk.y;
    if (micH > 0.05 && abs(P.x + 40.0) < 6.5 && P.y > 24.0 && P.y < 51.0) {
      float my = 54.5 - micH * (24.5 / 20.0);
      float dGroundClip = P.y - 50.0;
      col = bSolid(col, max(dGroundClip, bSegment(P, vec2(-40.0, my), vec2(-40.0, 50.5), 0.8)), B_INK, aa);
      // 25 degrees, clipped smoothly into the grass as it rises and sinks.
      col = bPaint(col, max(dGroundClip, bPhaseEll(P - vec2(-40.0, my), 4.8, 3.8, 0.42261826, 0.90630779)), vec3(0.62, 0.65, 0.70), aa, grain);
    }
  }

  // ---- The fence at the left ----
  if (P.x < leftE + 48.0 && P.y > -20.0 && P.y < 42.0) {
    float fx = leftE;
    float dRails = min(bSegment(P, vec2(fx + 45.0, -13.5), vec2(fx + 7.0, 16.5), 1.6),
                       bSegment(P, vec2(fx + 45.0, -7.5), vec2(fx + 7.0, 36.5), 1.6));
    col = bPaint(col, dRails, vec3(0.95, 0.93, 0.88), aa, grain);
    float dPosts = min(bRoundBox(P - vec2(fx + 40.5, -8.0), vec2(1.8, 10.0), 0.5),
                       min(bRoundBox(P - vec2(fx + 30.5, 5.0), vec2(1.9, 15.0), 0.5),
                           bRoundBox(P - vec2(fx + 16.5, 21.5), vec2(2.1, 18.5), 0.5)));
    col = bPaint(col, dPosts, vec3(0.99, 0.98, 0.95), aa, grain);
  }

  // ---- The butterfly ----
  vec4 fly = uHead[BLK_BUTTERFLY];
  if (fly.x > 0.5) {
    vec2 qB = P - fly.yz;
    if (dot(qB, qB) < 196.0) {
      float span = fly.w;
      vec4 tilt = uHead[BLK_BUTTERFLY_TILT];
      vec4 wings = uHead[BLK_BUTTERFLY_WINGS];
      vec4 hind = uHead[BLK_BUTTERFLY_HIND];
      vec2 uB = vec2(qB.x * tilt.x + qB.y * tilt.y, -qB.x * tilt.y + qB.y * tilt.x);
      float dFar = min(bPhaseEll(vec2(uB.x + 1.4, (uB.y + 3.4 * span) / span), 4.6, 3.6, tilt.z, tilt.w),
                       bPhaseEll(vec2(uB.x - 2.4, (uB.y + 2.5 * span) / span), 3.3, 2.7, wings.x, wings.y)) * span;
      col = bSolid(col, dFar, vec3(1.0, 0.62, 0.12), aa);
      float dNear = min(bPhaseEll(vec2(uB.x + 1.2, (uB.y - 3.6 * span) / span), 4.8, 3.8, wings.z, wings.w),
                        bPhaseEll(vec2(uB.x - 2.6, (uB.y - 2.6 * span) / span), 3.5, 2.9, hind.x, hind.y)) * span;
      col = bSolid(col, dNear, vec3(1.0, 0.87, 0.16), aa);
      float dSpots = min(bCircle(uB - vec2(-1.5, -3.6 * span), 1.35 * span),
                         bCircle(uB - vec2(-1.4, 3.8 * span), 1.45 * span));
      col = mix(col, vec3(0.96, 0.34, 0.18), bFill(dSpots, aa) * bFill(min(dFar, dNear) + 0.5, aa));
      float dAnt = min(min(bSegment(uB, vec2(-3.8, -0.2), vec2(-6.8, -2.5), 0.38),
                           bSegment(uB, vec2(-3.8, 0.2), vec2(-6.8, 2.5), 0.38)),
                       min(bCircle(uB - vec2(-6.8, -2.5), 0.62), bCircle(uB - vec2(-6.8, 2.5), 0.62)));
      col = bSolid(col, dAnt, B_INK, aa);
      float dBody = min(bEllipse(uB - vec2(0.3, 0.0), vec2(4.0, 0.95)), bCircle(uB - vec2(-3.8, 0.0), 1.15));
      col = bSolid(col, dBody, vec3(0.24, 0.16, 0.11), aa);
    }
  }

  // ---- The gulls ----
  for (int i = 0; i < 3; i++) {
    vec4 gull = uHead[BLK_GULLS + i];
    vec2 gp = gull.yz;
    if (gull.x > 0.5 && abs(P.x - gp.x) < 8.0 && abs(P.y - gp.y) < 6.5) {
      float cFlap = cos(gull.w * TAU);
      float down = max(cFlap, 0.0);
      float up = max(-cFlap, 0.0);
      float elbX = 2.8 - 1.1 * down * down;
      float elbY = -0.15 + 1.55 * cFlap;
      float tipX = 5.5 - 2.9 * down * down - 0.5 * up;
      float tipY = 0.2 + 3.3 * cFlap;
      vec2 elbL = gp + vec2(-elbX, elbY);
      vec2 tipL = gp + vec2(-tipX, tipY);
      vec2 elbR = gp + vec2(elbX, elbY);
      vec2 tipR = gp + vec2(tipX, tipY);
      float dGull = min(min(bSegment(P, gp, elbL, 0.82), bSegment(P, elbL, tipL, 0.70)),
                        min(bSegment(P, gp, elbR, 0.82), bSegment(P, elbR, tipR, 0.70)));
      col = bSolid(col, min(dGull, bCircle(P - gp, 1.10)), vec3(1.0), aa);
    }
  }

  // ---- The UFO and its beam ----
  vec4 ufo = uHead[BLK_UFO];
  if (ufo.x > 0.5) {
    float uy = q3;
    float bx = ufo.y + 8.0;
    vec2 apex = vec2(bx, uy + 1.5);
    if (ufo.z > 0.5 && P.y >= apex.y && P.y <= 0.0) {
      float tY = (P.y - apex.y) / max(-apex.y, 1.0);
      float dCone = abs(P.x - bx) - 16.0 * tY;
      if (dCone < aa) {
        float coneFill = bFill(dCone, aa);
        col = mix(col, vec3(0.31, 0.93, 0.0), coneFill * 0.62);
        float dx1 = mod(tick * 0.45, 32.0) - 16.0;
        float dx2 = mod(tick * 0.90 - 6.0, 32.0) - 16.0;
        float dScan = min(bSegment(P, apex, vec2(bx + dx1, 0.0), 0.62),
                          bSegment(P, apex, vec2(bx + dx2, 0.0), 0.62));
        col = mix(col, vec3(0.87, 1.0, 0.31), bFill(dScan, aa) * coneFill * 0.90);
      }
    }
    vec2 uc = apex;
    if (abs(P.x - uc.x) < 11.0 && abs(P.y - uc.y) < 8.0) {
      vec3 dome = ufo.w > 0.5 ? vec3(1.0, 0.45, 0.45) : vec3(0.65, 0.85, 0.95);
      col = bPaint(col, bCircle(P - (uc + vec2(0.0, -1.5)), 4.5), dome, aa, grain);
      col = bPaint(col, bEllipse(P - uc, vec2(9.0, 3.2)), vec3(0.82, 0.84, 0.88), aa, grain);
      vec2 lp = P - uc - vec2(0.0, 0.2);
      lp.x -= clamp(floor(lp.x / 4.2 + 0.5), -1.0, 1.0) * 4.2;
      col = bSolid(col, bCircle(lp, 1.0), vec3(1.0, 0.9, 0.2), aa);
    }
  }

  // ---- The mirror ball ----
  vec4 disco = uHead[BLK_DISCO];
  if (disco.x > 0.5) {
    float by = disco.y;
    if (disco.z > 0.5 && by - 14.0 > -halfH && abs(P.x) < 1.2) {
      col = bSolid(col, bSegment(P, vec2(0.0, -halfH), vec2(0.0, by - 14.0), 0.75), B_INK, aa);
    }
    vec2 bP = P - vec2(0.0, by);
    if (dot(bP, bP) < 289.0) {
      vec2 uv = bP / 15.0;
      float r2 = dot(uv, uv);
      vec3 ballCol = vec3(0.78, 0.82, 0.88);
      if (r2 < 1.0) {
        float energy = rvReadInput(IN_ENERGY);
        float treble = rvReadInput(IN_TREBLE);
        float z = sqrt(1.0 - r2);
        float lat = acos(clamp(uv.y, -1.0, 1.0));
        float lon = rv_atan2(uv.x, z) + tick * 0.018;
        vec2 tile = vec2(lon * 4.5, lat * 3.8);
        vec2 tileUV = fract(tile);
        float hVal = bHash(floor(tile));
        float sp1 = 0.5 + 0.5 * sin(tick * 0.075 + hVal * 18.0);
        float sp2 = sp1 * sp1;
        float sparkle = sp2 * sp2;
        vec3 tint = 0.65 + 0.35 * cos(hVal * 6.28 + tick * 0.025 + vec3(0.0, 2.1, 4.2));
        ballCol = mix(vec3(0.74, 0.78, 0.86), tint, 0.42 + 0.38 * energy);
        ballCol += vec3(0.95) * sparkle * (0.45 + 0.45 * treble);
        float grid = smoothstep(0.08, 0.16, min(tileUV.x, tileUV.y)) * smoothstep(0.08, 0.16, min(1.0 - tileUV.x, 1.0 - tileUV.y));
        ballCol = mix(vec3(0.28, 0.31, 0.38), ballCol, grid);
      }
      col = bPaint(col, bCircle(bP, 15.0), ballCol, aa, grain);
    }
  }

  // ---- The turning colour balls of six colours ----
  float ballLim = min(16.0, 14.0 + aa);
  float ballLim2 = ballLim * ballLim;
  for (int i = 0; i < 2; i++) {
    vec4 ball = uHead[BLK_BALLS + i];
    vec2 q = P - ball.yz;
    float q2 = dot(q, q);
    if (ball.x > 0.5 && q2 < ballLim2) {
      float r = sqrt(q2);
      float dBall = r - 14.0;
      if (dBall < aa) {
        float ang = rv_atan2(q.y, q.x) - ball.w * TAU;
        float sectorPos = (ang + PI) / (PI / 3.0);
        float idx = floor(sectorPos + 0.5);
        float secA = mod(idx - 1.0, 6.0);
        float secB = mod(idx, 6.0);
        float seamDist = (fract(sectorPos + 0.5) - 0.5) * max(r, 0.5) * (PI / 3.0);
        vec3 c = mix(bBallColour(secA), bBallColour(secB), smoothstep(-aa, aa, seamDist));

        vec2 uv = q / 14.0;
        float z = sqrt(max(0.0, 1.0 - dot(uv, uv)));
        float diff = dot(vec3(uv, z), BALL_LIGHT);
        float hi = smoothstep(0.55, 0.92, diff);
        float sh = smoothstep(0.25, -0.35, diff);
        c = mix(c, min(c * 1.18 + vec3(0.08), vec3(1.0)), hi * 0.65);
        c = mix(c, c * 0.78, sh * (0.45 + 0.40 * grain));
        col = bPaint(col, dBall, c, aa, grain);
        col = bSolid(col, r - 2.8, vec3(1.0, 0.99, 0.95), aa);
      }
    }
  }

  // ---- The mole's hole sits at a quarter of the width ----
  if (tunnel.w > 0.01) {
    float holeScale = clamp(tunnel.w, 0.0, 1.0);
    float tx = floor(floor(W + 0.5) / 4.0) - 0.5 * W;
    vec2 holeC = vec2(tx - 7.0, base);
    if (abs(P.x - holeC.x) < 14.0 && P.y > base - 30.0 && P.y < base + 7.0) {
      col = bPaint(col, bEllipse(P - holeC, vec2(12.0, 6.0) * holeScale), vec3(0.48, 0.25, 0.04), aa, grain);
      vec4 mole = uHead[BLK_MOLE];
      float pop = mole.y;
      if (mole.x > 0.5 && pop > 0.01) {
        float torsoY = (base - 11.0) + (1.0 - pop) * 18.0;
        float hy = torsoY + (pop > 0.85 ? mole.z : 0.0);
        // Below the hole's front lip the grass hides it.
        float relX = clamp((P.x - holeC.x) / max(11.5 * holeScale, 0.5), -1.0, 1.0);
        float dClip = P.y - (base + 4.2 * holeScale * sqrt(max(0.0, 1.0 - relX * relX)));
        vec3 orange = vec3(0.93, 0.47, 0.05);
        col = bPaint(col, max(dClip, bRoundBox(P - vec2(tx - 7.0, torsoY + 7.5), vec2(7.5), 2.0)), orange, aa, grain);
        float dEars = min(bCircle(P - vec2(tx - 11.0, hy - 5.0), 4.0), bCircle(P - vec2(tx - 3.0, hy - 5.0), 4.0));
        col = bPaint(col, max(dClip, dEars), orange * 0.90, aa, grain);
        col = bPaint(col, max(dClip, bCircle(P - vec2(tx - 7.0, hy), 8.0)), orange, aa, grain);
        // Its nose and its eyes. The eyes are open or shut.
        vec2 eye = vec2(abs(P.x - (tx - 7.0)), P.y);
        float dEyes = mole.w > 0.5
          ? bSegment(eye, vec2(0.8, hy - 2.0), vec2(3.2, hy - 2.0), 0.65)
          : bCircle(eye - vec2(2.2, hy - 2.2), 1.15);
        dEyes = min(dEyes, bEllipse(P - vec2(tx - 7.0, hy), vec2(1.6, 1.15)));
        col = bSolid(col, max(dClip, dEyes), B_INK, aa);
        if (pop > 0.65) {
          vec2 paw = vec2(abs(P.x - (tx - 7.0)), P.y);
          float dPaws = bSegment(paw, vec2(5.0, base - 1.0), vec2(5.0, base + 3.0), 0.72);
          col = mix(col, B_INK, bFill(dPaws, aa) * clamp((pop - 0.65) / 0.25, 0.0, 1.0));
        }
      }
    }
  }

  // ---- The sheep ----
  col = bSheep(col, P, aa, grain, grassBot * 0.62);

  // ---- The red bird on the sheep's back ----
  vec4 bird = uHead[BLK_BIRD];
  if (bird.x > 0.5) {
    float ax = bird.y;
    float fy = bird.z;
    if (abs(P.x - ax) < 14.0 && P.y > fy + 3.5 && P.y < fy + 32.0) {
      float ay = fy + 20.0;
      float dCrest = min(bSegment(P, vec2(ax, fy + 13.0), vec2(ax, fy + 8.0), 0.7),
                         bSegment(P, vec2(ax, fy + 13.0), vec2(ax + 3.0, fy + 8.0), 0.7));
      col = bSolid(col, dCrest, vec3(0.80, 0.0, 0.0), aa);
      vec2 foot = vec2(abs(P.x - ax), P.y);
      col = bSolid(col, bSegment(foot, vec2(2.0, fy + 25.0), vec2(2.0, fy + 30.0), 0.75), B_INK, aa);
      col = bPaint(col, bCircle(P - vec2(ax, ay), 6.8), vec3(1.0, 0.25, 0.0), aa, grain);
      // Wings sit behind the head so wing roots never cover the bird's face.
      vec4 wing = uHead[BLK_BIRD_WINGS];
      float wingY = mix(ay, fy + 10.0, bird.w);
      float dWings = min(bPhaseEll(P - vec2(ax + 7.0, wingY), 4.0, 5.0, wing.x, wing.y),
                         bPhaseEll(P - vec2(ax - 7.0, wingY), 4.0, 5.0, -wing.x, wing.y));
      col = bPaint(col, dWings, vec3(1.0, 0.25, 0.0), aa, grain);
      col = bPaint(col, bCircle(P - vec2(ax, fy + 15.0), 4.0), vec3(1.0, 0.67, 0.0), aa, grain);
      vec2 bEye = vec2(abs(P.x - ax), P.y);
      col = bSolid(col, bCircle(bEye - vec2(1.35, fy + 14.0), 1.65), vec3(1.0), aa);
      col = bSolid(col, bCircle(bEye - vec2(1.25, fy + 14.1), 0.75), B_INK, aa);
    }
  }

  fragColor = vec4(sat3(col + keepUniforms), 1.0);
}
