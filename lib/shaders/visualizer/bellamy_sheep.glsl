// Bellamy's sheep: its shadow, legs, wool, head, and the marks of its face and
// outfit. The CPU lays out the pose and the shapes
// (visualizer/src/scene/builtin_states/bellamy.rs). This file reads only the
// sheep's own blocks of `uHead`, so a pass that draws the sheep alone can include
// it with bellamy_shapes.glsl and bellamy_blocks.glsl.

// The puffs of wool lie on an ellipse of 30 by 15 about the body; each is at most
// 7 by 5, so a puff further than this from a pixel cannot reach it.
const float B_PUFF_REACH = 8.5;
// The most marks a sheep has (`MARKS` in bellamy.rs).
const int B_MARKS = 16;

vec3 bUnpackColour(float c) {
  return vec3(floor(c / 65536.0), mod(floor(c / 256.0), 256.0), mod(c, 256.0)) / 255.0;
}

// One mark's distance: `m0` is (a, b), `m1` is (r, cut, code, colour) and `kind`
// the code's kind (see `Mark` in bellamy.rs).
float bMark(vec2 P, vec4 m0, vec4 m1, float kind) {
  if (kind < 1.5) return bCircle(P - m0.xy, m1.x);
  if (kind < 2.5) return bSegment(P, m0.xy, m0.zw, m1.x);
  if (kind < 3.5) return bRoundBox(P - m0.xy, m0.zw, m1.x);
  if (kind < 5.5) {
    float d = bEllipse(P - m0.xy, m0.zw);
    return max(d, kind < 4.5 ? P.y - m1.y : m1.y - P.y);
  }
  vec2 dir = m0.zw - m0.xy;
  vec2 n = normalize(vec2(-dir.y, dir.x)) * m1.x;
  return bTriangle(P, m0.xy, m0.zw + n, m0.zw - n);
}

// The covered paints accumulate the coverage of every fill as premultiplied
// alpha, so a pass that draws the sheep alone on a transparent background (the
// agent window) knows how much of the pixel the sheep covers.
vec3 bSolidC(vec3 bg, float d, vec3 col, float aa, inout float cover) {
  float f = bFill(d, aa);
  cover = f + cover * (1.0 - f);
  return bSolid(bg, d, col, aa);
}

vec3 bPaintC(vec3 bg, float d, vec3 col, float aa, float grain, inout float cover) {
  float f = bFill(d, aa);
  cover = f + cover * (1.0 - f);
  return bPaint(bg, d, col, aa, grain);
}

vec3 bSheepCovered(vec3 col, vec2 P, float aa, float grain, vec3 shadowCol, out float cover);

vec3 bSheep(vec3 col, vec2 P, float aa, float grain, vec3 shadowCol) {
  float cover = 0.0;
  return bSheepCovered(col, P, aa, grain, shadowCol, cover);
}

vec3 bSheepCovered(vec3 col, vec2 P, float aa, float grain, vec3 shadowCol, out float cover) {
  cover = 0.0;
  vec4 body = uHead[BLK_SHEEP];
  float x = body.x;
  float y = body.y;
  float headX = x - 35.0 + body.z;
  float headY = y + body.w;
  // The sheep's box: the body reaches 46 to the right and its shadow lies 35 below
  // the ground, while the head (with ears and hats) can orbit the body during
  // HeadCircle (hx up to 70, hy in [-17, 17]) or reach out during Point.
  float loX = min(x - 68.0, headX - 33.0);
  float hiX = max(x + 46.0, headX + 33.0);
  float loY = min(min(y, 0.0) - 44.0, headY - 36.0);
  float hiY = max(max(y, 0.0) + 44.0, headY + 24.0);
  if (P.x < loX || P.x > hiX || P.y < loY || P.y > hiY) {
    return col;
  }

  // The shadow on the grass shrinks as the sheep leaves the ground.
  float shScale = clamp(1.0 + y * 0.02, 0.55, 1.15);
  float dShadow = bEllipse(P - vec2(x - 4.0, 35.5), vec2(25.0, 3.6) * shScale);
  if (dShadow < 1.0) {
    float g = step(0.38, bHash(floor(P * 2.0)));
    float fShadow = (1.0 - smoothstep(-2.5, 1.0, dShadow)) * g * 0.52;
    col = mix(col, shadowCol, fShadow);
    cover = fShadow + cover * (1.0 - fShadow);
  }

  // The legs: hip, knee, foot. The punk and the cowboy wear boots of their colour
  // with a spur.
  vec4 feet = uHead[BLK_FEET];
  float topY = y + 15.0;
  vec4 face = uHead[BLK_FACE];
  vec3 boot = bUnpackColour(face.z);
  bool spurs = face.w > 0.5;
  for (int leg = 0; leg < 4; leg++) {
    vec4 l = uHead[BLK_LEGS + leg];
    float footY = leg == 0 ? feet.x : (leg == 1 ? feet.y : (leg == 2 ? feet.z : feet.w));
    vec2 knee = vec2(l.y + 0.5, l.z);
    vec2 foot = vec2(l.w + 0.5, footY);
    col = bSolidC(col, bSegment(P, vec2(l.x + 0.5, topY), knee, 0.78), B_INK, aa, cover);
    col = bSolidC(col, bSegment(P, knee, foot, 0.78), boot, aa, cover);
    if (spurs) {
      col = bSolidC(col, bSegment(P, knee + vec2(0.0, 4.0), vec2(foot.x - 4.0, foot.y), 0.78), boot, aa, cover);
    }
  }

  // The wool: a shade on the belly dissolves into the colour. Each puff gets a
  // shaded lower rim, and then the body covers their inner halves.
  vec3 woolCol = bUnpackColour(uHead[BLK_CLOCK].y);
  float cr = smoothstep(2.0, 12.5, (P.x - x) * 0.20 + (P.y - y));
  float gw = step(1.0 - cr * 0.85, bHash(floor(P * 2.2)));
  vec3 shadedWool = mix(woolCol, woolCol * vec3(0.93, 0.80, 0.68), gw * 0.78);
  if (abs(P.x - x) < 30.0 + B_PUFF_REACH && abs(P.y - y) < 15.0 + B_PUFF_REACH) {
    float pg = step(0.38, bHash(floor(P * 2.5)));
    for (int i = 0; i < 21; i++) {
      vec4 puff = uHead[BLK_WOOL + i];
      vec2 d = P - puff.xy;
      if (abs(d.x) < puff.z + 1.5 && abs(d.y) < puff.w + 1.5) {
        float dPuff = bEllipse(d, puff.zw);
        float pRim = smoothstep(-3.0, 0.0, dPuff) * smoothstep(-1.0, 3.0, d.x * 0.3 + d.y);
        vec3 pCol = mix(shadedWool, shadedWool * vec3(0.91, 0.77, 0.65), pRim * pg * 0.65);
        float fPuff = bFill(dPuff, aa);
        col = mix(col, pCol, fPuff);
        cover = fPuff + cover * (1.0 - fPuff);
      }
    }
    col = bSolidC(col, bEllipse(P - vec2(x, y), vec2(29.4, 14.4)), shadedWool, aa, cover);
  }

  if (P.x > headX - 30.0 && P.x < headX + 30.0 && P.y > headY - 22.0 && P.y < headY + 22.0) {
    // The tongue lies under the head and never shows together with the grin.
    // It turns by 40/512 of a turn.
    if (face.x > 0.5 && face.y < 0.5) {
      col = bSolidC(col, bPhaseEll(P - vec2(headX, headY + 10.0), 8.0, 10.0, 0.47139674, 0.88192126), vec3(1.0, 0.53, 0.53), aa, cover);
    }

    // The head turns by -20/512 of a turn and its ears by 100/512. The ears also
    // turn up about their roots.
    vec4 ears = uHead[BLK_EARS];
    float dHead = bPhaseEll(P - vec2(headX, headY), 14.0, 16.0, -0.24298018, 0.97003125);
    vec2 pEarR = bTurn(P, vec2(headX + 10.5, headY - 9.0), ears.xy);
    float dEarR = bPhaseEll(pEarR - vec2(headX + 15.8, headY - 3.5), 8.0, 10.0, 0.94154407, 0.33688985);
    vec2 pEarL = bTurn(P, vec2(headX - 3.5, headY - 11.2), ears.zw);
    float dEarL = bPhaseEll(pEarL - vec2(headX - 9.5, headY - 9.0), 12.0, 5.0, -0.94154407, 0.33688985);
    float dHeadAll = min(dHead, min(dEarR, dEarL));
    if (dHeadAll < aa) {
      float fHead = bFill(dHeadAll, aa);
      col = mix(col, B_INK, fHead);
      cover = fHead + cover * (1.0 - fHead);
      // A warm light along the head's upper left rim.
      float hRim = smoothstep(-4.8, 0.0, dHeadAll) * smoothstep(2.0, -6.0, (P.x - headX) * 0.5 + (P.y - headY));
      float g = step(1.0 - hRim * 0.85, bHash(floor(P * 2.4)));
      col = mix(col, vec3(0.46, 0.39, 0.52), g * bFill(dHeadAll, aa) * 0.75);
    }
  }

  // The marks: eyes or glasses, the crest, the earring, the hat, bow or badge. A
  // mark joins the shape so far (start, union, cut, within). Where a mark says so,
  // the shape is drawn in a flat colour or with the grain.
  vec4 box = uHead[BLK_MARKS_BOX];
  if (P.x > box.x && P.x < box.z && P.y > box.y && P.y < box.w) {
    float shape = 1e5;
    for (int i = 0; i < B_MARKS; i++) {
      vec4 m1 = uHead[BLK_MARKS + 2 * i + 1];
      float code = m1.z;
      if (code > 0.5) {
        vec4 m0 = uHead[BLK_MARKS + 2 * i];
        float kind = mod(code, 8.0);
        float join = mod(floor(code / 8.0), 4.0);
        float paint = floor(code / 32.0);
        float d = bMark(P, m0, m1, kind);
        shape = join < 0.5 ? d : (join < 1.5 ? min(shape, d) : (join < 2.5 ? max(shape, -d) : max(shape, d)));
        if (paint > 0.5) {
          vec3 c = bUnpackColour(m1.w);
          col = paint > 1.5 ? bPaintC(col, shape, c, aa, grain, cover) : bSolidC(col, shape, c, aa, cover);
          shape = 1e5;
        }
      }
    }
  }

  // The grin: a crescent of teeth.
  if (face.y > 0.5) {
    vec2 qG = P - vec2(headX - 1.8, headY + 5.8);
    if (abs(qG.x) < 9.0 && abs(qG.y) < 8.0) {
      float yTopLip = -1.8 + 1.65 * (1.0 - clamp((qG.x * qG.x) / 48.0, 0.0, 1.0));
      float dGrin = max(bEllipse(qG, vec2(7.6, 6.5)), -(qG.y - yTopLip));
      col = bSolidC(col, dGrin, vec3(1.0, 1.0, 0.98), aa, cover);
      if (dGrin < -0.35) {
        float yPart = 3.1 - 0.095 * (qG.x * qG.x);
        float dPart = max(abs(qG.y - yPart) - 0.46, abs(qG.x) - 5.8);
        float dVert = max(min(abs(qG.x), abs(abs(qG.x) - 3.3)) - 0.36, max(0.4 - qG.y, qG.y - 5.6));
        col = bSolidC(col, min(dPart, dVert), B_INK, aa, cover);
      }
    }
  }
  return col;
}
