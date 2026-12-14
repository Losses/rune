uniform sampler2D uSrc;
uniform vec2 uDir;
in vec2 vUV;
out vec4 oCol;
void main(){
  vec3 c = texture(uSrc, vUV).rgb * 0.2270;
  c += texture(uSrc, vUV + uDir * 1.3846).rgb * 0.3162;
  c += texture(uSrc, vUV - uDir * 1.3846).rgb * 0.3162;
  c += texture(uSrc, vUV + uDir * 3.2308).rgb * 0.0703;
  c += texture(uSrc, vUV - uDir * 3.2308).rgb * 0.0703;
  oCol = vec4(c, 1.0);
}
