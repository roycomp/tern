// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Home's GLSL ES 3.00 sources, with the GPU spike's conventions (`crate::glass`, whose down
//! pass and full-screen triangle Home uses as they are; its up pass Home has its own of,
//! [`UP_FS`], blended for the frost): pixels top-down, the first row in
//! memory at window row 0 and texture v 0, colours premultiplied. Positions are in pixels of
//! the 1080p frame (`u_view`), mapped onto the target whatever its size (`u_fb`).
//!
//! Every program ends through the output's curve (`encode`): sRGB as it is on an SDR output;
//! on a PQ or HLG output (an HDR file playing) the colours are made linear, moved to BT.2020's
//! primaries and put at ITU-R BT.2408's reference white (203 cd/m², 75% HLG), so the UI
//! neither glares nor greys out over HDR video.
//!
//! Corners are superellipses (an L4 norm; a capsule's ends are one round curve each; `g2box`): where a
//! corner meets a straight side its curvature is zero, as the side's is, so the outline is curvature-continuous (G2), never the
//! visible kink of a circular arc. Its gradient is exact, so the glass's normal (for the bend
//! and the light) is smooth all round the rim.

/// The shared functions, after each fragment shader's declarations.
macro_rules! common {
    () => {
        "uniform int u_transfer;
vec3 encode(vec3 c) {
    if (u_transfer == 0) {
        return c;
    }
    vec3 lin = pow(max(c, vec3(0.0)), vec3(2.2));
    lin = mat3(0.6274, 0.0691, 0.0164, 0.3293, 0.9195, 0.0880, 0.0433, 0.0114, 0.8956) * lin;
    if (u_transfer == 1) {
        vec3 y = pow(lin * (203.0 / 10000.0), vec3(0.1593017578125));
        return pow((0.8359375 + 18.8515625 * y) / (1.0 + 18.6875 * y), vec3(78.84375));
    }
    vec3 e = lin * 0.2646;
    vec3 lo = sqrt(3.0 * e);
    vec3 hi = 0.17883277 * log(max(12.0 * e - 0.28466892, 1e-6)) + 0.55991073;
    return mix(lo, hi, step(vec3(1.0 / 12.0), e));
}
vec4 out_color(vec4 c) {
    if (c.a <= 0.0) {
        return vec4(0.0);
    }
    if (u_transfer == 0) {
        return c;
    }
    return vec4(encode(c.rgb / c.a) * c.a, c.a);
}
"
    };
}

/// Home's background where no picture shows: plain black (the user, 2026-12-16), through
/// the output's curve like everything else.
pub const BACKGROUND_FS: &str = concat!(
    "#version 300 es
precision highp float;
in vec2 v_uv;
out vec4 o_color;
",
    common!(),
    "void main() {
    o_color = vec4(encode(vec3(0.0)), 1.0);
}
"
);

/// The shapes' vertices: pixels of the 1080p frame to clip space.
pub const SHAPE_VS: &str = "#version 300 es
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_local;
layout(location = 2) in vec2 a_size;
layout(location = 3) in vec4 a_params;
layout(location = 4) in vec4 a_color;
layout(location = 5) in float a_opacity;
layout(location = 6) in vec2 a_uv;
uniform vec2 u_view;
out vec2 v_uv;
out vec2 v_local;
out vec2 v_size;
flat out vec4 v_params;
out vec4 v_color;
flat out float v_opacity;
out float v_y;
void main() {
    v_local = a_local;
    v_size = a_size;
    v_params = a_params;
    v_color = a_color;
    v_opacity = a_opacity;
    v_y = a_pos.y;
    v_uv = a_uv;
    gl_Position = vec4(a_pos / u_view * 2.0 - 1.0, 0.0, 1.0);
}
";

/// The glass's vertices: the shapes' ([`SHAPE_VS`]), and how much the glass darkens what is
/// behind it for its white words to read, one number for the whole piece (`v_shade`, 1 where
/// it leaves it as it is).
///
/// It is measured here, at the piece's corners, not for each pixel: a few points spread over
/// it, read from the blurred picture the glass samples anyway, at the level of detail whose
/// texels are about as far apart as the points, so nearly all of what is behind counts and
/// none of what is beside it. So it costs a few dozen reads a piece, asks nothing back from
/// the GPU, needs no timer, and follows a cross-fade or a moving bubble frame by frame. The
/// lighter points count for more (a mean of fourth powers): half a white picture behind a
/// bubble is as hard on its words as a whole one.
pub fn glass_vs() -> String {
    const MAIN: &str = "void main() {\n";
    let measure = "uniform sampler2D u_blur;
flat out float v_shade;
float shade_of(vec2 at, vec2 size) {
    vec2 cell = size / vec2(LENS_SHADE_ACROSS, LENS_SHADE_DOWN);
    float lod = clamp(log2(max(0.5 * min(cell.x, cell.y) / LENS_TEXEL, 1.0)), 0.0, LENS_LOD_MAX);
    float sum = 0.0;
    for (float y = 0.5; y < LENS_SHADE_DOWN; y += 1.0) {
        for (float x = 0.5; x < LENS_SHADE_ACROSS; x += 1.0) {
            vec3 c = textureLod(u_blur, (at + cell * vec2(x, y)) / u_view, lod).rgb;
            float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
            sum += l * l * l * l;
        }
    }
    float light = sqrt(sqrt(sum / (LENS_SHADE_ACROSS * LENS_SHADE_DOWN)));
    return min(1.0, LENS_SHADE_ABOVE / max(light, 1e-3));
}
";
    SHAPE_VS.replace(
        MAIN,
        &[
            crate::lens::glsl().as_str(),
            measure,
            MAIN,
            // glass over video samples nothing (`v_params.w`): it is dark enough as it is
            "    v_shade = a_params.w > 0.5 ? 1.0 : shade_of(a_pos - a_local * a_size, a_size);\n",
        ]
        .concat(),
    )
}

/// The shapes' declarations and shared functions, before the lens's constants
/// (`crate::lens`).
const SHAPE_FS_HEAD: &str = concat!(
    "#version 300 es
precision highp float;
in vec2 v_local;
in vec2 v_size;
flat in vec4 v_params;
in vec4 v_color;
flat in float v_opacity;
flat in float v_shade;
in float v_y;
in vec2 v_uv;
uniform sampler2D u_blur;
// a picture's draw binds its picture where the glass's capture would be (unit 0): a picture
// is drawn on its own (`crate::levels`), never with glass
uniform sampler2D u_pic;
uniform vec2 u_view;
uniform vec2 u_fb;
uniform float u_alpha;
uniform vec2 u_fade;
uniform float u_frost;
out vec4 o_color;
",
    common!(),
);

/// The shapes: glass, shadows, fills, the stand-in art, progress, pictures (`scene::Kind`): its
/// declarations, the lens's numbers (`crate::lens`) and its body.
pub fn shape_fs() -> String {
    [SHAPE_FS_HEAD, &crate::lens::glsl(), SHAPE_FS_BODY].concat()
}

/// The declaration of the glass's darkening ([`glass_vs`]), a constant in the other groups'
/// programs, whose vertices ([`SHAPE_VS`]) don't give it.
const SHADE_IN: &str = "flat in float v_shade;\n";

/// The groups of shape kinds, each with a program of its own ([`group_fs`]): by what a kind
/// reads and how long its part of the shader is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// No texture: shadows, fills, progress bars.
    Flat,
    /// A picture, or a tile's stand-in art.
    Picture,
    Glass,
    Rating,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Flat, Group::Picture, Group::Glass, Group::Rating];

    /// The group of a kind's number (`scene::Kind::code`).
    pub fn of(code: f32) -> Group {
        match code.round() as i32 {
            0 => Group::Glass,
            1 | 2 | 4 => Group::Flat,
            6 | 7 => Group::Rating,
            _ => Group::Picture,
        }
    }

    /// Its place in [`Group::ALL`].
    pub fn index(self) -> usize {
        match self {
            Group::Flat => 0,
            Group::Picture => 1,
            Group::Glass => 2,
            Group::Rating => 3,
        }
    }

    /// The kinds' numbers its program keeps a branch for (the picture's is the last `else`).
    fn keeps(self, kind: i32) -> bool {
        Group::of(kind as f32) == self
    }
}

/// `fs` with the output's curve a constant in place of the uniform: the compiler keeps
/// that curve's arithmetic alone.
pub fn with_transfer(fs: &str, transfer: i32) -> String {
    fs.replace(
        "uniform int u_transfer;",
        &format!("const int u_transfer = {transfer};"),
    )
}

/// The shapes' fragment shader for one group of kinds and one curve of the output, made
/// of the whole text ([`shape_fs`]): only that group's kinds keep their branch (the others'
/// conditions are `false`, so the compiler drops them and what only they use), and the
/// curve is a constant ([`with_transfer`]). The whole text is no program any more: one
/// program that switched on the kind and the curve for every pixel was a fifth slower on
/// the Pi 5's V3D than these (2026-12-20, 2970 frames, none differing).
///
/// None where the text no longer has the places this edits (a test says so).
pub fn group_fs(group: Group, transfer: i32) -> Option<String> {
    const RATING: &str = "    } else if (kind == 6) {";
    const PICTURE: &str = "    } else {\n        // a picture (premultiplied";
    let mut fs = shape_fs();
    if fs.matches(RATING).count() != 1 || fs.matches(PICTURE).count() != 1 {
        return None;
    }
    for kind in [0, 1, 2, 3, 4, 6, 7] {
        if !group.keeps(kind) {
            fs = fs.replace(&format!("kind == {kind}"), "false");
        }
    }
    if !group.keeps(5) {
        fs = fs.replace(
            PICTURE,
            "    } else if (false) {\n        // a picture (premultiplied",
        );
    }
    if group != Group::Glass {
        // only the glass's vertices measure it (`glass_vs`)
        fs = fs.replace(SHADE_IN, "const float v_shade = 1.0;\n");
    }
    Some(with_transfer(&fs, transfer))
}

/// The flat inside of a box-like piece of glass, for a pane's turn (`crate::once`): what the
/// glass's branch of the shapes' shader comes to at least
/// [`glass_inside_inset`] pixels in from every side, where the bevel's slope, the bend, the
/// softness and what the rim gathers are all 0 and the outline covers fully. One sample of
/// what is beneath, a touch magnified, and the material; no outline, no lens. A small
/// program of its own, so the GPU runs it as it runs a plain picture's.
///
/// The normal there is (0, 0, 1) put through `normalize` as the whole shader does it, at
/// run time (`u_weight` is 1: a constant would be folded by the compiler, and what a GPU
/// makes of `normalize` is its own), so the light and the shade come out the same.
pub fn glass_inside_fs(transfer: i32) -> String {
    let main = "void main() {
    float a = v_params.z;
    vec2 size = v_size;
    vec2 p = v_local * size - size * 0.5;
    vec3 nrm = normalize(vec3(0.0, 0.0, u_weight));
    vec3 light_dir = normalize(vec3(-0.45, -0.89, 1.2));
    float shade = dot(nrm, light_dir) - light_dir.z;
    float sheen = (1.0 - nrm.z) * (1.0 - nrm.z);
    float lit = LENS_LIGHT * (1.0 + a) * max(shade, 0.0) + LENS_SHEEN * sheen;
    float dark = 1.0 + LENS_SHADE * min(shade, 0.0);
    float fr = clamp(u_frost, 0.0, 1.0);
    float scale = u_fb.x / u_view.x;
    vec2 lim = max(size * 0.5 - vec2(LENS_INSET), vec2(0.0));
    vec2 q = p * (1.0 - LENS_MAGNIFY);
    vec2 o = gl_FragCoord.xy - p * scale;
    vec3 col = textureLod(u_blur, (o + clamp(q, -lim, lim) * scale) / u_fb, 0.0).rgb * v_shade;
    col = max(mix(vec3(dot(col, vec3(0.2126, 0.7152, 0.0722))), col,
        1.0 + LENS_SATURATE * fr), vec3(0.0));
    col = mix(col, v_color.rgb, v_color.a * mix(0.15, 1.0, fr));
    col = col * (1.0 + (0.05 + 0.10 * a) * mix(0.3, 1.0, fr))
        + (0.022 + 0.03 * a) * mix(0.2, 1.0, fr);
    col += (1.0 - v_local.y) * 0.035 * mix(0.25, 1.0, fr);
    col = col * dark + vec3(lit);
    float f = u_alpha * v_opacity;
    if (u_fade.y > u_fade.x) {
        f *= smoothstep(u_fade.x, u_fade.y, v_y);
    }
    o_color = out_color(vec4(col, 1.0) * f);
}
";
    let fs = [
        SHAPE_FS_HEAD,
        "uniform float u_weight;\n",
        &crate::lens::glsl(),
        main,
    ]
    .concat();
    with_transfer(&fs, transfer)
}

/// How far in from every side of a box-like piece of glass `w` by `h` with corners of
/// `radius` its flat inside begins ([`glass_inside_fs`]): past the corners' curve and past
/// the lens's soft zone (`crate::lens`), and a pixel more. None for a capsule, which has no
/// flat inside to speak of, or a shape too small to have one.
pub fn glass_inside_inset(w: f32, h: f32, radius: f32) -> Option<f32> {
    let least = 0.5 * w.min(h);
    let r = radius.min(least);
    if r > 0.95 * least {
        return None;
    }
    let bevel = crate::lens::bevel(w, h);
    let inset = (r.max(crate::lens::SOFT_ZONE * bevel.max(1e-3)) + 2.0).ceil();
    (inset * 2.0 + 16.0 <= w.min(h)).then_some(inset)
}

/// The shapes' body, after the lens's constants.
const SHAPE_FS_BODY: &str =
    "// a rounded box with superellipse (L4) corners centred at the origin: its signed distance
// (pixels, negative inside) and its outward normal
float g2box(vec2 p, vec2 half_size, float r, out vec2 n) {
    float least = min(half_size.x, half_size.y);
    r = min(r, least);
    vec2 s = vec2(p.x < 0.0 ? -1.0 : 1.0, p.y < 0.0 ? -1.0 : 1.0);
    if (r > 0.95 * least) {
        // a capsule: each end is one curve, (u/a)^m + (v/r)^2 = 1, u along the capsule and
        // v across it. Across (power 2) the tip is round like a circle's, with no flat
        // side; along (m > 2) the curvature falls to zero where the end meets the straight
        // side, so the outline stays curvature-continuous (G2), which a half circle is not.
        // The end is a little longer than a half circle's so it looks as round.
        bool wide = half_size.x >= half_size.y;
        float len = wide ? half_size.x : half_size.y;
        float u = wide ? abs(p.x) : abs(p.y);
        float v = wide ? abs(p.y) : abs(p.x);
        // a box as long as it is wide is a circle (no straight side to meet): m = 2
        float m = mix(2.0, 2.7, smoothstep(r, 1.3 * r, len));
        float a = min(1.18 * r, len);
        float cu = u - (len - a);
        vec2 g;
        float d;
        if (cu > 0.0) {
            float t = cu / a;
            float f = sqrt(pow(t, m) + (v / r) * (v / r));
            d = (f - 1.0) * r;
            g = vec2(0.5 * m * pow(t, m - 1.0) / a, v / (r * r));
        } else {
            d = v - r;
            g = vec2(0.0, 1.0);
        }
        g = wide ? g : g.yx;
        n = normalize(s * max(g, vec2(1e-6)));
        return d;
    }
    // a corner small beside its box: a superellipse (L4), curvature zero at both joins
    vec2 q = abs(p) - (half_size - vec2(r));
    if (q.x > 0.0 && q.y > 0.0) {
        vec2 q2 = q * q;
        float l = sqrt(sqrt(q2.x * q2.x + q2.y * q2.y));
        n = normalize(s * q2 * q);
        return l - r;
    }
    n = q.x > q.y ? vec2(s.x, 0.0) : vec2(0.0, s.y);
    return max(q.x, q.y) - r;
}
float cover(float d) {
    return clamp(0.5 - d / max(fwidth(d), 1e-3), 0.0, 1.0);
}
vec3 hsv(float h, float s, float v) {
    vec3 k = clamp(abs(fract(h + vec3(0.0, 2.0, 1.0) / 3.0) * 6.0 - 3.0) - 1.0, 0.0, 1.0);
    return v * mix(vec3(1.0), k, s);
}
// the lens's bevel (crate::lens): its width for a shape, its slope `inside` pixels in
float lens_bevel(vec2 size) {
    return max(min(0.5 * min(size.x, size.y) * LENS_BEVEL, LENS_BEVEL_MAX), 0.0);
}
float lens_slope(float inside, float bevel) {
    float u = 1.0 - clamp(inside / max(bevel, 1e-3), 0.0, 1.0);
    float ease = smoothstep(0.0, LENS_EASE, u);
    return min(u / sqrt(max(1.0 - u * u, 1e-6)) * ease, LENS_SLOPE_MAX);
}
// the way the lens bends at `p`, outward: from the shape's core (its long middle line, a
// point for a square), so a rounded end bends round its own centre, all along the rim with
// no break at a corner; on the core itself the outline's normal
vec2 lens_away(vec2 p, vec2 half_size, vec2 n) {
    float m = min(half_size.x, half_size.y);
    vec2 away = p - clamp(p, -(half_size - vec2(m)), half_size - vec2(m));
    return dot(away, away) > 1e-6 ? normalize(away) : n;
}
// the ratings' icons (crate::ratings::Glyph), Tern's own drawings: `q` runs from -1 to 1
// across the square, y down. Each part is laid over what is under it; in the all-white
// look a part cuts a thin gap round itself instead, so the drawing still reads in one colour
vec4 put(vec4 under, float d, vec3 col, float gap, bool mono) {
    float k = cover(d);
    float cut = cover(d - gap);
    if (mono) {
        return vec4(k) + under * (1.0 - cut);
    }
    return vec4(col * k, k) + under * (1.0 - k);
}
float circ(vec2 p, vec2 c, float r) {
    return length(p - c) - r;
}
float blend_min(float a, float b, float k) {
    float h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0);
    return mix(b, a, h) - k * h * (1.0 - h);
}
float stroke(vec2 p, vec2 a, vec2 b, float r) {
    vec2 pa = p - a;
    vec2 ba = b - a;
    float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    return length(pa - ba * h) - r;
}
// a five-pointed star, a point up: its tips `ro` from the middle, its notches `ri`
float star5(vec2 p, float ro, float ri) {
    float seg = 1.2566371;
    float a = atan(p.x + 1e-5, -p.y);
    a = abs(mod(a + 0.5 * seg, seg) - 0.5 * seg);
    vec2 q = length(p) * vec2(cos(a), sin(a));
    vec2 t = vec2(ro, 0.0);
    vec2 e = ri * vec2(cos(0.5 * seg), sin(0.5 * seg)) - t;
    vec2 w = q - t;
    float h = clamp(dot(w, e) / dot(e, e), 0.0, 1.0);
    float d = length(w - e * h);
    return e.x * w.y - e.y * w.x > 0.0 ? -d : d;
}
// a tub, wider at its opening (`top`) than at its foot (`bot`), its half widths `wt`, `wb`
float tub(vec2 p, float top, float bot, float wt, float wb) {
    float u = clamp((p.y - top) / (bot - top), 0.0, 1.0);
    float slope = (wt - wb) / (bot - top);
    float dx = (abs(p.x) - mix(wt, wb, u)) / sqrt(1.0 + slope * slope);
    return max(dx, max(top - p.y, p.y - bot));
}
const vec3 SPLAT[7] = vec3[7](
    vec3(0.30, 0.66, 0.22), vec3(1.20, 0.60, 0.17), vec3(2.05, 0.70, 0.24),
    vec3(2.95, 0.58, 0.16), vec3(3.80, 0.68, 0.22), vec3(4.70, 0.60, 0.18),
    vec3(5.55, 0.70, 0.20));
const vec3 CORN_UP[5] = vec3[5](
    vec3(-0.44, -0.24, 0.25), vec3(0.44, -0.24, 0.25), vec3(-0.19, -0.48, 0.27),
    vec3(0.20, -0.50, 0.26), vec3(0.00, -0.76, 0.21));
const vec3 CORN_OUT[5] = vec3[5](
    vec3(0.46, 0.70, 0.19), vec3(0.78, 0.76, 0.15), vec3(0.56, 0.40, 0.17),
    vec3(0.86, 0.48, 0.12), vec3(0.30, 0.12, 0.15));
vec4 rating_icon(int which, vec2 q, bool mono) {
    const float GAP = 0.11;
    vec4 c = vec4(0.0);
    if (which == 0) {
        // a tomato: its body, a gleam on it, its leaves and stalk
        float body = (length((q - vec2(0.0, 0.16)) / vec2(0.90, 0.78)) - 1.0) * 0.78;
        c = put(c, body, vec3(0.88, 0.18, 0.12), GAP, mono);
        if (!mono) {
            float gleam = (length((q - vec2(-0.42, -0.06)) / vec2(0.14, 0.22)) - 1.0) * 0.14;
            float g = cover(gleam) * 0.45;
            c.rgb = mix(c.rgb, vec3(c.a), g);
        }
        float leaf = star5(q - vec2(0.0, -0.56), 0.50, 0.18) - 0.03;
        leaf = min(leaf, stroke(q, vec2(0.0, -0.6), vec2(0.16, -0.96), 0.08));
        c = put(c, leaf, vec3(0.30, 0.64, 0.20), GAP, mono);
    } else if (which == 1) {
        // a splat: a blob, its arms, and drops thrown off
        float d = circ(q, vec2(0.0, 0.02), 0.46);
        for (int i = 0; i < 7; i++) {
            vec3 s = SPLAT[i];
            d = blend_min(d, circ(q, vec2(sin(s.x), -cos(s.x)) * s.y, s.z), 0.18);
        }
        d = min(d, circ(q, vec2(0.80, -0.78), 0.10));
        d = min(d, circ(q, vec2(-0.90, 0.56), 0.08));
        d = min(d, circ(q, vec2(0.66, 0.90), 0.07));
        c = put(c, d, vec3(0.44, 0.70, 0.20), GAP, mono);
    } else if (which == 2 || which == 3) {
        // a popcorn tub, striped, full; or tipped over on its side, the corn spilt
        bool up = which == 2;
        vec3 red = up ? vec3(0.86, 0.15, 0.15) : vec3(0.55, 0.32, 0.30);
        vec3 paper = up ? vec3(0.97, 0.95, 0.91) : vec3(0.70, 0.68, 0.65);
        vec3 corn = up ? vec3(1.00, 0.91, 0.60) : vec3(0.76, 0.70, 0.55);
        vec3 edge = corn * 0.70;
        float scale = up ? 1.0 : 0.78;
        vec2 t = up ? q : vec2(dot(q - vec2(0.02, 0.30), vec2(0.24, 0.97)),
            dot(q - vec2(0.02, 0.30), vec2(-0.97, 0.24))) / scale;
        float body = tub(t, -0.10, 0.95, 0.66, 0.44) * scale;
        float hw = mix(0.66, 0.44, clamp((t.y + 0.10) / 1.05, 0.0, 1.0));
        float st = (t.x / hw + 1.0) * 2.5;
        float dd = abs(fract((st - 0.5) * 0.5 + 0.5) - 0.5) * 2.0;
        float fw = max(fwidth(st), 1e-3);
        float stripe_red = clamp(0.5 - (dd - 0.5) / fw, 0.0, 1.0);
        float seam = clamp(0.5 - (abs(dd - 0.5) - 0.09) / fw, 0.0, 1.0);
        if (up) {
            for (int i = 0; i < 5; i++) {
                vec3 kn = CORN_UP[i];
                float d = circ(q, kn.xy, kn.z);
                c = put(c, d - 0.05, edge, 0.0, mono);
                c = put(c, d, corn, GAP, mono);
            }
        }
        float k = cover(body);
        float cut = cover(body - GAP);
        if (mono) {
            float a = k * (1.0 - seam);
            c = vec4(a) + c * (1.0 - cut);
        } else {
            vec3 col = mix(paper, red, stripe_red);
            c = vec4(col * k, k) + c * (1.0 - k);
        }
        if (!up) {
            for (int i = 0; i < 5; i++) {
                vec3 kn = CORN_OUT[i];
                float d = circ(q, kn.xy, kn.z);
                c = put(c, d - 0.05, edge, 0.0, mono);
                c = put(c, d, corn, GAP, mono);
            }
        }
    } else {
        // a star badge: a rounded square, a star in it
        vec2 n;
        float badge = g2box(q, vec2(0.86), 0.36, n);
        c = put(c, badge, vec3(0.97, 0.74, 0.10), GAP, mono);
        float star = star5(q - vec2(0.0, 0.05), 0.66, 0.27) - 0.04;
        float s = cover(star);
        c = mono ? c * (1.0 - s) : vec4(mix(c.rgb, vec3(0.10, 0.07, 0.02) * c.a, s), c.a);
    }
    return c;
}
void main() {
    int kind = int(v_params.y + 0.5);
    float a = v_params.z;
    float b = v_params.w;
    vec2 size = v_size;
    vec2 p = v_local * size - size * 0.5;
    vec2 n;
    vec4 c = vec4(0.0);
    if (kind == 0) {
        // glass: a slab with its rim rounded over (crate::lens)
        float d = g2box(p, size * 0.5, v_params.x, n);
        float k = cover(d);
        float inside = max(-d, 0.0);
        float bevel = lens_bevel(size);
        float slope = lens_slope(inside, bevel);
        // the bevel's normal: the outline's, tilted outward by the slope; lit from the top
        // left, in front: brighter where it faces the light, darker where it turns away
        vec3 nrm = normalize(vec3(n * slope, 1.0));
        vec3 light_dir = normalize(vec3(-0.45, -0.89, 1.2));
        float shade = dot(nrm, light_dir) - light_dir.z;
        float sheen = (1.0 - nrm.z) * (1.0 - nrm.z);
        float facing = dot(n, light_dir.xy / length(light_dir.xy));
        // the rim of light: a pixel or two, brightest where the edge faces the light, and on
        // the far side too, as a lens catches it
        float line = exp(-inside / (1.1 + 0.4 * a));
        float rim = line * (0.18 + 0.50 * max(facing, 0.0) + 0.30 * max(-facing, 0.0));
        rim *= 1.0 + 0.8 * a;
        float lit = LENS_LIGHT * (1.0 + a) * max(shade, 0.0) + LENS_SHEEN * sheen;
        float dark = 1.0 + LENS_SHADE * min(shade, 0.0);
        vec3 col;
        // the frost: at 1 Home's full look; towards 0 the tint, the lift and the sheen fade
        // (the backdrop's blur with them, `frost.rs`), the bend, rim and bevel stay
        float fr = clamp(u_frost, 0.0, 1.0);
        if (b > 0.5) {
            // nothing to sample beneath: a still translucent layer with its painted light,
            // kept dark enough for its words over a bright picture
            col = (v_color.rgb + vec3(rim + lit * 0.6)) * dark;
            float alpha = mix(v_color.a * mix(0.45, 1.0, fr), 1.0, min(1.0, rim + lit));
            c = vec4(col * alpha, alpha) * k;
        } else {
            // what is beneath, through the lens: on the flat nearly in place, a touch
            // magnified (one sample); through the bevel bent inward, past the middle towards
            // the far side, and always soft (four samples spread round the bent point, the
            // wider the further it is bent, so what the rim mirrors is a glow, never crisp
            // or speckled, even unfrosted). Every sample stays inside the shape's box, the
            // region its capture holds.
            float scale = u_fb.x / u_view.x;
            float shift = min(LENS_DEPTH * bevel * slope, LENS_REACH * min(size.x, size.y));
            vec2 lim = max(size * 0.5 - vec2(LENS_INSET), vec2(0.0));
            vec2 way = lens_away(p, size * 0.5, n);
            vec2 q = p * (1.0 - LENS_MAGNIFY) - way * shift;
            vec2 o = gl_FragCoord.xy - p * scale;
            // the softness eases in from a little inside the bevel, so the band it bends in
            // has a soft inner edge
            float zone = clamp(1.0 - inside / (LENS_SOFT_ZONE * max(bevel, 1e-3)), 0.0, 1.0);
            float soft = LENS_SOFT * zone * zone * (3.0 - 2.0 * zone) + LENS_SOFT_SHIFT * shift;
            if (soft > 0.0) {
                // four taps round the bent point, each from the level of detail as coarse as
                // the softness (the texture's levels: `render.rs`), so together a smooth blur
                float lod = clamp(log2(max(soft / LENS_TEXEL, 1.0)), 0.0, LENS_LOD_MAX);
                vec2 u1 = (way + vec2(-way.y, way.x)) * (0.35 * soft);
                vec2 u2 = vec2(-u1.y, u1.x);
                col = textureLod(u_blur, (o + clamp(q + u1, -lim, lim) * scale) / u_fb, lod).rgb;
                col += textureLod(u_blur, (o + clamp(q - u1, -lim, lim) * scale) / u_fb, lod).rgb;
                col += textureLod(u_blur, (o + clamp(q + u2, -lim, lim) * scale) / u_fb, lod).rgb;
                col += textureLod(u_blur, (o + clamp(q - u2, -lim, lim) * scale) / u_fb, lod).rgb;
                col *= 0.25;
            } else {
                col = textureLod(u_blur, (o + clamp(q, -lim, lim) * scale) / u_fb, 0.0).rgb;
            }
            // darkened where it is too light for white words (`glass_vs`), all of it alike
            col *= v_shade;
            // the material: what shows through a little more vivid, as frosted as the glass;
            // the bevel gathers its light (more vivid, brighter, less tinted), so what it
            // bends in keeps its colour while the flat is frosted
            float gather = min(slope / LENS_RIM_SLOPE, 1.0);
            col = max(mix(vec3(dot(col, vec3(0.2126, 0.7152, 0.0722))), col,
                1.0 + LENS_SATURATE * fr + LENS_RIM_VIVID * gather), vec3(0.0));
            col *= 1.0 + LENS_RIM_GAIN * gather;
            col = mix(col, v_color.rgb,
                v_color.a * mix(0.15, 1.0, fr) * (1.0 - LENS_RIM_CLEAR * gather));
            col = col * (1.0 + (0.05 + 0.10 * a) * mix(0.3, 1.0, fr))
                + (0.022 + 0.03 * a) * mix(0.2, 1.0, fr);
            col += (1.0 - v_local.y) * 0.035 * mix(0.25, 1.0, fr);
            col = col * dark + vec3(rim + lit);
            c = vec4(col, 1.0) * k;
        }
    } else if (kind == 1) {
        // a soft shadow (or glow) of the shape inside the quad
        float spread = max(a, 1.0);
        float d = g2box(p, max(size * 0.5 - vec2(spread), vec2(1.0)), v_params.x, n);
        float s = 1.0 - smoothstep(-spread * 0.4, spread, d);
        c = v_color * s * s;
    } else if (kind == 2) {
        float d = g2box(p, size * 0.5, v_params.x, n);
        c = v_color * cover(d);
    } else if (kind == 3) {
        // a tile's stand-in art
        float d = g2box(p, size * 0.5, v_params.x, n);
        vec3 c2 = hsv(a, 0.6, 0.42);
        float t = clamp(dot(v_local, vec2(0.65, 0.35)), 0.0, 1.0);
        vec3 col = mix(v_color.rgb, c2, smoothstep(0.0, 1.0, t));
        col += 0.20 * exp(-4.0 * length(v_local - vec2(0.15 + 0.4 * b, 0.05)));
        col *= 0.93 + 0.07 * sin((v_local.x * 2.0 - v_local.y) * 5.0 + b * 6.283);
        col = mix(col, col * 0.30, smoothstep(0.30, 1.0, v_local.y));
        c = vec4(col, 1.0) * cover(d);
    } else if (kind == 4) {
        // a progress bar: the part done full, the rest faint
        float d = g2box(p, size * 0.5, v_params.x, n);
        float done = step(v_local.x, a);
        c = v_color * cover(d) * mix(0.25, 1.0, done);
    } else if (kind == 6) {
        // a rating's icon (above), in the square inside the quad
        vec2 q = p / (0.5 * min(size.x, size.y));
        c = rating_icon(int(a + 0.5), q, b > 0.5) * v_color;
    } else if (kind == 7) {
        // a circle filled clockwise from its top as far as `a`, its ends round
        float line = 0.5 * v_params.x;
        float mid = 0.5 * min(size.x, size.y) - line;
        float whole = abs(length(p) - mid) - line;
        float turn = fract(atan(p.x, -p.y) / 6.2831853 + 1.0);
        vec2 end = mid * vec2(sin(a * 6.2831853), -cos(a * 6.2831853));
        float ends = min(length(p - vec2(0.0, -mid)), length(p - end)) - line;
        float done = a >= 1.0 || turn <= a ? whole : ends;
        c = v_color * max(0.25 * cover(whole), cover(done));
    } else {
        // a picture (premultiplied, as the core decodes it), clipped by the same outline as
        // the rest, darkened toward its foot (a) and its left (b) for words over it
        float d = g2box(p, size * 0.5, v_params.x, n);
        vec4 t = texture(u_pic, v_uv);
        float foot = a * smoothstep(0.30, 1.0, v_local.y);
        float side = b * (1.0 - smoothstep(0.0, 0.6, v_local.x));
        t.rgb *= 1.0 - clamp(foot + side, 0.0, 0.92);
        c = t * v_color * cover(d);
    }
    float f = u_alpha * v_opacity;
    if (u_fade.y > u_fade.x) {
        f *= smoothstep(u_fade.x, u_fade.y, v_y);
    }
    o_color = out_color(c * f);
}
";

/// A plain picture (a poster, a still, a logo, a backdrop; a sheet of the ground or its
/// blurred copy, `crate::ground`): square, no outline to clip by, so no distance field: its
/// texture (premultiplied) times the colour, darkened toward its foot (`a`) and its left
/// (`b`) for words over it, at the shape's and the layer's opacity. With the shapes' vertex
/// layout ([`SHAPE_VS`]); a program of its own, small, so the GPU runs it with all its threads
/// (the shapes' program, with the glass in it, holds more registers).
pub const PLAIN_FS: &str = concat!(
    "#version 300 es
precision highp float;
in vec2 v_local;
in vec2 v_size;
flat in vec4 v_params;
in vec4 v_color;
flat in float v_opacity;
in float v_y;
in vec2 v_uv;
uniform sampler2D u_pic;
uniform float u_alpha;
uniform vec2 u_fade;
out vec4 o_color;
",
    common!(),
    "void main() {
    vec4 t = texture(u_pic, v_uv);
    float dark = v_params.z * smoothstep(0.30, 1.0, v_local.y)
        + v_params.w * (1.0 - smoothstep(0.0, 0.6, v_local.x));
    t.rgb *= 1.0 - clamp(dark, 0.0, 0.92);
    float f = u_alpha * v_opacity;
    if (u_fade.y > u_fade.x) {
        f *= smoothstep(u_fade.x, u_fade.y, v_y);
    }
    o_color = out_color(t * v_color * f);
}
"
);

/// The ground's vertices where a shade lies over it ([`GROUND_FS`]): the shapes' own, and each
/// one's place in the shade (`scene::Shade`: 0 at its middle, 1 at its reach, right and up of
/// it; and in its corner's), which the fragments are given ready made.
pub const GROUND_VS: &str = "#version 300 es
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_local;
layout(location = 3) in vec4 a_params;
layout(location = 5) in float a_opacity;
layout(location = 6) in vec2 a_uv;
uniform vec2 u_view;
uniform vec2 u_shade_at;
uniform vec2 u_shade_per;
out vec2 v_uv;
out vec4 v_shade;
out float v_down;
flat out float v_foot;
flat out float v_opacity;
void main() {
    v_uv = a_uv;
    v_shade = vec4((a_pos - u_shade_at) * u_shade_per, a_pos * SHADE_CORNER);
    v_down = a_local.y;
    v_foot = a_params.z;
    v_opacity = a_opacity;
    gl_Position = vec4(a_pos / u_view * 2.0 - 1.0, 0.0, 1.0);
}
";

/// [`GROUND_VS`] with the shade's numbers in it.
pub fn ground_vs() -> String {
    let [right, down] = crate::scene::Shade::CORNER;
    let per = format!("vec2({:.8}, {:.8})", 1.0 / right, 1.0 / down);
    GROUND_VS.replace("SHADE_CORNER", &per)
}

/// A backdrop with the shade a hero's words lie in over it (`scene::Shade`): its picture (white:
/// a backdrop has no colour of its own), darkened toward its foot as the plain program darkens
/// it and by the shade, all in the one draw that lays it: no layer blended over the frame. The
/// shade falls off over the square of the distance, so that it takes no root.
///
/// Dithered: what it writes is 8 bits a channel, and over a dark or an even picture a fall-off
/// this long would show each step as a line. Half a step of noise either way (Jimenez's
/// interleaved gradient noise, from a talk on Call of Duty's renderer, SIGGRAPH 2014) hides
/// them, still from frame to frame, and leaves a value that is a whole step as it is.
pub const GROUND_FS: &str = concat!(
    "#version 300 es
precision highp float;
in vec2 v_uv;
in vec4 v_shade;
in float v_down;
flat in float v_foot;
flat in float v_opacity;
uniform sampler2D u_pic;
uniform float u_alpha;
uniform vec2 u_shade;
out vec4 o_color;
",
    common!(),
    "void main() {
    vec2 q = max(v_shade.xy, 0.0);
    vec2 w = max(1.0 - vec2(dot(q, q), dot(v_shade.zw, v_shade.zw)), 0.0);
    w *= w * vec2(3.0 - 2.0 * w.x, 1.0) * u_shade;
    vec4 t = texture(u_pic, v_uv);
    t.rgb *= (1.0 - v_foot * smoothstep(0.30, 1.0, v_down)) * (1.0 - w.x) * (1.0 - w.y);
    o_color = out_color(t * (u_alpha * v_opacity));
    float n = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
    o_color.rgb += (n - 0.5) / 255.0;
}
"
);

/// The blur's up pass (the dual filter's: eight taps half a source texel out, `u_step`), its
/// result weighted by `u_weight` so that, blended over the target, it is mixed with what the
/// target held: the frost's step between two blur levels (`crate::frost::BlurPlan`). At 1,
/// the plain up pass.
pub const UP_FS: &str = "#version 300 es
precision highp float;
in vec2 v_uv;
uniform sampler2D u_src;
uniform vec2 u_step;
uniform float u_weight;
out vec4 o_color;
void main() {
    vec2 h = u_step;
    vec4 s = texture(u_src, v_uv + vec2(-2.0 * h.x, 0.0));
    s += texture(u_src, v_uv + vec2(-h.x, h.y)) * 2.0;
    s += texture(u_src, v_uv + vec2(0.0, 2.0 * h.y));
    s += texture(u_src, v_uv + vec2(h.x, h.y)) * 2.0;
    s += texture(u_src, v_uv + vec2(2.0 * h.x, 0.0));
    s += texture(u_src, v_uv + vec2(h.x, -h.y)) * 2.0;
    s += texture(u_src, v_uv + vec2(0.0, -2.0 * h.y));
    s += texture(u_src, v_uv + vec2(-h.x, -h.y)) * 2.0;
    o_color = s / 12.0 * u_weight;
}
";

/// The glyphs' vertices.
pub const TEXT_VS: &str = "#version 300 es
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;
uniform vec2 u_view;
out vec2 v_uv;
out vec4 v_color;
out float v_y;
void main() {
    v_uv = a_uv;
    v_color = a_color;
    v_y = a_pos.y;
    gl_Position = vec4(a_pos / u_view * 2.0 - 1.0, 0.0, 1.0);
}
";

/// Text: the atlas's coverage times the colour.
pub const TEXT_FS: &str = concat!(
    "#version 300 es
precision highp float;
in vec2 v_uv;
in vec4 v_color;
in float v_y;
uniform sampler2D u_atlas;
uniform float u_alpha;
uniform vec2 u_fade;
out vec4 o_color;
",
    common!(),
    "void main() {
    float f = u_alpha;
    if (u_fade.y > u_fade.x) {
        f *= smoothstep(u_fade.x, u_fade.y, v_y);
    }
    o_color = out_color(v_color * texture(u_atlas, v_uv).a * f);
}
"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shaders_are_glsl_es_3_and_write_their_output() {
        let ground_vs = ground_vs();
        assert!(ground_vs.contains("vec2(0.00100000, 0.00303030)"));
        let glass_vs = glass_vs();
        for vs in [SHAPE_VS, TEXT_VS, ground_vs.as_str(), glass_vs.as_str()] {
            assert!(vs.starts_with("#version 300 es\n"));
            assert!(vs.contains("gl_Position ="));
            assert_eq!(vs.matches('{').count(), vs.matches('}').count());
        }
        // the glass's vertices are the shapes' and its darkening, which only its programs take
        assert!(glass_vs.contains("v_shade = a_params.w > 0.5 ? 1.0 :"));
        assert!(glass_vs.contains(&format!("flat out{}", &SHADE_IN["flat in".len()..])));
        assert!(!SHAPE_VS.contains("v_shade"));
        assert!(glass_inside_fs(0).contains(SHADE_IN));
        assert!(UP_FS.contains("u_weight") && UP_FS.contains("o_color ="));
        let shape_fs = shape_fs();
        assert!(shape_fs.contains("uniform float u_frost;"));
        assert!(shape_fs.contains("uniform sampler2D u_pic;") && SHAPE_VS.contains("v_uv = a_uv;"));
        assert!(PLAIN_FS.contains("uniform sampler2D u_pic;") && !PLAIN_FS.contains("g2box"));
        for fs in [
            BACKGROUND_FS,
            shape_fs.as_str(),
            TEXT_FS,
            PLAIN_FS,
            GROUND_FS,
        ] {
            assert!(fs.starts_with("#version 300 es\nprecision highp float;\n"));
            assert!(fs.contains("o_color ="));
            assert!(fs.contains("uniform int u_transfer;"));
            assert_eq!(fs.matches('{').count(), fs.matches('}').count());
            assert_eq!(fs.matches('(').count(), fs.matches(')').count());
        }
        // a group's shader is made of the whole text
        for g in Group::ALL {
            let fs = group_fs(g, 1).expect("the places to edit");
            assert!(fs.contains("const int u_transfer = 1;") && !fs.contains("uniform int"));
            assert_eq!(fs.contains(SHADE_IN), g == Group::Glass);
            assert!(fs.contains(" float v_shade"), "{g:?}");
            assert_eq!(fs.matches('{').count(), fs.matches('}').count());
            // its own kinds' branches kept, the others' gone
            let kept: Vec<i32> = [0, 1, 2, 3, 4, 6, 7]
                .into_iter()
                .filter(|k| fs.contains(&format!("kind == {k}")))
                .collect();
            let picture = fs.contains("    } else {\n        // a picture (premultiplied");
            match g {
                Group::Flat => assert_eq!((kept, picture), (vec![1, 2, 4], false)),
                Group::Picture => assert_eq!((kept, picture), (vec![3], true)),
                Group::Glass => assert_eq!((kept, picture), (vec![0], false)),
                Group::Rating => assert_eq!((kept, picture), (vec![6, 7], false)),
            }
            assert_eq!(Group::ALL[g.index()], g);
        }
        // every kind is in one group
        for k in [
            crate::scene::Kind::Glass,
            crate::scene::Kind::Shadow,
            crate::scene::Kind::Fill,
            crate::scene::Kind::Art,
            crate::scene::Kind::Progress,
            crate::scene::Kind::Picture,
            crate::scene::Kind::Rating,
            crate::scene::Kind::Ring,
        ] {
            let g = Group::of(k.code());
            assert_eq!(Group::ALL.iter().filter(|x| **x == g).count(), 1);
        }
        assert_eq!(
            Group::of(crate::scene::Kind::Picture.code()),
            Group::Picture
        );
        assert_eq!(Group::of(crate::scene::Kind::Art.code()), Group::Picture);
        assert!(with_transfer(PLAIN_FS, 2).contains("const int u_transfer = 2;"));
        assert!(with_transfer(TEXT_FS, 0).contains("const int u_transfer = 0;"));
        // every kind of shape has its branch
        for k in [
            "kind == 0",
            "kind == 1",
            "kind == 2",
            "kind == 3",
            "kind == 4",
            "kind == 6",
            "kind == 7",
        ] {
            assert!(shape_fs.contains(k), "{k}");
        }
        // the vertex layout matches the scene's
        for (loc, _) in crate::scene::SHAPE_ATTRIBUTES {
            assert!(SHAPE_VS.contains(&format!("layout(location = {loc})")));
        }
        for (loc, _) in crate::scene::GLYPH_ATTRIBUTES {
            assert!(TEXT_VS.contains(&format!("layout(location = {loc})")));
        }
    }

    #[test]
    fn the_glass_s_flat_inside_begins_past_its_corners_and_its_soft_zone() {
        // Settings' pane: its bevel is the widest (34), the soft zone 1.6 of it, corners 56
        assert_eq!(glass_inside_inset(1728.0, 880.0, 56.0), Some(58.0));
        // square corners: the soft zone alone
        assert_eq!(glass_inside_inset(1728.0, 880.0, 0.0), Some(57.0));
        // a capsule, and a box too small to have a flat inside
        assert_eq!(glass_inside_inset(440.0, 56.0, 28.0), None);
        assert_eq!(glass_inside_inset(120.0, 100.0, 12.0), Some(28.0));
        assert_eq!(glass_inside_inset(40.0, 40.0, 8.0), None);
        // the program: the glass's sample and material without its outline or its lens
        let fs = glass_inside_fs(0);
        for part in [
            "normalize(vec3(0.0, 0.0, u_weight))",
            "LENS_MAGNIFY",
            "LENS_SATURATE * fr",
            "textureLod(u_blur",
        ] {
            assert!(fs.contains(part), "{part}");
        }
        for part in ["g2box", "fwidth", "lens_slope", "LENS_RIM_GAIN"] {
            assert!(
                !fs.contains(&format!("{part}(")) && !fs.contains(&format!("{part} *")),
                "{part}"
            );
        }
        assert_ne!(glass_inside_fs(1), fs, "a program a curve");
    }
}
