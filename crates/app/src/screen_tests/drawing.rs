//! What a screen paints, read back in tests: every letter with its box and
//! the part of the window it may paint in. Letters are as wide as the
//! terminal themes' font, the widest the app writes in, on every system, so
//! a text that fits here fits there.

use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_kit::{
    AtlasKey, AtlasTextureId, AtlasTextureKind, AtlasTile, Bounds, DevicePixels, Font, FontId,
    FontMetrics, FontRun, GlyphId, Hsla, LineLayout, NoopTextSystem, Pixels, PlatformAtlas,
    PlatformHeadlessRenderer, PlatformTextSystem, RenderGlyphParams, ScaledPixels, Scene, Size,
    TextRenderingMode, TileId, point, px, size,
};
use image::RgbaImage;

/// A result as GPUI's traits spell it.
type Answer<T> = gpui_kit::Result<T>;

/// How wide a letter is and how far it rises from the line it sits on, as
/// parts of the font's size.
const WIDE: f32 = 0.6;
const RISES: f32 = 0.7;

/// Text without a font: every letter 0.6 of the size wide, as in JetBrains
/// Mono, and its glyph is the letter itself.
pub struct Letters;

impl PlatformTextSystem for Letters {
    fn add_fonts(&self, _: Vec<Cow<'static, [u8]>>) -> Answer<()> {
        Ok(())
    }

    fn all_font_names(&self) -> Vec<String> {
        Vec::new()
    }

    fn font_id(&self, font: &Font) -> Answer<FontId> {
        NoopTextSystem.font_id(font)
    }

    fn font_metrics(&self, font: FontId) -> FontMetrics {
        NoopTextSystem.font_metrics(font)
    }

    fn typographic_bounds(&self, font: FontId, glyph: GlyphId) -> Answer<Bounds<f32>> {
        NoopTextSystem.typographic_bounds(font, glyph)
    }

    fn advance(&self, font: FontId, _: GlyphId) -> Answer<Size<f32>> {
        NoopTextSystem.advance(font, GlyphId(1))
    }

    fn glyph_for_char(&self, _: FontId, letter: char) -> Option<GlyphId> {
        Some(GlyphId(letter as u32))
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Answer<Bounds<DevicePixels>> {
        let em = f32::from(params.font_size) * params.scale_factor;
        let blank = char::from_u32(params.glyph_id.0).is_none_or(char::is_whitespace);
        if blank {
            return Ok(Bounds::default());
        }
        let pixels = |part: f32| DevicePixels((part * em).round() as i32);
        Ok(Bounds::new(
            point(DevicePixels(0), pixels(-RISES)),
            size(pixels(WIDE), pixels(RISES)),
        ))
    }

    fn rasterize_glyph(
        &self,
        _: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> Answer<(Size<DevicePixels>, Vec<u8>)> {
        Ok((bounds.size, Vec::new()))
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        let mut line = NoopTextSystem.layout_line(text, font_size, runs);
        let mut at = px(0.);
        for glyph in line.runs.iter_mut().flat_map(|run| &mut run.glyphs) {
            let letter = text[glyph.index..].chars().next().unwrap_or(' ');
            glyph.id = GlyphId(letter as u32);
            glyph.is_emoji = false;
            glyph.position.x = at;
            at += font_size * WIDE;
        }
        line.width = at;
        line
    }

    fn recommended_rendering_mode(&self, _: FontId, _: Pixels) -> TextRenderingMode {
        TextRenderingMode::Grayscale
    }
}

/// The tiles of what was painted; a letter's tile is numbered as the letter,
/// anything else past every letter.
#[derive(Default)]
struct Tiles(Mutex<HashMap<AtlasKey, AtlasTile>>);

const PAST_LETTERS: u32 = char::MAX as u32 + 1;

impl PlatformAtlas for Tiles {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> Answer<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Answer<Option<AtlasTile>> {
        let mut tiles = self.0.lock().unwrap();
        if let Some(tile) = tiles.get(&key) {
            return Ok(Some(*tile));
        }
        let Some((size, _)) = build()? else {
            return Ok(None);
        };
        let number = match &key {
            AtlasKey::Glyph(glyph) => glyph.glyph_id.0,
            _ => PAST_LETTERS,
        };
        let tile = AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: AtlasTextureKind::Monochrome,
            },
            tile_id: TileId(number),
            padding: 0,
            bounds: Bounds::new(point(DevicePixels(0), DevicePixels(0)), size),
        };
        tiles.insert(key, tile);
        Ok(Some(tile))
    }

    fn remove(&self, key: &AtlasKey) {
        self.0.lock().unwrap().remove(key);
    }
}

/// One letter as painted, in window pixels.
#[derive(Debug, Clone, Copy)]
struct Letter {
    letter: char,
    place: Bounds<Pixels>,
    /// Where it may paint: what is out of it does not show.
    shows: Bounds<Pixels>,
}

/// A line drawn around something.
#[derive(Debug, Clone, Copy)]
struct Border {
    color: Hsla,
    place: Bounds<Pixels>,
    shows: Bounds<Pixels>,
}

/// Keeps what the frame it is asked for paints instead of an image.
#[derive(Clone, Default)]
pub struct Reader(Rc<RefCell<Painted>>);

impl Reader {
    pub fn renderer(&self) -> Box<dyn PlatformHeadlessRenderer> {
        Box::new(Renderer {
            tiles: Arc::new(Tiles::default()),
            read: self.clone(),
        })
    }

    /// What the last frame asked for paints.
    pub fn painted(&self) -> Painted {
        self.0.borrow().clone()
    }
}

struct Renderer {
    tiles: Arc<Tiles>,
    read: Reader,
}

/// GPUI's test windows have two device pixels in each pixel.
const SCALE: f32 = 2.;

fn in_pixels(bounds: Bounds<ScaledPixels>) -> Bounds<Pixels> {
    let pixels = |scaled: ScaledPixels| px(scaled.as_f32() / SCALE);
    Bounds::new(
        point(pixels(bounds.origin.x), pixels(bounds.origin.y)),
        size(pixels(bounds.size.width), pixels(bounds.size.height)),
    )
}

impl PlatformHeadlessRenderer for Renderer {
    fn render_scene_to_image(&mut self, scene: &Scene, _: Size<DevicePixels>) -> Answer<RgbaImage> {
        let mut letters: Vec<Letter> = scene
            .monochrome_sprites
            .iter()
            .filter_map(|sprite| {
                Some(Letter {
                    letter: char::from_u32(sprite.tile.tile_id.0)?,
                    place: in_pixels(sprite.bounds),
                    shows: in_pixels(sprite.content_mask.bounds),
                })
            })
            .collect();
        // The scene keeps equal letters together, not texts.
        let reading = |Letter { place, shows, .. }: &Letter| {
            [place.bottom(), shows.left(), shows.top(), place.left()].map(f32::from)
        };
        letters.sort_by(|one, other| {
            let (one, other) = (reading(one), reading(other));
            one.partial_cmp(&other).unwrap_or(Ordering::Equal)
        });
        let borders = scene
            .quads
            .iter()
            .filter(|quad| quad.border_widths.top.as_f32() > 0.)
            .map(|quad| Border {
                color: quad.border_color,
                place: in_pixels(quad.bounds),
                shows: in_pixels(quad.content_mask.bounds),
            })
            .collect();
        *self.read.0.borrow_mut() = Painted { letters, borders };
        Ok(RgbaImage::new(1, 1))
    }

    fn render_scene(&mut self, _: &Scene, _: Size<DevicePixels>) -> Answer<()> {
        Ok(())
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.tiles.clone()
    }
}

/// What one frame paints.
#[derive(Clone, Default)]
pub struct Painted {
    /// In reading order.
    letters: Vec<Letter>,
    borders: Vec<Border>,
}

/// Less than this is rounding, not a letter out of its place.
const ROUNDING: Pixels = px(1.);

impl Painted {
    /// Every text on screen, top to bottom.
    pub fn lines(&self) -> Vec<String> {
        self.runs().into_iter().map(|run| self.read(run)).collect()
    }

    /// The middle of the `nth` text that has `wanted` in it, from the top.
    pub fn middle_of(&self, wanted: &str, nth: usize) -> Option<gpui_kit::Point<Pixels>> {
        self.runs()
            .into_iter()
            .filter(|run| self.read(run.clone()).contains(wanted))
            .nth(nth)
            .map(|run| self.place(run).center())
    }

    /// The texts with a letter cut on its left or right, which scrolling
    /// down does not bring back.
    pub fn cut_at_the_side(&self) -> Vec<String> {
        self.with_a_letter(|Letter { place, shows, .. }| {
            place.left() < shows.left() - ROUNDING || place.right() > shows.right() + ROUNDING
        })
    }

    /// The texts with a letter cut anywhere. One that ends right at a space
    /// between two words looks whole, which another window width gives away.
    pub fn cut(&self) -> Vec<String> {
        self.with_a_letter(|Letter { place, shows, .. }| {
            place.left() < shows.left() - ROUNDING
                || place.right() > shows.right() + ROUNDING
                || place.top() < shows.top() - ROUNDING
                || place.bottom() > shows.bottom() + ROUNDING
        })
    }

    /// The texts painted over one another.
    pub fn overlapping(&self) -> Vec<(String, String)> {
        let runs = self.runs();
        let boxes: Vec<Bounds<Pixels>> = runs.iter().map(|run| self.place(run.clone())).collect();
        let mut found = Vec::new();
        for (at, one) in boxes.iter().enumerate() {
            for (after, other) in boxes.iter().enumerate().skip(at + 1) {
                let shared = one.intersect(other).size;
                if shared.width > ROUNDING && shared.height > ROUNDING {
                    found.push((self.read(runs[at].clone()), self.read(runs[after].clone())));
                }
            }
        }
        found
    }

    /// The boxes with a border of `color`, whatever its opacity, and whether
    /// each shows from top to bottom.
    pub fn bordered(&self, color: Hsla) -> Vec<(Bounds<Pixels>, bool)> {
        let mut boxes: Vec<(Bounds<Pixels>, Bounds<Pixels>)> = Vec::new();
        for Border { place, shows, .. } in self
            .borders
            .iter()
            .filter(|border| border.color.alpha(1.) == color.alpha(1.))
        {
            let shown = place.intersect(shows);
            // GPUI paints a border side by side.
            match boxes.iter_mut().find(|(one, _)| one == place) {
                Some((_, seen)) => *seen = seen.union(&shown),
                None => boxes.push((*place, shown)),
            }
        }
        boxes
            .into_iter()
            .map(|(place, seen)| (place, place.size.height - seen.size.height < ROUNDING))
            .collect()
    }

    fn with_a_letter(&self, wrong: impl Fn(&Letter) -> bool) -> Vec<String> {
        self.runs()
            .into_iter()
            .filter(|run| self.letters[run.clone()].iter().any(&wrong))
            .map(|run| self.read(run))
            .collect()
    }

    /// The letters side by side on the same line.
    fn runs(&self) -> Vec<Range<usize>> {
        let mut runs: Vec<Range<usize>> = Vec::new();
        for (at, letter) in self.letters.iter().enumerate() {
            let follows = at.checked_sub(1).is_some_and(|before| {
                let before = &self.letters[before];
                let gap = letter.place.left() - before.place.right();
                before.place.bottom() == letter.place.bottom()
                    && before.place.size.height == letter.place.size.height
                    && before.shows == letter.shows
                    && gap > -ROUNDING
                    && gap < before.place.size.width * 1.5
            });
            match runs.last_mut() {
                Some(run) if follows => run.end = at + 1,
                _ => runs.push(at..at + 1),
            }
        }
        runs
    }

    fn place(&self, run: Range<usize>) -> Bounds<Pixels> {
        self.letters[run]
            .iter()
            .map(|letter| letter.place.intersect(&letter.shows))
            .reduce(|all, one| all.union(&one))
            .unwrap_or_default()
    }

    fn read(&self, run: Range<usize>) -> String {
        let mut text = String::new();
        let mut end = None;
        for letter in &self.letters[run] {
            if end.is_some_and(|end| letter.place.left() > end + ROUNDING) {
                text.push(' ');
            }
            text.push(letter.letter);
            end = Some(letter.place.right());
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, Div, HeadlessAppContext, Render, Window, div};

    use super::*;

    struct Page(fn() -> Div);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().text_size(px(20.)).child((self.0)())
        }
    }

    fn drawn(page: fn() -> Div) -> Painted {
        let reader = Reader::default();
        let renderer = reader.clone();
        let mut app =
            HeadlessAppContext::with_platform(Arc::new(Letters), Arc::new(()), move || {
                Ok(Some(renderer.renderer()))
            });
        let window = app
            .open_window(size(px(400.), px(200.)), |_, cx| cx.new(|_| Page(page)))
            .unwrap();
        app.capture_screenshot(window.into()).unwrap();
        reader.painted()
    }

    #[test]
    fn a_text_with_room_is_read_whole() {
        let painted = drawn(|| div().child("Preço de custo").child("R$ 32,34"));
        assert_eq!(painted.lines(), ["Preço de custo", "R$ 32,34"]);
        assert!(painted.cut().is_empty());
        assert!(painted.overlapping().is_empty());
    }

    #[test]
    fn a_text_wider_than_its_box_is_cut_at_the_side() {
        let painted = drawn(|| {
            div()
                .w(px(80.))
                .overflow_hidden()
                .whitespace_nowrap()
                .child("Preço de custo")
        });
        assert_eq!(painted.cut_at_the_side(), ["Preço d"]);
        assert_eq!(painted.cut(), ["Preço d"]);
    }

    #[test]
    fn a_text_taller_than_its_box_is_cut_but_not_at_the_side() {
        let painted = drawn(|| div().h(px(20.)).overflow_hidden().child("Preço"));
        assert_eq!(painted.cut(), ["Preço"]);
        assert!(painted.cut_at_the_side().is_empty());
    }

    #[test]
    fn a_text_over_another_one_is_told() {
        let painted = drawn(|| {
            div()
                .child(div().h(px(5.)).child("Preço"))
                .child(div().child("Custo"))
        });
        assert_eq!(
            painted.overlapping(),
            [("Preço".to_owned(), "Custo".to_owned())]
        );
    }
}
