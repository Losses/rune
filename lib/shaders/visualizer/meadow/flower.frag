#ifndef MEADOW_FLOWER_NEAR
#define MEADOW_FLOWER_NEAR 0
#endif
#ifndef MEADOW_T0
#define MEADOW_T0 0
#endif
#ifndef MEADOW_FLOWER_BAKE
#define MEADOW_FLOWER_BAKE 0
#endif
#if MEADOW_FLOWER_BAKE
out vec4 oCol;
void main(){
  oCol = vec4(0.0);
}
#else
in vec2 vUV;
in vec3 vRel;
#if MEADOW_T0
flat in vec3 vCol;
flat in float vE;
flat in int vSp;
out vec4 oCol;
void main(){
  vec3 col;
  float e = 0.0;
  if (vE < 0.0){
    col = vCol;
  } else {
    float r2 = dot(vUV, vUV);
    vec4 A = flA(vSp), B = flB(vSp);
    vec3 alb = r2 < 0.14 ? B.rgb : A.rgb * (0.86 + 0.18 * (1.0 - r2));
    col = alb * vCol + A.rgb * vE * 0.7;
    e = vE;
  }
  oCol = outc(fogit(col, vRel), e);
}
#else
in float vPart;
in vec3 vLight;
in vec3 vStem;
in float vE;
in vec3 vLd;
flat in int vSp;
flat in vec4 vBall;
flat in vec3 vToC;
out vec4 oCol;
float q3(float x){ return floor(clamp(x, 0.0, 1.2) * 3.0 + 0.5) / 3.0; }
float shade(vec3 nn){ return 0.68 + 0.42 * q3(dot(normalize(nn), normalize(vLd + vec3(0.0, 0.0, 0.25)))); }
void main(){
  vec3 col;
  float e = 0.0;
  gl_FragDepth = gl_FragCoord.z;
  if (vPart < 0.5){
    col = vStem;
#if MEADOW_FLOWER_NEAR
  } else if (vPart > 2.5){
    vec4 A = flA(vSp), B = flB(vSp);
    int pat = int(A.w + 0.5);
    float u = vUV.x, v = vUV.y;
    float wv = pat == 1 ? (v < 0.82 ? 0.9 : sqrt(max(0.0, 1.0 - (v - 0.82) / 0.18)))
             : pat == 7 ? sin(3.14159 * v) * (1.0 - 0.45 * v)
             : sin(3.14159 * pow(max(clamp(v, 0.0, 1.0), 1e-6), 0.75)) * (pat == 3 ? 1.0 - 0.25 * v * v : 1.0);
    if (abs(u) > wv || v < 0.0) discard;
    vec3 alb = A.rgb * (0.8 + 0.28 * v) * (1.0 - 0.1 * (1.0 - step(0.14, abs(u))));
    if (pat == 0) alb = mix(B.rgb, alb, smoothstep(0.08, 0.3, v));
    col = alb * vLight + A.rgb * vE * 0.7;
    e = vE;
#endif
  } else if (vPart > 1.5){
    vec2 q = vUV;
    float y = clamp(q.y, 0.0, 1.0);
    int shp = int(vLd.x + 0.5);
    float hw;
    if (shp == 1){
      hw = pow(max(sin(3.14159 * pow(max(y, 1e-6), 0.55)), 1e-6), 0.8) * (0.9 + 0.1 * step(0.5, fract(y * 14.0)));
    } else if (shp == 2){
      hw = 0.9 * min(1.0, y * 12.0) * (1.0 - smoothstep(0.82, 1.0, y));
    } else if (shp == 3){
      hw = sin(3.14159 * pow(max(y, 1e-6), 0.7)) * (1.0 - 0.2 * y);
    } else if (shp == 4){
      hw = sin(3.14159 * pow(max(y, 1e-6), 0.7)) * (0.45 + 0.55 * (1.0 - fract(y * 5.0)));
    } else {
      hw = sin(3.14159 * pow(max(y, 1e-6), 0.8)) * (1.0 - 0.4 * y);
    }
    if (q.y < 0.0 || abs(q.x) > hw) discard;
    float rib = 1.0 - step(0.1, abs(q.x));
    col = vStem * (q.x < 0.0 ? 1.1 : 0.9) * (1.0 + 0.18 * rib);
    if (shp == 2 || shp == 3) col *= vec3(0.9, 1.0, 1.04) * (0.96 + 0.06 * step(0.5, fract(q.x * 3.0 + 0.5)));
  } else {
    vec4 A = flA(vSp), B = flB(vSp);
    int pat = int(A.w + 0.5);
    vec2 q = vUV;
    float r = length(q), a = atan(q.y, q.x);
    vec3 alb = A.rgb;
    bool backH = vPart > 1.3 && (pat == 0 || pat == 1 || pat == 7);
#if MEADOW_FLOWER_NEAR
    if (backH && pat != 6){
      if (r > 1.0) discard;
      alb = vStem * (1.05 + 0.15 * step(0.5, h2(floor(q * 4.0) + 3.0))) / max(vLight, vec3(0.05));
    } else if (backH){
      float rp = 0.7 + 0.3 * pow(max(abs(cos(a * B.w * 0.5)), 1e-6), 0.7);
      if (r > rp) discard;
      alb = r < 0.34 ? vStem / max(vLight, vec3(0.05)) : A.rgb * 0.62;
    } else if (pat == 0 || pat == 1 || pat == 7){
      if (r > 1.0) discard;
      alb = B.rgb * (0.9 + 0.2 * h2(floor(q * 4.0) + float(vSp))) * shade(vec3(q * 0.9, 0.6));
    } else if (pat == 0){
#else
    if (backH){
      float rp = 0.7 + 0.3 * pow(max(abs(cos(a * B.w * 0.5)), 1e-6), 0.7);
      if (r > rp) discard;
      alb = r < 0.34 ? vStem / max(vLight, vec3(0.05)) : A.rgb * 0.62;
    } else if (pat == 0){
#endif
      float rp = 0.62 + 0.38 * pow(max(abs(cos(a * B.w * 0.5)), 1e-6), 0.7);
      if (r > rp) discard;
      float edge = pow(max(abs(sin(a * B.w * 0.5)), 1e-6), 6.0);
      alb = r < 0.3 ? B.rgb * shade(vec3(q / 0.3 * 0.9, 0.6)) : A.rgb * shade(vec3(-q * 0.45, 1.0)) * (0.85 + 0.2 * smoothstep(0.3, 0.9, r)) * (1.0 - 0.18 * edge * step(0.45, r));
    } else if (pat == 1){
      if (r > 1.0) discard;
      if (r < 0.34) alb = B.rgb * (0.85 + 0.3 * h2(floor(q * 6.0))) * shade(vec3(q / 0.34, 0.55));
      else {
        float sx = abs(fract(a * B.w / TAU + 0.5) - 0.5);
        if (sx > 0.3 - 0.12 * r) discard;
        alb = A.rgb * (0.82 + 0.22 * (1.0 - r)) * shade(vec3(-q * 0.4, 1.0)) * (1.0 - 0.15 * step(0.12, sx));
      }
    } else if (pat == 2 || pat == 6 || pat == 8){
      float R = pat == 2 ? 0.92 : pat == 6 ? 0.8 : 0.95;
      float r2 = dot(q, q) / (R * R);
      if (r2 > 1.0) discard;
      float z = sqrt(1.0 - r2);
      vec3 tc = vec3(vToC.x, 0.0, vToC.y);
      vec3 sd = vec3(-vToC.y, 0.0, vToC.x);
      vec3 nw = normalize(sd * (q.x / R) + vec3(0.0, q.y / R, 0.0) + tc * z);
      vec3 g = nw * (pat == 2 ? 5.0 : pat == 6 ? 5.5 : 6.5) + vToC.z;
      vec3 cc = floor(g), f = fract(g) - 0.5;
      float hv = h2(cc.xy + cc.z * vec2(17.0, 31.0));
      bool flo = dot(f, f) < 0.16 + 0.07 * hv;
      if (r2 > 0.78 && !flo) discard;
      float ld = dot(nw, uSunDir);
      float k;
      if (pat == 6){
        alb = flo ? A.rgb * (0.95 + 0.12 * hv) : mix(A.rgb, B.rgb, 0.5) * 0.72;
        k = 0.55 + 0.6 * q3(ld * 0.5 + 0.5);
      } else if (pat == 2){
        alb = flo ? mix(A.rgb, B.rgb, step(0.8, hv)) * (0.95 + 0.15 * hv) : A.rgb * 0.5;
        k = 0.5 + 0.62 * q3(ld * 0.5 + 0.5);
      } else {
        if (!flo && hv < 0.35 && r2 > 0.3) discard;
        alb = r2 < 0.03 ? B.rgb : flo ? A.rgb : A.rgb * 0.8;
        if (flo && hv > 0.86) alb = mix(A.rgb, B.rgb, 0.5);
        k = 0.66 + 0.46 * q3(ld * 0.5 + 0.5);
      }
      alb *= k * (0.76 + 0.24 * smoothstep(-0.7, 0.3, nw.y));
      vec4 cp = uVP * vec4(vBall.xyz + nw * R * vBall.w, 1.0);
      gl_FragDepth = clamp(cp.z / cp.w * 0.5 + 0.5, 0.0, 1.0);
    } else if (pat == 3){
      float y = q.y;
      if (y < -0.75 || y > 0.45 + 0.3 * abs(sin(q.x * 4.7))) discard;
      if (abs(q.x) > 0.62 * sqrt(clamp((y + 0.75) * 0.9, 0.0, 1.0))) discard;
      float wy = 0.62 * sqrt(clamp((y + 0.75) * 0.9, 0.0, 1.0));
      float fw = wy * 0.62;
      bool front = abs(q.x) < fw && y < 0.32 + 0.12 * cos(q.x / max(fw, 0.01) * 1.6);
      float cx = clamp(q.x / max(front ? fw : wy, 0.01), -1.0, 1.0);
      vec3 cn = vec3(cx, 0.15, sqrt(1.0 - cx * cx));
      alb = front ? A.rgb * shade(cn) * (0.92 + 0.12 * q.y) : mix(A.rgb, B.rgb, 0.25) * 0.7 * shade(cn);
    } else if (pat == 4){
      float arcY = 0.55 - 0.7 * q.x * q.x;
      bool hit = abs(q.y - arcY) < 0.08 && q.x > -0.85 && q.x < 0.75;
      alb = B.rgb;
      for (int i = 0; i < 3; i++){
        float fx = -0.5 + 0.48 * float(i);
        vec2 c = vec2(fx, 0.55 - 0.7 * fx * fx - 0.32);
        vec2 d = (q - c) / 0.24;
        if (d.y < 0.6 && dot(d, d) < 1.0 + 0.3 * step(d.y, 0.0)){ hit = true; alb = A.rgb * shade(vec3(d, sqrt(max(0.0, 1.0 - dot(d, d) * 0.7)))) * (d.y < -0.75 ? 0.8 : 1.0); }
      }
      if (!hit) discard;
    } else if (pat == 5){
      float y = q.y;
      float hw = (0.18 + 0.42 * (1.0 - (y + 1.0) * 0.5)) * B.w;
      if (y < -0.95 || y > 0.95 || abs(q.x) > hw) discard;
      float d = h2(floor(q * 6.0) + vec2(float(vSp), 7.0));
      if (d < 0.2) discard;
      float cx = clamp(q.x / max(hw, 0.01), -1.0, 1.0);
      alb = mix(A.rgb, B.rgb, step(0.75, d)) * shade(vec3(cx, 0.2, sqrt(1.0 - cx * cx)));
    } else {
      float rp = 0.38 + 0.62 * pow(max(abs(cos(a * B.w * 0.5)), 1e-6), 2.5);
      if (r > rp) discard;
      alb = r < 0.26 ? B.rgb * shade(vec3(q / 0.26, 0.6)) : A.rgb * (0.85 + 0.2 * (1.0 - r)) * shade(vec3(-q * 0.4, 1.0));
    }
    col = alb * vLight;
    col += A.rgb * vE * 0.7;
    e = vE;
  }
  oCol = outc(fogit(col, vRel), e);
}
#endif
#endif
