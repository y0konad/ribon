//! Turning the model and the config into a list of things to draw.
//!
//! The layout is a small, explicit model: each group is an island (or bare text) holding
//! its modules left to right; the three anchors are then placed with the bar's gap
//! between them, and the centre is clamped so it never overlaps its neighbours.

use crate::clock;
use crate::color::Color;
use crate::config::{Config, ModuleCfg, ModuleKind, Position, ThemeColors};
use crate::model::{self, Model, WsState};
use crate::render::{Frame, Item};
use crate::text::TextRenderer;

/// A piece of a module: a value, or a label and its value.
struct Seg {
    text: String,
    color: Color,
    /// A background drawn behind the segment (the active workspace block).
    bg: Option<Color>,
    /// Padding on each side of the text, inside the background.
    pad: f32,
}

struct MeasuredSeg {
    seg: Seg,
    width: f32,
}

struct ModuleLayout {
    segs: Vec<MeasuredSeg>,
    gap: f32,
}

struct GroupLayout {
    position: Position,
    island: bool,
    padding: f32,
    spacing: f32,
    width: f32,
    modules: Vec<ModuleLayout>,
}

impl GroupLayout {
    /// The island's width, from what its modules measure right now.
    fn recompute_width(&mut self) {
        let inner: f32 = self.modules.iter().map(ModuleLayout::width).sum();
        // A group with nothing to show (no player, no tray) draws nothing at all: it
        // neither shows an island nor keeps the space one would take.
        let empty = self.modules.iter().all(|m| m.segs.is_empty());
        let count = self.modules.len().saturating_sub(1) as f32;
        self.width = if empty {
            0.0
        } else {
            2.0 * self.padding + inner + self.spacing * count
        };
    }
}

impl ModuleLayout {
    fn width(&self) -> f32 {
        let content: f32 = self.segs.iter().map(|s| s.width + 2.0 * s.seg.pad).sum();
        let gaps = self.gap * self.segs.len().saturating_sub(1) as f32;
        content + gaps
    }
}

/// The text the center island shows right now: the active/held track if any,
/// otherwise the rotating 4-word coding/motivation idle quote.
pub fn center_text(config: &Config, m: &Model) -> Option<String> {
    let music_cfg = config
        .groups
        .iter()
        .flat_map(|g| &g.modules)
        .find(|m| m.kind == ModuleKind::Music)?;
    module_music_text(music_cfg, m)
}

fn module_music_text(cfg: &ModuleCfg, m: &Model) -> Option<String> {
    let raw = match m.music.as_ref() {
        Some(music) => music.title.clone(),
        None => {
            let rotate = cfg.idle_rotate_secs.unwrap_or(300);
            model::select_idle_quote(cfg.idle_quotes.as_deref(), m.now, rotate)?
        }
    };
    Some(match cfg.max {
        Some(max) => model::truncate(&raw, max),
        None => raw,
    })
}

/// Build one bar's frame at the given width.
///
/// `display` overrides the music text while the drum effect is running. `scale` is the
/// compositor's buffer scale: the frame is built in physical pixels, so a 2x output gets
/// geometry and text at twice the size and the buffer is declared at that scale, instead
/// of being stretched to fit.
pub fn build(
    config: &Config,
    model: &Model,
    text: &mut TextRenderer,
    width: f32,
    display: Option<&str>,
    scale: f32,
) -> Frame {
    let scale = if scale.is_finite() && scale >= 1.0 {
        scale
    } else {
        1.0
    };
    let height = config.bar.height * scale;
    // The surface is exactly the bar: the top margin is the layer's own margin, so the
    // island starts at the surface's first row.
    let top = 0.0;
    let size = config.bar.font_size * scale;
    let side = config.bar.side_margin * scale;
    let gap = config.bar.gap * scale;
    let line = text.line_height_for(size);
    let text_y = top + (height - line) / 2.0;

    // Measure every group first: an anchor needs all its widths before it can be placed.
    let mut groups: Vec<GroupLayout> = Vec::with_capacity(config.groups.len());
    for group in &config.groups {
        let padding = if group.island {
            group.padding * scale
        } else {
            0.0
        };
        let mut modules = Vec::with_capacity(group.modules.len());
        for module in &group.modules {
            let segs = module_segments(module, model, &config.theme, display, scale);
            let measured: Vec<MeasuredSeg> = segs
                .into_iter()
                .map(|seg| {
                    let width = text.measure(&seg.text, size);
                    MeasuredSeg { seg, width }
                })
                .collect();
            modules.push(ModuleLayout {
                segs: measured,
                gap: module.gap() * scale,
            });
        }
        let mut layout = GroupLayout {
            position: group.position,
            island: group.island,
            padding,
            spacing: group.spacing * scale,
            width: 0.0,
            modules,
        };
        layout.recompute_width();
        groups.push(layout);
    }

    // Where each anchor begins.
    let mut placed: Vec<Option<f32>> = vec![None; groups.len()];
    let at = |groups: &[GroupLayout], want: Position| -> Vec<usize> {
        groups
            .iter()
            .enumerate()
            .filter(|(_, g)| g.position == want)
            .map(|(i, _)| i)
            .collect()
    };

    let left_idx = at(&groups, Position::Left);
    let right_idx = at(&groups, Position::Right);
    let centre_idx = at(&groups, Position::Center);

    let mut left_end = place_row(&groups, &mut placed, &left_idx, side, gap);
    if !left_idx.is_empty() && left_end > width - side {
        // The bar is narrower than the readings on its left: their text gives first, so the
        // bar still starts where the design puts it.
        for &i in &left_idx {
            placed[i] = None;
        }
        shrink(
            &mut groups,
            &left_idx,
            left_end - (width - side),
            text,
            size,
        );
        left_end = place_row(&groups, &mut placed, &left_idx, side, gap);
    }
    if !left_idx.is_empty() && left_end > width - side {
        for &i in &left_idx {
            placed[i] = None;
        }
        log::debug!("a bar {width} wide has no room for the left-hand readings");
        left_end = side;
    }

    let mut right_total = anchored_total(&groups, &right_idx, gap);
    let mut right_start = width - side - right_total;
    if !right_idx.is_empty() && right_start < left_end + gap {
        // The right anchor would ride over the left island on a narrow bar. Its text gives
        // the same way the centre's does, rather than the two being drawn on top of each
        // other.
        shrink(
            &mut groups,
            &right_idx,
            (left_end + gap) - right_start,
            text,
            size,
        );
        right_total = anchored_total(&groups, &right_idx, gap);
        right_start = width - side - right_total;
    }
    if !right_idx.is_empty() && right_start < left_end + gap {
        log::debug!("a bar {width} wide has no room for the right-hand readings");
    } else {
        place_row(&groups, &mut placed, &right_idx, right_start, gap);
    }

    // The room between the two outer anchors is all the centre may ever use. When what it
    // wants to show is wider than that, the title is what gives: cutting it keeps every
    // island where the design puts it, where letting it grow would push it under its
    // neighbours. A centre that cannot fit even cut is not drawn at all.
    let room = (right_start - left_end - 2.0 * gap).max(0.0);
    let centre_total = anchored_total(&groups, &centre_idx, gap);
    if centre_total > room {
        shrink(&mut groups, &centre_idx, centre_total - room, text, size);
    }
    let centre_total = anchored_total(&groups, &centre_idx, gap);
    if centre_total > 0.0 && centre_total <= room {
        let lower = (left_end + gap).max(0.0);
        let upper = (right_start - gap - centre_total).max(lower);
        let start = ((width - centre_total) / 2.0).clamp(lower, upper.max(lower));
        place_row(&groups, &mut placed, &centre_idx, start, gap);
    }

    // Emit.
    let mut frame = Frame {
        background: config.background,
        items: Vec::new(),
    };
    for (i, group) in groups.iter().enumerate() {
        let Some(x0) = placed[i] else { continue };
        if group.width <= 0.0 {
            continue;
        }
        if group.island {
            frame.items.push(Item::Rect {
                x: x0,
                y: top,
                w: group.width,
                h: height,
                fill: config.theme.island_fill,
                border: Some(config.theme.island_border),
            });
        }
        let mut mx = x0 + group.padding;
        for module in &group.modules {
            for seg in &module.segs {
                let seg_w = seg.width + 2.0 * seg.seg.pad;
                if let Some(bg) = seg.seg.bg {
                    frame.items.push(Item::Rect {
                        x: mx,
                        y: top,
                        w: seg_w,
                        h: height,
                        fill: bg,
                        border: None,
                    });
                }
                frame.items.push(Item::Text {
                    x: mx + seg.seg.pad,
                    y: text_y,
                    text: seg.seg.text.clone(),
                    size,
                    color: seg.seg.color,
                });
                mx += seg_w + module.gap;
            }
            // Back off the trailing gap from inside the module, then add the module gap.
            if !module.segs.is_empty() {
                mx -= module.gap;
            }
            mx += group.spacing;
        }
    }
    frame
}

/// The width of a set of anchored groups plus the gap between them.
fn anchored_total(groups: &[GroupLayout], indexes: &[usize], gap: f32) -> f32 {
    indexes.iter().map(|&i| groups[i].width).sum::<f32>()
        + gap * indexes.len().saturating_sub(1) as f32
}

/// Put one anchor's groups in order from `start`, and say where the last one ends.
fn place_row(
    groups: &[GroupLayout],
    placed: &mut [Option<f32>],
    indexes: &[usize],
    start: f32,
    gap: f32,
) -> f32 {
    let mut x = start;
    for &i in indexes {
        placed[i] = Some(x);
        x += groups[i].width + gap;
    }
    if indexes.is_empty() {
        start
    } else {
        x - gap
    }
}

/// Cut the text in `indexes` until the anchor is `excess` narrower, and re-measure it.
///
/// A segment cut down to nothing is dropped, so a module with no text left stops holding
/// an island open.
fn shrink(
    groups: &mut [GroupLayout],
    indexes: &[usize],
    excess: f32,
    text: &mut TextRenderer,
    size: f32,
) {
    let mut excess = excess;
    for &i in indexes {
        for module in &mut groups[i].modules {
            for seg in &mut module.segs {
                if excess <= 0.0 {
                    break;
                }
                let wanted = (seg.width - excess).max(0.0);
                let (fitted, measured) = fit_to_width(text, &seg.seg.text, size, wanted);
                excess -= seg.width - measured;
                seg.width = measured;
                seg.seg.text = fitted;
            }
        }
        groups[i]
            .modules
            .retain(|module| module.segs.iter().any(|seg| !seg.seg.text.is_empty()));
        groups[i].recompute_width();
    }
}

/// The longest prefix of `content` that fits in `max_width`, with an ellipsis when it had
/// to be cut, and what it measures.
///
/// The cut is by character, never by byte: a title can be any script, and slicing a string
/// on a byte boundary that is not a character boundary is a panic.
fn fit_to_width(text: &mut TextRenderer, content: &str, size: f32, max_width: f32) -> (String, f32) {
    let full = text.measure(content, size);
    if full <= max_width {
        return (content.to_string(), full);
    }
    let characters: Vec<char> = content.chars().collect();
    let mut best = (String::new(), 0.0);
    let mut low = 0usize;
    let mut high = characters.len();
    while low <= high {
        let mid = (low + high) / 2;
        let mut candidate: String = characters[..mid].iter().collect();
        if mid > 0 {
            candidate.push('…');
        }
        let measured = text.measure(&candidate, size);
        if measured <= max_width {
            best = (candidate, measured);
            low = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            high = mid - 1;
        }
    }
    best
}

/// The label/value pairs, or the single values, a module contributes.
fn module_segments(
    cfg: &ModuleCfg,
    model: &Model,
    theme: &ThemeColors,
    display: Option<&str>,
    scale: f32,
) -> Vec<Seg> {
    let value = |text: String| Seg {
        text,
        color: theme.strong,
        bg: None,
        pad: 0.0,
    };
    let label = |text: &str| Seg {
        text: text.to_string(),
        color: theme.label,
        bg: None,
        pad: 0.0,
    };
    let named = |label_text: &str, value_text: String| -> Vec<Seg> {
        vec![label(label_text), value(value_text)]
    };
    match cfg.kind {
        ModuleKind::Host => {
            let template = cfg.format.clone().unwrap_or_else(|| "{user}@{host}".to_string());
            let text = template
                .replace("{user}", &model.user)
                .replace("{host}", &model.host);
            let text = if cfg.uppercase.unwrap_or(true) {
                model::upper(&text)
            } else {
                text
            };
            vec![Seg {
                text,
                color: theme.text,
                bg: None,
                pad: 0.0,
            }]
        }
        ModuleKind::Workspaces => {
            let count = cfg.count.unwrap_or(5);
            let pad = cfg.pad.unwrap_or(0.0) * scale;
            let mut out = Vec::new();
            for idx in 1..=count {
                let state = model
                    .workspaces
                    .iter()
                    .find(|w| w.idx == idx)
                    .map(|w| w.state);
                let (color, bg) = match state {
                    Some(WsState::Active) => (theme.ws_active_fg, Some(theme.ws_active_bg)),
                    Some(WsState::Occupied) => (theme.ws_occupied, None),
                    Some(WsState::Empty) => (theme.ws_empty, None),
                    None => (theme.ws_empty, None),
                };
                out.push(Seg {
                    text: idx.to_string(),
                    color,
                    bg,
                    pad,
                });
            }
            out
        }
        ModuleKind::Music => {
            let Some(base) = module_music_text(cfg, model) else {
                return Vec::new();
            };
            let text = match display {
                Some(text) => text.to_string(),
                None => base,
            };
            let color = match model.music.as_ref() {
                Some(music) if music.playing => theme.strong,
                Some(_) => theme.label,
                None => theme.text,
            };
            vec![Seg {
                text,
                color,
                bg: None,
                pad: 0.0,
            }]
        }
        ModuleKind::Net => {
            let show_ip = cfg.show_ip.unwrap_or(true);
            let state = match model.net.as_ref() {
                Some(net) if show_ip => match (&net.ip, net.vpn, net.up) {
                    (Some(ip), true, _) => format!("VPN {ip}"),
                    (Some(ip), false, _) => ip.clone(),
                    (None, _, true) => "LINK".to_string(),
                    (None, _, false) => "DOWN".to_string(),
                },
                Some(net) => {
                    if net.up {
                        "LINK".to_string()
                    } else {
                        "DOWN".to_string()
                    }
                }
                None => "-".to_string(),
            };
            named(cfg.label.as_deref().unwrap_or("NET"), state)
        }
        ModuleKind::Volume => {
            let state = match model.volume {
                Some(v) if v.muted => "MUTE".to_string(),
                Some(v) => format!("{}%", v.percent),
                None => "-".to_string(),
            };
            named(cfg.label.as_deref().unwrap_or("VOL"), state)
        }
        ModuleKind::Notifications => {
            let n = model.notifications.unwrap_or(0);
            named(cfg.label.as_deref().unwrap_or("MSG"), n.to_string())
        }
        ModuleKind::Tray => {
            let n = model.tray.unwrap_or(0);
            named(cfg.label.as_deref().unwrap_or("TRAY"), n.to_string())
        }
        ModuleKind::Cpu => {
            let state = model.sys.map_or("-".to_string(), |s| format!("{}%", s.cpu));
            named(cfg.label.as_deref().unwrap_or("CPU"), state)
        }
        ModuleKind::Ram => {
            let state = model
                .sys
                .map_or("-".to_string(), |s| format!("{}.{}G", s.ram_tenths_gib / 10, s.ram_tenths_gib % 10));
            named(cfg.label.as_deref().unwrap_or("RAM"), state)
        }
        ModuleKind::Clock => {
            let fmt = cfg.format.clone().unwrap_or_else(|| "%H:%M".to_string());
            let raw = clock::format(&clock::local(model.now), &fmt);
            let text = if cfg.uppercase.unwrap_or(true) {
                model::upper(&raw)
            } else {
                raw
            };
            let color = if model.now == 0 {
                theme.label
            } else {
                theme.strong
            };
            vec![Seg {
                text,
                color,
                bg: None,
                pad: 0.0,
            }]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::model::{Music, NetState, Volume};

    /// A model with nothing in it, which each test fills in with what it is about.
    fn quiet() -> Model {
        Model {
            user: "y0konad".into(),
            host: "y0koarch".into(),
            workspaces: Vec::new(),
            music: None,
            net: None,
            volume: None,
            notifications: None,
            tray: None,
            sys: None,
            now: 0,
        }
    }

    fn theme() -> crate::config::ThemeColors {
        Config::parse(crate::config::DEFAULT_TOML).unwrap().theme
    }

    /// A real text renderer, so the widths in these tests are the widths the bar draws.
    fn renderer(cfg: &Config) -> TextRenderer {
        TextRenderer::new(
            &cfg.bar.font,
            cfg.bar.font_size,
            &cfg.bar.fallback,
            cfg.bar.fallback_size,
            cfg.bar.tracking,
        )
    }

    fn music_seg(music: Option<Music>) -> Vec<Seg> {
        let mut model = quiet();
        model.music = music;
        let cfg = Config::parse(crate::config::DEFAULT_TOML).unwrap();
        let module = cfg
            .groups
            .iter()
            .flat_map(|g| &g.modules)
            .find(|m| m.kind == ModuleKind::Music)
            .expect("the default theme shows what is playing");
        module_segments(module, &model, &theme(), None, 1.0)
    }

    #[test]
    fn what_is_playing_is_drawn_in_the_strong_colour() {
        let segs = music_seg(Some(Music {
            title: "A - B".into(),
            playing: true,
        }));
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text, "A - B");
        assert_eq!(segs[0].color, theme().strong);
    }

    #[test]
    fn a_paused_track_is_drawn_in_the_label_colour() {
        // The reference gives the paused string `foreground: 6a6a64ff`, the same grey its
        // labels use, which is what makes a paused bar look quiet rather than bright.
        let segs = music_seg(Some(Music {
            title: "A - B".into(),
            playing: false,
        }));
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].color, theme().label);
    }

    #[test]
    fn no_player_shows_a_four_word_coding_quote_by_default() {
        let segs = music_seg(None);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text.split_whitespace().count(), 4);
        assert_eq!(segs[0].color, theme().text);
    }

    #[test]
    fn empty_idle_quotes_override_hides_the_island_when_idle() {
        let model = quiet();
        let mut module = Config::parse(crate::config::DEFAULT_TOML)
            .unwrap()
            .groups
            .into_iter()
            .flat_map(|g| g.modules)
            .find(|m| m.kind == ModuleKind::Music)
            .unwrap();
        module.idle_quotes = Some(Vec::new());
        assert!(module_segments(&module, &model, &theme(), None, 1.0).is_empty());
    }

    #[test]
    fn a_long_title_is_cut_to_the_configured_length_with_an_ellipsis() {
        let long = "x".repeat(200);
        let segs = music_seg(Some(Music {
            title: long.clone(),
            playing: true,
        }));
        assert_eq!(segs[0].text.chars().count(), 60);
        assert!(segs[0].text.ends_with('…'));
    }

    #[test]
    fn the_drum_overrides_the_title_while_it_turns() {
        let mut model = quiet();
        model.music = Some(Music {
            title: "settled".into(),
            playing: true,
        });
        let cfg = Config::parse(crate::config::DEFAULT_TOML).unwrap();
        let module = cfg
            .groups
            .iter()
            .flat_map(|g| &g.modules)
            .find(|m| m.kind == ModuleKind::Music)
            .unwrap();
        let segs = module_segments(module, &model, &theme(), Some("spinning"), 1.0);
        assert_eq!(segs[0].text, "spinning");
    }

    #[test]
    fn the_volume_module_says_mute_or_a_percentage() {
        let cfg = Config::parse(crate::config::DEFAULT_TOML).unwrap();
        let module = cfg
            .groups
            .iter()
            .flat_map(|g| &g.modules)
            .find(|m| m.kind == ModuleKind::Volume)
            .unwrap();
        let texts = |volume: Option<Volume>| {
            let mut model = quiet();
            model.volume = volume;
            let segs = module_segments(module, &model, &theme(), None, 1.0);
            segs.into_iter().map(|s| s.text).collect::<Vec<_>>()
        };
        assert_eq!(texts(Some(Volume { percent: 100, muted: false })), ["VOL", "100%"]);
        assert_eq!(texts(Some(Volume { percent: 72, muted: true })), ["VOL", "MUTE"]);
    }

    #[test]
    fn a_title_too_wide_for_the_bar_never_pushes_the_islands_together() {
        // The title is the only thing that may give: the islands keep the design's three
        // places, and a centre that cannot fit even cut is dropped rather than drawn over
        // its neighbours.
        let cfg = Config::parse(crate::config::DEFAULT_TOML).unwrap();
        let mut text = renderer(&cfg);
        let mut model = quiet();
        model.music = Some(Music {
            title: "W".repeat(400),
            playing: true,
        });
        for width in [520.0f32, 800.0, 1920.0, 3440.0] {
            let frame = build(&cfg, &model, &mut text, width, None, 1.0);
            let mut islands: Vec<(f32, f32)> = Vec::new();
            for item in &frame.items {
                match item {
                    Item::Rect {
                        x,
                        w,
                        border: Some(_),
                        ..
                    } => {
                        assert!(*x >= -0.01, "island starts before the bar at {width}: {x}");
                        assert!(
                            x + w <= width + 0.01,
                            "island leaves the bar at {width}: {x} + {w}"
                        );
                        islands.push((*x, *w));
                    }
                    Item::Rect { x, w, .. } => {
                        assert!(
                            *x >= -0.01 && x + w <= width + 0.01,
                            "a block leaves the bar at {width}: {x} + {w}"
                        );
                    }
                    Item::Text { x, .. } => {
                        assert!(*x >= -0.01 && *x <= width, "text leaves the bar at {width}: {x}");
                    }
                }
            }
            islands.sort_by(|a, b| a.0.total_cmp(&b.0));
            for pair in islands.windows(2) {
                assert!(
                    pair[0].0 + pair[0].1 <= pair[1].0 + 0.01,
                    "two islands overlap at {width}: {pair:?}"
                );
            }
        }
    }

    #[test]
    fn a_two_times_bar_is_built_at_twice_the_size() {
        // A hi-dpi output configures the surface in logical pixels and takes a buffer at the
        // buffer scale: the frame has to be built in physical ones, or the compositor
        // stretches a bar whose text is half the size it asked for.
        let cfg = Config::parse(crate::config::DEFAULT_TOML).unwrap();
        let mut text = renderer(&cfg);
        let mut model = quiet();
        model.music = Some(Music {
            title: "A track".into(),
            playing: true,
        });

        let one = build(&cfg, &model, &mut text, 960.0, None, 1.0);
        let two = build(&cfg, &model, &mut text, 1920.0, None, 2.0);
        let island_height = |frame: &Frame| {
            frame.items.iter().find_map(|item| match item {
                Item::Rect { h, .. } => Some(*h),
                _ => None,
            })
        };
        let text_size = |frame: &Frame| {
            frame.items.iter().find_map(|item| match item {
                Item::Text { size, .. } => Some(*size),
                _ => None,
            })
        };
        assert_eq!(island_height(&one), Some(24.0));
        assert_eq!(island_height(&two), Some(48.0));
        assert_eq!(text_size(&one), Some(14.0));
        assert_eq!(text_size(&two), Some(28.0));
        for item in &two.items {
            match item {
                Item::Rect { x, w, .. } => {
                    assert!(*x >= -0.01 && x + w <= 1920.0 + 0.01, "a block leaves the buffer");
                }
                Item::Text { x, .. } => assert!(*x >= -0.01 && *x <= 1920.0),
            }
        }
    }

    #[test]
    fn the_net_module_shows_vpn_ip_lan_ip_link_or_down() {
        let cfg = Config::parse(crate::config::DEFAULT_TOML).unwrap();
        let module = cfg
            .groups
            .iter()
            .flat_map(|g| &g.modules)
            .find(|m| m.kind == ModuleKind::Net)
            .unwrap();
        let text = |net: Option<NetState>| {
            let mut model = quiet();
            model.net = net;
            module_segments(module, &model, &theme(), None, 1.0)[1].text.clone()
        };
        assert_eq!(
            text(Some(NetState { up: true, ip: Some("10.10.14.23".into()), vpn: true })),
            "VPN 10.10.14.23"
        );
        assert_eq!(
            text(Some(NetState { up: true, ip: Some("192.168.1.50".into()), vpn: false })),
            "192.168.1.50"
        );
        assert_eq!(text(Some(NetState { up: true, ip: None, vpn: false })), "LINK");
        assert_eq!(text(Some(NetState { up: false, ip: None, vpn: false })), "DOWN");
        assert_eq!(text(None), "-");
    }
}
