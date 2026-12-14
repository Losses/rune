// Bellamy's shapes and paints: the signed distances and the flat motion-graphics
// fills of the scene's style (no outlines; a dissolve grain at the rims). The stage
// (bellamy_body.glsl) and the sheep (bellamy_sheep.glsl) share them. The canvas
// measures distances in the original's pixels.

// The grain of the style: a hash of a cell of the canvas.
float bHash(vec2 p) {
  p = fract(p * vec2(234.34, 435.345));
  p += dot(p, p + 34.23);
  return fract(p.x * p.y);
}

float bFill(float d, float aa) {
  return 1.0 - smoothstep(-aa, aa, d);
}

float bCircle(vec2 p, float r) {
  return length(p) - r;
}

// An ellipse's distance. Dividing it by its gradient keeps its edge as sharp all
// round.
float bEllipse(vec2 p, vec2 r) {
  vec2 rs = max(r, vec2(0.05));
  vec2 q = p / rs;
  float lq2 = dot(q, q);
  if (lq2 < 1e-8) return -min(rs.x, rs.y);
  float lq = sqrt(lq2);
  vec2 grad = q / (rs * lq);
  return (lq - 1.0) * inversesqrt(max(dot(grad, grad), 0.0025));
}

float bBox(vec2 p, vec2 b) {
  vec2 d = abs(p) - b;
  return length(max(d, 0.0)) + min(max(d.x, d.y), 0.0);
}

float bRoundBox(vec2 p, vec2 b, float r) {
  vec2 q = abs(p) - b + r;
  return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

float bSegment(vec2 p, vec2 a, vec2 b, float r) {
  vec2 pa = p - a;
  vec2 ba = b - a;
  float h = clamp(dot(pa, ba) / max(dot(ba, ba), 0.0001), 0.0, 1.0);
  return length(pa - ba * h) - r;
}

float bTriangle(vec2 p, vec2 p0, vec2 p1, vec2 p2) {
  vec2 e0 = p1 - p0;
  vec2 e1 = p2 - p1;
  vec2 e2 = p0 - p2;
  vec2 v0 = p - p0;
  vec2 v1 = p - p1;
  vec2 v2 = p - p2;
  vec2 pq0 = v0 - e0 * clamp(dot(v0, e0) / dot(e0, e0), 0.0, 1.0);
  vec2 pq1 = v1 - e1 * clamp(dot(v1, e1) / dot(e1, e1), 0.0, 1.0);
  vec2 pq2 = v2 - e2 * clamp(dot(v2, e2) / dot(e2, e2), 0.0, 1.0);
  float s = sign(e0.x * e2.y - e0.y * e2.x);
  vec2 d = min(min(vec2(dot(pq0, pq0), s * (v0.x * e0.y - v0.y * e0.x)),
                   vec2(dot(pq1, pq1), s * (v1.x * e1.y - v1.y * e1.x))),
               vec2(dot(pq2, pq2), s * (v2.x * e2.y - v2.y * e2.x)));
  return -sqrt(d.x) * sign(d.y);
}

// An ellipse that the original turns by a phase. `sp` and `cp` are the sine and
// cosine of the angle (the original's 512ths of a turn); the caller works them
// out where the angle is a constant.
float bPhaseEll(vec2 p, float rx, float ry, float sp, float cp) {
  float u = p.x / max(rx, 0.1);
  float v = p.y / max(ry, 0.1);
  float k = u * u + v * v - 2.0 * sp * u * v;
  if (k <= 0.00001) return -min(rx, ry);
  float sk = sqrt(k);
  float f = sk - abs(cp);
  vec2 grad = vec2((u - sp * v) / max(rx, 0.1), (v - sp * u) / max(ry, 0.1)) / sk;
  return f / max(length(grad), 0.05);
}

float bPhaseEll512(vec2 p, float rx, float ry, float ang512) {
  float phi = ang512 * (TAU / 512.0);
  return bPhaseEll(p, rx, ry, sin(phi), cos(phi));
}

// Turns `p` about `pivot` by the angle whose cosine and sine are `cs`.
vec2 bTurn(vec2 p, vec2 pivot, vec2 cs) {
  vec2 d = p - pivot;
  return vec2(d.x * cs.x + d.y * cs.y, -d.x * cs.y + d.y * cs.x) + pivot;
}

// A flat fill whose rim the style's grain dissolves into a shade. `grain` is the
// style's grain at the pixel and is 0 or 1. Every fill reads the same grain, so
// `bGrain` works it out once.
vec3 bPaint(vec3 bg, float d, vec3 fill, float aa, float grain) {
  if (d >= aa) return bg;
  float rim = smoothstep(-4.8, 0.2, d);
  vec3 f = mix(fill, fill * 0.83, rim * grain * 0.72);
  return mix(bg, f, bFill(d, aa));
}

float bGrain(vec2 p) {
  return step(0.40, bHash(floor(p * 2.3)));
}

vec3 bSolid(vec3 bg, float d, vec3 col, float aa) {
  if (d >= aa) return bg;
  return mix(bg, col, bFill(d, aa));
}

// The style's ink: the dark of the sheep's head, its legs and every small mark.
const vec3 B_INK = vec3(59.0, 48.0, 71.0) / 255.0;
