in vec2 aP;
uniform vec2 uGridOff;
uniform vec2 uGridMod;
out vec3 vRel;
out vec2 vW;
void main(){
  vec2 w = aP + uGridMod;
  float h = max(groundH(w), waterL(w));
  vec3 rel = vec3(aP.x + uGridOff.x, h - uCamY, aP.y + uGridOff.y);
  vRel = rel; vW = w;
  gl_Position = uVP * vec4(rel, 1.0);
}
