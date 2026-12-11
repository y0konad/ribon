//! The TOML configuration, its defaults, and the theme.
//!
//! The built-in default is `themes/default.toml`, so a bar with no config file still
//! draws the design the brief asks for. `~/.config/ribon/config.toml` overrides it and
//! is reloaded on save.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;

use crate::color::Color;

/// The exact default theme, compiled in.
pub const DEFAULT_TOML: &str = include_str!("../themes/default.toml");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Left,
    Center,
    Right,
}

impl Position {
    fn parse(text: &str) -> Result<Position> {
        Ok(match text {
            "left" => Position::Left,
            "center" | "centre" => Position::Center,
            "right" => Position::Right,
            other => bail!("position {other:?} is not left, center or right"),
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleKind {
    /// `user@host`, uppercased.
    Host,
    /// The workspaces of the focused monitor.
    Workspaces,
    /// What is playing.
    Music,
    /// Link state.
    Net,
    /// Output volume or mute.
    Volume,
    /// How many notifications mako is showing.
    Notifications,
    /// A date or time.
    Clock,
    /// How many tray items are registered.
    Tray,
    /// CPU load.
    Cpu,
    /// Used RAM.
    Ram,
}

/// One module inside a group.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleCfg {
    #[serde(rename = "type")]
    pub kind: ModuleKind,
    /// The label drawn before the value, in the label colour.
    #[serde(default)]
    pub label: Option<String>,
    /// A `strftime`-like format (clock) or a `{user}`/`{host}` template (host).
    #[serde(default)]
    pub format: Option<String>,
    /// Space between a label and its value.
    #[serde(default)]
    pub gap: Option<f32>,
    /// Longest text before it is truncated with an ellipsis.
    #[serde(default)]
    pub max: Option<usize>,
    /// How many workspace digits to draw.
    #[serde(default)]
    pub count: Option<u32>,
    /// Padding each side of a segment that has a background (the workspace digits).
    #[serde(default)]
    pub pad: Option<f32>,
    /// Force the text uppercase (defaults to what the module needs).
    #[serde(default)]
    pub uppercase: Option<bool>,
    /// Show the active IPv4 address next to `NET` (defaults to `true`).
    #[serde(default)]
    pub show_ip: Option<bool>,
    /// Custom English coding/motivation quotes shown in `music` when idle.
    /// Omit to use the built-in 4-word quotes; set `[]` to hide the island when idle.
    #[serde(default)]
    pub idle_quotes: Option<Vec<String>>,
    /// Seconds before rotating to the next idle quote (defaults to 300).
    #[serde(default)]
    pub idle_rotate_secs: Option<u64>,
    /// Seconds to keep the last track visible when playback drops briefly between songs (defaults to 6).
    #[serde(default)]
    pub hold_secs: Option<u64>,
}

impl ModuleCfg {
    /// Space between a label and its value, matching what the reference bar shows.
    pub fn gap(&self) -> f32 {
        self.gap.unwrap_or(12.0)
    }
}

/// A run of modules drawn together, as one island or as bare text.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub position: String,
    #[serde(default = "yes")]
    pub island: bool,
    #[serde(default = "eight")]
    pub padding: f32,
    #[serde(default = "eight")]
    pub spacing: f32,
    #[serde(default)]
    pub modules: Vec<ModuleCfg>,
}

fn yes() -> bool {
    true
}

fn eight() -> f32 {
    8.0
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Bar {
    pub height: f32,
    pub top_margin: f32,
    pub side_margin: f32,
    pub gap: f32,
    pub font: String,
    pub font_size: f32,
    pub fallback: Vec<String>,
    pub fallback_size: f32,
    pub tracking: f32,
    pub background: String,
    pub outputs: Vec<String>,
}

impl Default for Bar {
    fn default() -> Self {
        Bar {
            height: 24.0,
            top_margin: 8.0,
            side_margin: 6.0,
            gap: 8.0,
            font: "monospace".to_string(),
            font_size: 14.0,
            fallback: Vec::new(),
            fallback_size: 13.0,
            tracking: 1.0,
            background: "#00000000".to_string(),
            outputs: Vec::new(),
        }
    }
}

/// The white-on-black theme, as written in the config.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Theme {
    pub text: String,
    pub strong: String,
    pub label: String,
    pub island_fill: String,
    pub island_border: String,
    pub ws_active_bg: String,
    pub ws_active_fg: String,
    pub ws_occupied: String,
    pub ws_empty: String,
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            text: "#d8d8d0".to_string(),
            strong: "#f0f0e8".to_string(),
            label: "#6a6a64".to_string(),
            island_fill: "#000000cc".to_string(),
            island_border: "#8a8a84".to_string(),
            ws_active_bg: "#f0f0e8".to_string(),
            ws_active_fg: "#000000".to_string(),
            ws_occupied: "#9a9a94".to_string(),
            ws_empty: "#4a4a46".to_string(),
        }
    }
}

/// The revolver effect's parameters.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Drum {
    pub frame_ms: u64,
    pub start_frame: usize,
    pub step: usize,
    pub max_chars: usize,
}

impl Default for Drum {
    fn default() -> Self {
        Drum {
            frame_ms: 35,
            start_frame: 5,
            step: 1,
            max_chars: 0,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawConfig {
    bar: Bar,
    theme: Theme,
    drum: Drum,
    group: Vec<Group>,
}

impl Default for RawConfig {
    fn default() -> Self {
        RawConfig {
            bar: Bar::default(),
            theme: Theme::default(),
            drum: Drum::default(),
            group: Vec::new(),
        }
    }
}

/// The parsed, resolved configuration: strings turned into colours and positions.
#[derive(Clone, Debug)]
pub struct Config {
    pub bar: Bar,
    pub background: Color,
    pub theme: ThemeColors,
    pub drum: Drum,
    pub groups: Vec<Placed>,
    /// Where this config was read from, for the reload watcher.
    pub path: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug)]
pub struct ThemeColors {
    pub text: Color,
    pub strong: Color,
    pub label: Color,
    pub island_fill: Color,
    pub island_border: Color,
    pub ws_active_bg: Color,
    pub ws_active_fg: Color,
    pub ws_occupied: Color,
    pub ws_empty: Color,
}

/// A group with its position parsed and its modules kept in order.
#[derive(Clone, Debug)]
pub struct Placed {
    pub position: Position,
    pub island: bool,
    pub padding: f32,
    pub spacing: f32,
    pub modules: Vec<ModuleCfg>,
}

impl Config {
    /// Read `path`, or the default file, or the built-in theme.
    pub fn load(path: Option<&Path>) -> Result<Config> {
        let explicit = path.map(PathBuf::from);
        let chosen = match &explicit {
            Some(p) => Some(p.clone()),
            None => default_path().filter(|p| p.exists()),
        };
        let (text, from) = match &chosen {
            Some(p) => (
                std::fs::read_to_string(p)
                    .with_context(|| format!("reading {}", p.display()))?,
                Some(p.clone()),
            ),
            None => (DEFAULT_TOML.to_string(), None),
        };
        let mut config = Config::parse(&text).with_context(|| match &from {
            Some(p) => format!("in {}", p.display()),
            None => "in the built-in default theme".to_string(),
        })?;
        config.path = from;
        Ok(config)
    }

    /// Parse a config, resolving colours and validating positions.
    pub fn parse(text: &str) -> Result<Config> {
        let raw: RawConfig = toml::from_str(text).context("parsing the config")?;
        validate(&raw)?;
        let theme = ThemeColors {
            text: Color::parse(&raw.theme.text).context("[theme] text")?,
            strong: Color::parse(&raw.theme.strong).context("[theme] strong")?,
            label: Color::parse(&raw.theme.label).context("[theme] label")?,
            island_fill: Color::parse(&raw.theme.island_fill).context("[theme] island_fill")?,
            island_border: Color::parse(&raw.theme.island_border).context("[theme] island_border")?,
            ws_active_bg: Color::parse(&raw.theme.ws_active_bg).context("[theme] ws_active_bg")?,
            ws_active_fg: Color::parse(&raw.theme.ws_active_fg).context("[theme] ws_active_fg")?,
            ws_occupied: Color::parse(&raw.theme.ws_occupied).context("[theme] ws_occupied")?,
            ws_empty: Color::parse(&raw.theme.ws_empty).context("[theme] ws_empty")?,
        };
        let background = Color::parse(&raw.bar.background).context("[bar] background")?;
        let mut groups = Vec::with_capacity(raw.group.len());
        for (i, group) in raw.group.iter().enumerate() {
            let position = Position::parse(&group.position)
                .with_context(|| format!("group {i}"))?;
            groups.push(Placed {
                position,
                island: group.island,
                padding: group.padding,
                spacing: group.spacing,
                modules: group.modules.clone(),
            });
        }
        if groups.is_empty() {
            bail!("no [[group]] was defined, so the bar would have nothing to show");
        }
        Ok(Config {
            bar: raw.bar,
            background,
            theme,
            drum: raw.drum,
            groups,
            path: None,
        })
    }
}

/// Check the numbers that a config can get wrong in a way that draws nothing, spins a
/// thread for the rest of the session, or panics the renderer.
///
/// Every message names the table and key it came from, because `--check-config` is where
/// a person sees it and the config is the only thing they can edit.
fn validate(raw: &RawConfig) -> Result<()> {
    let bar = &raw.bar;
    // `nan` passes a `<= 0.0` test and lands in the surface as a zero height.
    if !bar.height.is_finite() || bar.height <= 0.0 {
        bail!(
            "[bar] height must be a positive number of pixels, but it is {}",
            bar.height
        );
    }
    for (key, value) in [
        ("top_margin", bar.top_margin),
        ("side_margin", bar.side_margin),
        ("gap", bar.gap),
    ] {
        if !value.is_finite() || value < 0.0 {
            bail!("[bar] {key} must be at or above zero, but it is {value}");
        }
    }
    // A zero or negative font size is a division by zero in the letter tracking and a
    // zero-pixel line box everywhere else.
    for (key, value) in [
        ("font_size", bar.font_size),
        ("fallback_size", bar.fallback_size),
    ] {
        if !value.is_finite() || value <= 0.0 {
            bail!("[bar] {key} must be a positive number, but it is {value}");
        }
    }
    if !bar.tracking.is_finite() {
        bail!("[bar] tracking must be a real number, but it is {}", bar.tracking);
    }

    let drum = &raw.drum;
    if drum.frame_ms == 0 {
        bail!("[drum] frame_ms must be at least 1, or the animation would never settle");
    }
    if drum.step == 0 {
        bail!("[drum] step must be at least 1, or no letter would ever turn");
    }
    // The stop frame of the last letter is `start_frame + n * step`, so a large step is a
    // bar that repaints every frame for minutes after the track changed.
    if drum.start_frame.saturating_add(drum.step.saturating_mul(64)) > 6_000 {
        bail!(
            "[drum] start_frame ({}) and step ({}) would spin for minutes; keep \
             start_frame + 64 * step at 6000 frames or less",
            drum.start_frame,
            drum.step
        );
    }

    for (i, group) in raw.group.iter().enumerate() {
        for (key, value) in [("padding", group.padding), ("spacing", group.spacing)] {
            if !value.is_finite() || value < 0.0 {
                bail!("group {i}: {key} must be at or above zero, but it is {value}");
            }
        }
        for (j, module) in group.modules.iter().enumerate() {
            let at = format!("group {i}, module {j} ({:?})", module.kind);
            for (key, value) in [("gap", module.gap), ("pad", module.pad)] {
                if let Some(value) = value
                    && (!value.is_finite() || value < 0.0)
                {
                    bail!("{at}: {key} must be at or above zero, but it is {value}");
                }
            }
            // Every digit is a shaped string, a measured width and a drawn glyph: a count
            // in the billions is a bar that never finishes its first frame.
            if let Some(count) = module.count
                && count > 64
            {
                bail!("{at}: count is {count}; at most 64 workspace digits are drawn");
            }
        }
    }
    Ok(())
}

/// `$XDG_CONFIG_HOME/ribon/config.toml`, or `~/.config/ribon/config.toml`.
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("ribon").join("config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_default_is_the_design() {
        let config = Config::parse(DEFAULT_TOML).expect("the default theme parses");
        assert_eq!(config.bar.height, 24.0);
        assert_eq!(config.bar.top_margin, 8.0);
        assert_eq!(config.bar.side_margin, 6.0);
        assert_eq!(config.bar.gap, 16.0);
        assert_eq!(config.bar.font, "Terminess Nerd Font Mono");
        assert_eq!(config.bar.font_size, 14.0);
        assert_eq!(config.bar.tracking, 0.0);
        // The theme's colours are the design's own strings, read back through the parser
        // every other colour in the bar goes through.
        assert_eq!(config.theme.text, Color::parse("#d8d8d0").unwrap());
        assert_eq!(config.theme.strong, Color::parse("#f0f0e8").unwrap());
        assert_eq!(config.theme.label, Color::parse("#6a6a64").unwrap());
        assert_eq!(config.theme.island_fill, Color::parse("#000000cc").unwrap());
        assert_eq!(config.theme.island_border, Color::parse("#8a8a84").unwrap());
        assert!(config.background.is_transparent());
    }

    #[test]
    fn the_default_has_three_positions_and_the_designed_modules() {
        let config = Config::parse(DEFAULT_TOML).unwrap();
        let order: Vec<Position> = config.groups.iter().map(|g| g.position).collect();
        assert_eq!(
            order,
            [Position::Left, Position::Left, Position::Center, Position::Right]
        );
        assert!(!config.groups[1].island, "workspaces have no island");
        let right: Vec<ModuleKind> = config.groups[3]
            .modules
            .iter()
            .map(|m| m.kind)
            .collect();
        assert_eq!(
            right,
            [
                ModuleKind::Net,
                ModuleKind::Cpu,
                ModuleKind::Ram,
                ModuleKind::Volume,
                ModuleKind::Clock,
                ModuleKind::Clock
            ]
        );
    }

    #[test]
    fn a_config_that_names_a_group_position_wrong_is_rejected() {
        let bad = DEFAULT_TOML.replace("position = \"left\"", "position = \"sideways\"");
        assert!(Config::parse(&bad).is_err());
    }

    #[test]
    fn a_config_with_a_bad_colour_is_rejected() {
        let bad = DEFAULT_TOML.replace("\"#d8d8d0\"", "\"not-a-colour\"");
        assert!(Config::parse(&bad).is_err());
    }

    #[test]
    fn geometry_that_would_draw_nothing_is_rejected() {
        // `nan` passes a `<= 0.0` test and reaches the surface as a zero height.
        assert!(Config::parse(&DEFAULT_TOML.replace("height = 24", "height = nan")).is_err());
        assert!(Config::parse(&DEFAULT_TOML.replace("height = 24", "height = 0.0")).is_err());
        // A zero font size is a division by zero in the tracking and a 0 px line box.
        assert!(Config::parse(&DEFAULT_TOML.replace("font_size = 14", "font_size = 0.0")).is_err());
        assert!(Config::parse(&DEFAULT_TOML.replace("top_margin = 8", "top_margin = -1.0")).is_err());
    }

    #[test]
    fn a_drum_that_would_never_settle_is_rejected() {
        assert!(Config::parse(&DEFAULT_TOML.replace("frame_ms = 35", "frame_ms = 0")).is_err());
        assert!(Config::parse(&DEFAULT_TOML.replace("step = 1", "step = 0")).is_err());
        assert!(Config::parse(&DEFAULT_TOML.replace("step = 1", "step = 1000")).is_err());
    }

    #[test]
    fn an_absurd_workspace_count_is_rejected() {
        assert!(Config::parse(&DEFAULT_TOML.replace("count = 5", "count = 4000000000")).is_err());
    }

    #[test]
    fn the_drum_defaults_match_the_brief() {
        let config = Config::parse(DEFAULT_TOML).unwrap();
        assert_eq!(config.drum.frame_ms, 35);
        assert_eq!(config.drum.start_frame, 5);
        assert_eq!(config.drum.step, 1);
        assert_eq!(config.drum.max_chars, 0);
    }
}
