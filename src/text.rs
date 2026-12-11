//! Text: shaping with cosmic-text and blending the glyph coverage into the shm buffer.
//!
//! One buffer is shaped per coloured segment. Glyph coverage is blended straight into
//! the `wl_shm` bytes (premultiplied R, G, B, A), so no intermediate image is built for
//! an ordinary outline glyph.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use swash::scale::{Render, ScaleContext, Source, StrikeWith};

use crate::color::Color;

/// How many shaped strings are kept before the oldest is dropped.
///
/// Sized from measurement, not taste. A quiet bar holds about 63, and each one costs
/// about 8 KB of heap. The drum is what makes this a bound worth having: one song change
/// shapes about 45 strings it will never ask for again - frame 1 is never drawn twice -
/// and at a larger cap they push the strings that *are* asked for again (the host, the
/// workspaces, the labels) out of the cache and get reshaped on every frame. 128 leaves
/// the steady set alone and still caps the transient burst at about a megabyte.
const SHAPED_KEPT: usize = 128;
/// How many rasterised glyphs cosmic-text may hold before its unbounded cache is reset.
const GLYPHS_KEPT: usize = 2048;

struct Shaped {
    buffer: Buffer,
    width: f32,
}

type Key = (String, u32);

/// Which glyph sources to try, in order.
///
/// The embedded alpha bitmaps come first on purpose: Terminess ships `EBDT`/`EBLC`
/// strikes, and FreeType-backed toolkits (what the reference bar uses) pick them, which
/// is why that bar's letters are crisp single pixels. cosmic-text's own rasteriser only
/// offers outline and colour sources, so it draws the outline and the text comes out
/// soft. Everything without a strike at this size falls through to the hinted outline.
const SOURCES: [Source; 4] = [
    Source::Bitmap(StrikeWith::ExactSize),
    Source::ColorBitmap(StrikeWith::BestFit),
    Source::ColorOutline(0),
    Source::Outline,
];

/// One rasterised glyph, ready to composite.
struct Raster {
    left: i32,
    top: i32,
    w: u32,
    h: u32,
    /// Whether the pixels are RGBA (an emoji) rather than 8-bit coverage.
    colour: bool,
    data: Vec<u8>,
}

type GlyphKey = (cosmic_text::fontdb::ID, u16, u32);

pub struct TextRenderer {
    fonts: FontSystem,
    scale: ScaleContext,
    glyphs: HashMap<GlyphKey, Arc<Raster>>,
    family: String,
    /// The weight the named face is actually registered under.
    ///
    /// cosmic-text only keeps a face for the default family when its registered weight
    /// matches the attributes, and Terminess Nerd Font Mono is registered as *Medium*
    /// (500), not Normal. Asking for Normal silently drops it and the whole bar renders
    /// in a proportional fallback, so the real weight is looked up once and used.
    weight: cosmic_text::Weight,
    size: f32,
    fallback_size: f32,
    tracking: f32,
    cache: HashMap<Key, Shaped>,
    order: VecDeque<Key>,
}

/// Whether a character is better served by the CJK fallback face, which the design puts
/// one pixel smaller than the Latin one.
fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x1100..=0x11FF      // Hangul Jamo
        | 0x2E80..=0x2EFF    // CJK radicals
        | 0x3000..=0x303F    // CJK punctuation
        | 0x3040..=0x309F    // Hiragana
        | 0x30A0..=0x30FF    // Katakana
        | 0x3400..=0x4DBF    // CJK extension A
        | 0x4E00..=0x9FFF    // CJK unified
        | 0xAC00..=0xD7AF    // Hangul syllables
        | 0xF900..=0xFAFF    // CJK compatibility
        | 0xFF00..=0xFFEF    // Fullwidth forms
        | 0x20000..=0x2FA1F  // CJK extensions B+
    )
}

/// Split a string into runs that share one font size: CJK runs use the fallback size.
pub fn chunks(text: &str, size: f32, fallback_size: f32) -> Vec<(&str, f32)> {
    let mut out: Vec<(&str, f32)> = Vec::new();
    let mut start = 0;
    let mut current: Option<bool> = None;
    for (i, ch) in text.char_indices() {
        let cjk = is_cjk(ch);
        if let Some(previous) = current
            && previous != cjk
        {
            out.push((&text[start..i], if previous { fallback_size } else { size }));
            start = i;
        }
        current = Some(cjk);
    }
    if start < text.len() {
        out.push((&text[start..], if current == Some(true) { fallback_size } else { size }));
    }
    out
}

impl TextRenderer {
    pub fn new(
        family: &str,
        size: f32,
        fallback: &[String],
        fallback_size: f32,
        tracking: f32,
    ) -> TextRenderer {
        let mut fonts = load_fonts(family, fallback);
        // Point the generic families at something real, so a glyph the named face lacks
        // has somewhere to fall back to.
        if let Some(first) = fallback.first() {
            fonts.db_mut().set_sans_serif_family(first.clone());
            fonts.db_mut().set_serif_family(first.clone());
        }
        fonts.db_mut().set_monospace_family(family.to_string());
        if !installed(&fonts, family) {
            log::warn!("the font family {family:?} is not installed; falling back");
        }
        let weight = face_weight(&fonts, family);
        keep_only(&mut fonts, family, fallback);
        TextRenderer {
            fonts,
            scale: ScaleContext::new(),
            glyphs: HashMap::new(),
            family: family.to_string(),
            weight,
            size,
            fallback_size,
            tracking,
            cache: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// The line box for a size, which is the bar's own unless the compositor asked for a
    /// scaled buffer.
    pub fn line_height_for(&self, size: f32) -> f32 {
        (size * 1.3).ceil()
    }

    /// The fallback size that goes with a requested size.
    ///
    /// The CJK face is one pixel smaller than the Latin one at the bar's own size; at any
    /// other size it has to keep that proportion, or a 2x bar draws its CJK runs at 1x.
    fn fallback_for(&self, size: f32) -> f32 {
        if self.size > 0.0 && size.is_finite() {
            self.fallback_size * (size / self.size)
        } else {
            self.fallback_size
        }
    }

    fn key(text: &str, size: f32) -> Key {
        (text.to_string(), size.round() as u32)
    }

    /// Shape `text` at `size` if it is not already in the cache.
    fn ensure(&mut self, text: &str, size: f32) {
        let key = Self::key(text, size);
        if self.cache.contains_key(&key) {
            return;
        }
        let TextRenderer {
            fonts,
            cache,
            order,
            tracking,
            family,
            weight,
            ..
        } = self;
        let line = (size * 1.3).ceil();
        let mut buffer = Buffer::new(fonts, Metrics::new(size, line));
        buffer.set_size(None, None);
        let attrs = Attrs::new()
            .family(Family::Name(family))
            .weight(*weight)
            .letter_spacing(*tracking / size);
        buffer.set_hinting(cosmic_text::Hinting::Enabled);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        let width = buffer
            .layout_runs()
            .fold(0.0f32, |acc, run| acc.max(run.line_w));
        if cache.len() >= SHAPED_KEPT
            && let Some(oldest) = order.pop_front()
        {
            cache.remove(&oldest);
        }
        order.push_back(key.clone());
        cache.insert(key, Shaped { buffer, width });
    }

    /// Width of `text` in logical pixels, summing the CJK and Latin runs.
    pub fn measure(&mut self, text: &str, size: f32) -> f32 {
        let mut total = 0.0;
        let fallback = self.fallback_for(size);
        for (chunk, piece_size) in chunks(text, size, fallback) {
            if chunk.is_empty() {
                continue;
            }
            self.ensure(chunk, piece_size);
            let some = self.cache.get(&Self::key(chunk, piece_size));
            total += some.map_or(0.0, |shaped| shaped.width);
        }
        total
    }

    /// Draw `text` with its line box top-left at `x, y`.
    ///
    /// Every glyph is snapped to whole pixels and rasterised from the source that suits
    /// it: the font's own bitmap strike when it has one at this size (crisp), the hinted
    /// outline otherwise.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        canvas: &mut [u8],
        stride: usize,
        width: u32,
        height: u32,
        x: i32,
        y: i32,
        text: &str,
        size: f32,
        color: Color,
    ) {
        let mut pen = x;
        let fallback = self.fallback_for(size);
        for (chunk, piece_size) in chunks(text, size, fallback) {
            if chunk.is_empty() {
                continue;
            }
            self.ensure(chunk, piece_size);
            let TextRenderer {
                fonts,
                scale,
                glyphs,
                cache,
                ..
            } = self;
            let key = Self::key(chunk, piece_size);
            let Some(Shaped { buffer, width: advance }) = cache.get(&key) else {
                continue;
            };
            let advance = *advance as i32;
            for run in buffer.layout_runs() {
                for glyph in run.glyphs.iter() {
                    let physical = glyph.physical((0.0, run.line_y), 1.0);
                    let gkey = (glyph.font_id, glyph.glyph_id, glyph.font_size.to_bits());
                    let raster = match glyphs.get(&gkey) {
                        Some(raster) => raster.clone(),
                        None => {
                            let Some(raster) = rasterise(
                                fonts,
                                scale,
                                glyph.font_id,
                                glyph.font_weight,
                                glyph.glyph_id,
                                glyph.font_size,
                            ) else {
                                continue;
                            };
                            if glyphs.len() >= GLYPHS_KEPT {
                                glyphs.clear();
                            }
                            let raster = Arc::new(raster);
                            glyphs.insert(gkey, raster.clone());
                            raster
                        }
                    };
                    let px = pen + physical.x + raster.left;
                    let py = y + physical.y - raster.top;
                    blend(canvas, stride, width, height, px, py, &raster, color);
                }
            }
            pen += advance;
        }
    }

    /// Let the glyph cache go once it has grown past the cap.
    pub fn trim(&mut self) {
        if self.glyphs.len() >= GLYPHS_KEPT {
            self.glyphs.clear();
        }
    }
}

/// Rasterise one glyph from the best source the font offers at this size.
fn rasterise(
    fonts: &mut FontSystem,
    scale: &mut ScaleContext,
    font_id: cosmic_text::fontdb::ID,
    weight: cosmic_text::fontdb::Weight,
    glyph_id: u16,
    size: f32,
) -> Option<Raster> {
    let font = fonts.get_font(font_id, weight)?;
    let mut scaler = scale
        .builder(font.as_swash())
        .size(size)
        .hint(true)
        .build();
    let mut render = Render::new(&SOURCES);
    render.format(swash::zeno::Format::Alpha);
    let image = render.render(&mut scaler, glyph_id)?;
    let placement = image.placement;
    if placement.width == 0 || placement.height == 0 {
        return None;
    }
    Some(Raster {
        left: placement.left,
        top: placement.top,
        w: placement.width,
        h: placement.height,
        colour: matches!(image.content, swash::scale::image::Content::Color),
        data: image.data,
    })
}

/// Composite one glyph over the premultiplied shm bytes.
#[allow(clippy::too_many_arguments)]
fn blend(
    canvas: &mut [u8],
    stride: usize,
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    raster: &Raster,
    color: Color,
) {
    let (fw, fh) = (width as i32, height as i32);
    if raster.w == 0 || raster.h == 0 {
        return;
    }
    for row in 0..raster.h {
        let py = y + row as i32;
        if py < 0 || py >= fh {
            continue;
        }
        for col in 0..raster.w {
            let px = x + col as i32;
            if px < 0 || px >= fw {
                continue;
            }
            let s = (row as usize * raster.w as usize + col as usize)
                * if raster.colour { 4 } else { 1 };
            // Coverage for an outline or a monochrome bitmap; straight RGBA otherwise.
            let (sr, sg, sb, a) = if raster.colour {
                let a = raster.data[s + 3] as u32;
                (
                    raster.data[s] as u32 * a / 255,
                    raster.data[s + 1] as u32 * a / 255,
                    raster.data[s + 2] as u32 * a / 255,
                    a,
                )
            } else {
                let a = raster.data[s] as u32;
                (
                    color.r as u32 * a / 255,
                    color.g as u32 * a / 255,
                    color.b as u32 * a / 255,
                    a,
                )
            };
            if a == 0 {
                continue;
            }
            let inv = 255 - a;
            let i = py as usize * stride + px as usize * 4;
            canvas[i] = (sr + (canvas[i] as u32 * inv + 127) / 255) as u8;
            canvas[i + 1] = (sg + (canvas[i + 1] as u32 * inv + 127) / 255) as u8;
            canvas[i + 2] = (sb + (canvas[i + 2] as u32 * inv + 127) / 255) as u8;
            canvas[i + 3] = (a + (canvas[i + 3] as u32 * inv + 127) / 255).min(255) as u8;
        }
    }
}

/// Load only the exact files the named family and its fallbacks resolve to.
///
/// The system database is asked first, so the file is the one fontconfig — and every
/// other program on the machine — picks; then only those files are loaded. Loading a
/// handful instead of every installed face is deterministic, cheap in memory, and lets
/// the bar say in its log exactly which file it is drawing with.
fn load_fonts(family: &str, fallback: &[String]) -> FontSystem {
    use cosmic_text::fontdb::{Family as DbFamily, Query, Source};
    let probe = FontSystem::new();
    let mut files: Vec<PathBuf> = Vec::new();
    let resolve = |name: &str| -> Option<(String, Option<PathBuf>)> {
        let query = Query {
            families: &[DbFamily::Name(name)],
            ..Default::default()
        };
        let id = probe.db().query(&query)?;
        let face = probe.db().face(id)?;
        let path = match &face.source {
            Source::File(path) => Some(path.clone()),
            Source::SharedFile(path, _) => Some(path.clone()),
            Source::Binary(_) => None,
        };
        Some((face.post_script_name.clone(), path))
    };
    let wanted: Vec<String> = std::iter::once(family.to_string())
        .chain(fallback.iter().cloned())
        .collect();
    for name in &wanted {
        match resolve(name) {
            Some((post, Some(path))) => {
                log::info!("font {name:?} ({post}) <- {}", path.display());
                if !files.contains(&path) {
                    files.push(path);
                }
            }
            Some((post, None)) => log::warn!("font {name:?} ({post}) has no file on disk"),
            None => log::warn!("font {name:?} was not found; it will be substituted"),
        }
    }
    drop(probe);
    if files.is_empty() {
        log::warn!("no font file could be resolved; using every installed font");
        return FontSystem::new();
    }
    FontSystem::new_with_fonts(files.into_iter().map(Source::File))
}

fn installed(fonts: &FontSystem, family: &str) -> bool {
    let wanted = family.to_lowercase();
    fonts.db().faces().any(|face| {
        face.families
            .iter()
            .any(|(name, _)| name.to_lowercase() == wanted)
    })
}

/// The weight the named family is registered under, which the attributes must match.
fn face_weight(fonts: &FontSystem, family: &str) -> cosmic_text::Weight {
    use cosmic_text::fontdb::{Family as DbFamily, Query};
    let query = Query {
        families: &[DbFamily::Name(family)],
        ..Default::default()
    };
    fonts
        .db()
        .query(&query)
        .and_then(|id| fonts.db().face(id).map(|face| face.weight))
        .unwrap_or(cosmic_text::Weight::NORMAL)
}

/// Drop every face that is not the requested family or one of the fallbacks, so the bar
/// maps only the fonts it draws with.
fn keep_only(fonts: &mut FontSystem, family: &str, fallback: &[String]) {
    let mut keep: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        let lower = name.to_lowercase();
        if !keep.contains(&lower) {
            keep.push(lower);
        }
    };
    add(family);
    for name in fallback {
        add(name);
    }
    for name in ["Noto Color Emoji", "Symbols Nerd Font", "Noto Sans"] {
        add(name);
    }
    let ids: Vec<_> = fonts
        .db()
        .faces()
        .filter(|face| {
            !face
                .families
                .iter()
                .any(|(name, _)| keep.contains(&name.to_lowercase()))
        })
        .map(|face| face.id)
        .collect();
    for id in ids {
        fonts.db_mut().remove_face(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cjk_and_latin_split_into_their_own_sizes() {
        let got = chunks("abあいうc", 14.0, 13.0);
        assert_eq!(got, vec![("ab", 14.0), ("あいう", 13.0), ("c", 14.0)]);
    }

    #[test]
    fn a_plain_string_is_one_run() {
        assert_eq!(chunks("hello", 14.0, 13.0), vec![("hello", 14.0)]);
    }

    #[test]
    fn hangul_is_treated_as_cjk() {
        assert_eq!(chunks("가나", 14.0, 13.0), vec![("가나", 13.0)]);
    }
}

