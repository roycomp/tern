// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Home's GLSL ES 3.00 sources, with the GPU spike's conventions (`crate::glass`, whose blur
//! passes and full-screen triangle Home uses as they are): pixels top-down, the first row in
//! memory at window row 0 and texture v 0, colours premultiplied. Positions are in pixels of
//! the 1080p frame (`u_view`), mapped onto the target whatever its size (`u_fb`).
//!
//! Every program ends through the output's curve (`encode`): sRGB as it is on an SDR output;
//! on a PQ or HLG output (an HDR file playing) the colours are made linear, moved to BT.2020's
//! primaries and put at ITU-R BT.2408's reference white (203 cd/m², 75% HLG), so the UI
//! neither glares nor greys out over HDR video.
//!
//! Corners are superellipses (an L4 norm, rounder for a capsule's ends; `g2box`): where a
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
uniform vec2 u_view;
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
    gl_Position = vec4(a_pos / u_view * 2.0 - 1.0, 0.0, 1.0);
}
";

/// The shapes: glass, shadows, fills, the stand-in art, icons, progress (`scene::Kind`).
pub const SHAPE_FS: &str = concat!(
    "#version 300 es
precision highp float;
in vec2 v_local;
in vec2 v_size;
flat in vec4 v_params;
in vec4 v_color;
flat in float v_opacity;
in float v_y;
uniform sampler2D u_blur;
uniform vec2 u_view;
uniform vec2 u_fb;
uniform float u_alpha;
uniform vec2 u_fade;
out vec4 o_color;
",
    common!(),
    "// a rounded box with superellipse (L4) corners centred at the origin: its signed distance
// (pixels, negative inside) and its outward normal
float g2box(vec2 p, vec2 half_size, float r, out vec2 n) {
    float least = min(half_size.x, half_size.y);
    r = min(r, least);
    // the corner's norm: L4 for a corner small beside its box (a squircle); towards 2.4 as
    // the corner takes the whole short side, so a capsule's ends are fully round and still
    // meet the straight sides with no jump in curvature (any exponent above 2 does)
    float e = mix(4.0, 2.4, smoothstep(0.6, 1.0, r / max(least, 1.0)));
    vec2 s = vec2(p.x < 0.0 ? -1.0 : 1.0, p.y < 0.0 ? -1.0 : 1.0);
    vec2 q = abs(p) - (half_size - vec2(r));
    if (q.x > 0.0 && q.y > 0.0) {
        float l = pow(pow(q.x, e) + pow(q.y, e), 1.0 / e);
        n = normalize(s * pow(q, vec2(e - 1.0)));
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
float seg(vec2 p, vec2 a, vec2 b) {
    vec2 pa = p - a, ba = b - a;
    float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    return length(pa - ba * h);
}
float box(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}
// an icon's ink, in icon units (the icon -0.5 to 0.5 across), negative inside
float icon(int id, vec2 p) {
    float w = 0.05;
    if (id == 0) {
        vec2 c = vec2(-0.07, -0.07);
        float ring = abs(length(p - c) - 0.22) - w;
        return min(ring, seg(p, c + vec2(0.156), vec2(0.33)) - w * 1.2);
    }
    if (id == 1) {
        float body = abs(box(p - vec2(0.0, 0.1), vec2(0.36, 0.22), 0.06)) - w;
        float top = abs(box(p - vec2(0.0, -0.24), vec2(0.36, 0.07), 0.03)) - w;
        float s1 = seg(p, vec2(-0.18, -0.31), vec2(-0.08, -0.17)) - w;
        float s2 = seg(p, vec2(0.04, -0.31), vec2(0.14, -0.17)) - w;
        return min(min(body, top), min(s1, s2));
    }
    if (id == 2) {
        float screen = abs(box(p - vec2(0.0, -0.06), vec2(0.40, 0.26), 0.07)) - w;
        return min(screen, seg(p, vec2(-0.17, 0.36), vec2(0.17, 0.36)) - w);
    }
    if (id == 3) {
        float ring = abs(length(p) - 0.38) - w;
        vec2 q = mat2(0.7071, 0.7071, -0.7071, 0.7071) * p;
        float needle = (abs(q.x) / 0.085 + abs(q.y) / 0.27 - 1.0) * 0.08;
        return min(ring, needle);
    }
    if (id == 4) {
        float a = atan(p.y, p.x);
        float r = length(p);
        float teeth = 0.30 + 0.075 * smoothstep(-0.25, 0.25, cos(a * 8.0));
        return max(r - teeth, 0.12 - r);
    }
    if (id == 5) {
        float r = length(p);
        float ring = abs(r - 0.3) - w;
        float ang = atan(p.x, -p.y);
        if (abs(ang) < 0.62) {
            vec2 e = 0.3 * vec2(sin(0.62), -cos(0.62));
            ring = min(length(p - e), length(p - vec2(-e.x, e.y))) - w;
        }
        return min(ring, seg(p, vec2(0.0, -0.42), vec2(0.0, -0.06)) - w);
    }
    if (id == 6) {
        vec2 q = p - vec2(0.05, 0.0);
        return max(-q.x - 0.2, q.x * 0.5 + abs(q.y) * 0.866 - 0.17);
    }
    return min(box(p - vec2(-0.12, 0.0), vec2(0.06, 0.24), 0.03),
               box(p - vec2(0.12, 0.0), vec2(0.06, 0.24), 0.03));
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
        // glass
        float d = g2box(p, size * 0.5, v_params.x, n);
        float k = cover(d);
        float inside = max(-d, 0.0);
        float small = min(size.x, size.y) * 0.5;
        float bevel = min(24.0, small * 0.8);
        float e = 1.0 - smoothstep(0.0, bevel, inside);
        vec2 light_dir = normalize(vec2(-0.45, -0.89));
        float facing = dot(n, light_dir);
        // the rim of light: a pixel or two, brightest where the edge faces the light, and on
        // the far side too, as a lens catches it
        float line = exp(-inside / (1.1 + 0.4 * a));
        float rim = line * (0.16 + 0.50 * max(facing, 0.0) + 0.22 * max(-facing, 0.0));
        rim *= 1.0 + 0.8 * a;
        // a broad soft specular inside the lit edge
        float spec = e * e * pow(max(facing, 0.0), 2.0) * (0.10 + 0.10 * a);
        vec3 col;
        if (b > 0.5) {
            // nothing to sample beneath: a still translucent layer with its painted light
            col = v_color.rgb + vec3(rim + spec * 0.6);
            float alpha = mix(v_color.a, 1.0, min(1.0, rim + spec));
            c = vec4(col * alpha, alpha) * k;
        } else {
            // the backdrop, bent outward near the rim and a little magnified within; its
            // colours parted slightly where it bends most
            float scale = u_fb.x / u_view.x;
            vec2 bend = -n * e * e * min(28.0, small * 0.6) - p * 0.035;
            vec2 at = gl_FragCoord.xy + bend * scale;
            vec2 split = -n * e * e * 2.5 * scale;
            col.r = texture(u_blur, (at + split) / u_fb).r;
            col.g = texture(u_blur, at / u_fb).g;
            col.b = texture(u_blur, (at - split) / u_fb).b;
            col = mix(col, v_color.rgb, v_color.a);
            col = col * (1.05 + 0.10 * a) + 0.022 + 0.03 * a;
            col += vec3(rim + spec);
            col += (1.0 - v_local.y) * 0.035;
            col *= 1.0 - 0.10 * e * max(-facing, 0.0);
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
        float d = icon(int(a + 0.5), v_local - 0.5) * size.x;
        c = v_color * cover(d);
    } else {
        // a progress bar: the part done full, the rest faint
        float d = g2box(p, size * 0.5, v_params.x, n);
        float done = step(v_local.x, a);
        c = v_color * cover(d) * mix(0.25, 1.0, done);
    }
    float f = u_alpha * v_opacity;
    if (u_fade.y > u_fade.x) {
        f *= smoothstep(u_fade.x, u_fade.y, v_y);
    }
    o_color = out_color(c * f);
}
"
);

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
        for fs in [BACKGROUND_FS, SHAPE_FS, TEXT_FS] {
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
            assert!(SHAPE_FS.contains(k), "{k}");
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
