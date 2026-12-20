// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a frame draws, as data: shapes (glass, shadows, fills, the tiles' stand-in art, a
//! progress bar) and glyphs (text and icons, from the atlas), in layers drawn in order over the backdrop; and the vertices the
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
    /// Glass: what is drawn beneath it, blurred, bent at the rim, tinted by the colour (rgb,
    /// strength in alpha), a rim light and a specular, all as frosted as the scene says;
    /// beneath it is everything drawn before it in the frame, lower glass included
    /// (`crate::levels`). `a`: focus (0 to 1; a focused capsule's capture covers the glass it
    /// sits on); `b`: 1 for glass with nothing to sample beneath (over video: a still
    /// translucent layer, the design's fallback).
    Glass,
    /// A soft shadow or glow of the rounded shape inside the quad, `a` pixels of blur.
    Shadow,
    /// A plain rounded shape.
    Fill,
    /// A tile's stand-in art: a gradient from the colour to the hue `a` (0 to 1), a light
    /// fall-off, and a darker foot for the label; `b` a seed for its pattern.
    Art,
    /// A progress bar: `a` the part done (0 to 1).
    Progress,
    /// A picture of the library's ([`Shape::pic`]: its texture and the part of it shown),
    /// clipped by the shape's rounded outline, multiplied by the colour (white: as it is);
    /// darkened toward its foot by `a` and toward its left by `b` (words over it).
    Picture,
    /// A rating's icon, Tern's own drawing (`crate::ratings::Glyph`), drawn by its distance
    /// field in the square quad, crisp at any size: `a` which (`Glyph::code`), `b` 1 for the
    /// all-white look; multiplied by the colour (white: as drawn).
    Rating,
}

impl Kind {
    /// The number the shader switches on.
    pub fn code(self) -> f32 {
        match self {
            Kind::Glass => 0.0,
            Kind::Shadow => 1.0,
            Kind::Fill => 2.0,
            Kind::Art => 3.0,
            Kind::Progress => 4.0,
            Kind::Picture => 5.0,
            Kind::Rating => 6.0,
        }
    }
}

/// How a picture fills its shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    /// All of the shape, the picture cut at its sides or ends to keep its aspect (a poster,
    /// a still, a backdrop).
    Cover,
    /// Inside the shape, its aspect kept, the shape made the picture's size; placed at the
    /// shape's left (`x` 0), middle (0.5) or right (1), and top (`y` 0) to bottom (1). A
    /// logo.
    Contain { x: f32, y: f32 },
    /// As [`Fit::Contain`], its shadow instead: the picture's own alpha blurred, black (the
    /// shape's colour), reaching `crate::silhouette::PAD` of its height past it on each side
    /// (made once as the picture is uploaded). A clear logo's over video.
    Shadow { x: f32, y: f32 },
}

/// A library picture asked at a size (pixels of the 1080p frame; the store asks the core
/// for it at the buffers' scale): what a shape of [`Kind::Picture`] shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PicKey {
    pub picture: tern_api::library::PictureId,
    pub w: u16,
    pub h: u16,
}

/// A shape's picture: which, how it fits, and once the store has it on the GPU its texture
/// (`crate::pictures`; 0 before) and the part of it shown (`u0, v0, u1, v1`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pic {
    pub key: PicKey,
    pub fit: Fit,
    pub tex: u32,
    pub uv: [f32; 4],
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
    /// A [`Kind::Picture`]'s picture.
    pub pic: Option<Pic>,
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
            pic: None,
        }
    }

    /// A library picture over `x, y, w, h` (corner `radius`), asked at `size` (the largest
    /// it is drawn at, a focused tile's), fitted as `fit` says; white, opaque until set.
    #[allow(clippy::too_many_arguments)]
    pub fn picture(
        picture: tern_api::library::PictureId,
        size: (f32, f32),
        fit: Fit,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
    ) -> Shape {
        let key = PicKey {
            picture,
            w: size.0.round().clamp(1.0, f32::from(u16::MAX)) as u16,
            h: size.1.round().clamp(1.0, f32::from(u16::MAX)) as u16,
        };
        Shape {
            pic: Some(Pic {
                key,
                fit,
                tex: 0,
                uv: [0.0, 0.0, 1.0, 1.0],
            }),
            ..Shape::new(Kind::Picture, x, y, w, h, radius)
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
    /// Part of every screen that has it (Home's bar): it stays as it is while one such
    /// screen cross-fades into another (`crate::view`'s turn).
    pub steady: bool,
    /// A part of a screen that the screen it changes to has too, at the same place (not 0:
    /// its key, e.g. Explore's switch while the half changes): while one cross-fades into
    /// the other, the one coming in shows at once and the one going out not at all.
    pub hold: u8,
    /// Comes up from below the frame as its screen morphs in from the hero's card, and goes
    /// back down out of it as the screen morphs back (a film's information, `crate::view`'s
    /// morph): it moves instead of cross-fading.
    pub rises: bool,
}

impl Layer {
    pub fn new() -> Layer {
        Layer {
            shapes: Vec::new(),
            glyphs: Vec::new(),
            alpha: 1.0,
            fade: None,
            steady: false,
            hold: 0,
            rises: false,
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
    /// Pictures over Home's background, part of it (a hero's backdrop, cross-fading): drawn
    /// after it, and into what the glass samples (`crate::render`'s blurred background),
    /// so the glass bends them as it does the background. Only over
    /// [`Backdrop::Background`].
    pub background: Vec<Shape>,
    pub layers: Vec<Layer>,
    pub transfer: Transfer,
    /// The glass's frost, 0.0 (nearly clear) to 1.0 (the full look): `crate::frost`.
    pub frost: f32,
    /// Whether the glass blurs what is beneath it (`ui.glass_blur`, `crate::frost::BLUR_KEY`):
    /// off, it samples the sharp scene and no blur is made at all.
    pub blur: bool,
}

impl Scene {
    /// A frame of these layers over `backdrop`, with nothing over the background.
    pub fn new(backdrop: Backdrop, layers: Vec<Layer>, transfer: Transfer, frost: f32) -> Scene {
        Scene {
            backdrop,
            background: Vec::new(),
            layers,
            transfer,
            frost,
            blur: true,
        }
    }

    #[cfg(test)]
    pub fn shapes(&self) -> impl Iterator<Item = &Shape> {
        self.layers.iter().flat_map(|l| l.shapes.iter())
    }
}

/// Floats per shape vertex: position 2, place in the quad 2 (0 to 1), size 2, params 4
/// (radius, kind, a, b), colour 4, opacity 1, a picture's texture coordinates 2.
pub const SHAPE_FLOATS: usize = 17;
pub const SHAPE_ATTRIBUTES: [(u32, i32); 7] =
    [(0, 2), (1, 2), (2, 2), (3, 4), (4, 4), (5, 1), (6, 2)];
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
    add_shape_vertices(shapes, out);
}

/// The shapes' two triangles each, after what `out` holds (several draws' vertices in one
/// buffer).
pub fn add_shape_vertices(shapes: &[Shape], out: &mut Vec<f32>) {
    out.reserve(shapes.len() * 6 * SHAPE_FLOATS);
    for s in shapes {
        let [u0, v0, u1, v1] = s.pic.map_or([0.0, 0.0, 1.0, 1.0], |p| p.uv);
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
                u0 + lx * (u1 - u0),
                v0 + ly * (v1 - v0),
            ]);
        }
    }
}

/// The number the candidates' shader takes for a quad of one colour (a shadow's interior):
/// no [`Kind`] of the scene's, only a part of one (`crate::candidate`).
pub const SOLID_CODE: f32 = 7.0;

/// The part of a shadow where its shader gives its colour alone, as a rectangle (x0, y0, x1,
/// y1, in the frame's pixels): inside the shadow's own outline by 0.4 of its spread, clear of
/// its corners, and a pixel further in for the arithmetic. None where there is none worth a
/// quad of its own (under 64 pixels a side), or for a shape that is no shadow.
///
/// The shader (`shaders.rs`, kind 1): `s = 1 - smoothstep(-0.4 spread, spread, d)` with `d`
/// the distance to the outline of half size `size / 2 - spread`, so `s` is exactly 1 where
/// `d <= -0.4 spread`. Clear of the corners `d` is the larger of the two distances to the
/// sides (a capsule: the distance across it, short of its ends).
pub fn shadow_interior(s: &Shape) -> Option<[f32; 4]> {
    if s.kind != Kind::Shadow {
        return None;
    }
    let spread = s.a.max(1.0);
    let (hx, hy) = ((s.w * 0.5 - spread).max(1.0), (s.h * 0.5 - spread).max(1.0));
    let least = hx.min(hy);
    let r = s.radius.min(least);
    let inset = 0.4 * spread + 1.0;
    let (x, y) = if r > 0.95 * least {
        // a capsule: short of each end's curve along it, 0.4 spread inside across it
        let len = hx.max(hy);
        let along = len - (1.18 * r).min(len) - 1.0;
        let across = r - inset;
        if hx >= hy {
            (along, across)
        } else {
            (across, along)
        }
    } else {
        // clear of the corners along the longer side, 0.4 spread inside along the other
        let clear = inset.max(r + 1.0);
        if hx >= hy {
            (hx - clear, hy - inset)
        } else {
            (hx - inset, hy - clear)
        }
    };
    if !(x >= 32.0 && y >= 32.0) {
        return None;
    }
    let (cx, cy) = (s.x + s.w * 0.5, s.y + s.h * 0.5);
    Some([cx - x, cy - y, cx + x, cy + y])
}

/// The rectangles a shape's quad is made of round `hole` (inside it): above, left, right,
/// below, each with something to it.
pub fn round_hole(s: &Shape, hole: [f32; 4]) -> Vec<[f32; 4]> {
    let (x0, y0, x1, y1) = (s.x, s.y, s.x + s.w, s.y + s.h);
    [
        [x0, y0, x1, hole[1]],
        [x0, hole[1], hole[0], hole[3]],
        [hole[2], hole[1], x1, hole[3]],
        [x0, hole[3], x1, y1],
    ]
    .into_iter()
    .filter(|r| r[2] > r[0] && r[3] > r[1])
    .collect()
}

/// Two triangles for the part `part` (x0, y0, x1, y1) of a shape's quad, after what `out`
/// holds: every attribute as the whole quad would have it there (its place in the quad, the
/// picture's coordinates), so the shader works out the same shape; `code` in place of the
/// kind's number where one is given.
pub fn add_shape_part(s: &Shape, part: [f32; 4], code: Option<f32>, out: &mut Vec<f32>) {
    let [u0, v0, u1, v1] = s.pic.map_or([0.0, 0.0, 1.0, 1.0], |p| p.uv);
    let local = |v: f32, from: f32, size: f32| if size != 0.0 { (v - from) / size } else { 0.0 };
    for (cx, cy) in CORNERS {
        let x = part[0] + cx * (part[2] - part[0]);
        let y = part[1] + cy * (part[3] - part[1]);
        let (lx, ly) = (local(x, s.x, s.w), local(y, s.y, s.h));
        out.extend_from_slice(&[
            x,
            y,
            lx,
            ly,
            s.w,
            s.h,
            s.radius,
            code.unwrap_or_else(|| s.kind.code()),
            s.a,
            s.b,
            s.color[0],
            s.color[1],
            s.color[2],
            s.color[3],
            s.opacity,
            u0 + lx * (u1 - u0),
            v0 + ly * (v1 - v0),
        ]);
    }
}

/// The glyphs' two triangles each, the atlas coordinates normalised by its size.
#[cfg(test)]
pub fn glyph_vertices(glyphs: &[GlyphQuad], atlas: (u32, u32), out: &mut Vec<f32>) {
    out.clear();
    add_glyph_vertices(glyphs, atlas, out);
}

/// The glyphs' two triangles each, after what `out` holds.
pub fn add_glyph_vertices(glyphs: &[GlyphQuad], atlas: (u32, u32), out: &mut Vec<f32>) {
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
    fn a_shadow_s_interior_is_inside_its_outline_and_the_ring_and_it_make_the_quad() {
        // a pane's shadow: 1000 x 600, 40 of spread, corners of 30
        let s = Shape::new(Kind::Shadow, 100.0, 50.0, 1000.0, 600.0, 30.0).params(40.0, 0.0);
        let i = shadow_interior(&s).expect("an interior");
        // 0.4 spread inside the outline (itself a spread inside the quad), clear of the
        // corners along the longer side
        assert!(
            i[1] >= 50.0 + 40.0 + 16.0 && i[3] <= 650.0 - 40.0 - 16.0,
            "{i:?}"
        );
        assert!(
            i[0] >= 100.0 + 40.0 + 30.0 && i[2] <= 1100.0 - 40.0 - 30.0,
            "{i:?}"
        );
        // most of the quad
        let share = (i[2] - i[0]) * (i[3] - i[1]) / (1000.0 * 600.0);
        assert!(share > 0.6, "{share}");
        // the ring and the interior tile the quad: no gap, no overlap
        let ring = round_hole(&s, i);
        assert_eq!(ring.len(), 4);
        let area: f32 = ring.iter().map(|r| (r[2] - r[0]) * (r[3] - r[1])).sum();
        let whole = area + (i[2] - i[0]) * (i[3] - i[1]);
        assert!((whole - 600_000.0).abs() < 1.0, "{whole}");
        // a capsule keeps clear of its ends; a small shadow and another kind have none
        let c = Shape::new(Kind::Shadow, 0.0, 0.0, 900.0, 200.0, 100.0).params(10.0, 0.0);
        let i = shadow_interior(&c).expect("a capsule's");
        assert!(
            i[0] > 100.0 && i[2] < 800.0 && i[1] > 10.0 && i[3] < 190.0,
            "{i:?}"
        );
        let small = Shape::new(Kind::Shadow, 0.0, 0.0, 120.0, 120.0, 8.0).params(30.0, 0.0);
        assert_eq!(shadow_interior(&small), None);
        let fill = Shape::new(Kind::Fill, 0.0, 0.0, 900.0, 600.0, 8.0);
        assert_eq!(shadow_interior(&fill), None);
    }

    #[test]
    fn a_part_of_a_quad_carries_the_whole_quad_s_attributes_at_its_corners() {
        let s = Shape::new(Kind::Shadow, 10.0, 20.0, 100.0, 50.0, 12.0)
            .params(8.0, 0.0)
            .color([0.1, 0.2, 0.3, 0.4])
            .opacity(0.5);
        let (mut whole, mut part) = (Vec::new(), Vec::new());
        shape_vertices(&[s], &mut whole);
        // the whole quad as a part: the same vertices
        add_shape_part(&s, [10.0, 20.0, 110.0, 70.0], None, &mut part);
        assert_eq!(whole, part);
        // its right half, as one colour: half way across at its left corners
        part.clear();
        add_shape_part(&s, [60.0, 20.0, 110.0, 70.0], Some(SOLID_CODE), &mut part);
        assert_eq!(part.len(), 6 * SHAPE_FLOATS);
        assert_eq!(&part[0..4], &[60.0, 20.0, 0.5, 0.0]);
        assert_eq!(part[7], SOLID_CODE);
        assert_eq!(&part[4..7], &whole[4..7]);
        assert_eq!(&part[8..15], &whole[8..15]);
    }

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
        assert_eq!(&last[10..15], &[0.1, 0.2, 0.3, 0.4, 0.5]);
        assert_eq!(
            &last[15..],
            &[1.0, 1.0],
            "no picture: the quad's own corners"
        );
        let mut p = Shape::picture(
            tern_api::library::PictureId(7),
            (100.0, 150.0),
            Fit::Cover,
            0.0,
            0.0,
            100.0,
            150.0,
            10.0,
        );
        if let Some(pic) = p.pic.as_mut() {
            pic.uv = [0.25, 0.0, 0.75, 1.0];
        }
        shape_vertices(&[p], &mut v);
        let first = &v[..SHAPE_FLOATS];
        assert_eq!(&first[15..], &[0.25, 0.0]);
        let last = &v[v.len() - SHAPE_FLOATS..];
        assert_eq!(&last[15..], &[0.75, 1.0]);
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
