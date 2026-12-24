IN vec2 aCorner;
OUT vec2 vCorner;

void main() {
  vCorner = aCorner;
  gl_Position = vec4(aCorner * 2.0 - 1.0, 0.0, 1.0);
}
