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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Volume {
    pub percent: u32,
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub user: String,
    pub host: String,
    /// Workspaces of the focused monitor, in order.
    pub workspaces: Vec<Workspace>,
    pub music: Option<Music>,
    /// `None` while the link state is not known.
    pub net_up: Option<bool>,
    pub volume: Option<Volume>,
    pub notifications: Option<u32>,
    pub tray: Option<u32>,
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
            net_up: None,
            volume: None,
            notifications: None,
            tray: None,
            now: 0,
        }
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
pub fn resolve_title(mpris_title: &str, artist: &str, playing: bool, tab: Option<&str>) -> String {
    if playing
        && let Some(page) = tab
        && page != mpris_title
    {
        return page.to_string();
    }
    let title = mpris_title.trim();
    let artist = artist.trim();
    if title.is_empty() && artist.is_empty() {
        String::new()
    } else if artist.is_empty() {
        title.to_string()
    } else if title.is_empty() {
        artist.to_string()
    } else {
        format!("{title} - {artist}")
    }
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
}
