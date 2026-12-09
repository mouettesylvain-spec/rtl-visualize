// rtlv-render shaders: analytically anti-aliased rounded rects with soft shadows, wires
// (straight and quarter-arc segments) and coverage-atlas glyphs. All geometry is expanded to
// quads in physical pixels in the vertex stage (flat camera), so anti-aliasing is exactly one
// pixel wide at every zoom.

struct Globals {
    viewport: vec4<f32>, // w, h, px per world unit, time (s)
    cam: vec4<f32>,      // target x, y (scene-local), pixels per point, snap-to-pixel flag
    layer: vec4<f32>,    // front layer, light mix (0 dark, 1 light), global alpha, dim-others flag
    ids: vec4<u32>,      // hover, select, previous hover, flow flag
    anim: vec4<f32>,     // hover t, previous hover t, select t, far-zoom mix
    bg: vec4<f32>,
    surface: vec4<f32>,
    surface_alt: vec4<f32>,
    border: vec4<f32>,
    frame: vec4<f32>,
    grid: vec4<f32>,
    shadow: vec4<f32>,
    text: vec4<f32>,
    text_dim: vec4<f32>,
    wire: vec4<f32>,
    select: vec4<f32>,
    hover: vec4<f32>,
    hilite: vec4<f32>,
    fog: vec4<f32>,
    accent: array<vec4<f32>, 8>,
    bundle: array<vec4<f32>, 4>,
    tb: array<vec4<f32>, 10>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<storage, read> params: array<vec4<f32>>;
@group(0) @binding(2) var atlas: texture_2d<f32>;
@group(0) @binding(3) var atlas_s: sampler;
@group(0) @binding(4) var<storage, read> hl_bits: array<u32>;

const DEAD: vec4<f32> = vec4<f32>(3.0, 3.0, 3.0, 1.0);

const CARD: u32 = 0u;
const FRAME: u32 = 1u;
const GHOST: u32 = 2u;
const PORT: u32 = 3u;
const SOCKET: u32 = 4u;
const CHIP: u32 = 5u;
const ROW: u32 = 6u;
const TAG: u32 = 7u;
const SWATCH: u32 = 8u;
const RUBBER: u32 = 9u;
const NEW_OUTLINE: u32 = 10u;
const NEW_TAG: u32 = 11u;
const WARN_MARK: u32 = 12u;
const DIM_MARK: u32 = 13u;
const DASHED: u32 = 14u;
const DOTTED: u32 = 15u;
const SCREEN: u32 = 100u;

fn corner(vi: u32) -> vec2<f32> {
    var c = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    return c[vi];
}

// Mirrors lod::kind_weight in Rust.
fn kind_weight(k: u32, p: vec4<f32>) -> f32 {
    if (k == 0u || k == 6u) { return p.x; }
    if (k == 1u || k == 3u || k == 7u || k == 9u) { return p.x * p.y; }
    if (k == 2u || k == 5u || k == 8u) { return p.x * p.z; }
    return p.x * p.w;
}

// Per-instance opacity packed into the fractional part of `kind` (see morph.rs).
fn inst_alpha(k: f32) -> f32 {
    let f = fract(k);
    return select(1.0, min(f / 0.99, 1.0), f > 0.0);
}

// Mirrors labels::legibility.
fn legibility(em: f32) -> f32 {
    return smoothstep(6.2, 7.4, em);
}

fn fog_amount(layer: f32) -> f32 {
    return clamp((g.layer.x - layer - 1.0) * 0.3, 0.0, 0.75);
}

fn to_screen(w: vec2<f32>) -> vec2<f32> {
    return (w - g.cam.xy) * g.viewport.z + g.viewport.xy * 0.5;
}

fn to_clip(p: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(p.x / g.viewport.x * 2.0 - 1.0, 1.0 - p.y / g.viewport.y * 2.0, 0.0, 1.0);
}

fn paint(token: u32) -> vec3<f32> {
    if (token >= 48u) { return g.tb[(token - 48u) % 10u].rgb; }
    if (token >= 32u) { return g.accent[(token - 32u) % 8u].rgb; }
    if (token >= 16u) { return g.bundle[(token - 16u) % 4u].rgb; }
    if (token == 1u) { return g.text_dim.rgb; }
    if (token == 2u || token == 3u) { return g.wire.rgb; }
    if (token == 4u) { return g.grid.rgb; }
    return g.text.rgb;
}

fn sd_round_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// two bits per id: highlighted (trace), multi-selected
fn set_bits(id: u32) -> u32 {
    let w = id >> 4u;
    if (w >= arrayLength(&hl_bits)) { return 0u; }
    return (hl_bits[w] >> ((id & 15u) * 2u)) & 3u;
}

// x: hover amount, y: select amount, z: member of the highlight set (trace results)
fn states(id: u32) -> vec3<f32> {
    if (id == 0u) { return vec3<f32>(0.0, 0.0, 0.0); }
    var h = 0.0;
    if (id == g.ids.x) { h = g.anim.x; }
    else if (id == g.ids.z) { h = g.anim.y; }
    let bits = set_bits(id);
    var s = select(0.0, g.anim.z, id == g.ids.y);
    if ((bits & 2u) != 0u) { s = 1.0; }
    return vec3<f32>(h, s, select(0.0, 1.0, (bits & 1u) != 0u));
}

// Straight-alpha "source over destination".
fn over(src: vec4<f32>, dst: vec4<f32>) -> vec4<f32> {
    let a = src.a + dst.a * (1.0 - src.a);
    if (a <= 0.0) { return vec4<f32>(0.0, 0.0, 0.0, 0.0); }
    return vec4<f32>((src.rgb * src.a + dst.rgb * dst.a * (1.0 - src.a)) / a, a);
}

// ---------------------------------------------------------------- rects

struct RectOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) lp: vec2<f32>,
    @location(1) @interpolate(flat) hs: vec2<f32>,
    @location(2) @interpolate(flat) misc: vec4<f32>,   // radius, weight, fog, header (px)
    @location(3) @interpolate(flat) kinds: vec4<u32>,  // style, accent, id, kind
    @location(4) @interpolate(flat) global: f32,       // scene opacity (1 for screen overlays)
};

@vertex
fn vs_rect(
    @builtin(vertex_index) vi: u32,
    @location(0) rect: vec4<f32>,
    @location(1) mt: vec4<f32>,   // radius, layer, kind, accent
    @location(2) ids: vec3<u32>,  // id, owner, style
    @location(3) param: f32,
) -> RectOut {
    var o: RectOut;
    let screen = ids.z >= SCREEN;
    let st = ids.z % SCREEN;
    let kind = u32(mt.z);
    var w = inst_alpha(mt.z);
    if (!screen) {
        w = w * kind_weight(kind, params[ids.y]);
        // chips carry detail text (`param` = its em size): they come and go with it, so that
        // no empty pill is ever left behind
        if (kind == 3u) {
            w = w * (1.0 - g.anim.w);
            if (param > 0.0) { w = w * legibility(param * g.viewport.z / g.cam.z); }
        }
        // a boundary tag too low for a line of text is not drawn as a blank bar
        if (ids.z == TAG) { w = w * smoothstep(6.5, 7.5, rect.w * g.viewport.z / g.cam.z); }
        // ... and neither is its pin (`param` = tag height), so no column of unnamed dots
        if ((ids.z == PORT || ids.z == SOCKET) && param > 0.0) {
            w = w * smoothstep(6.5, 7.5, param * g.viewport.z / g.cam.z);
        }
    }
    o.pos = DEAD;
    o.lp = vec2<f32>(0.0, 0.0);
    o.hs = vec2<f32>(1.0, 1.0);
    o.misc = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    o.kinds = vec4<u32>(st, 0u, 0u, kind);
    o.global = select(g.layer.z, 1.0, screen);
    if (w < 0.01) { return o; }
    let ppp = g.cam.z;
    let z = select(g.viewport.z, 1.0, screen);
    var p0 = rect.xy;
    var p1 = rect.xy + rect.zw;
    if (!screen) {
        p0 = to_screen(p0);
        p1 = to_screen(p1);
        if (g.cam.w > 0.5 && (st == CARD || st == FRAME || st == GHOST || st == CHIP || st == TAG
            || st == DASHED || st == DOTTED)) {
            p0 = floor(p0 + vec2<f32>(0.5, 0.5));
            p1 = floor(p1 + vec2<f32>(0.5, 0.5));
        }
    }
    // warnings stay visible far out: never under 6 points, up to 8 while port rows have room
    if (st == WARN_MARK) {
        let own = p1.x - p0.x;
        let side = max(own, clamp(20.0 * z, 6.0 * ppp, 8.0 * ppp));
        let grow = vec2<f32>((side - own) * 0.5, (side - own) * 0.5);
        p0 = p0 - grow;
        p1 = p1 + grow;
    }
    var m = 2.0;
    let hl = states(ids.x);
    if (st == CARD || st == DASHED || st == DOTTED) { m = clamp(26.0 * z, 6.0 * ppp, 44.0 * ppp); }
    else if (st == TAG) { m = clamp(12.0 * z, 4.0 * ppp, 20.0 * ppp); }
    else if (st == PORT || st == SOCKET || st == SWATCH || st == WARN_MARK || st == DIM_MARK) {
        m = 4.0 * ppp;
    }
    else if (st == NEW_OUTLINE) { m = 4.0 * ppp; }
    if (hl.x + hl.y + hl.z > 0.0) { m = max(m, 14.0 * ppp); }
    let hs = (p1 - p0) * 0.5;
    let c = corner(vi) * 2.0 - vec2<f32>(1.0, 1.0);
    let lp = c * (hs + vec2<f32>(m, m));
    o.pos = to_clip(p0 + hs + lp);
    o.lp = lp;
    o.hs = hs;
    var fog = 0.0;
    if (!screen) { fog = fog_amount(mt.y); }
    o.misc = vec4<f32>(mt.x * z, w, fog, param * z);
    o.kinds = vec4<u32>(st, u32(mt.w), ids.x, kind);
    return o;
}

// Card, tag and ghost boxes: body, header band, border, shadow and state rings.
fn card(v: RectOut, d: f32, r: f32, hl: vec3<f32>) -> vec4<f32> {
    let ppp = g.cam.z;
    let st = v.kinds.x;
    let tag = st == TAG;
    let ghost = st == GHOST;
    var acc = g.accent[v.kinds.y % 8u].rgb;
    // testbench cards carry a kind token as their accent
    if (v.kinds.y >= 48u) { acc = paint(v.kinds.y); }
    var far = g.anim.w;
    var body = g.surface.rgb;
    var edge = g.border.rgb;
    if (tag) {
        far = 0.0;
        if (v.kinds.y >= 16u) {
            let c = paint(v.kinds.y);
            body = mix(body, c, 0.07);
            edge = mix(edge, c, 0.45);
        }
    }
    let header = v.misc.w;
    var div = 0.0;
    if (!tag && header > 0.0) {
        let y = v.lp.y + v.hs.y;
        body = mix(body, g.surface_alt.rgb, clamp(header - y + 0.5, 0.0, 1.0));
        if (header < 2.0 * v.hs.y - 2.0 * ppp) {
            div = clamp(ppp * 0.5 + 0.5 - abs(y - header), 0.0, 1.0);
        }
        body = mix(body, g.border.rgb, div * (1.0 - far));
    }
    if (!tag && !ghost) {
        body = mix(body, mix(g.surface.rgb, acc, 0.13), far);
        edge = mix(edge, acc, 0.55 * far);
    }
    // the outline pattern of testbench states: dashes (conditional) or dots (run time only)
    var pattern = 1.0;
    if (st == DASHED || st == DOTTED) {
        let along = select(v.lp.x, v.lp.y, v.hs.x - abs(v.lp.x) < v.hs.y - abs(v.lp.y));
        if (st == DASHED) {
            pattern = clamp((0.3 - abs(fract(along / (11.0 * ppp)) - 0.5)) * 11.0 * ppp + 0.5, 0.0, 1.0);
        } else {
            pattern = clamp((0.22 - abs(fract(along / (6.0 * ppp)) - 0.5)) * 6.0 * ppp + 0.5, 0.0, 1.0);
        }
        edge = mix(edge, mix(g.text_dim.rgb, acc, 0.5), 0.8);
    }
    var bw = ppp;
    if (st == DASHED || st == DOTTED) { bw = 1.6 * ppp; }
    edge = mix(edge, g.hover.rgb, hl.x);
    bw = bw + 0.4 * ppp * hl.x;
    if (hl.z > 0.0) { edge = g.hilite.rgb; bw = 2.0 * ppp; }
    if (hl.y > 0.0) { edge = mix(edge, g.select.rgb, hl.y); bw = max(bw, ppp * (1.0 + hl.y)); }
    let cov = clamp(0.5 - d, 0.0, 1.0);
    let inner = clamp(d + bw + 0.5, 0.0, 1.0);
    var fa = 1.0;
    if (ghost) {
        fa = 0.55;
        let dash = step(0.45, fract((v.lp.x + v.lp.y) / (9.0 * ppp)));
        edge = mix(body, g.text_dim.rgb, dash);
        if (hl.x + hl.y + hl.z > 0.0) { edge = mix(g.hover.rgb, g.select.rgb, step(0.5, hl.y)); }
    }
    var shape = vec4<f32>(mix(body, edge, inner), mix(fa, 1.0, inner) * cov);
    if (pattern < 1.0 && hl.x + hl.y + hl.z == 0.0) {
        // gaps of the outline show the body
        shape = vec4<f32>(mix(body, edge, inner * pattern), cov);
    }

    var out = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    if (!ghost && d > -r - 2.0) {
        let z = g.viewport.z;
        let big = select(1.0, 0.45, tag);
        let blur = clamp(20.0 * z * big, 4.0 * ppp, 36.0 * ppp) * (1.0 + 0.3 * hl.x);
        let off = clamp(7.0 * z * big, 1.0 * ppp, 12.0 * ppp) * (1.0 + 0.5 * hl.x);
        let ds = sd_round_box(v.lp - vec2<f32>(0.0, off), v.hs, r);
        let soft = 1.0 - smoothstep(-blur * 0.5, blur, ds);
        let contact = 1.0 - smoothstep(-ppp, 3.0 * ppp, sd_round_box(v.lp - vec2<f32>(0.0, ppp), v.hs, r));
        let sa = g.shadow.a * (soft * soft * (0.85 + 0.3 * hl.x) + 0.35 * contact);
        out = vec4<f32>(g.shadow.rgb, clamp(sa, 0.0, 0.85));
    }
    // dark theme: faint halo on hover
    if (hl.x > 0.0) {
        let a = exp(-max(d, 0.0) / (5.0 * ppp)) * 0.22 * hl.x * (1.0 - 0.6 * g.layer.y);
        out = over(vec4<f32>(g.hover.rgb, a), out);
    }
    if (hl.z > 0.0) {
        let a = exp(-max(d, 0.0) / (5.0 * ppp)) * (0.34 - 0.14 * g.layer.y);
        out = over(vec4<f32>(g.hilite.rgb, a), out);
    }
    if (hl.y > 0.0) {
        let a = clamp(3.0 * ppp - abs(d - 2.5 * ppp) + 0.5, 0.0, 1.0) * 0.34 * hl.y;
        out = over(vec4<f32>(g.select.rgb, a), out);
    }
    out.a = out.a * (1.0 - cov);
    return over(shape, out);
}

// Equilateral-ish triangle pointing up, filling the square of half size `s`.
fn sd_triangle(p: vec2<f32>, s: f32) -> f32 {
    let base = p.y - 0.86 * s;
    // outward normal of the right flank, from the apex (0, -s) to (s, 0.86 s)
    let n = normalize(vec2<f32>(1.86, -1.0));
    let flank = dot(vec2<f32>(abs(p.x), p.y + s), n);
    return max(base, flank);
}

// Unconnected markers: shape tells the severity, filled / hollow whether all or part.
fn marker(v: RectOut, hl: vec3<f32>, hot: vec3<f32>, heat: f32) -> vec4<f32> {
    let ppp = g.cam.z;
    let s = min(v.hs.x, v.hs.y);
    let warn = v.kinds.x == WARN_MARK;
    var d: f32;
    if (warn) { d = sd_triangle(v.lp, s); }
    else { d = (abs(v.lp.x) + abs(v.lp.y) - 0.92 * s) * 0.7071; }
    var ink = g.text_dim.rgb;
    if (warn) { ink = g.accent[3].rgb; }
    if (heat > 0.0) { ink = mix(ink, hot, heat); }
    let partial = v.misc.w > 0.0;
    let c = clamp(0.5 - d, 0.0, 1.0);
    var fill = ink;
    if (partial) {
        let ring = clamp(d + max(0.22 * s, 1.1 * ppp) + 0.5, 0.0, 1.0);
        fill = mix(g.surface.rgb, ink, ring);
    }
    if (warn && !partial && s > 3.4 * ppp) {
        // the "!" cut out of a filled triangle
        let bar = max(abs(v.lp.x) - max(0.11 * s, 0.55 * ppp), abs(v.lp.y - 0.06 * s) - 0.28 * s);
        let dot = length(v.lp - vec2<f32>(0.0, 0.61 * s)) - max(0.13 * s, 0.65 * ppp);
        let mark = clamp(0.5 - min(bar, dot), 0.0, 1.0);
        fill = mix(fill, g.surface.rgb, mark);
    }
    // a surface-coloured casing separates it from wires and borders and hides the pin dot
    // underneath
    let casing = clamp(0.5 - min(d - 1.5 * ppp, length(v.lp) - 0.8 * s - ppp), 0.0, 1.0);
    var col = over(vec4<f32>(fill, c), vec4<f32>(g.surface.rgb, casing));
    if (heat > 0.0) {
        let a = exp(-max(d, 0.0) / (4.0 * ppp)) * 0.45 * heat * (1.0 - c);
        col = over(col, vec4<f32>(hot, a));
    }
    return col;
}

@fragment
fn fs_rect(v: RectOut) -> @location(0) vec4<f32> {
    let st = v.kinds.x;
    let ppp = g.cam.z;
    let r = clamp(v.misc.x, 0.0, min(v.hs.x, v.hs.y));
    let d = sd_round_box(v.lp, v.hs, r);
    let cov = clamp(0.5 - d, 0.0, 1.0);
    var hl = states(v.kinds.z);
    // identity swatches (param > 0) keep their colour in every state
    if (st == SWATCH && v.misc.w > 0.0) { hl = vec3<f32>(0.0, 0.0, 0.0); }
    var hot = g.hilite.rgb;
    if (hl.x > 0.0) { hot = g.hover.rgb; }
    if (hl.y > 0.0) { hot = g.select.rgb; }
    let heat = max(hl.x, max(hl.y, hl.z));
    var col = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    // the marker overlays do not react to the state of the item they mark
    if (st == NEW_OUTLINE || st == NEW_TAG) { hl = vec3<f32>(0.0, 0.0, 0.0); }

    if (st == NEW_OUTLINE) {
        // dashed line on a background-coloured casing, faint tint inside
        let along = select(v.lp.x, v.lp.y, v.hs.x - abs(v.lp.x) < v.hs.y - abs(v.lp.y));
        let dash = clamp((0.32 - abs(fract(along / (10.0 * ppp)) - 0.5)) * 10.0 * ppp + 0.5, 0.0, 1.0);
        let casing = clamp(2.6 * ppp - abs(d) + 0.5, 0.0, 1.0);
        let line = clamp(1.25 * ppp - abs(d) + 0.5, 0.0, 1.0);
        col = vec4<f32>(g.accent[2].rgb, 0.08 * cov);
        col = over(vec4<f32>(g.bg.rgb, 0.85 * casing), col);
        col = over(vec4<f32>(g.accent[2].rgb, line * dash), col);
    } else if (st == NEW_TAG) {
        let rim = clamp(0.5 - (d - 1.2 * ppp), 0.0, 1.0);
        col = over(vec4<f32>(g.accent[2].rgb, cov), vec4<f32>(g.bg.rgb, rim));
    } else if (st == CARD || st == GHOST || st == TAG || st == DASHED || st == DOTTED) {
        col = card(v, d, r, hl);
    } else if (st == WARN_MARK || st == DIM_MARK) {
        col = marker(v, hl, hot, heat);
    } else if (st == RUBBER) {
        let inner = clamp(d + ppp + 0.5, 0.0, 1.0);
        col = vec4<f32>(g.select.rgb, mix(0.12, 0.9, inner) * cov);
    } else if (st == FRAME) {
        var edge = g.border.rgb;
        var bw = ppp;
        if (hl.z > 0.0) { edge = g.hilite.rgb; bw = 1.5 * ppp; }
        if (hl.y > 0.0) { edge = mix(edge, g.select.rgb, hl.y); bw = 1.5 * ppp; }
        let inner = clamp(d + bw + 0.5, 0.0, 1.0);
        col = vec4<f32>(mix(g.frame.rgb, edge, inner), mix(0.62, 1.0, inner) * cov);
    } else if (st == PORT || st == SWATCH) {
        let grow = 1.4 * ppp * heat;
        let rad = min(v.hs.x, v.hs.y);
        let dc = length(v.lp) - rad - grow;
        let c = clamp(0.5 - dc, 0.0, 1.0);
        var fill = paint(v.kinds.y);
        if (heat > 0.0) { fill = mix(fill, hot, heat); }
        if (v.kinds.y == 3u) {
            let ring = clamp(dc + 1.4 * ppp + 0.5, 0.0, 1.0);
            fill = mix(g.surface.rgb, fill, ring);
        }
        col = vec4<f32>(fill, c);
        if (st == PORT) {
            let halo = clamp(0.5 - (dc - 1.6 * ppp), 0.0, 1.0);
            col = over(col, vec4<f32>(g.surface.rgb, halo));
        }
        if (heat > 0.0) {
            let a = exp(-max(dc, 0.0) / (4.0 * ppp)) * 0.45 * heat * (1.0 - c);
            col = over(col, vec4<f32>(hot, a));
        }
    } else if (st == SOCKET) {
        var fill = paint(v.kinds.y);
        if (heat > 0.0) { fill = mix(fill, hot, 0.75 * heat); }
        // two grooves: "this connector carries several wires"
        let gy = abs(abs(v.lp.y) - v.hs.y * 0.27);
        let groove = clamp(max(v.hs.y * 0.055, 0.45 * ppp) - gy + 0.5, 0.0, 1.0)
            * step(abs(v.lp.x), v.hs.x * 0.55) * step(5.0 * ppp, v.hs.y);
        fill = mix(fill, g.surface.rgb, groove * 0.8);
        col = vec4<f32>(fill, cov);
        let halo = clamp(0.5 - (d - 1.6 * ppp), 0.0, 1.0);
        col = over(col, vec4<f32>(g.surface.rgb, halo));
        if (heat > 0.0) {
            let a = exp(-max(d, 0.0) / (4.0 * ppp)) * 0.45 * heat * (1.0 - cov);
            col = over(col, vec4<f32>(hot, a));
        }
    } else if (st == CHIP) {
        let c = paint(v.kinds.y);
        var fill = mix(g.surface.rgb, c, 0.12 + 0.06 * g.layer.y);
        var edge = mix(g.surface.rgb, c, 0.55);
        if (v.kinds.y == 1u) { fill = g.surface_alt.rgb; edge = g.border.rgb; }
        if (heat > 0.0) { edge = mix(edge, hot, heat); fill = mix(fill, hot, 0.14 * heat); }
        let inner = clamp(d + ppp + 0.5, 0.0, 1.0);
        col = vec4<f32>(mix(fill, edge, inner), cov);
    } else if (st == ROW) {
        col = vec4<f32>(hot, (0.11 * hl.x + 0.17 * hl.y + 0.05 * hl.z * (1.0 - hl.y)) * cov);
    }
    var a = col.a * v.misc.y * v.global;
    if (a < 0.003) { discard; }
    return vec4<f32>(mix(col.rgb, g.fog.rgb, v.misc.z), a);
}

@fragment
fn fs_rect_pick(v: RectOut) -> @location(0) vec4<u32> {
    let r = clamp(v.misc.x, 0.0, min(v.hs.x, v.hs.y));
    var grow = 0.0;
    if (v.kinds.x == PORT || v.kinds.x == SOCKET || v.kinds.x == SWATCH
        || v.kinds.x == WARN_MARK || v.kinds.x == DIM_MARK) {
        grow = min(3.0 * g.cam.z, 0.6 * min(v.hs.x, v.hs.y));
    }
    let d = sd_round_box(v.lp, v.hs, r) - grow;
    if (d > 0.0 || v.misc.y < 0.2 || v.kinds.z == 0u) { discard; }
    return vec4<u32>(v.kinds.z, 0u, 0u, 0u);
}

// ---------------------------------------------------------------- wires

struct EdgeOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) lp: vec2<f32>,                          // line: (along, across); arc: quadrant coords
    @location(1) @interpolate(flat) geom: vec4<f32>,     // length | radius, half width, weight, fog
    @location(2) @interpolate(flat) kinds: vec4<u32>,    // kind, accent, id, shape
    @location(3) @interpolate(flat) dist: f32,           // px along the wire at the segment start
};

@vertex
fn vs_edge(
    @builtin(vertex_index) vi: u32,
    @location(0) p: vec4<f32>,
    @location(1) mt: vec4<f32>,   // width, layer, kind, accent
    @location(2) ids: vec3<u32>,  // id, owner, shape
    @location(3) ex: vec3<f32>,   // dist, ctr
) -> EdgeOut {
    var o: EdgeOut;
    let kind = u32(mt.z);
    var w = kind_weight(kind, params[ids.y]) * inst_alpha(mt.z);
    // dashed leads of logic stubs (kind CHIP) follow the stub text (9.5 em, metrics::STUB_SIZE)
    if (kind == 3u) { w = w * (1.0 - g.anim.w) * legibility(9.5 * g.viewport.z / g.cam.z); }
    o.pos = DEAD;
    o.lp = vec2<f32>(0.0, 0.0);
    o.geom = vec4<f32>(1.0, 1.0, 0.0, 0.0);
    let shape = ids.z & 3u;
    o.kinds = vec4<u32>(kind, 0u, 0u, ids.z);
    o.dist = 0.0;
    if (w < 0.01) { return o; }
    let ppp = g.cam.z;
    let z = g.viewport.z;
    let lo = min(0.62 * mt.x, 3.0) * ppp;
    let hi = max(2.4 * mt.x, 3.0) * ppp;
    let st = states(ids.x);
    let hw = 0.5 * clamp(mt.x * z, lo, hi) + 0.55 * ppp * max(st.x, max(st.y, st.z));
    var m = 2.0;
    if (st.x + st.y + st.z > 0.0) { m = 10.0 * ppp; }
    let a = to_screen(p.xy);
    let b = to_screen(p.zw);
    let c = corner(vi);
    var wp: vec2<f32>;
    var len: f32;
    if (shape == 2u) {
        let ctr = to_screen(ex.yz);
        let u = a - ctr;
        let v = b - ctr;
        let rad = length(u);
        if (rad < 0.01) { return o; }
        let e1 = u / rad;
        let e2 = v / max(length(v), 0.01);
        o.lp = c * (rad + hw + m);
        wp = ctr + e1 * o.lp.x + e2 * o.lp.y;
        len = rad;
    } else {
        len = length(b - a);
        var dir = vec2<f32>(1.0, 0.0);
        if (len > 1e-4) { dir = (b - a) / len; }
        let n = vec2<f32>(-dir.y, dir.x);
        var ext = 0.0;
        if (shape == 0u) { ext = hw + m; }
        let s = mix(-ext, len + ext, c.x);
        let t = mix(-(hw + m), hw + m, c.y);
        o.lp = vec2<f32>(s, t);
        wp = a + dir * s + n * t;
    }
    o.pos = to_clip(wp);
    o.geom = vec4<f32>(len, hw, w, fog_amount(mt.y));
    o.kinds = vec4<u32>(kind, u32(mt.w), ids.x, ids.z);
    o.dist = ex.x * z;
    return o;
}

// (signed distance to the stroke, position along the segment)
fn edge_dist(v: EdgeOut) -> vec2<f32> {
    if ((v.kinds.w & 3u) == 2u) {
        let d = abs(length(v.lp) - v.geom.x) - v.geom.y;
        return vec2<f32>(d, atan2(v.lp.y, v.lp.x) * v.geom.x);
    }
    let s = v.lp.x;
    let q = vec2<f32>(s - clamp(s, 0.0, v.geom.x), v.lp.y);
    return vec2<f32>(length(q) - v.geom.y, s);
}

@fragment
fn fs_edge(v: EdgeOut) -> @location(0) vec4<f32> {
    let ds = edge_dist(v);
    let d = ds.x;
    let ppp = g.cam.z;
    var cov = clamp(0.5 - d, 0.0, 1.0);
    let hl = states(v.kinds.z);
    let bundle = v.kinds.x == 5u;
    var col = g.wire.rgb;
    if (bundle) { col = g.bundle[0].rgb; }
    if (v.kinds.y != 0u) { col = paint(v.kinds.y); }
    var alpha = 1.0;
    if (g.layer.w > 0.5 && hl.x + hl.y + hl.z == 0.0) { alpha = 0.22; }
    var glow = vec3<f32>(0.0, 0.0, 0.0);
    var ga = 0.0;
    if (hl.z > 0.0) { col = g.hilite.rgb; glow = col; ga = 0.45; }
    if (hl.x > 0.0) {
        if (bundle) { col = mix(col, g.text.rgb, 0.22 * hl.x); } else { col = mix(col, g.hover.rgb, hl.x); }
        glow = col;
        ga = max(ga, 0.35 * hl.x);
    }
    if (hl.y > 0.0) { col = mix(col, g.select.rgb, hl.y); glow = col; ga = max(ga, 0.5 * hl.y); }
    if (g.ids.w != 0u && hl.z > 0.0) {
        let period = 16.0 * ppp;
        let ph = fract((v.dist + ds.y - g.viewport.w * 34.0 * ppp) / period);
        let dash = smoothstep(0.0, 0.15, ph) * (1.0 - smoothstep(0.35, 0.5, ph));
        col = mix(col, mix(vec3<f32>(1.0, 1.0, 1.0), g.bg.rgb, g.layer.y), 0.7 * dash);
    }
    // stroke pattern flags (seg::DASHED / seg::DOTTED), along the whole wire
    if ((v.kinds.w & 12u) != 0u && hl.x + hl.y + hl.z == 0.0) {
        let along = v.dist + ds.y;
        var on = 1.0;
        if ((v.kinds.w & 4u) != 0u) {
            on = clamp((0.3 - abs(fract(along / (12.0 * ppp)) - 0.5)) * 12.0 * ppp + 0.5, 0.0, 1.0);
        } else {
            let period = max(4.0 * v.geom.y, 5.0 * ppp);
            on = clamp((0.25 - abs(fract(along / period) - 0.5)) * period + 0.5, 0.0, 1.0);
        }
        cov = cov * on;
    }
    var out = vec4<f32>(col, cov);
    if (ga > 0.0) {
        let a = exp(-max(d, 0.0) / (3.5 * ppp)) * ga * (1.0 - cov);
        out = over(out, vec4<f32>(glow, a));
    }
    let a = out.a * v.geom.z * alpha * g.layer.z;
    if (a < 0.003) { discard; }
    return vec4<f32>(mix(out.rgb, g.fog.rgb, v.geom.w), a);
}

@fragment
fn fs_edge_pick(v: EdgeOut) -> @location(0) vec4<u32> {
    if (edge_dist(v).x > 3.5 * g.cam.z || v.geom.z < 0.2 || v.kinds.z == 0u) { discard; }
    return vec4<u32>(v.kinds.z, 0u, 0u, 0u);
}

// ---------------------------------------------------------------- glyphs (screen space)

struct GlyphOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
};

@vertex
fn vs_glyph(
    @builtin(vertex_index) vi: u32,
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) slant: vec4<f32>,  // slant, baseline y
) -> GlyphOut {
    var o: GlyphOut;
    let c = corner(vi);
    var p = rect.xy + c * rect.zw;
    p.x = p.x + slant.x * (slant.y - p.y);
    o.pos = to_clip(p);
    o.uv = mix(uv.xy, uv.zw, c);
    o.color = color;
    return o;
}

@fragment
fn fs_glyph(v: GlyphOut) -> @location(0) vec4<f32> {
    let c = textureSample(atlas, atlas_s, v.uv).r;
    // Gamma-space blending thins light-on-dark and fattens dark-on-light text; compensate.
    let cov = pow(c, mix(0.82, 1.08, g.layer.y));
    let a = cov * v.color.a;
    if (a < 0.004) { discard; }
    return vec4<f32>(v.color.rgb, a);
}
