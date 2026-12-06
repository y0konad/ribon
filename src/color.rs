//! Straight (non-premultiplied) RGBA colours, parsed from the strings a config writes.

use anyhow::{Result, bail};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub fn is_transparent(&self) -> bool {
        self.a == 0
    }

    /// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`, with the `#` optional.
    pub fn parse(text: &str) -> Result<Color> {
        let hex = text.trim();
        let hex = hex.strip_prefix('#').unwrap_or(hex);
        if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("{text:?} is not a hex colour");
        }
        let short = |s: &str| u8::from_str_radix(s, 16).map(|v| v * 17);
        let pair = |s: &str| u8::from_str_radix(s, 16);
        let (r, g, b, a) = match hex.len() {
            3 => (short(&hex[0..1])?, short(&hex[1..2])?, short(&hex[2..3])?, 255),
            4 => (
                short(&hex[0..1])?,
                short(&hex[1..2])?,
                short(&hex[2..3])?,
                short(&hex[3..4])?,
            ),
            6 => (
                pair(&hex[0..2])?,
                pair(&hex[2..4])?,
                pair(&hex[4..6])?,
                255,
            ),
            8 => (
                pair(&hex[0..2])?,
                pair(&hex[2..4])?,
                pair(&hex[4..6])?,
                pair(&hex[6..8])?,
            ),
            other => bail!("{text:?} has {other} hex digits; want 3, 4, 6 or 8"),
        };
        Ok(Color { r, g, b, a })
    }

    /// tiny-skia's colour, for the rectangle and path filling.
    pub fn skia(&self) -> tiny_skia::Color {
        tiny_skia::Color::from_rgba8(self.r, self.g, self.b, self.a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A colour written the way a test wants to read it.
    const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }

    #[test]
    fn colours_parse_in_every_accepted_form() {
        assert_eq!(Color::parse("#000000").unwrap(), rgba(0, 0, 0, 255));
        assert_eq!(Color::parse("8a8a84").unwrap(), rgba(0x8a, 0x8a, 0x84, 255));
        assert_eq!(Color::parse("#000000cc").unwrap(), rgba(0, 0, 0, 0xcc));
        assert_eq!(Color::parse("#f0f0e8").unwrap(), rgba(0xf0, 0xf0, 0xe8, 255));
    }

    #[test]
    fn a_short_colour_doubles_its_digits() {
        assert_eq!(Color::parse("#abc").unwrap(), rgba(0xaa, 0xbb, 0xcc, 255));
        assert_eq!(Color::parse("#abcd").unwrap(), rgba(0xaa, 0xbb, 0xcc, 0xdd));
    }

    #[test]
    fn a_bad_colour_is_an_error() {
        assert!(Color::parse("#12345").is_err());
        assert!(Color::parse("zzz").is_err());
    }
}
