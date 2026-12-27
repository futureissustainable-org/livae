// The window's light. Nothing is painted: every frame the real tree and window are lit from where the sun or the moon
// stands.
// 1. The tree is drawn from the light's point of view into eight depth slabs, tiles of one picture (leaves let a
//    little green light through, wood none).
// 2. For every pixel of the panel, rays go to points across the light's disc and its aureole, through the opening in
//    the wall, the frame and the eight slabs. The part that arrives is the direct light; the sky's comes through the
//    same opening.
// 3. The result stays in linear light, spreads a little (glare and bounce), melts into the black below, and lands on
//    the glass with its grain, its dust and its rim.
// `fc` counts pixels from the panel's bottom left, up.

struct U {
  s: vec4f, e1: vec4f, e2: vec4f,   // towards the light, and the two axes across it
  span: vec4f,                      // what the slabs cover across: least x, y, then 1 / size
  depth: vec4f,                     // the first slab's depth, all slabs' depth, a tile's pixels
  air: vec4f,                       // seconds, wind, leaves on the tree, rays a pixel
  leaf: vec4f, sun: vec4f, sky: vec4f, ambient: vec4f,
  disc: vec4f,                      // half width of the disc, of the aureole (tangents), the aureole's share
  wall: vec4f,                      // the panel's width in metres, its left edge, the wall's height
  win: vec4f,                       // the opening: z from, to, y from, to
  res: vec4f,                       // the light's picture: width, height, the whole wall's height
  out: vec4f,                       // the frame: width, height, the whole wall's height, pixels a point
  tone: vec4f,                      // exposure, gain, rim, where highlights ease off
  melt: vec4f, melt_hue: vec4f,
  more: vec4f,                      // average the light over its neighbours, corner radius, the side wall's x, its depth
}
@group(0) @binding(0) var<uniform> u: U;
@group(1) @binding(0) var pic: texture_2d<f32>;
@group(1) @binding(1) var smp: sampler;

const PI = 3.14159265;

fn sway(ph: f32, far: f32) -> vec3f {
  let t = u.air.x;
  let g = 0.55 + 0.45 * sin(t * 0.23 + ph * 1.3) * sin(t * 0.11 + 0.7);
  return u.air.y * g * far * far * (vec3f(0.07, 0.012, 0.05) * sin(t * 1.15 + ph) + vec3f(0.03, 0.01, 0.024) * sin(t * 2.7 + ph * 2.1 + 1.0));
}
fn across(x: vec3f) -> vec2f { return vec2f(dot(x, u.e1.xyz), dot(x, u.e2.xyz)); }
fn slab(x: vec3f) -> f32 { return floor(pow(clamp((dot(x, u.s.xyz) - u.depth.x) / u.depth.y, 0.0, 1.0), 0.6) * 7.9999); }

// A point `q` (0 to 1) of slab `n`'s tile, four tiles across and two down.
fn tile(q: vec2f, n: f32) -> vec4f {
  let at = (vec2f(n % 4.0, floor(n / 4.0)) + q) * vec2f(0.25, 0.5);
  return vec4f(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
}

struct Leaf { @builtin(position) pos: vec4f, @location(0) uv: vec2f, @location(1) q: vec2f }

@vertex fn leaf_vs(@builtin(vertex_index) i: u32, @location(0) base: vec3f, @location(1) axis: vec3f, @location(2) side: vec3f, @location(3) ph: vec4f) -> Leaf {
  let uv = vec2f(f32(i >> 1u), f32(i & 1u) - 0.5);
  let t = u.air.x;
  let n = normalize(cross(axis, side));
  let fl = u.air.y * (0.3 + 0.5 * ph.w) * sin(t * (4.5 + 3.0 * ph.w) + ph.z) * 0.5 * (0.5 + 0.5 * sin(t * 0.4 + ph.x));
  let s = side * cos(fl) + n * length(side) * sin(fl);
  let a = axis + n * length(axis) * 0.22 * sin(fl * 0.7 + 1.0);
  let b = base + sway(ph.x, ph.y);
  let q = (across(b + a * uv.x + s * uv.y) - u.span.xy) * u.span.zw;
  var o: Leaf;
  o.uv = uv;
  o.q = q;
  o.pos = tile(q, slab(b));
  if (fract(ph.w * 7.31) >= u.air.z) { o.pos = vec4f(2.0, 2.0, 2.0, 1.0); }
  return o;
}
@fragment fn leaf_fs(v: Leaf) -> @location(0) vec4f {
  let x = v.uv.x;
  let stem = select(0.5 * pow(sin(PI * pow(max((x - 0.07) / 0.93, 0.0), 0.62)), 0.85) * (1.0 - 0.14 * x), 0.035, x < 0.07);
  let d = stem - abs(v.uv.y);
  let w = fwidth(d);
  if (any(v.q < vec2f(0.0)) || any(v.q > vec2f(1.0))) { discard; }
  return vec4f(mix(vec3f(1.0), u.leaf.rgb * (0.75 + 0.5 * x), smoothstep(-w, w, d)), 1.0);
}

struct Wood { @builtin(position) pos: vec4f, @location(0) q: vec2f }

@vertex fn wood_vs(@builtin(vertex_index) i: u32, @location(0) a0: vec3f, @location(1) b0: vec3f, @location(2) r: vec2f, @location(3) ph: vec3f) -> Wood {
  let along = f32(i >> 1u);
  let edge = f32(i & 1u) * 2.0 - 1.0;
  let p0 = a0 + sway(ph.x, ph.y);
  let p1 = b0 + sway(ph.x, ph.z);
  let a = across(p0);
  let b = across(p1);
  let dir = b - a;
  let l = length(dir);
  let t = select(vec2f(1.0, 0.0), dir / max(l, 1e-6), l > 1e-6);
  let thick = mix(r.x, r.y, along);
  let q = (mix(a, b, along) + vec2f(-t.y, t.x) * thick * edge + t * thick * (along * 2.0 - 1.0) * 0.6 - u.span.xy) * u.span.zw;
  var o: Wood;
  o.q = q;
  o.pos = tile(q, slab(mix(p0, p1, 0.5)));
  return o;
}
@fragment fn wood_fs(v: Wood) -> @location(0) vec4f {
  if (any(v.q < vec2f(0.0)) || any(v.q > vec2f(1.0))) { discard; }
  return vec4f(0.0, 0.0, 0.0, 1.0);
}

@vertex fn full_vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  return vec4f(f32(i & 1u) * 4.0 - 1.0, 1.0 - f32(i >> 1u) * 4.0, 0.0, 1.0);
}

fn h1(p: vec2f) -> f32 { var q = fract(p.xyx * 0.1031); q += dot(q, q.yzx + 33.33); return fract((q.x + q.y) * q.z); }
fn h2(p: vec2f) -> vec2f { var q = fract(p.xyx * vec3f(0.1031, 0.1030, 0.0973)); q += dot(q, q.yzx + 33.33); return fract((q.xx + q.yz) * q.zy); }
fn vn(p: vec2f) -> f32 {
  let i = floor(p);
  var f = fract(p);
  f = f * f * (3.0 - 2.0 * f);
  return mix(mix(h1(i), h1(i + vec2f(1.0, 0.0)), f.x), mix(h1(i + vec2f(0.0, 1.0)), h1(i + vec2f(1.0, 1.0)), f.x), f.y);
}
// Evenly spread noise: neighbouring pixels take different rays, and any few of them together take them all.
fn spread(fc: vec2f) -> f32 { return fract(52.9829189 * fract(dot(fc, vec2f(0.06711056, 0.00583715)))); }

fn inside(g: vec2f) -> bool { return g.x > u.win.x && g.x < u.win.y && g.y > u.win.z && g.y < u.win.w; }
fn bar(g: vec2f) -> bool {
  let w = g - u.win.xz;
  let sz = u.win.yw - u.win.xz;
  if (w.x < 0.045 || w.x > sz.x - 0.045 || w.y < 0.045 || w.y > sz.y - 0.045) { return true; }
  let c = sz * 0.5;
  let f = abs((w + c * 0.5) - floor((w + c * 0.5) / c) * c - c * 0.5);
  return f.x < 0.017 || f.y < 0.015;
}
// Where the ray from `p` goes through the opening, and whether it does.
struct Way { at: vec2f, open: bool }
fn through(p: vec3f, d: vec3f) -> Way {
  let inv = 1.0 / d.x;
  let g0 = p + (u.more.z - p.x) * inv * d;
  let g1 = p + (u.more.z + u.more.w - p.x) * inv * d;
  var w = Way(g0.zy, false);
  if (d.x <= 0.0 || !inside(g0.zy) || !inside(g1.zy)) { return w; }
  for (var i = 0; i < 4; i++) {
    if (bar((p + (u.more.z + 0.10 + 0.01 * f32(i) - p.x) * inv * d).zy)) { return w; }
  }
  w.open = true;
  return w;
}
fn trees(q: vec2f, depth: f32, off: vec2f) -> vec3f {
  var t = vec3f(1.0);
  let edge = 0.5 / u.depth.z;
  for (var l = 0; l < 8; l++) {
    let d = u.depth.x + u.depth.y * pow((f32(l) + 0.5) / 8.0, 1.6667) - depth;
    let uv = clamp((q + d * off - u.span.xy) * u.span.zw, vec2f(edge), vec2f(1.0 - edge));
    t *= textureSampleLevel(pic, smp, (vec2f(f32(l & 3), f32(l >> 2u)) + uv) * vec2f(0.25, 0.5), 0.0).rgb;
  }
  return t;
}

@fragment fn light_fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let fc = vec2f(pos.x, u.res.z - pos.y);
  let p = vec3f(fc.x / u.res.x * u.wall.x + u.wall.y, fc.y / u.res.z * u.wall.z, 0.0);
  let depth = dot(p, u.s.xyz);
  let q = across(p);
  let rot = 2.0 * PI * spread(fc);
  let rays = u.air.w;
  let nc = floor(rays * 0.75);
  let na = rays - nc;
  var disc = vec3f(0.0);
  var aureole = vec3f(0.0);
  if (dot(u.sun.rgb, vec3f(1.0)) > 0.0) {
    for (var k = 0; k < 96; k++) {
      if (f32(k) >= rays) { break; }
      let core = f32(k) < nc;
      let fk = select(f32(k) - nc, f32(k), core) + 0.5;
      let r = select(u.disc.x + (u.disc.y - u.disc.x) * pow(fk / na, 1.35), sqrt(fk / nc) * u.disc.x, core);
      let th = fk * 2.39996 + rot + select(1.7, 0.0, core);
      let off = r * vec2f(cos(th), sin(th));
      let way = through(p, normalize(u.s.xyz + off.x * u.e1.xyz + off.y * u.e2.xyz));
      if (!way.open) { continue; }
      // Old glass bends the light a little and gathers it in places.
      let bend = 0.0016 * (vec2f(vn(way.at * 9.0 + 3.0), vn(way.at * 9.0 + 17.0)) - 0.5);
      let gather = 1.0 + 0.34 * (vn(way.at * 12.0) * 0.6 + vn(way.at * 27.0 + 5.0) * 0.4 - 0.5);
      let t = trees(q, depth, off + bend) * gather;
      if (core) { disc += t; } else { aureole += t; }
    }
  }
  let seen = (1.0 - u.disc.z) * disc / nc + u.disc.z * aureole / max(na, 1.0);
  var e = 0.0;
  for (var j = 0; j < 3; j++) {
    for (var i = 0; i < 3; i++) {
      let v = vec3f(u.more.z, u.win.z + (f32(j) + 0.5) * (u.win.w - u.win.z) / 3.0, u.win.x + (f32(i) + 0.5) * (u.win.y - u.win.x) / 3.0) - p;
      let r2 = dot(v, v);
      e += max(v.z, 0.0) * max(v.x, 0.0) / (r2 * r2);
    }
  }
  e *= (u.win.y - u.win.x) * (u.win.w - u.win.z) / 9.0 / PI;
  return vec4f(u.sun.rgb * seen + u.sky.rgb * e * u.sky.w + u.ambient.rgb, 1.0);
}

// Half the size, for the glare.
@fragment fn half_fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  return textureSampleLevel(pic, smp, pos.xy * 2.0 / vec2f(textureDimensions(pic)), 0.0);
}

fn lum(c: vec3f) -> f32 { return dot(c, vec3f(0.2126, 0.7152, 0.0722)); }
fn at(uv: vec2f, lod: f32) -> vec3f { return textureSampleLevel(pic, smp, uv, lod).rgb; }

@fragment fn glass_fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let fc = vec2f(pos.x, u.out.z - pos.y);
  let uv = pos.xy / u.out.xy;
  let px = fc / u.out.w;
  let size = vec2f(textureDimensions(pic));
  var l = at(uv, 0.0);
  if (u.more.x > 0.0) {
    let tx = 1.0 / size;
    l *= 0.16;
    for (var i = 0; i < 4; i++) {
      let e = vec2f(select(-1.0, 1.0, i < 2), select(-1.0, 1.0, i % 2 == 0));
      l += 0.09 * at(uv + tx * e * 1.5, 0.0) + 0.12 * at(uv + tx * select(vec2f(0.0, e.y * 1.6), vec2f(e.y * 1.6, 0.0), i < 2), 0.0);
    }
  }
  let glare = at(uv, 2.0) * 0.10 + at(uv, 3.5) * 0.09 + at(uv, 5.0) * 0.07 + at(uv, 7.0) * 0.05;
  // The melt: light that lets go of the glass. It fades exponentially, blurs as it fades, and its own colour is the
  // last thing to leave.
  let down = pos.y / u.out.w;
  let d = max(0.0, down - mix(u.melt.x, u.melt.y, smoothstep(u.melt.w, 1.0, uv.x))) / u.melt.z;
  let k = exp(-pow(d, 1.6)) * (1.0 - smoothstep(2.2, 3.1, d));
  let t = clamp(d / 2.1, 0.0, 1.0);
  let keep = pow(vec3f(k), u.melt_hue.rgb);
  let r = 0.062 * t * t + 0.004 * t;
  if (r > 0.0004) {
    let a0 = 2.0 * PI * spread(fc);
    let lod = max(u.more.x * 1.4, log2(r * size.x * 0.55 + 1e-4));
    var s = vec3f(0.0);
    for (var i = 0; i < 14; i++) {
      let f = f32(i) + 0.5;
      let a = f * 2.39996 + a0;
      s += at(uv + sqrt(f / 14.0) * r * vec2f(cos(a), -sin(a) * u.out.x / u.out.y), lod);
    }
    l = mix(l, s / 14.0, smoothstep(0.0, 0.12, t));
  }
  var c = (l * 0.84 + glare) * keep;
  c *= (0.95 + 0.1 * h1(floor(px * 1.6))) * (0.95 + 0.1 * vn(px * 0.035)) * (0.97 + 0.06 * vn(px * 0.31));
  // Dust, here and there.
  let cell = floor(px / 11.0);
  if (h1(cell + 3.7) > 0.975) {
    let far = length(px - (cell + 0.2 + 0.6 * h2(cell)) * 11.0);
    c += l * keep * keep * smoothstep(0.9, 0.2, far) * (0.3 + 0.9 * h1(cell + 9.1)) * smoothstep(0.15, 0.5, lum(l * keep));
  }
  let raw = c;
  c *= u.tone.y;
  var col = 1.0 - exp(-c * u.tone.x);
  col *= pow(1.0 + pow(max(lum(col), 1e-4) / u.tone.w, 4.0), -0.25);
  // The panel's edge catches the light.
  let hp = u.out.xz * 0.5;
  let rad = u.more.y * u.out.w;
  let qq = abs(fc - hp) - (hp - rad);
  let edge = max(-(length(max(qq, vec2f(0.0))) + min(max(qq.x, qq.y), 0.0) - rad) / u.out.w, 0.0);
  let rim = 1.0 - exp(-raw * u.tone.x * u.tone.z * exp(-edge / 1.25));
  col = max(col, rim * exp(-edge / 1.6));
  col += (spread(fc + 17.0) - 0.5) / 255.0;
  return vec4f(clamp(col, vec3f(0.0), vec3f(1.0)), 1.0);
}
