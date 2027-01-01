struct Globals {
  size: vec4f,            // w, h, unit (px per 1080p px), seconds
  fwd: array<vec4f, 3>,   // layout px -> canvas px, rows of a homography
  inv: array<vec4f, 3>,
  inv_prev: array<vec4f, 3>,
  card: vec4f,            // x, y, w, h in layout px
  content: vec4f,         // the recording inside the card
  crop: vec4f,            // source px: x, y, w, h
  src: vec4f,             // source w, h, mip levels, -
  style: vec4f,           // radius, border, shutter (frames), chrome height
  border: vec4f,
  bg: vec4f,              // kind, a, b, stop count
  bg2: vec4f,             // image: uv scale xy, blur level, -
  stops: array<vec4f, 16>, // oklab + alpha
  pos: array<vec4f, 4>,   // 16 stop positions
  waves: array<vec4f, 4>, // x, y, radius, strength in canvas px
  trail: array<vec4f, 32>,// x, y, -, -
  holes: array<vec4f, 8>, // highlight rects: centre, half size in layout px
  counts: vec4f,          // waves, trail, holes, -
};
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var t_content: texture_2d<f32>;
@group(0) @binding(3) var t_chrome: texture_2d<f32>;
@group(0) @binding(4) var t_image: texture_2d<f32>;
@group(0) @binding(5) var t_webcam: texture_2d<f32>;
@group(0) @binding(6) var t_atlas: texture_2d<f32>;
@group(0) @binding(7) var t_sprite: texture_2d_array<f32>;

struct Full { @builtin(position) pos: vec4f, @location(0) uv: vec2f };
@vertex fn vs_full(@builtin(vertex_index) i: u32) -> Full {
  let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
  return Full(vec4f(p * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0), p);
}

fn sat(x: f32) -> f32 { return clamp(x, 0.0, 1.0); }
fn hash2(p: vec2f) -> f32 { let q = fract(p * vec2f(0.1031, 0.1030)); let r = q + dot(q, q.yx + 33.33); return fract((r.x + r.y) * r.x * 13.7); }
fn dither(p: vec2f) -> vec3f { return vec3f((hash2(p) + hash2(p + 71.7) - 1.0) / 255.0); }

// ---------- background
fn lab_to_srgb(c: vec3f) -> vec3f {
  let l = c.x + 0.3963377774 * c.y + 0.2158037573 * c.z;
  let m = c.x - 0.1055613458 * c.y - 0.0638541728 * c.z;
  let s = c.x - 0.0894841775 * c.y - 1.2914855480 * c.z;
  let v = vec3f(l * l * l, m * m * m, s * s * s);
  let rgb = vec3f(4.0767416621 * v.x - 3.3077115913 * v.y + 0.2309699292 * v.z,
                 -1.2684380046 * v.x + 2.6097574011 * v.y - 0.3413193965 * v.z,
                 -0.0041960863 * v.x - 0.7034186147 * v.y + 1.7076147010 * v.z);
  let k = clamp(rgb, vec3f(0.0), vec3f(1.0));
  return select(1.055 * pow(k, vec3f(1.0 / 2.4)) - 0.055, 12.92 * k, k <= vec3f(0.0031308));
}
fn stop_at(i: i32) -> f32 { return g.pos[i / 4][i % 4]; }

fn mesh(uv0: vec2f, t: f32) -> vec3f {
  let asp = g.size.xy / min(g.size.x, g.size.y);
  var q = uv0;
  q += 0.11 * vec2f(sin(q.y * 3.3 * asp.y + t * 0.61 + 0.7), cos(q.x * 2.9 * asp.x - t * 0.53 + 2.1));
  q += 0.05 * vec2f(sin(q.y * 6.1 - t * 0.37 + 4.0), cos(q.x * 5.3 * asp.x + t * 0.41));
  let a = vec2f(0.12 + 0.13 * sin(t * 0.47), 0.10 + 0.12 * cos(t * 0.39));
  let b = vec2f(0.92 + 0.10 * cos(t * 0.35 + 1.0), 0.22 + 0.15 * sin(t * 0.44));
  let c = vec2f(0.72 + 0.14 * sin(t * 0.31 + 2.0), 0.98 + 0.10 * cos(t * 0.42));
  let d = vec2f(0.16 + 0.12 * cos(t * 0.29 + 3.0), 0.86 + 0.12 * sin(t * 0.36));
  let k = vec4f(dot(q - a, q - a), dot(q - b, q - b), dot(q - c, q - c), dot(q - d, q - d));
  var w = exp(-k * vec4f(5.2, 5.6, 5.0, 6.0));
  w /= w.x + w.y + w.z + w.w;
  var lab = (g.stops[0] * w.x + g.stops[1] * w.y + g.stops[2] * w.z + g.stops[3] * w.w).xyz;
  // Soft silk folds: light moving across the surface.
  let f = sin((q.x * 1.7 + q.y * 1.1) * 4.2 + 1.6 * sin(q.y * 2.6 + t * 0.3) + t * 0.25);
  lab.x += 0.035 * f * (0.4 + lab.x);
  return lab_to_srgb(lab);
}

fn bspline(f: f32) -> vec4f {
  let a = 1.0 - f;
  return vec4f(a * a * a, 4.0 - 3.0 * f * f * (2.0 - f), 4.0 - 3.0 * a * a * (2.0 - a), f * f * f) / 6.0;
}
// Smooth cubic reconstruction of one mip level: a wide, blur-quality filter in four fetches.
fn soft(t: texture_2d<f32>, uv: vec2f, level: f32) -> vec4f {
  let dim = vec2f(textureDimensions(t, i32(level)));
  let p = uv * dim - 0.5;
  let i = floor(p);
  let wx = bspline(p.x - i.x);
  let wy = bspline(p.y - i.y);
  let sx = vec2f(wx.x + wx.y, wx.z + wx.w);
  let sy = vec2f(wy.x + wy.y, wy.z + wy.w);
  let ox = (i.x + vec2f(-0.5 + wx.y / sx.x, 1.5 + wx.w / sx.y)) / dim.x;
  let oy = (i.y + vec2f(-0.5 + wy.y / sy.x, 1.5 + wy.w / sy.y)) / dim.y;
  return sy.x * (sx.x * textureSampleLevel(t, samp, vec2f(ox.x, oy.x), level) + sx.y * textureSampleLevel(t, samp, vec2f(ox.y, oy.x), level))
       + sy.y * (sx.x * textureSampleLevel(t, samp, vec2f(ox.x, oy.y), level) + sx.y * textureSampleLevel(t, samp, vec2f(ox.y, oy.y), level));
}

@fragment fn fs_bg(v: Full) -> @location(0) vec4f {
  let kind = i32(g.bg.x);
  if kind == 1 { return vec4f(g.stops[0].rgb * g.stops[0].a, g.stops[0].a); }
  if kind == 2 {
    // Like CSS: the line is long enough that the first and last stops sit on the corners.
    let d = vec2f(g.bg.y, g.bg.z);
    let t = dot((v.uv - 0.5) * g.size.xy, d) / (abs(d.x) * g.size.x + abs(d.y) * g.size.y) + 0.5;
    let n = i32(g.bg.w);
    var c = g.stops[0];
    for (var i = 1; i < n; i++) { c = mix(c, g.stops[i], sat((t - stop_at(i - 1)) / max(stop_at(i) - stop_at(i - 1), 1e-5))); }
    return vec4f(clamp(lab_to_srgb(c.xyz) + dither(v.pos.xy), vec3f(0.0), vec3f(1.0)) * c.a, c.a);
  }
  if kind == 3 { return vec4f(mesh(v.uv, g.size.w * g.bg.y) + dither(v.pos.xy), 1.0); }
  let uv = (v.uv - 0.5) * g.bg2.xy + 0.5;
  let lod = g.bg2.z;
  if lod < 0.0 {
    let f = f32(textureDimensions(t_image).x) * g.bg2.x / g.size.x;
    return vec4f(textureSampleLevel(t_image, samp, uv, max(log2(f), 0.0)).rgb, 1.0);
  }
  let near = soft(t_image, uv, floor(lod));
  let far = soft(t_image, uv, floor(lod) + 1.0);
  return vec4f(mix(near, far, fract(lod)).rgb + dither(v.pos.xy), 1.0);
}

// ---------- the recording
fn rrect(p: vec2f, h: vec2f, r0: f32) -> f32 {
  let r = min(r0, min(h.x, h.y));
  let q = abs(p) - h + r;
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
fn to_layout(p: vec2f) -> vec2f {
  let v = vec3f(p, 1.0);
  return vec2f(dot(g.inv[0].xyz, v), dot(g.inv[1].xyz, v)) / dot(g.inv[2].xyz, v);
}
fn to_layout_prev(p: vec2f) -> vec2f {
  let v = vec3f(p, 1.0);
  return vec2f(dot(g.inv_prev[0].xyz, v), dot(g.inv_prev[1].xyz, v)) / dot(g.inv_prev[2].xyz, v);
}
fn cubic(x: f32) -> f32 {
  let a = abs(x);
  if a < 1.0 { return (1.5 * a - 2.5) * a * a + 1.0; }
  if a < 2.0 { return ((-0.5 * a + 2.5) * a - 4.0) * a + 2.0; }
  return 0.0;
}
// Catmull-Rom, widened when shrinking so nothing is skipped; mips only bring the ratio under 2.
fn sharp(p: vec2f, f: f32) -> vec3f {
  let lv = clamp(floor(log2(max(f, 1.0))), 0.0, g.src.z - 1.0);
  let s = exp2(lv);
  let r = clamp(f / s, 1.0, 2.0);
  let q = p / s - 0.5;
  let lo = vec2i(ceil(g.crop.xy / s - 0.01));
  let hi = max(vec2i(floor((g.crop.xy + g.crop.zw) / s + 0.01)) - 1, lo);
  let i0 = vec2i(ceil(q - 2.0 * r));
  let n = i32(ceil(4.0 * r));
  var c = vec3f(0.0);
  var w = 0.0;
  for (var j = 0; j < n; j++) {
    let wy = cubic((f32(i0.y + j) - q.y) / r);
    for (var i = 0; i < n; i++) {
      let k = cubic((f32(i0.x + i) - q.x) / r) * wy;
      c += k * textureLoad(t_content, clamp(i0 + vec2i(i, j), lo, hi), i32(lv)).rgb;
      w += k;
    }
  }
  return clamp(c / w, vec3f(0.0), vec3f(1.0));
}
// Premultiplied colour of the card at a layout position. `px` = layout px per canvas px.
fn card(l: vec2f, px: f32, hq: bool, gap: f32) -> vec4f {
  let d = rrect(l - g.card.xy - g.card.zw * 0.5, g.card.zw * 0.5, g.style.x);
  let cov = sat(0.5 - d / px);
  if cov <= 0.0 { return vec4f(0.0); }
  var col: vec3f;
  if l.y < g.content.y {
    let dim = vec2f(textureDimensions(t_chrome));
    let k = 1.0 / vec2f(g.card.z, g.style.w);
    let uv = (l - g.card.xy) * k;
    let lod = max(log2(px * gap * dim.x * k.x) - 0.6, 0.0);
    let o = px * 0.25 * k;
    col = 0.25 * (textureSampleLevel(t_chrome, samp, uv + o * vec2f(0.5, 1.0), lod) + textureSampleLevel(t_chrome, samp, uv + o * vec2f(-1.0, 0.5), lod)
                + textureSampleLevel(t_chrome, samp, uv + o * vec2f(1.0, -0.5), lod) + textureSampleLevel(t_chrome, samp, uv - o * vec2f(0.5, 1.0), lod)).rgb;
  } else {
    let k = g.crop.zw / g.content.zw;
    let p = g.crop.xy + (l - g.content.xy) * k;
    let f = px * max(k.x, k.y);
    if hq { col = sharp(p, f); }
    else {
      let lod = max(log2(f * gap), 0.0);
      let m = vec2f(min(0.5 * exp2(ceil(lod)), 0.5 * min(g.crop.z, g.crop.w)));
      col = textureSampleLevel(t_content, samp, clamp(p, g.crop.xy + m, g.crop.xy + g.crop.zw - m) / g.src.xy, lod).rgb;
    }
  }
  if g.style.y > 0.0 { col = mix(col, g.border.rgb, g.border.a * sat(0.5 + (d + g.style.y) / px)); }
  return vec4f(col, 1.0) * cov;
}

@fragment fn fs_card(v: Full) -> @location(0) vec4f {
  var p = v.pos.xy;
  for (var i = 0; i < i32(g.counts.x); i++) {
    let w = g.waves[i];
    let d = p - w.xy;
    let r = length(d);
    let x = (r - w.z) / (16.0 * g.size.z + w.z * 0.24);
    p -= d / max(r, 1.0) * w.w * x * exp(1.0 - 2.0 * x * x) * 1.6;
  }
  let l = to_layout(p);
  let px = max(length(to_layout(p + vec2f(1.0, 0.0)) - l), length(to_layout(p + vec2f(0.0, 1.0)) - l));
  var e = (to_layout_prev(p) - l) * g.style.z;
  e *= min(1.0, 110.0 * g.size.z * px / max(length(e), 1e-4));
  let span = length(e) / px;
  // Nothing of the card near this pixel during the exposure: leave early.
  let mid = l + e * 0.5 - g.card.xy - g.card.zw * 0.5;
  if any(abs(mid) > g.card.zw * 0.5 + abs(e) * 0.5 + 2.0 * px) { return vec4f(0.0); }
  if span < 0.6 { return card(l, px, true, 1.0); }
  let n = clamp(i32(ceil(span)), 3, 36);
  let gap = max(span / f32(n) * 0.9, 1.0); // prefilter to the tap spacing, or taps show as stripes
  var c = vec4f(0.0);
  for (var i = 0; i < n; i++) { c += card(l + e * ((f32(i) + 0.5) / f32(n)), px, false, gap); }
  c /= f32(n);
  if span < 1.8 { c = mix(card(l, px, true, 1.0), c, (span - 0.6) / 1.2); }
  return c;
}

// ---------- everything else: instanced quads with analytic shapes
struct Prim {
  @location(0) quad: vec4f,   // centre, half size
  @location(1) xf: vec4f,     // cos, sin, space (1 = layout), kind
  @location(2) a: vec4f,
  @location(3) b: vec4f,
  @location(4) c0: vec4f,     // straight alpha
  @location(5) c1: vec4f,
  @location(6) uv: vec4f,
};
struct PV {
  @builtin(position) pos: vec4f,
  @location(0) l: vec2f,
  @location(1) @interpolate(flat) hs: vec2f,
  @location(2) @interpolate(flat) a: vec4f,
  @location(3) @interpolate(flat) b: vec4f,
  @location(4) @interpolate(flat) c0: vec4f,
  @location(5) @interpolate(flat) c1: vec4f,
  @location(6) @interpolate(flat) uv: vec4f,
  @location(7) @interpolate(flat) kind: i32,
  @location(8) world: vec2f,
};
@vertex fn vs_prim(@builtin(vertex_index) i: u32, p: Prim) -> PV {
  let corner = vec2f(f32(i & 1u), f32(i >> 1u)) * 2.0 - 1.0;
  let l = corner * p.quad.zw;
  let w = p.quad.xy + vec2f(l.x * p.xf.x - l.y * p.xf.y, l.x * p.xf.y + l.y * p.xf.x);
  var h = vec3f(w, 1.0);
  if p.xf.z > 0.5 { h = vec3f(dot(g.fwd[0].xyz, h), dot(g.fwd[1].xyz, h), dot(g.fwd[2].xyz, h)); }
  var o: PV;
  o.pos = vec4f(2.0 * h.x / g.size.x - h.z, h.z - 2.0 * h.y / g.size.y, 0.0, h.z);
  o.l = l; o.hs = p.quad.zw; o.a = p.a; o.b = p.b; o.c0 = p.c0; o.c1 = p.c1; o.uv = p.uv; o.kind = i32(p.xf.w); o.world = w;
  return o;
}
fn erf2(x: vec2f) -> vec2f {
  let s = sign(x); let a = abs(x);
  var r = 1.0 + (0.278393 + (0.230389 + 0.078108 * a * a) * a) * a;
  r *= r;
  return s - s / (r * r);
}
// Gaussian-blurred rounded rectangle: exact across x, integrated numerically down y.
fn blurred_rrect(p: vec2f, h: vec2f, r0: f32, sigma: f32) -> f32 {
  let r = min(r0, min(h.x, h.y));
  let lo = max(p.y - 3.0 * sigma, -h.y);
  let hi = min(p.y + 3.0 * sigma, h.y);
  if hi <= lo { return 0.0; }
  let dy = (hi - lo) / 12.0;
  var sum = 0.0;
  for (var i = 0; i < 12; i++) {
    let y = lo + (f32(i) + 0.5) * dy;
    let c = max(abs(y) - (h.y - r), 0.0);
    let hx = h.x - r + sqrt(max(r * r - c * c, 0.0));
    let e = erf2((p.x + vec2f(-hx, hx)) * 0.70710678 / sigma);
    let t = (y - p.y) / sigma;
    sum += 0.5 * (e.y - e.x) * exp(-0.5 * t * t) * dy;
  }
  return sum * 0.39894228 / sigma;
}
fn seg(p: vec2f, a: vec2f, b: vec2f) -> vec2f { // distance, position along
  let ab = b - a;
  let h = sat(dot(p - a, ab) / max(dot(ab, ab), 1e-6));
  return vec2f(length(p - a - ab * h), h);
}

@fragment fn fs_prim(v: PV) -> @location(0) vec4f {
  let px = max(length(dpdx(v.l)), length(dpdy(v.l)));
  let c = v.c0;
  switch v.kind {
    case 0: { // rounded rect: a = half, radius, border width; c0 -> c1 down; uv = border colour
      let d = rrect(v.l, v.a.xy, v.a.z);
      var col = mix(c, v.c1, sat(v.l.y / max(v.a.y, 1e-3) * 0.5 + 0.5));
      if v.a.w > 0.0 {
        let k = v.uv.a * sat(0.5 + (d + v.a.w) / px);
        let a = mix(col.a, 1.0, k);
        col = vec4f(mix(col.rgb * col.a, v.uv.rgb, k) / max(a, 1e-4), a);
      }
      let a = col.a * sat(0.5 - d / px);
      return vec4f(col.rgb * a, a);
    }
    case 1: { // shadow: a = half, radius, sigma
      let a = c.a * blurred_rrect(v.l, v.a.xy, v.a.z, v.a.w);
      return vec4f(c.rgb * a, sat(a + dither(v.pos.xy).x * step(0.002, a)));
    }
    case 2: { // ring: a = radius, half thickness, softness
      let d = abs(length(v.l) - v.a.x) - v.a.y;
      let s = max(v.a.z, px * 0.5);
      let a = c.a * (1.0 - smoothstep(-s, s, d));
      return vec4f(c.rgb * a, a);
    }
    case 3: { // glow: a = radius, falloff power, additive amount
      let a = c.a * pow(sat(1.0 - length(v.l) / v.a.x), v.a.y);
      return vec4f(c.rgb * a, a * (1.0 - v.a.z));
    }
    case 4: { // capsule from a.xy to a.zw, radius b.x -> b.y, softness b.z
      let s = seg(v.l, v.a.xy, v.a.zw);
      let k = max(v.b.z, px * 0.5);
      let a = c.a * (1.0 - smoothstep(-k, k, s.x - mix(v.b.x, v.b.y, s.y)));
      return vec4f(c.rgb * a, a);
    }
    case 5: { // glyph
      let uv = mix(v.uv.xy, v.uv.zw, v.l / v.hs * 0.5 + 0.5);
      let t = textureSampleLevel(t_atlas, samp, uv, 0.0);
      if v.a.x > 0.5 { return t * c.a; }
      return vec4f(c.rgb, 1.0) * (t.a * c.a);
    }
    case 6: { // cursor: a = layer, smear xy; the quad includes the smear, b.xy = sprite half size
      let n = select(1, 14, abs(v.a.y) + abs(v.a.z) > 0.7 * px);
      let lod = max(log2(px * 256.0 / v.b.x) - 0.9, 0.0);
      var off = array<vec2f, 4>(vec2f(0.125, 0.375), vec2f(-0.375, 0.125), vec2f(0.375, -0.125), vec2f(-0.125, -0.375));
      var t = vec4f(0.0);
      for (var i = 0; i < n; i++) {
        let q = v.l - v.a.yz * (f32(i) / f32(max(n - 1, 1)) - 0.5) * f32(min(n - 1, 1));
        for (var j = 0; j < 4; j++) {
          let uv = (q + off[j] * px) / v.b.xy * 0.5 + 0.5;
          if all(uv > vec2f(0.0)) && all(uv < vec2f(1.0)) { t += textureSampleLevel(t_sprite, samp, uv, i32(v.a.x), lod); }
        }
      }
      return t / f32(4 * n) * c.a;
    }
    case 7: { // cursor shadow: a wide cubic filter over a small mip of the same sprite
      let lod = i32(v.a.y);
      let dim = vec2f(textureDimensions(t_sprite, lod).xy);
      let p = (v.l / v.b.xy * 0.5 + 0.5) * dim - 0.5;
      let i = floor(p);
      let wx = bspline(p.x - i.x); let wy = bspline(p.y - i.y);
      var a = 0.0;
      for (var y = 0; y < 4; y++) { for (var x = 0; x < 4; x++) {
        let q = vec2i(i) + vec2i(x - 1, y - 1);
        if all(q >= vec2i(0)) && all(q < vec2i(dim)) { a += wx[x] * wy[y] * textureLoad(t_sprite, q, i32(v.a.x), lod).a; }
      } }
      return vec4f(c.rgb, 1.0) * (a * c.a);
    }
    case 8: { // webcam: a = half, radius, border
      let d = rrect(v.l, v.a.xy, v.a.z);
      let uv = mix(v.uv.xy, v.uv.zw, v.l / v.a.xy * 0.5 + 0.5);
      let f = px * abs(v.uv.w - v.uv.y) * f32(textureDimensions(t_webcam).y) / (2.0 * v.a.y);
      let lod = max(log2(f) - 0.5, 0.0);
      let o = px * 0.25 * (v.uv.zw - v.uv.xy) / (2.0 * v.a.xy);
      var t = 0.25 * (textureSampleLevel(t_webcam, samp, uv + o * vec2f(0.5, 1.0), lod) + textureSampleLevel(t_webcam, samp, uv + o * vec2f(-1.0, 0.5), lod)
                    + textureSampleLevel(t_webcam, samp, uv + o * vec2f(1.0, -0.5), lod) + textureSampleLevel(t_webcam, samp, uv - o * vec2f(0.5, 1.0), lod)).rgb;
      t = mix(t, v.c1.rgb, v.c1.a * sat(0.5 + (d + v.a.w) / px));
      return vec4f(t, 1.0) * (c.a * sat(0.5 - d / px));
    }
    case 9: { // dim all but a circle: a = centre, radius, softness
      let a = c.a * smoothstep(-v.a.w, v.a.w, length(v.l - v.a.xy) - v.a.z);
      return vec4f(c.rgb * a, a);
    }
    case 10: { // dim the card but the highlighted rects; a = card half, card radius, hole radius
      let edge = rrect(v.l, v.a.xy, v.a.z);
      var d = 1e9;
      for (var i = 0; i < i32(g.counts.z); i++) { d = min(d, rrect(v.world - g.holes[i].xy, g.holes[i].zw, v.a.w)); }
      let a = c.a * sat(0.5 - edge / px) * sat(0.5 + d / px);
      return vec4f(c.rgb * a, a);
    }
    case 11: { // four-point star: a = radius
      let q = abs(v.l) / v.a.x;
      let core = sat((1.0 - sqrt(q.x) - sqrt(q.y)) * 2.5);
      let halo = pow(sat(1.0 - length(q) * 1.6), 2.0) * 0.5;
      let a = c.a * max(core, halo);
      return vec4f(mix(c.rgb, vec3f(1.0), core * 0.7) * a, a);
    }
    case 12: { // comet tail along g.trail; a = head radius
      var m = 0.0;
      let n = i32(g.counts.y);
      for (var i = 0; i + 1 < n; i++) {
        let s = seg(v.world, g.trail[i].xy, g.trail[i + 1].xy);
        let u = 1.0 - (f32(i) + s.y) / f32(n - 1);
        let k = s.x / (v.a.x * u * u + 0.4 * px);
        m = max(m, u * u * (0.85 * (1.0 - smoothstep(0.55, 1.0, k * 0.8)) + 0.25 * exp(-k * k * 0.35)));
      }
      let a = c.a * min(m, 1.0);
      return vec4f(c.rgb * a, a);
    }
    case 13: { // arrow a.xy -> a.zw; b = half shaft, head length, head half width, grow; uv.x = softness
      let ab = v.a.zw - v.a.xy;
      let len = max(length(ab), 1e-3);
      let dir = ab / len;
      let q = vec2f(dot(v.l - v.a.xy, dir), abs(dot(v.l - v.a.xy, vec2f(-dir.y, dir.x))));
      let hl = min(v.b.y, len);
      let sh = max(len - hl * 0.72, 0.0);
      let t = sat(q.x / max(sh, 1e-3));
      let shaft = length(vec2f(q.x - clamp(q.x, 0.0, sh), q.y)) - v.b.x * mix(0.45, 1.0, t);
      // Head: the kite between the tip, a swept-back barb and the notch on the shaft, rounded.
      let w = v.b.z * hl / v.b.y;
      let rr = v.b.x * 0.5;
      let side = dot(q - vec2f(len, 0.0), normalize(vec2f(w, hl))) + rr;
      let back = dot(q - vec2f(len - hl, w), normalize(vec2f(-w, -hl * 0.28))) + rr;
      let head = length(max(vec2f(side, back), vec2f(0.0))) + min(max(side, back), 0.0) - rr;
      let d = min(shaft, head) - v.b.w;
      let s = max(v.uv.x, px * 0.5);
      let a = c.a * (1.0 - smoothstep(-s, s, d));
      return vec4f(c.rgb * a, a);
    }
    default: { return vec4f(0.0); }
  }
}
