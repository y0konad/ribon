//! Painting: tiny-skia rectangles and borders, then glyph coverage.

use anyhow::{Context as _, Result};
use tiny_skia::{FillRule, Paint, PathBuilder, PixmapMut, Rect, Stroke, Transform};

use crate::color::Color;
use crate::text::TextRenderer;

/// One thing to draw, in logical pixels.
pub enum Item {
    /// A filled rectangle, optionally with a 1 px border inside its edge.
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Color,
        border: Option<Color>,
    },
    /// A run of text with its line-box top-left at `x, y`.
    Text {
        x: f32,
        y: f32,
        text: String,
        size: f32,
        color: Color,
    },
}

/// A whole bar for one surface, ready to paint.
#[derive(Default)]
pub struct Frame {
    pub background: Color,
    pub items: Vec<Item>,
}

impl Frame {
    /// Whether anything is drawn at all (an empty frame needs no repaint).
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.background.is_transparent()
    }
}

/// Paint `frame` into a `wl_shm` buffer of premultiplied R, G, B, A bytes.
pub fn paint(
    canvas: &mut [u8],
    stride: usize,
    width: u32,
    height: u32,
    frame: &Frame,
    text: &mut TextRenderer,
) -> Result<()> {
    if canvas.len() < stride * height as usize {
        anyhow::bail!("the shm slice is smaller than the surface");
    }
    canvas[..stride * height as usize].fill(0);
    {
        let mut pixmap = PixmapMut::from_bytes(canvas, width, height)
            .context("wrapping the shm buffer")?;
        if !frame.background.is_transparent() {
            let mut pb = PathBuilder::new();
            if let Some(rect) = Rect::from_xywh(0.0, 0.0, width as f32, height as f32) {
                pb.push_rect(rect);
            }
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(frame.background.skia());
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        for item in &frame.items {
            if let Item::Rect {
                x,
                y,
                w,
                h,
                fill,
                border,
            } = item
            {
                fill_rect(&mut pixmap, *x, *y, *w, *h, *fill);
                if let Some(border) = border {
                    stroke_rect(&mut pixmap, *x, *y, *w, *h, *border);
                }
            }
        }
    }
    // Text last, straight into the bytes: it composites over whatever the rects laid down.
    for item in &frame.items {
        if let Item::Text {
            x,
            y,
            text: content,
            size,
            color,
        } = item
        {
            text.draw(
                canvas,
                stride,
                width,
                height,
                x.round() as i32,
                y.round() as i32,
                content,
                *size,
                *color,
            );
        }
    }
    text.trim();
    Ok(())
}

fn fill_rect(pixmap: &mut PixmapMut<'_>, x: f32, y: f32, w: f32, h: f32, color: Color) {
    if color.is_transparent() || w <= 0.0 || h <= 0.0 {
        return;
    }
    let mut pb = PathBuilder::new();
    if let Some(rect) = Rect::from_xywh(x, y, w, h) {
        pb.push_rect(rect);
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color.skia());
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

/// A 1 px border hugging the inside of the edge, so it lands on whole pixels.
fn stroke_rect(pixmap: &mut PixmapMut<'_>, x: f32, y: f32, w: f32, h: f32, color: Color) {
    if color.is_transparent() || w < 2.0 || h < 2.0 {
        return;
    }
    let mut pb = PathBuilder::new();
    if let Some(rect) = Rect::from_xywh(x + 0.5, y + 0.5, w - 1.0, h - 1.0) {
        pb.push_rect(rect);
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color.skia());
        paint.anti_alias = false;
        let stroke = Stroke {
            width: 1.0,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}
