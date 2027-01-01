// Mip reduction, colour conversion in, and privacy redaction.
struct Full { @builtin(position) pos: vec4f, @location(0) uv: vec2f };
@vertex fn vs_full(@builtin(vertex_index) i: u32) -> Full {
  let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
  return Full(vec4f(p * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0), p);
}
struct U { n: vec4f, rect: array<vec4f, 16>, kind: array<vec4f, 16> };
@group(0) @binding(0) var t0: texture_2d<f32>;
@group(0) @binding(1) var t1: texture_2d<f32>;
@group(0) @binding(2) var s: sampler;
@group(0) @binding(3) var<uniform> u: U;

// Averages 2x2 exactly for even sizes; for odd ones the footprint widens a little so nothing drifts.
@fragment fn fs_mip(v: Full) -> @location(0) vec4f {
  let d = vec2f(textureDimensions(t0));
  let o = (d / max(floor(d * 0.5), vec2f(1.0)) * 0.25) / d;
  return 0.25 * (textureSampleLevel(t0, s, v.uv + o, 0.0) + textureSampleLevel(t0, s, v.uv - o, 0.0)
               + textureSampleLevel(t0, s, v.uv + vec2f(o.x, -o.y), 0.0) + textureSampleLevel(t0, s, v.uv + vec2f(-o.x, o.y), 0.0));
}

// n.x = 1 for full range, n.y = Kr, n.z = Kb
@fragment fn fs_nv12(v: Full) -> @location(0) vec4f {
  let d = vec2f(textureDimensions(t0));
  var y = textureLoad(t0, vec2i(v.pos.xy), 0).r;
  // Chroma is sited on the left luma column.
  var c = textureSampleLevel(t1, s, (v.pos.xy + vec2f(0.5, 0.0)) / d, 0.0).rg - 128.0 / 255.0;
  if u.n.x < 0.5 { y = (y * 255.0 - 16.0) / 219.0; c *= 255.0 / 224.0; }
  let kr = u.n.y; let kb = u.n.z; let kg = 1.0 - kr - kb;
  let r = y + 2.0 * (1.0 - kr) * c.y;
  let b = y + 2.0 * (1.0 - kb) * c.x;
  return vec4f(clamp(vec3f(r, (y - kr * r - kb * b) / kg, b), vec3f(0.0), vec3f(1.0)), 1.0);
}

fn bspline(f: f32) -> vec4f {
  let a = 1.0 - f;
  return vec4f(a * a * a, 4.0 - 3.0 * f * f * (2.0 - f), 4.0 - 3.0 * a * a * (2.0 - a), f * f * f) / 6.0;
}
fn soft(uv: vec2f, level: i32) -> vec3f {
  let dim = vec2i(textureDimensions(t0, level));
  let p = uv * vec2f(dim) - 0.5;
  let i = floor(p);
  let wx = bspline(p.x - i.x); let wy = bspline(p.y - i.y);
  var c = vec3f(0.0);
  for (var y = 0; y < 4; y++) { for (var x = 0; x < 4; x++) {
    c += wx[x] * wy[y] * textureLoad(t0, clamp(vec2i(i) + vec2i(x - 1, y - 1), vec2i(0), dim - 1), level).rgb;
  } }
  return c;
}
// Redacted areas are rebuilt only from a tiny mip, so no fine detail survives anywhere downstream.
@fragment fn fs_redact(v: Full) -> @location(0) vec4f {
  let d = vec2f(textureDimensions(t0));
  var c = textureLoad(t0, vec2i(v.pos.xy), 0).rgb;
  for (var i = 0; i < i32(u.n.x); i++) {
    let r = u.rect[i];
    if v.pos.x < r.x || v.pos.y < r.y || v.pos.x > r.z || v.pos.y > r.w { continue; }
    let cell = u.kind[i].y;
    let top = f32(textureNumLevels(t0)) - 1.0;
    if u.kind[i].x < 0.5 {
      let lv = min(log2(cell), top - 1.0);
      c = mix(soft(v.uv, i32(lv)), soft(v.uv, i32(lv) + 1), fract(lv));
    } else {
      let q = r.xy + (floor((v.pos.xy - r.xy) / cell) + 0.5) * cell;
      c = soft(min(q, r.zw - 1.0) / d, i32(min(ceil(log2(cell)), top)));
    }
  }
  return vec4f(c, 1.0);
}
