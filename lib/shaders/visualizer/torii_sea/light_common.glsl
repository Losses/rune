// Lightweight shared lighting, camera view ray, hash, and paper shading helpers
// for Torii Sea fragment passes (without sea facets, gate layouts, or shadow tracing).

const vec3 LANTERN = vec3(1.0, 0.52, 0.2);

#define LIGHT_SUN        (uHead[55].xyz)
#define LIGHT_CLOUDS     (uHead[55].w)
#define LIGHT_SUN_COLOUR (uHead[56].xyz)
#define LIGHT_NIGHT      (uHead[56].w)
#define LIGHT_ZENITH     (uHead[57].xyz)
#define LIGHT_DISC       (uHead[57].w)
#define LIGHT_HORIZON    (uHead[58].xyz)
#define LIGHT_AMBIENT    (uHead[59].xyz)
#define LIGHT_SKY_SUN    (uHead[60].xyz)
#define LIGHT_SKY_COLOUR (uHead[61].xyz)

float tsHash(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

float tsBand(int i) {
  if (i == 1) return rvReadInput(22.0);
  if (i == 2) return rvReadInput(23.0);
  return rvReadInput(21.0);
}

vec3 spiritColour() {
  return uHead[62].xyz;
}

float lanternGlow(float i) {
  int bi = int(mod(floor(abs(i) + 0.5), 3.0));
  float b = clamp(tsBand(bi) / 1.5, 0.0, 1.0);
  float lanterns = rvReadParam(3.0);
  float energy = rvReadInput(25.0);
  return lanterns * mix(1.0, 1.6, LIGHT_NIGHT) * mix(0.3, 1.8, energy) * (0.6 + 0.8 * b);
}

vec3 tsViewDir(vec2 pxP) {
  vec3 fwd = normalize(uHead[1].xyz);
  vec3 right = normalize(cross(vec3(0.0, 1.0, 0.0), fwd));
  vec3 up = cross(fwd, right);
  vec2 p2 = rv_rotate(pxP, uHead[0].w) * max(uHead[1].w, 0.05) * 0.8;
  return normalize(fwd + right * p2.x + up * p2.y);
}

vec3 paperLit(vec3 n0, vec3 d, vec3 glow) {
  vec3 n = (dot(n0, d) > 0.0) ? -n0 : n0;
  vec3 paper = vec3(0.93, 0.9, 0.84);
  float sun = max(dot(n, LIGHT_SUN), 0.0) + 0.3 * max(dot(-n, LIGHT_SUN), 0.0);
  vec3 c = paper * (LIGHT_SUN_COLOUR * sun * 0.8 + LIGHT_AMBIENT * (0.55 + 0.45 * n.y)) + glow;
  float sp = max(dot(reflect(d, n), LIGHT_SUN), 0.0);
  float sp2 = sp * sp;
  float sp3 = sp2 * sp;
  float sp6 = sp3 * sp3;
  float sp12 = sp6 * sp6;
  float sp24 = sp12 * sp12;
  c += LIGHT_SUN_COLOUR * sp24 * 0.25;
  return c;
}
