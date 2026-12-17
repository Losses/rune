uniform sampler2D uScene;
uniform sampler2D uB;
uniform sampler2D uR;
uniform float uRayK;
uniform vec2 uArt;
uniform vec2 uScreen;
uniform float uScale;
uniform vec2 uOff;
uniform float uFlash;
uniform float uBloom;
uniform vec3 uFlashCol;
in vec2 vUV;
out vec4 oCol;
float bay4(ivec2 p){
  int x = p.x & 3, y = p.y & 3;
  int b = ((x ^ y) & 1) * 8 + (y & 1) * 4 + ((x ^ y) & 2) + ((y >> 1) & 1);
  return (float(b) + 0.5) / 16.0;
}
void main(){
  vec2 fc = vec2(gl_FragCoord.x, uScreen.y - gl_FragCoord.y) + uOff;
  ivec2 ap = clamp(ivec2(floor(fc / uScale)), ivec2(0), ivec2(uArt) - 1);
  vec3 c = texelFetch(uScene, ap, 0).rgb;
  if (uBloom > 0.0) c += texture(uB, fc / (uScale * uArt)).rgb * 1.6 * uBloom;
  if (uRayK > 0.5) c += texture(uR, (vec2(ap) + 0.5) / uArt).rgb;
  c += uFlashCol * uFlash;
  c = floor(c * 31.0 + bay4(ap)) / 31.0;
  vec2 v = gl_FragCoord.xy / uScreen - 0.5;
  c *= 1.0 - 0.5 * pow(max(dot(v, v) * 1.6, 1e-6), 1.6);
  oCol = vec4(c, 1.0);
}
