// Shared metallic leaf / glossy lacquer shading for Emoji Tunnel solids (badge, flake).

vec3 envMap(vec3 r) {
  float ahead = max(r.z, 0.0);
  float ahead2 = ahead * ahead;
  float ahead4 = ahead2 * ahead2;
  vec3 e = mix(stCol(17), stCol(18), smoothstep(-0.6, 0.8, r.y));
  e += stCol(19) * ((ahead4 * ahead4 * ahead2) * 4.0 + ahead2 * 0.25);
  e += stCol(20) * smoothstep(0.3, 1.0, -r.z) * smoothstep(-0.4, 0.6, r.y) * 0.35;
  float a = dot(r, vec3(0.64, -0.36, 0.68));
  float b = dot(r, vec3(-0.5, -0.66, 0.56));
  e += stCol(21) * exp(-a * a / 0.012) * smoothstep(-0.2, 0.3, r.y) * 3.0;
  e += stCol(22) * exp(-b * b / 0.008) * smoothstep(0.4, -0.3, r.x) * 2.0;
  return e;
}

float fresnel(float cosv, float f0) {
  float u = 1.0 - sat(cosv);
  float u2 = u * u;
  return f0 + (1.0 - f0) * (u2 * u2 * u);
}

vec3 shadeMaterial(vec3 col, vec3 n, vec3 d, float leaf) {
  vec3 refl = reflect(d, n);
  vec3 env = envMap(refl);
  float keyRefl = max(dot(refl, normalize(KEY)), 0.0);
  float kr2 = keyRefl * keyRefl;
  float kr4 = kr2 * kr2;
  float kr12 = kr4 * kr4 * kr4;
  if (leaf > 0.5) {
    return col * env * 0.9 + col * kr12 * 1.2 + col * 0.3;
  }
  float kr24 = kr12 * kr12;
  float kr48 = kr24 * kr24;
  float kr96 = kr48 * kr48;
  float kr192 = kr96 * kr96;
  float kr300 = (kr192 * kr96) * kr12;
  float cosv = max(dot(n, -d), 0.0);
  float lit = 0.35 + 0.65 * max(dot(n, normalize(KEY)), 0.0);
  return col * lit + env * fresnel(cosv, 0.045) + stCol(23) * kr300 * 1.5;
}
