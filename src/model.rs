//! The bar's state: one plain value, owned by the event loop and rebuilt from events.

/// One workspace, as the bar draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsState {
    /// The active workspace on its monitor.
    Active,
    /// A workspace that has windows.
    Occupied,
    /// A workspace that exists but is empty.
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub idx: u32,
    pub state: WsState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Music {
    pub title: String,
    pub playing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetState {
    pub up: bool,
    pub ip: Option<String>,
    pub vpn: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Volume {
    pub percent: u32,
    pub muted: bool,
}

/// CPU load and used RAM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sys {
    pub cpu: u32,
    /// Used RAM in tenths of a GiB.
    pub ram_tenths_gib: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub user: String,
    pub host: String,
    /// Workspaces of the focused monitor, in order.
    pub workspaces: Vec<Workspace>,
    pub music: Option<Music>,
    /// `None` while the network state is not yet known.
    pub net: Option<NetState>,
    pub volume: Option<Volume>,
    pub notifications: Option<u32>,
    pub tray: Option<u32>,
    pub sys: Option<Sys>,
    /// Unix seconds of the last clock reading.
    pub now: i64,
}

impl Default for Model {
    fn default() -> Self {
        Model {
            user: String::new(),
            host: String::new(),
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
}

/// Default English coding & motivation quotes shown when no music is playing.
/// Every quote has the exact same word count (4 words) so the center island keeps
/// a steady visual rhythm.
pub const DEFAULT_IDLE_QUOTES: &[&str] = &[
    "SHIP CLEAN CODE DAILY",
    "BUILD FAST STAY SHARP",
    "THINK DEEP WRITE SIMPLE",
    "KEEP PUSHING BREAK LIMITS",
    "SOLVE HARD THINGS FIRST",
    "MAKE EVERY LINE COUNT",
    "STAY CURIOUS KEEP BUILDING",
    "DEBUG WITH CALM FOCUS",
    "MASTER CRAFT EVERY DAY",
    "TRUST PROCESS OWN RESULTS",
    "WRITE LESS SOLVE MORE",
    "CODE HARD STAY HUMBLE",
];

/// Pick the active idle quote for the current clock timestamp.
/// Returns `None` only when the user explicitly configured an empty list (`idle_quotes = []`).
pub fn select_idle_quote(custom: Option<&[String]>, now: i64, rotate_secs: u64) -> Option<String> {
    let step = rotate_secs.max(1);
    let slot = (now.max(0) as u64) / step;
    match custom {
        Some([]) => None,
        Some(list) => Some(list[(slot as usize) % list.len()].clone()),
        None => Some(DEFAULT_IDLE_QUOTES[(slot as usize) % DEFAULT_IDLE_QUOTES.len()].to_string()),
    }
}

/// The YouTube tab title inside a Helium window title, if this is one.
///
/// A Helium window whose active tab is a YouTube video is titled
/// `(114) Some Video - YouTube - Helium`; the leading `(N) ` is the unread count and the
/// rest is the page title. Any other window (Helium on another site, another app) is not
/// a YouTube tab and returns `None`.
pub fn youtube_tab(window_title: &str) -> Option<&str> {
    const SUFFIX: &str = " - YouTube - Helium";
    let page = window_title.strip_suffix(SUFFIX)?;
    // Drop a leading "(114) " unread marker, if there is one.
    let page = match page.strip_prefix('(') {
        Some(rest) => match rest.find(") ") {
            // Only a short numeric marker counts, so a title that genuinely starts with a
            // parenthesised word is left alone.
            Some(at) if rest[..at].chars().all(|c| c.is_ascii_digit()) => &rest[at + 2..],
            _ => page,
        },
        None => page,
    };
    let page = page.trim();
    if page.is_empty() { None } else { Some(page) }
}

/// What the center island shows, given the MPRIS reading and the focused Helium tab.
///
/// Rule from the brief: while something is playing, if the focused Helium window is a
/// YouTube tab whose title differs from the MPRIS title, the tab title wins — that is
/// what stops an advert's title from being shown. Otherwise it is `title - artist`, or
/// just the title when there is no artist.
/// One line, with control characters turned into spaces.
///
/// A title is drawn as a single run of text: a newline in one would put the rest of it
/// below the bar, where nothing shows. The title comes from another program.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub fn resolve_title(mpris_title: &str, artist: &str, playing: bool, tab: Option<&str>) -> String {
    if playing
        && let Some(page) = tab
        && page != mpris_title
    {
        return one_line(page);
    }
    let title = mpris_title.trim();
    let artist = artist.trim();
    let composed = if title.is_empty() && artist.is_empty() {
        String::new()
    } else if artist.is_empty() {
        title.to_string()
    } else if title.is_empty() {
        artist.to_string()
    } else {
        format!("{title} - {artist}")
    };
    one_line(&composed)
}

/// Truncate to `max` characters, adding an ellipsis when something was dropped.
pub fn truncate(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

/// Uppercase, for the modules the design keeps in capitals.
pub fn upper(text: &str) -> String {
    text.to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_playing_player_with_a_different_youtube_tab_shows_the_tab() {
        // The advert case: MPRIS says one thing, the page title another.
        let tab = youtube_tab("(114) Michael Jackson - You Rock My World - YouTube - Helium");
        assert_eq!(tab, Some("Michael Jackson - You Rock My World"));
        assert_eq!(
            resolve_title("Advertisement - 30s", "Advertiser", true, tab),
            "Michael Jackson - You Rock My World"
        );
    }

    #[test]
    fn a_paused_player_ignores_the_tab() {
        let tab = youtube_tab("(1) Other - YouTube - Helium");
        assert_eq!(
            resolve_title("Song", "Artist", false, tab),
            "Song - Artist"
        );
    }

    #[test]
    fn a_matching_tab_leaves_the_mpris_title_alone() {
        let tab = youtube_tab("Song - YouTube - Helium");
        assert_eq!(resolve_title("Song", "Artist", true, tab), "Song - Artist");
    }

    #[test]
    fn a_non_youtube_helium_window_is_not_a_tab() {
        assert_eq!(youtube_tab("Hack The Box :: Machines - Helium"), None);
        assert_eq!(youtube_tab("Some Video - YouTube"), None);
    }

    #[test]
    fn the_unread_marker_is_only_dropped_when_it_is_a_number() {
        assert_eq!(youtube_tab("(12) Video - YouTube - Helium"), Some("Video"));
        assert_eq!(
            youtube_tab("(HD) Video - YouTube - Helium"),
            Some("(HD) Video")
        );
    }

    #[test]
    fn a_title_with_a_newline_is_drawn_on_one_line() {
        // Titles come from other programs: a newline would draw the rest of the text below
        // the bar, outside anything the surface shows.
        assert_eq!(resolve_title("Song\nArtist", "", false, None), "Song Artist");
        assert_eq!(resolve_title("A\tB", "", false, None), "A B");
        assert_eq!(
            resolve_title("Song", "Art\rist", false, None),
            "Song - Art ist"
        );
    }

    #[test]
    fn no_artist_means_just_the_title() {
        assert_eq!(resolve_title("Song", "", false, None), "Song");
    }

    #[test]
    fn truncation_adds_one_ellipsis() {
        assert_eq!(truncate("abcdef", 10), "abcdef");
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("abcdef", 60), "abcdef");
        assert_eq!(truncate("あいうえお", 3), "あい…");
    }

    #[test]
    fn all_default_idle_quotes_have_exact_same_word_count() {
        assert!(!DEFAULT_IDLE_QUOTES.is_empty());
        let expected = DEFAULT_IDLE_QUOTES[0].split_whitespace().count();
        assert_eq!(expected, 4);
        for quote in DEFAULT_IDLE_QUOTES {
            assert_eq!(
                quote.split_whitespace().count(),
                expected,
                "quote {quote:?} must have {expected} words"
            );
        }
    }

    #[test]
    fn idle_quote_rotates_and_respects_empty_override() {
        let q0 = select_idle_quote(None, 0, 300).unwrap();
        let q1 = select_idle_quote(None, 300, 300).unwrap();
        assert_ne!(q0, q1);
        assert_eq!(select_idle_quote(Some(&[]), 0, 300), None);
    }
}
