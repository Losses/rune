uniform sampler2D uSrc;
uniform vec2 uTexel;
in vec2 vUV;
out vec4 oCol;
void main(){
  vec3 c = vec3(0.0);
  for (int j = 0; j < 2; j++) for (int i = 0; i < 2; i++){
    vec4 s = texture(uSrc, vUV + (vec2(float(i), float(j)) - 0.5) * uTexel);
    c += s.rgb * s.a;
  }
  oCol = vec4(c * 0.25, 1.0);
}
