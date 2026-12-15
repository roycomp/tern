// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a frame draws, as data: shapes (glass, shadows, fills, the tiles' stand-in art, icons,
//! a progress bar) and glyphs, in layers drawn in order over the backdrop; and the vertices the
//! renderer uploads for them. Coordinates are pixels of the 1080p frame, top-down; the
//! renderer maps them onto the plane's buffers whatever their size (the plane scales those to
//! the mode on screen). Colours are sRGB, premultiplied; the renderer puts them through the
//! output's curve.

use tern_api::plane::Transfer;

/// The frame Home is laid out on.
pub const VIEW_W: f32 = 1920.0;
pub const VIEW_H: f32 = 1080.0;

/// What a shape is; the shape shader draws each kind its own way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Glass: the blurred backdrop bent at the rim, tinted by the colour (rgb, strength in
    /// alpha), a rim light and a specular. `a`: focus (0 to 1); `b`: 1 for glass with nothing
    /// to sample beneath (over video: a still translucent layer, the design's fallback).
    Glass,
    /// A soft shadow or glow of the rounded shape inside the quad, `a` pixels of blur.
    Shadow,
    /// A plain rounded shape.
    Fill,
    /// A tile's stand-in art: a gradient from the colour to the hue `a` (0 to 1), a light
    /// fall-off, and a darker foot for the label; `b` a seed for its pattern.
    Art,
    /// An icon (`Icon`), `a` its number.
    Icon,
    /// A progress bar: `a` the part done (0 to 1).
    Progress,
}

impl Kind {
    /// The number the shader switches on.
    pub fn code(self) -> f32 {
        match self {
            Kind::Glass => 0.0,
            Kind::Shadow => 1.0,
            Kind::Fill => 2.0,
            Kind::Art => 3.0,
            Kind::Icon => 4.0,
            Kind::Progress => 5.0,
        }
    }
}

/// The icons the shader draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Search,
    Movies,
    Tv,
    Explore,
    Settings,
    Power,
    Play,
    Pause,
}

impl Icon {
    pub fn code(self) -> f32 {
        match self {
            Icon::Search => 0.0,
            Icon::Movies => 1.0,
            Icon::Tv => 2.0,
            Icon::Explore => 3.0,
            Icon::Settings => 4.0,
            Icon::Power => 5.0,
            Icon::Play => 6.0,
            Icon::Pause => 7.0,
        }
    }
}

/// A shape on the frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub kind: Kind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// The corner's size (a superellipse corner: G2, curvature-continuous).
    pub radius: f32,
    pub a: f32,
    pub b: f32,
    pub color: [f32; 4],
    /// The whole shape's opacity (a piece of glass fading in).
    pub opacity: f32,
}

impl Shape {
    pub fn new(kind: Kind, x: f32, y: f32, w: f32, h: f32, radius: f32) -> Shape {
        Shape {
            kind,
            x,
            y,
            w,
            h,
            radius,
            a: 0.0,
            b: 0.0,
            color: [1.0; 4],
            opacity: 1.0,
        }
    }

    pub fn params(mut self, a: f32, b: f32) -> Shape {
        self.a = a;
        self.b = b;
        self
    }

    pub fn color(mut self, color: [f32; 4]) -> Shape {
        self.color = color;
        self
    }

    pub fn opacity(mut self, opacity: f32) -> Shape {
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }
}

/// A glyph from the atlas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphQuad {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Its place in the atlas, in atlas pixels: x, y, width, height.
    pub atlas: [u32; 4],
    pub color: [f32; 4],
}

/// Shapes, then glyphs over them, drawn with one opacity and, where set, faded out toward
/// the top (the content passing under the bar).
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub shapes: Vec<Shape>,
    pub glyphs: Vec<GlyphQuad>,
    pub alpha: f32,
    /// Fully hidden above the first y, fully shown below the second.
    pub fade: Option<(f32, f32)>,
}

impl Layer {
    pub fn new() -> Layer {
        Layer {
            shapes: Vec::new(),
            glyphs: Vec::new(),
            alpha: 1.0,
            fade: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty() && self.glyphs.is_empty()
    }
}

impl Default for Layer {
    fn default() -> Layer {
        Layer::new()
    }
}

/// What lies under the layers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    /// Home's own background (which the glass blurs).
    Background,
    /// Transparent: the video shows through.
    Clear,
}

/// A whole frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub backdrop: Backdrop,
    pub layers: Vec<Layer>,
    pub transfer: Transfer,
}

#[cfg(test)]
impl Scene {
    pub fn shapes(&self) -> impl Iterator<Item = &Shape> {
        self.layers.iter().flat_map(|l| l.shapes.iter())
    }
}

/// Floats per shape vertex: position 2, place in the quad 2 (0 to 1), size 2, params 4
/// (radius, kind, a, b), colour 4, opacity 1.
pub const SHAPE_FLOATS: usize = 15;
pub const SHAPE_ATTRIBUTES: [(u32, i32); 6] = [(0, 2), (1, 2), (2, 2), (3, 4), (4, 4), (5, 1)];
/// Floats per glyph vertex: position 2, atlas coordinates 2, colour 4.
pub const GLYPH_FLOATS: usize = 8;
pub const GLYPH_ATTRIBUTES: [(u32, i32); 3] = [(0, 2), (1, 2), (2, 4)];

const CORNERS: [(f32, f32); 6] = [
    (0.0, 0.0),
    (1.0, 0.0),
    (0.0, 1.0),
    (0.0, 1.0),
    (1.0, 0.0),
    (1.0, 1.0),
];

/// The shapes' two triangles each.
pub fn shape_vertices(shapes: &[Shape], out: &mut Vec<f32>) {
    out.clear();
    out.reserve(shapes.len() * 6 * SHAPE_FLOATS);
    for s in shapes {
        for (lx, ly) in CORNERS {
            out.extend_from_slice(&[
                s.x + lx * s.w,
                s.y + ly * s.h,
                lx,
                ly,
                s.w,
                s.h,
                s.radius,
                s.kind.code(),
                s.a,
                s.b,
                s.color[0],
                s.color[1],
                s.color[2],
                s.color[3],
                s.opacity,
            ]);
        }
    }
}

/// The glyphs' two triangles each, the atlas coordinates normalised by its size.
pub fn glyph_vertices(glyphs: &[GlyphQuad], atlas: (u32, u32), out: &mut Vec<f32>) {
    out.clear();
    out.reserve(glyphs.len() * 6 * GLYPH_FLOATS);
    let (aw, ah) = (atlas.0.max(1) as f32, atlas.1.max(1) as f32);
    for g in glyphs {
        let [ax, ay, w, h] = g.atlas;
        let (u0, v0) = (ax as f32 / aw, ay as f32 / ah);
        let (u1, v1) = ((ax + w) as f32 / aw, (ay + h) as f32 / ah);
        for (lx, ly) in CORNERS {
            out.extend_from_slice(&[
                g.x + lx * g.w,
                g.y + ly * g.h,
                u0 + lx * (u1 - u0),
                v0 + ly * (v1 - v0),
                g.color[0],
                g.color[1],
                g.color[2],
                g.color[3],
            ]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_is_two_triangles_of_whole_vertices() {
        let s = Shape::new(Kind::Glass, 10.0, 20.0, 100.0, 50.0, 12.0)
            .params(0.5, 1.0)
            .color([0.1, 0.2, 0.3, 0.4])
            .opacity(0.5);
        let mut v = Vec::new();
        shape_vertices(&[s, s], &mut v);
        assert_eq!(v.len(), 2 * 6 * SHAPE_FLOATS);
        let total: i32 = SHAPE_ATTRIBUTES.iter().map(|a| a.1).sum();
        assert_eq!(total as usize, SHAPE_FLOATS);
        let last = &v[v.len() - SHAPE_FLOATS..];
        assert_eq!(&last[..6], &[110.0, 70.0, 1.0, 1.0, 100.0, 50.0]);
        assert_eq!(&last[6..10], &[12.0, 0.0, 0.5, 1.0]);
        assert_eq!(&last[10..], &[0.1, 0.2, 0.3, 0.4, 0.5]);
    }

    #[test]
    fn a_glyph_samples_its_part_of_the_atlas() {
        let g = GlyphQuad {
            x: 5.0,
            y: 6.0,
            w: 10.0,
            h: 20.0,
            atlas: [100, 50, 10, 20],
            color: [1.0; 4],
        };
        let mut v = Vec::new();
        glyph_vertices(&[g], (200, 100), &mut v);
        assert_eq!(v.len(), 6 * GLYPH_FLOATS);
        let total: i32 = GLYPH_ATTRIBUTES.iter().map(|a| a.1).sum();
        assert_eq!(total as usize, GLYPH_FLOATS);
        assert_eq!(&v[..4], &[5.0, 6.0, 0.5, 0.5]);
        let last = &v[v.len() - GLYPH_FLOATS..];
        assert_eq!(&last[..4], &[15.0, 26.0, 0.55, 0.7]);
    }
}
