// Canvas to encoder input: packed NV12 (BT.709, limited range) or straight-alpha RGBA.
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> o: array<u32>;

fn at(x: u32, y: u32, d: vec2u) -> vec3f { return textureLoad(t, vec2u(min(x, d.x - 1u), min(y, d.y - 1u)), 0).rgb; }
fn luma(c: vec3f) -> u32 { return u32(16.5 + 219.0 * dot(c, vec3f(0.2126, 0.7152, 0.0722))); }
fn chroma(c: vec3f) -> u32 {
  let y = dot(c, vec3f(0.2126, 0.7152, 0.0722));
  return u32(128.5 + 224.0 * (c.b - y) / 1.8556) | (u32(128.5 + 224.0 * (c.r - y) / 1.5748) << 8u);
}
// One invocation covers 4x2 px: two words of luma, one of chroma.
@compute @workgroup_size(16, 16) fn nv12(@builtin(global_invocation_id) id: vec3u) {
  let d = textureDimensions(t);
  let words = (d.x + 3u) / 4u;
  let rows = d.y / 2u;
  if id.x >= words || id.y >= rows { return; }
  let x = id.x * 4u;
  let y = id.y * 2u;
  var p: array<vec3f, 10>; // columns x-1 .. x+3, two rows
  for (var j = 0u; j < 2u; j++) { for (var i = 0u; i < 5u; i++) { p[j * 5u + i] = at(max(x + i, 1u) - 1u, y + j, d); } }
  for (var j = 0u; j < 2u; j++) {
    let k = j * 5u + 1u;
    o[(y + j) * words + id.x] = luma(p[k]) | (luma(p[k + 1u]) << 8u) | (luma(p[k + 2u]) << 16u) | (luma(p[k + 3u]) << 24u);
  }
  // Chroma sits on the even columns: 1-2-1 across, averaged over both rows.
  let a = (p[0] + 2.0 * p[1] + p[2] + p[5] + 2.0 * p[6] + p[7]) / 8.0;
  let b = (p[2] + 2.0 * p[3] + p[4] + p[7] + 2.0 * p[8] + p[9]) / 8.0;
  o[d.y * words + id.y * words + id.x] = chroma(a) | (chroma(b) << 16u);
}
@compute @workgroup_size(16, 16) fn rgba(@builtin(global_invocation_id) id: vec3u) {
  let d = textureDimensions(t);
  if id.x >= d.x || id.y >= d.y { return; }
  let c = textureLoad(t, id.xy, 0);
  o[id.y * d.x + id.x] = pack4x8unorm(vec4f(min(c.rgb / max(c.a, 1e-4), vec3f(1.0)), c.a));
}
