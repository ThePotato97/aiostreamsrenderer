use crate::layered;
use kurbo::{Affine, BezPath, PathEl, Point, Rect};
use peniko::{Blob, Fill, FontData};
use skrifa::raw::TableProvider;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{self, Command, Format, Mask, Style, Vector};
use swash::{CacheKey, FontRef};

pub const FIRST_SIDE: usize = 1024;
const MOST_SIDE: usize = 4096;
/// Larger paths are kept in tiles.
pub const TILE: u32 = 128;
pub const LARGEST: f64 = 512.0;
/// A wider one takes a lot of room and looks much the same.
const WIDEST_BLUR: f32 = 10.0;

#[derive(Clone, Copy)]
pub struct Entry {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    pub left: i32,
    pub top: i32,
    /// How many times larger it is drawn than it is kept.
    pub shrink: u16,
    /// The atlas's side when it was placed.
    pub side: u16,
}

impl Entry {
    pub fn uv(&self) -> Rect {
        let place = |v: u16| v as f64 / self.side as f64;
        Rect::new(
            place(self.x),
            place(self.y),
            place(self.x + self.width),
            place(self.y + self.height),
        )
    }

    pub fn size(&self) -> (u32, u32) {
        let shrink = self.shrink as u32;
        (self.width as u32 * shrink, self.height as u32 * shrink)
    }
}

/// A glyph with colours of its own, as emoji have.
#[derive(Clone)]
pub struct ColorGlyph {
    pub picture: Blob<u8>,
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
}

#[derive(Clone)]
pub enum Drawn {
    Mask(Entry),
    Color(ColorGlyph),
}

#[derive(PartialEq, Eq, Hash)]
struct GlyphKey {
    font: u64,
    index: u32,
    glyph: u32,
    size: u32,
    quarter: u8,
    coords: u64,
    slant: u32,
}

#[derive(Clone, Copy)]
struct Face {
    offset: u32,
    key: CacheKey,
    /// Whether it may have glyphs made of layers of gradients.
    is_layered: bool,
    /// Whether its glyphs are pictures in an `sbix` table.
    #[cfg(target_vendor = "apple")]
    has_pictures: bool,
}

#[derive(Default)]
struct Shelf {
    x: usize,
    y: usize,
    height: usize,
}

/// Glyphs and paths rasterised once into a texture of one channel.
pub struct Atlas {
    side: usize,
    pixels: Vec<u8>,
    glyphs: HashMap<GlyphKey, Option<Drawn>>,
    paths: HashMap<u64, Option<Entry>>,
    /// By where the sharp one is and how much they are blurred.
    blurred: HashMap<(u16, u16, u16, u16, u16), Option<Entry>>,
    solid: Option<Entry>,
    scaler: ScaleContext,
    faces: HashMap<(u64, u32), Face>,
    shelf: Shelf,
    /// The rows changed since the last recording.
    dirty: Option<(usize, usize)>,
    pub full: bool,
}

impl Default for Atlas {
    fn default() -> Self {
        Self {
            side: FIRST_SIDE,
            pixels: vec![0; FIRST_SIDE * FIRST_SIDE],
            glyphs: HashMap::new(),
            paths: HashMap::new(),
            blurred: HashMap::new(),
            solid: None,
            scaler: ScaleContext::new(),
            faces: HashMap::new(),
            shelf: Shelf::default(),
            dirty: None,
            full: false,
        }
    }
}

/// Glyphs further apart than a quarter of a pixel look different.
fn quarter(v: f64) -> u8 {
    ((v - v.floor()) * 4.0) as u8 & 3
}

impl Atlas {
    pub fn clear(&mut self) {
        self.glyphs.clear();
        self.paths.clear();
        self.blurred.clear();
        self.solid = None;
        let drawn = self.shelf.y + self.shelf.height;
        self.pixels[..drawn * self.side].fill(0);
        self.shelf = Shelf::default();
        self.dirty = None;
        self.full = false;
    }

    pub fn side(&self) -> usize {
        self.side
    }

    /// Whether it grew, which empties it.
    pub fn fit(&mut self, screen: (u32, u32)) -> bool {
        let pixels = screen.0 as f64 * screen.1 as f64 / 2.0;
        let wanted = (pixels.sqrt() as usize).next_power_of_two().min(MOST_SIDE);
        let mut grew = false;
        while self.side < wanted && self.grow() {
            grew = true;
        }
        grew
    }

    /// Doubles its side, which empties it.
    pub fn grow(&mut self) -> bool {
        if self.side >= MOST_SIDE {
            return false;
        }
        self.side *= 2;
        self.pixels = vec![0; self.side * self.side];
        self.shelf = Shelf::default();
        self.clear();
        true
    }

    /// The rows that changed since it was last asked, and which the first of them is.
    pub fn take_changes(&mut self) -> Option<(usize, Vec<u8>)> {
        let (from, to) = self.dirty.take()?;
        let side = self.side;
        Some((from, self.pixels[from * side..to * side].to_vec()))
    }

    fn place(&mut self, placement: zeno::Placement, data: &[u8]) -> Option<Entry> {
        self.place_above(placement, data, self.side)
    }

    fn place_above(
        &mut self,
        placement: zeno::Placement,
        data: &[u8],
        rows: usize,
    ) -> Option<Entry> {
        let (width, height) = (placement.width as usize, placement.height as usize);
        if width == 0 || height == 0 {
            return None;
        }
        let side = self.side;
        // A clear pixel between entries keeps filtering from mixing them.
        if self.shelf.x + width + 1 > side {
            self.shelf = Shelf {
                x: 0,
                y: self.shelf.y + self.shelf.height + 1,
                height: 0,
            };
        }
        let Shelf { x, y, .. } = self.shelf;
        if x + width + 1 > side || y + height + 1 > rows {
            self.full = true;
            return None;
        }
        for row in 0..height {
            let to = (y + row) * side + x;
            self.pixels[to..to + width].copy_from_slice(&data[row * width..(row + 1) * width]);
        }
        self.shelf.x += width + 1;
        self.shelf.height = self.shelf.height.max(height);
        // With the clear row below, which filtering reads too.
        let end = y + height + 1;
        let (from, to) = self.dirty.unwrap_or((y, end));
        self.dirty = Some((from.min(y), to.max(end)));
        Some(Entry {
            x: x as u16,
            y: y as u16,
            width: width as u16,
            height: height as u16,
            left: placement.left,
            top: placement.top,
            shrink: 1,
            side: side as u16,
        })
    }

    /// `slant` is how far it leans for each pixel up, for a font that has no italics.
    pub fn glyph(
        &mut self,
        font: &FontData,
        glyph: u32,
        size: f32,
        coords: &[i16],
        slant: f32,
        x: f64,
    ) -> Option<Drawn> {
        let mut hasher = DefaultHasher::new();
        coords.hash(&mut hasher);
        let quarter = quarter(x);
        let key = GlyphKey {
            font: font.data.id(),
            index: font.index,
            glyph,
            size: (size * 8.0) as u32,
            quarter,
            coords: hasher.finish(),
            slant: slant.to_bits(),
        };
        if let Some(drawn) = self.glyphs.get(&key) {
            return drawn.clone();
        }
        let data = font.data.as_ref();
        let index = font.index;
        let face = *self.faces.entry((key.font, index)).or_insert_with(|| {
            let f = FontRef::from_index(data, index as usize).unwrap();
            let parsed = skrifa::FontRef::from_index(data, index).ok();
            Face {
                offset: f.offset,
                key: f.key,
                is_layered: parsed
                    .as_ref()
                    .is_some_and(|f| f.colr().is_ok_and(|c| c.version() > 0)),
                #[cfg(target_vendor = "apple")]
                has_pictures: parsed.is_some_and(|f| {
                    let sbix = skrifa::raw::types::Tag::new(b"sbix");
                    f.table_data(sbix).is_some()
                }),
            }
        });
        if face.is_layered
            && let Ok(font) = skrifa::FontRef::from_index(data, index)
            && let Some(drawn) = layered::draw(&font, glyph, size, coords)
        {
            let drawn = Some(Drawn::Color(drawn));
            self.glyphs.insert(key, drawn.clone());
            return drawn;
        }
        #[cfg(target_vendor = "apple")]
        if face.has_pictures {
            let drawn = crate::coretext::draw(data, index, glyph, size).map(Drawn::Color);
            self.glyphs.insert(key, drawn.clone());
            return drawn;
        }
        let font = FontRef {
            data,
            offset: face.offset,
            key: face.key,
        };
        let mut scaler = self
            .scaler
            .builder(font)
            .size(size)
            .hint(false)
            .normalized_coords(coords)
            .build();
        let image = Render::new(&[
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
            Source::Outline,
        ])
        .format(Format::Alpha)
        .offset(Vector::new(quarter as f32 / 4.0, 0.0))
        .transform((slant != 0.0).then(|| zeno::Transform::new(1.0, 0.0, slant, 1.0, 0.0, 0.0)))
        .render(&mut scaler, glyph as u16);
        let drawn = image.and_then(|image| {
            if image.content != Content::Color {
                return self.place(image.placement, &image.data).map(Drawn::Mask);
            }
            let placement = image.placement;
            Some(Drawn::Color(ColorGlyph {
                picture: image.data.into(),
                width: placement.width,
                height: placement.height,
                left: placement.left,
                top: placement.top,
            }))
        });
        self.glyphs.insert(key, drawn.clone());
        drawn
    }

    pub fn blur(&mut self, of: Entry, sigma: f32) -> Option<Entry> {
        let sigma = sigma.min(WIDEST_BLUR);
        let key = (of.x, of.y, of.width, of.height, (sigma * 4.0) as u16);
        if let Some(blurred) = self.blurred.get(&key) {
            return blurred.map(|b| Entry {
                left: of.left + b.left,
                top: of.top + b.top,
                ..b
            });
        }
        // Kept smaller the more it is blurred, which hides the difference, as text shadows would otherwise fill
        // the atlas.
        let shrink = match sigma {
            6.0.. => 4,
            2.5.. => 2,
            _ => 1,
        };
        let sigma = sigma / shrink as f32;
        let margin = (sigma * 2.5).ceil() as usize;
        let width = (of.width as usize).div_ceil(shrink) + 2 * margin;
        let height = (of.height as usize).div_ceil(shrink) + 2 * margin;
        let mut pixels = vec![0.0; width * height];
        let area = (shrink * shrink) as f32;
        for row in 0..of.height as usize {
            let from = (of.y as usize + row) * self.side + of.x as usize;
            let to = (row / shrink + margin) * width + margin;
            for x in 0..of.width as usize {
                pixels[to + x / shrink] += self.pixels[from + x] as f32 / area;
            }
        }
        let weights: Vec<f32> = (0..=margin)
            .map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp())
            .collect();
        let sum = weights[0] + 2.0 * weights[1..].iter().sum::<f32>();
        for (count, step, lines, next) in [(width, 1, height, width), (height, width, width, 1)] {
            let sharp = pixels.clone();
            for line in 0..lines {
                for i in 0..count {
                    let at = |i: usize| sharp[line * next + i * step];
                    let near = (1..=margin).map(|d| {
                        let before = if i >= d { at(i - d) } else { 0.0 };
                        let after = if i + d < count { at(i + d) } else { 0.0 };
                        (before + after) * weights[d]
                    });
                    pixels[line * next + i * step] = (at(i) * weights[0] + near.sum::<f32>()) / sum;
                }
            }
        }
        let data: Vec<u8> = pixels.iter().map(|v| (v + 0.5) as u8).collect();
        let placement = zeno::Placement {
            left: -((margin * shrink) as i32),
            top: (margin * shrink) as i32,
            width: width as u32,
            height: height as u32,
        };
        // Leaves rows to sharp entries, so that a frame with more shadows than fit still shows its text.
        let sharp_rows = self.side / 4;
        let blurred = self
            .place_above(placement, &data, self.side - sharp_rows)
            .map(|entry| Entry {
                shrink: shrink as u16,
                ..entry
            });
        self.blurred.insert(key, blurred);
        blurred.map(|b| Entry {
            left: of.left + b.left,
            top: of.top + b.top,
            ..b
        })
    }

    /// A filled path, placed from the whole pixel its transform puts it at, or the tile of it that starts
    /// so far from there.
    pub fn path(
        &mut self,
        path: &BezPath,
        rule: Fill,
        transform: Affine,
        tile: Option<(i32, i32)>,
    ) -> Option<Entry> {
        let [a, b, c, d, e, f] = transform.as_coeffs();
        // A turned shape's offset changes with its angle, which CSS turns about the shape's centre: a quarter
        // of a pixel moves that centre about as the angle changes, so a spinner wobbles. Turned shapes change
        // with every angle anyway, so they keep their place to a 64th, which caching loses nothing to.
        let steps = if b != 0.0 || c != 0.0 { 64.0 } else { 4.0 };
        let part = |v: f64| ((v - v.floor()) * steps) as u16 % steps as u16;
        let (qx, qy) = (part(e), part(f));
        let mut hasher = DefaultHasher::new();
        for el in path.elements() {
            std::mem::discriminant(el).hash(&mut hasher);
            let (points, n) = points_of(el);
            for p in &points[..n] {
                (p.x.to_bits(), p.y.to_bits()).hash(&mut hasher);
            }
        }
        for v in [a, b, c, d] {
            ((v * 256.0) as i64).hash(&mut hasher);
        }
        (qx, qy, steps as u8, rule == Fill::NonZero, tile).hash(&mut hasher);
        let key = hasher.finish();
        if let Some(entry) = self.paths.get(&key) {
            return *entry;
        }
        let local = Affine::new([a, b, c, d, qx as f64 / steps, qy as f64 / steps]);
        let at = |p: Point| {
            let p = local * p;
            Vector::new(p.x as f32, p.y as f32)
        };
        let commands: Vec<Command> = path
            .elements()
            .iter()
            .map(|el| match *el {
                PathEl::MoveTo(p) => Command::MoveTo(at(p)),
                PathEl::LineTo(p) => Command::LineTo(at(p)),
                PathEl::QuadTo(a, b) => Command::QuadTo(at(a), at(b)),
                PathEl::CurveTo(a, b, c) => Command::CurveTo(at(a), at(b), at(c)),
                PathEl::ClosePath => Command::Close,
            })
            .collect();
        let rule = match rule {
            Fill::NonZero => zeno::Fill::NonZero,
            Fill::EvenOdd => zeno::Fill::EvenOdd,
        };
        let mut mask = Mask::new(commands.as_slice());
        mask.style(Style::Fill(rule)).format(Format::Alpha);
        if let Some((x, y)) = tile {
            mask.size(TILE, TILE).offset((-x as f32, -y as f32));
        }
        let (data, placement) = mask.render();
        let all = |value: u8| tile.is_some() && data.iter().all(|v| *v == value);
        let entry = if all(0) {
            None
        } else if all(255) {
            self.solid = self.solid.or_else(|| self.place(placement, &data));
            self.solid
        } else {
            self.place(placement, &data)
        };
        self.paths.insert(key, entry);
        entry
    }
}

pub(crate) fn points_of(el: &PathEl) -> ([Point; 3], usize) {
    let none = Point::ZERO;
    match *el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => ([p, none, none], 1),
        PathEl::QuadTo(a, b) => ([a, b, none], 2),
        PathEl::CurveTo(a, b, c) => ([a, b, c], 3),
        PathEl::ClosePath => ([none; 3], 0),
    }
}
