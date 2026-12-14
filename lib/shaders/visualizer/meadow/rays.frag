uniform sampler2D uSrc;
uniform sampler2D uDepth;
uniform vec4 uRay;
uniform vec3 uRayCol;
uniform float uAsp;
uniform int uRaySteps;
in vec2 vUV;
out vec4 oCol;
float rsrc(vec2 uv){
  if (uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0) return 0.0;
  float sky = step(0.9999999, texture(uDepth, uv).r);
  vec3 c = texture(uSrc, uv).rgb;
  vec2 dv = (uv - uRay.xy) * vec2(uAsp, 1.0);
  return sky * (0.3 + dot(c, vec3(0.3, 0.5, 0.2))) * exp(-dot(dv, dv) * uRay.w);
}
void main(){
  vec2 dir = uRay.xy - vUV;
  float jit = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
  int steps = clamp(uRaySteps, 6, 14);
  float fsteps = float(steps);
  vec2 st = dir * (0.9 / fsteps);
  vec2 p = vUV + st * jit;
  float acc = 0.0, w = 1.0;
  float decay = pow(0.94, 14.0 / fsteps);
  for (int i = 0; i < 14; i++){
    if (i >= steps) break;
    acc += rsrc(p) * w;
    w *= decay;
    p += st;
  }
  float norm = 9.0 * (fsteps / 14.0);
  oCol = vec4(uRayCol * (acc * uRay.z / norm), 1.0);
}
