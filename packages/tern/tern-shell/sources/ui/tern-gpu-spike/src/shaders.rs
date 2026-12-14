// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! GLSL ES 3.00 sources. Coordinates: pixels top-down; window y = pixel y, so the first row
//! in memory (the top of the screen when scanned out) is window row 0, and texture v = y / h
//! throughout: nothing is flipped anywhere. Colors are premultiplied.
//!
//! The blur is the dual filter (down: centre and four diagonal taps; up: eight taps), a
//! well-known pyramid blur for tile-based GPUs (Marius Bjørge, "Bandwidth-efficient
//! rendering", SIGGRAPH 2015); written here from that description.

/// Quads in pixels: the cards, the text, the glass panels (scene::ATTRIBUTES' layout).
pub const QUAD_VS: &str = "#version 300 es
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_local;
layout(location = 2) in vec2 a_uv;
layout(location = 3) in vec4 a_shape;
layout(location = 4) in vec4 a_color;
uniform vec2 u_view;
out vec2 v_px;
out vec2 v_uv;
out vec4 v_shape;
out vec4 v_color;
void main() {
    v_px = a_local * a_shape.xy;
    v_uv = a_uv;
    v_shape = a_shape;
    v_color = a_color;
    gl_Position = vec4(a_pos / u_view * 2.0 - 1.0, 0.0, 1.0);
}
";

/// One triangle over the viewport from gl_VertexID; v_uv 0..1 across it.
pub const FULL_VS: &str = "#version 300 es
out vec2 v_uv;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    v_uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
";

macro_rules! fragment {
    ($body:literal) => {
        concat!(
            "#version 300 es
precision highp float;
in vec2 v_px;
in vec2 v_uv;
in vec4 v_shape;
in vec4 v_color;
out vec4 o_color;
// signed distance to a rounded rectangle of `size` at the origin, corner radius r
float rrect(vec2 p, vec2 size, float r) {
    vec2 h = size * 0.5;
    vec2 q = abs(p - h) - (h - vec2(r));
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}
",
            $body
        )
    };
}

macro_rules! full_fragment {
    ($body:literal) => {
        concat!(
            "#version 300 es
precision highp float;
in vec2 v_uv;
out vec4 o_color;
",
            $body
        )
    };
}

/// A card: the texture (or white, `solid`) in a rounded rectangle, anti-aliased edge.
pub const CARD_FS: &str = fragment!(
    "uniform sampler2D u_tex;
void main() {
    float cover = clamp(0.5 - rrect(v_px, v_shape.xy, v_shape.z), 0.0, 1.0);
    vec4 c = mix(texture(u_tex, v_uv), vec4(1.0), v_shape.w) * v_color;
    o_color = c * cover;
}
"
);

/// Text: the glyph strip's coverage times the color.
pub const TEXT_FS: &str = fragment!(
    "uniform sampler2D u_tex;
void main() {
    o_color = v_color * texture(u_tex, v_uv).a;
}
"
);

/// Glass: the blurred backdrop seen through the panel, bent near the rim (refraction from
/// the edge's normal), tinted, with a specular rim lit from the top left.
pub const GLASS_FS: &str = fragment!(
    "uniform sampler2D u_blur;
uniform vec2 u_view;
void main() {
    float d = rrect(v_px, v_shape.xy, v_shape.z);
    float cover = clamp(0.5 - d, 0.0, 1.0);
    vec2 g = vec2(dFdx(d), dFdy(d));
    vec2 n = g / max(length(g), 1e-4);
    float rim = 1.0 - smoothstep(0.0, 28.0, -d);
    vec2 screen = gl_FragCoord.xy / u_view;
    vec2 bend = -n * rim * rim * 22.0 / u_view;
    vec3 b = texture(u_blur, screen + bend).rgb;
    vec3 c = mix(b, v_color.rgb, v_color.a) * 1.04 + 0.02;
    float spec = pow(max(dot(n, vec2(-0.55, -0.83)), 0.0), 6.0) * rim;
    c += vec3(0.55 * spec);
    o_color = vec4(c * cover, cover);
}
"
);

/// The UI scene's background: a slow gradient.
pub const BACKGROUND_FS: &str = full_fragment!(
    "uniform float u_time;
void main() {
    vec3 top = vec3(0.05, 0.08, 0.16);
    vec3 bottom = vec3(0.10, 0.04, 0.12);
    vec3 c = mix(top, bottom, v_uv.y) + 0.04 * sin(u_time * 0.5 + v_uv.x * 3.0);
    o_color = vec4(c, 1.0);
}
"
);

/// A moving picture standing in for video: bars and rings in shifting colors.
pub const PATTERN_FS: &str = full_fragment!(
    "uniform float u_time;
void main() {
    vec2 p = v_uv * vec2(16.0, 9.0);
    float bars = 0.5 + 0.5 * sin(p.x * 1.7 - u_time * 3.0);
    vec2 centre = vec2(8.0 + 5.0 * sin(u_time * 0.7), 4.5);
    float rings = 0.5 + 0.5 * sin(length(p - centre) * 3.0 - u_time * 4.0);
    vec3 c = 0.5 + 0.5 * cos(u_time * vec3(0.9, 1.3, 0.7) + vec3(0.0, 2.0, 4.0) + p.xyx * 0.35);
    o_color = vec4(c * mix(bars, rings, 0.5), 1.0);
}
"
);

/// Blur, down a level: u_step is one source texel.
pub const DOWN_FS: &str = full_fragment!(
    "uniform sampler2D u_src;
uniform vec2 u_step;
void main() {
    vec4 s = texture(u_src, v_uv) * 4.0;
    s += texture(u_src, v_uv - u_step);
    s += texture(u_src, v_uv + u_step);
    s += texture(u_src, v_uv + vec2(u_step.x, -u_step.y));
    s += texture(u_src, v_uv - vec2(u_step.x, -u_step.y));
    o_color = s / 8.0;
}
"
);

/// Blur, up a level: u_step is half a source texel.
pub const UP_FS: &str = full_fragment!(
    "uniform sampler2D u_src;
uniform vec2 u_step;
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
    o_color = s / 12.0;
}
"
);

/// A texture over the viewport, as is.
pub const COPY_FS: &str = full_fragment!(
    "uniform sampler2D u_src;
void main() {
    o_color = texture(u_src, v_uv);
}
"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shader_is_glsl_es_3_and_writes_its_output() {
        for vs in [QUAD_VS, FULL_VS] {
            assert!(vs.starts_with("#version 300 es\n"));
            assert!(vs.contains("gl_Position ="));
        }
        for fs in [
            CARD_FS,
            TEXT_FS,
            GLASS_FS,
            BACKGROUND_FS,
            PATTERN_FS,
            DOWN_FS,
            UP_FS,
            COPY_FS,
        ] {
            assert!(fs.starts_with("#version 300 es\nprecision highp float;\n"));
            assert!(fs.contains("o_color ="), "{fs}");
            assert_eq!(fs.matches('{').count(), fs.matches('}').count(), "{fs}");
            assert_eq!(fs.matches('(').count(), fs.matches(')').count(), "{fs}");
        }
    }
}
