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
    /// A circle that fills as work goes on, clockwise from its top, its ends round: the part
    /// done whole over a faint whole circle; `radius` its line's width, `a` the part (0 to 1).
    Ring,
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
            Kind::Ring => 7.0,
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

/// The shade a hero's words lie in (the user, 2026-12-30: a hill rising from the bottom left
/// corner, "a single shape that shifts right and up to cover the whole screen"): how much the
/// pictures over the background are darkened, by one smooth function of the place. Whole left
/// of and below the middle (`x`, `y`), and right and up of it falling off to nothing at its
/// reach, along ellipses: `w * w * (3 - 2 * w)` of `w`, one less the square of the distance (the
/// middle 0, the reach 1), so it is still nine tenths at 0.44 of the way and half at 0.71, and
/// has no edge at either end. The renderer draws it with the backdrop, in the same pixels (`crate::shaders`,
/// the ground's program); no shape of a layer. What it is for each screen:
/// `crate::layout::shade`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shade {
    pub x: f32,
    pub y: f32,
    /// How far right and how far up of the middle it reaches.
    pub right: f32,
    pub up: f32,
    /// How much of the picture's light it takes where it is whole.
    pub strength: f32,
    /// How much of it a small shade of its own takes in the frame's top left corner, where the
    /// quad-bar is, whose words the picture shines through ([`Shade::CORNER`]).
    pub bars: f32,
}

impl Shade {
    pub const NONE: Shade = Shade {
        x: 0.0,
        y: 0.0,
        right: 1.0,
        up: 1.0,
        strength: 0.0,
        bars: 0.0,
    };
    /// How far right and down the corner's shade reaches.
    pub const CORNER: [f32; 2] = [1000.0, 330.0];

    /// Whether anything of it shows.
    pub fn shows(&self) -> bool {
        self.hill() || self.bars > 0.001
    }

    fn hill(&self) -> bool {
        self.strength > 0.001
    }

    /// How much of the light the hill takes at a place of the frame, as the shader computes
    /// it.
    pub fn at(&self, x: f32, y: f32) -> f32 {
        let q = [
            ((x - self.x) / self.right).max(0.0),
            ((self.y - y) / self.up).max(0.0),
        ];
        let w = (1.0 - q[0] * q[0] - q[1] * q[1]).max(0.0);
        self.strength * w * w * (3.0 - 2.0 * w)
    }

    /// `self` on its way to `to`, `t` of it (0 to 1): one shade between the two, never one
    /// over the other. From none, or to none, the place stays and the strength alone goes.
    pub fn toward(&self, to: &Shade, t: f32) -> Shade {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let bars = (self.bars, to.bars);
        let (from, to) = match (self.hill(), to.hill()) {
            (false, _) => (
                &Shade {
                    strength: self.strength,
                    ..*to
                },
                to,
            ),
            (true, false) => (
                self,
                &Shade {
                    strength: to.strength,
                    ..*self
                },
            ),
            (true, true) => (self, to),
        };
        Shade {
            x: mix(from.x, to.x),
            y: mix(from.y, to.y),
            right: mix(from.right, to.right),
            up: mix(from.up, to.up),
            strength: mix(from.strength, to.strength),
            bars: mix(bars.0, bars.1),
        }
    }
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
    /// How the pictures over the background are darkened for a hero's words, part of the
    /// ground as they are: the glass bends it.
    pub shade: Shade,
    pub layers: Vec<Layer>,
    pub transfer: Transfer,
    /// The glass's frost, 0.0 (nearly clear) to 1.0 (the full look): `crate::frost`.
    pub frost: f32,
    /// Whether the glass blurs what is beneath it (`ui.glass_blur`, `crate::frost::BLUR_KEY`):
    /// off, it samples the sharp scene and no blur is made at all.
    pub blur: bool,
    /// A pane's turn over this frame's page, where one may come or is on its way: what the
    /// renderer blurs once for all of it (`crate::once`).
    pub turn: Option<Box<Turn>>,
}

/// A pane coming in over a page that fades out beneath it, or going (Settings over Home):
/// what the renderer needs to know of the frame to blur what lies beneath the pane once for
/// the whole turn, and not again in each of its frames (`crate::once`). The frame itself is
/// whole without it.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    /// The page's layers as they show with the pane away, each at its own opacity.
    pub page: Vec<Layer>,
    /// What stays over the page beneath the pane (Home's bars), as it is now.
    pub over: Vec<Layer>,
    /// Where the pane's glass is at any point of the turn: x, y, width, height.
    pub area: [f32; 4],
    /// While it turns: where it is.
    pub now: Option<Turning>,
}

/// Where a [`Turn`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turning {
    /// The scrim's layer among the frame's (one black fill over the whole frame), and the
    /// pane's (its first glass is the pane).
    pub scrim: usize,
    pub pane: usize,
    /// How far: 0 the pane away, 1 there. The page shows at `1 - s` of its opacity, what
    /// stays over it whole.
    pub s: f32,
}

impl Scene {
    /// A frame of these layers over `backdrop`, with nothing over the background.
    pub fn new(backdrop: Backdrop, layers: Vec<Layer>, transfer: Transfer, frost: f32) -> Scene {
        Scene {
            backdrop,
            background: Vec::new(),
            shade: Shade::NONE,
            layers,
            transfer,
            frost,
            blur: true,
            turn: None,
        }
    }

    /// The shade as it is drawn: none where there is no picture for it to darken (Home's own
    /// background is black).
    pub fn shaded(&self) -> Option<&Shade> {
        let seen = |s: &Shape| s.opacity > 0.0 && s.pic.is_some_and(|p| p.tex != 0);
        (self.shade.shows() && self.background.iter().any(seen)).then_some(&self.shade)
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

/// The part of `s` over the rectangle `x0, y0` to `x1, y1` (pixels of the frame, inside the
/// shape), as two triangles after what `out` holds: every vertex carries what the whole
/// shape's would there, so a program draws the same pixels over it as over the shape whole.
pub fn add_shape_part(s: &Shape, [x0, y0, x1, y1]: [f32; 4], out: &mut Vec<f32>) {
    let [u0, v0, u1, v1] = s.pic.map_or([0.0, 0.0, 1.0, 1.0], |p| p.uv);
    let (w, h) = (s.w.max(f32::MIN_POSITIVE), s.h.max(f32::MIN_POSITIVE));
    for (cx, cy) in CORNERS {
        let (x, y) = (x0 + cx * (x1 - x0), y0 + cy * (y1 - y0));
        let (lx, ly) = ((x - s.x) / w, (y - s.y) / h);
        out.extend_from_slice(&[
            x,
            y,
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

    #[test]
    fn a_part_of_a_shape_carries_what_the_whole_would_there() {
        let mut s = Shape::new(Kind::Glass, 100.0, 200.0, 400.0, 100.0, 20.0);
        s.a = 0.5;
        let mut whole = Vec::new();
        add_shape_vertices(std::slice::from_ref(&s), &mut whole);
        let mut part = Vec::new();
        add_shape_part(&s, [100.0, 200.0, 500.0, 300.0], &mut part);
        assert_eq!(part, whole, "all of it: the shape's own vertices");
        // its right half: positions and places in the quad from the middle on, all else alike
        part.clear();
        add_shape_part(&s, [300.0, 200.0, 500.0, 300.0], &mut part);
        for (p, w) in part.chunks(SHAPE_FLOATS).zip(whole.chunks(SHAPE_FLOATS)) {
            assert_eq!(p[0], if w[2] == 0.0 { 300.0 } else { 500.0 });
            assert_eq!(p[2], if w[2] == 0.0 { 0.5 } else { 1.0 });
            assert_eq!((p[1], p[3]), (w[1], w[3]));
            assert_eq!(p[4..15], w[4..15]);
            assert_eq!(p[15], p[2], "a shape without a picture: 0 to 1 across it");
        }
    }
}
