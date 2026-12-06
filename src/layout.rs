//! Turning the model and the config into a list of things to draw.
//!
//! The layout is a small, explicit model: each group is an island (or bare text) holding
//! its modules left to right; the three anchors are then placed with the bar's gap
//! between them, and the centre is clamped so it never overlaps its neighbours.

use crate::clock;
use crate::color::Color;
use crate::config::{Config, ModuleCfg, ModuleKind, Placed, Position, ThemeColors};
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
    group: Placed,
    padding: f32,
    spacing: f32,
    width: f32,
    modules: Vec<ModuleLayout>,
}

impl ModuleLayout {
    fn width(&self) -> f32 {
        let content: f32 = self.segs.iter().map(|s| s.width + 2.0 * s.seg.pad).sum();
        let gaps = self.gap * self.segs.len().saturating_sub(1) as f32;
        content + gaps
    }
}

/// The text the center island shows for the current track, truncated to `max`.
pub fn music_text(m: &Model, max: usize) -> Option<String> {
    let music = m.music.as_ref()?;
    Some(model::truncate(&music.title, max))
}

/// Build one bar's frame at the given width.
///
/// `display` overrides the music text while the drum effect is running.
pub fn build(
    config: &Config,
    model: &Model,
    text: &mut TextRenderer,
    width: f32,
    display: Option<&str>,
) -> Frame {
    let height = config.bar.height;
    // The surface is exactly the bar: the top margin is the layer's own margin, so the
    // island starts at the surface's first row.
    let top = 0.0;
    let size = config.bar.font_size;
    let side = config.bar.side_margin;
    let gap = config.bar.gap;
    let line = text.line_height();
    let text_y = top + (height - line) / 2.0;

    // Measure every group first: an anchor needs all its widths before it can be placed.
    let mut groups: Vec<GroupLayout> = Vec::with_capacity(config.groups.len());
    for group in &config.groups {
        let padding = if group.island { group.padding } else { 0.0 };
        let mut modules = Vec::with_capacity(group.modules.len());
        for module in &group.modules {
            let segs = module_segments(module, model, &config.theme, display);
            let measured: Vec<MeasuredSeg> = segs
                .into_iter()
                .map(|seg| {
                    let width = text.measure(&seg.text, size);
                    MeasuredSeg { seg, width }
                })
                .collect();
            modules.push(ModuleLayout {
                segs: measured,
                gap: module.gap(),
            });
        }
        let inner: f32 = modules.iter().map(ModuleLayout::width).sum();
        // A group with nothing to show (no player, no tray) draws nothing at all: it
        // neither shows an island nor keeps the space one would take.
        let empty = modules.iter().all(|m| m.segs.is_empty());
        let count = modules.len().saturating_sub(1) as f32;
        let width = if empty {
            0.0
        } else {
            2.0 * padding + inner + group.spacing * count
        };
        groups.push(GroupLayout {
            group: group.clone(),
            padding,
            spacing: group.spacing,
            width,
            modules,
        });
    }

    // Where each anchor begins.
    let mut placed: Vec<Option<f32>> = vec![None; groups.len()];
    let at = |groups: &[GroupLayout], want: Position| -> Vec<usize> {
        groups
            .iter()
            .enumerate()
            .filter(|(_, g)| g.group.position == want)
            .map(|(i, _)| i)
            .collect()
    };

    let left_idx = at(&groups, Position::Left);
    let mut x = side;
    let mut left_end = side;
    for &i in &left_idx {
        placed[i] = Some(x);
        x += groups[i].width + gap;
        left_end = x - gap;
    }

    let right_idx = at(&groups, Position::Right);
    let right_total: f32 = right_idx.iter().map(|&i| groups[i].width).sum::<f32>()
        + gap * right_idx.len().saturating_sub(1) as f32;
    let mut rx = width - side - right_total;
    let right_start = rx;
    for &i in &right_idx {
        placed[i] = Some(rx);
        rx += groups[i].width + gap;
    }

    let centre_idx = at(&groups, Position::Center);
    let centre_total: f32 = centre_idx.iter().map(|&i| groups[i].width).sum::<f32>()
        + gap * centre_idx.len().saturating_sub(1) as f32;
    if centre_total > 0.0 {
        let lower = (left_end + gap).max(0.0);
        let upper = (right_start - gap - centre_total).max(lower);
        let start = ((width - centre_total) / 2.0).clamp(lower, upper.max(lower));
        let mut cx = start;
        for &i in &centre_idx {
            placed[i] = Some(cx);
            cx += groups[i].width + gap;
        }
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
        if group.group.island {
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

/// The label/value pairs, or the single values, a module contributes.
fn module_segments(
    cfg: &ModuleCfg,
    model: &Model,
    theme: &ThemeColors,
    display: Option<&str>,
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
            let pad = cfg.pad.unwrap_or(0.0);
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
            let Some(music) = model.music.as_ref() else {
                return Vec::new();
            };
            let text = match display {
                Some(text) => text.to_string(),
                None => match cfg.max {
                    Some(max) => model::truncate(&music.title, max),
                    None => music.title.clone(),
                },
            };
            vec![Seg {
                text,
                color: if music.playing {
                    theme.strong
                } else {
                    theme.label
                },
                bg: None,
                pad: 0.0,
            }]
        }
        ModuleKind::Net => {
            let state = match model.net_up {
                Some(true) => "LINK",
                Some(false) => "DOWN",
                None => "-",
            };
            named(cfg.label.as_deref().unwrap_or("NET"), state.to_string())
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
    use crate::model::{Music, Volume};

    /// A model with nothing in it, which each test fills in with what it is about.
    fn quiet() -> Model {
        Model {
            user: "y0konad".into(),
            host: "y0koarch".into(),
            workspaces: Vec::new(),
            music: None,
            net_up: None,
            volume: None,
            notifications: None,
            tray: None,
            now: 0,
        }
    }

    fn theme() -> crate::config::ThemeColors {
        Config::parse(crate::config::DEFAULT_TOML).unwrap().theme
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
        module_segments(module, &model, &theme(), None)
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
    fn no_player_means_no_island_at_all() {
        assert!(music_seg(None).is_empty());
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
        let segs = module_segments(module, &model, &theme(), Some("spinning"));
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
            let segs = module_segments(module, &model, &theme(), None);
            segs.into_iter().map(|s| s.text).collect::<Vec<_>>()
        };
        assert_eq!(texts(Some(Volume { percent: 100, muted: false })), ["VOL", "100%"]);
        assert_eq!(texts(Some(Volume { percent: 72, muted: true })), ["VOL", "MUTE"]);
    }

    #[test]
    fn the_link_module_says_link_or_down() {
        let cfg = Config::parse(crate::config::DEFAULT_TOML).unwrap();
        let module = cfg
            .groups
            .iter()
            .flat_map(|g| &g.modules)
            .find(|m| m.kind == ModuleKind::Net)
            .unwrap();
        let text = |up: Option<bool>| {
            let mut model = quiet();
            model.net_up = up;
            module_segments(module, &model, &theme(), None)[1].text.clone()
        };
        assert_eq!(text(Some(true)), "LINK");
        assert_eq!(text(Some(false)), "DOWN");
    }
}
