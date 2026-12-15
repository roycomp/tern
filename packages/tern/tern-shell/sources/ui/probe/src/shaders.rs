// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The probe's own GLSL ES 3.00 sources, beside the spike's (`crate::glass`: the glass, the
//! blur's down and up passes, the moving pattern), with its conventions: pixels top-down, the
//! first row in memory at window row 0 and texture v 0, colours premultiplied.

/// The tapped picture into the 1/4-size copy: the blur's down filter (`glass::DOWN_FS`'s five
/// taps) read through the external sampler, which converts the picture's YUV to RGB with the
/// matrix and range its import named. `u_origin` and `u_extent` are the visible part (the
/// crop) in texture units; `u_step` the taps' reach. The values stay in the picture's own
/// curve (PQ for HDR10): blurred as they are, they match the video plane under them on an
/// output in the same curve.
pub const TAP_FS: &str = "#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES u_src;
uniform vec2 u_step;
uniform vec2 u_origin;
uniform vec2 u_extent;
in vec2 v_uv;
out vec4 o_color;
void main() {
    vec2 uv = u_origin + v_uv * u_extent;
    vec4 s = texture(u_src, uv) * 4.0;
    s += texture(u_src, uv - u_step);
    s += texture(u_src, uv + u_step);
    s += texture(u_src, uv + vec2(u_step.x, -u_step.y));
    s += texture(u_src, uv - vec2(u_step.x, -u_step.y));
    o_color = vec4((s / 8.0).rgb, 1.0);
}
";

/// A deliberately slow pass over the whole frame: `u_iterations` rounds of a hash per pixel,
/// its result kept (so the compiler can't drop the loop) at an alpha too small to see.
pub const HEAVY_FS: &str = "#version 300 es
precision highp float;
uniform float u_iterations;
in vec2 v_uv;
out vec4 o_color;
void main() {
    float a = v_uv.x * 0.7 + v_uv.y * 0.3;
    int n = int(u_iterations);
    for (int i = 0; i < n; i++) {
        a = fract(sin(a * 12.9898 + float(i) * 0.001) * 43758.5453);
    }
    o_color = vec4(0.0, 0.0, 0.0, a * 0.0001);
}
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shaders_are_glsl_es_3_and_write_their_output() {
        for fs in [TAP_FS, HEAVY_FS] {
            assert!(fs.starts_with("#version 300 es\n"));
            assert!(fs.contains("precision highp float;\n"));
            assert!(fs.contains("o_color ="));
            assert_eq!(fs.matches('{').count(), fs.matches('}').count());
            assert_eq!(fs.matches('(').count(), fs.matches(')').count());
        }
        // the extension comes before anything but the version (GLSL ES 3.00, 3.4)
        assert!(
            TAP_FS
                .lines()
                .nth(1)
                .is_some_and(|l| l.starts_with("#extension"))
        );
    }
}
