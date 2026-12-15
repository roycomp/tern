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

/// Home's background: a deep gradient with soft coloured light and two thin luminous arcs,
/// something for the glass to bend; dithered against banding. Drawn at the frame's size, and
/// once at a quarter of it for the blur.
pub const BACKGROUND_FS: &str = concat!(
    "#version 300 es
precision highp float;
in vec2 v_uv;
out vec4 o_color;
",
    common!(),
    "float hash(vec2 p) {
    return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453);
}
vec3 blob(vec2 q, vec2 c, vec2 r, vec3 col) {
    vec2 d = (q - c) / r;
    return col * exp(-dot(d, d));
}
float arc(vec2 q, vec2 c, float r, float w) {
    float d = length(q - c) - r;
    return exp(-d * d / (w * w));
}
void main() {
    vec2 q = vec2(v_uv.x * 16.0 / 9.0, v_uv.y);
    vec3 c = mix(vec3(0.040, 0.050, 0.095), vec3(0.020, 0.028, 0.055), v_uv.y);
    c += blob(q, vec2(0.30, 0.10), vec2(0.70, 0.50), vec3(0.06, 0.20, 0.30));
    c += blob(q, vec2(1.50, 0.22), vec2(0.65, 0.50), vec3(0.24, 0.10, 0.34));
    c += blob(q, vec2(1.25, 1.00), vec2(0.80, 0.42), vec3(0.30, 0.14, 0.05));
    c += blob(q, vec2(0.35, 1.00), vec2(0.70, 0.38), vec3(0.04, 0.12, 0.26));
    c += vec3(0.10, 0.13, 0.18) * arc(q, vec2(1.95, 1.55), 1.30, 0.012);
    c += vec3(0.12, 0.08, 0.14) * arc(q, vec2(-0.30, -0.70), 1.25, 0.018);
    c += (hash(gl_FragCoord.xy) - 0.5) / 255.0;
    o_color = vec4(encode(c), 1.0);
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
        for vs in [SHAPE_VS, TEXT_VS] {
            assert!(vs.starts_with("#version 300 es\n"));
            assert!(vs.contains("gl_Position ="));
        }
        assert!(UP_FS.contains("u_weight") && UP_FS.contains("o_color ="));
        let shape_fs = shape_fs();
        assert!(shape_fs.contains("uniform float u_frost;"));
        assert!(shape_fs.contains("uniform sampler2D u_pic;") && SHAPE_VS.contains("v_uv = a_uv;"));
        assert!(PLAIN_FS.contains("uniform sampler2D u_pic;") && !PLAIN_FS.contains("g2box"));
        for fs in [BACKGROUND_FS, shape_fs.as_str(), TEXT_FS, PLAIN_FS] {
            assert!(fs.starts_with("#version 300 es\nprecision highp float;\n"));
            assert!(fs.contains("o_color ="));
            assert!(fs.contains("uniform int u_transfer;"));
            assert_eq!(fs.matches('{').count(), fs.matches('}').count());
            assert_eq!(fs.matches('(').count(), fs.matches(')').count());
        }
        // every kind of shape has its branch
        for k in [
            "kind == 0",
            "kind == 1",
            "kind == 2",
            "kind == 3",
            "kind == 4",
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
}
