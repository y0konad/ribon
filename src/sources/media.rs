//! What is playing: MPRIS over the session bus, with the Helium/YouTube anti-ad rule.
//!
//! Event driven: the bar subscribes to `PropertiesChanged` and `NameOwnerChanged` and
//! asks the players again when one of the things it draws may have moved.

use std::collections::{HashMap, HashSet};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use calloop::channel::SyncSender;

use crate::dbus::{Arg, Connection, Value};
use crate::model::{Music, resolve_title};
use crate::sources::{Event, thread};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const OBJECT: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// Eventfd used by the niri source to wake the media thread immediately when the
/// focused Helium YouTube tab changes, keeping idle CPU at 0%.
static WAKE_FD: AtomicI32 = AtomicI32::new(-1);

/// Wake the media thread so it re-evaluates players with the new focused window/tab.
pub fn wake() {
    let fd = WAKE_FD.load(Ordering::Acquire);
    if fd >= 0 {
        let one: u64 = 1;
        // Safety: writing 8 bytes to a valid non-blocking eventfd.
        unsafe {
            libc::write(fd, &one as *const u64 as *const libc::c_void, 8);
        }
    }
}

fn open_wake_fd() -> Option<OwnedFd> {
    let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    Some(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn drain_wake_fd(fd: i32) {
    let mut buf: u64 = 0;
    loop {
        let n = unsafe { libc::read(fd, &mut buf as *mut u64 as *mut libc::c_void, 8) };
        if n <= 0 {
            break;
        }
    }
}

/// How interesting a player is: what is playing beats what is paused.
fn interest(status: &str) -> u8 {
    match status {
        "playing" => 2,
        "paused" => 1,
        _ => 0,
    }
}

fn is_browser_player(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("chromium")
        || lower.contains("chrome")
        || lower.contains("helium")
        || lower.contains("firefox")
        || lower.contains("brave")
        || lower.contains("vivaldi")
        || lower.contains("zen")
        || lower.contains("opera")
        || lower.contains("edge")
        || lower.contains("librewolf")
}

fn matches_tab(reading: &Reading, tab: &str) -> bool {
    let title = reading.title.trim();
    let tab = tab.trim();
    if title.is_empty() || tab.is_empty() {
        return false;
    }
    title == tab || tab.contains(title) || title.contains(tab)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Reading {
    name: String,
    title: String,
    artist: String,
    status: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    status: String,
    title: String,
    artist: String,
}

/// Tracks previous player readings so newly started or switched tracks take over from
/// stale background players while still staying locked onto ONE player when two play at once,
/// and ignoring muted browser hover-previews (e.g. YouTube home feed thumbnails).
#[derive(Default)]
struct Tracker {
    preferred: Option<String>,
    snapshots: HashMap<String, Snapshot>,
    /// Last track per browser player that was confirmed real (either played with live
    /// PipeWire audio or matched an actually opened YouTube video tab).
    last_audible: HashMap<String, (String, String)>,
}

impl Tracker {
    fn select<'a>(
        &mut self,
        candidates: &'a [Reading],
        focused_tab: Option<&str>,
        browser_audio_running: Option<bool>,
    ) -> Option<&'a Reading> {
        let active_names: HashSet<&str> = candidates.iter().map(|r| r.name.as_str()).collect();
        self.last_audible
            .retain(|name, _| active_names.contains(name.as_str()));

        let mut allowed: Vec<&'a Reading> = Vec::with_capacity(candidates.len());
        for r in candidates {
            if !is_browser_player(&r.name) {
                allowed.push(r);
                continue;
            }
            let key = (r.title.clone(), r.artist.clone());
            let has_text = !r.title.trim().is_empty() || !r.artist.trim().is_empty();
            if !has_text {
                continue;
            }
            let tab_confirmed = focused_tab.is_some_and(|tab| matches_tab(r, tab));
            let audio_confirmed = r.status == "playing" && browser_audio_running != Some(false);
            if audio_confirmed || tab_confirmed {
                self.last_audible.insert(r.name.clone(), key);
                allowed.push(r);
            } else if self.last_audible.get(&r.name) == Some(&key) {
                // Track was previously confirmed real and is now paused/silent.
                allowed.push(r);
            }
            // Otherwise it is an unclicked muted preview (e.g. YouTube feed hover): skip!
        }

        let mut just_activated: HashSet<&str> = HashSet::new();
        for r in &allowed {
            if r.status == "playing" {
                let fresh = match self.snapshots.get(&r.name) {
                    None => true,
                    Some(prev) => {
                        prev.status != "playing"
                            || prev.title != r.title
                            || prev.artist != r.artist
                    }
                };
                if fresh {
                    just_activated.insert(r.name.as_str());
                }
            }
        }
        self.snapshots = allowed
            .iter()
            .map(|r| {
                (
                    r.name.clone(),
                    Snapshot {
                        status: r.status.clone(),
                        title: r.title.clone(),
                        artist: r.artist.clone(),
                    },
                )
            })
            .collect();

        let winner = pick_winner(
            &allowed,
            self.preferred.as_deref(),
            &just_activated,
            focused_tab,
        );
        self.preferred = winner.map(|r| r.name.clone());
        winner
    }
}

/// Deterministic, activity-aware selection among active MPRIS players.
///
/// Rules:
/// - Highest interest score wins (`playing` > `paused`; `stopped` ignored).
/// - Players with empty title and artist are skipped so an empty transition tab
///   cannot hijack a valid player.
/// - Among players tied at the top score:
///   1. If `playing` and a single browser player matches the focused YouTube tab, it wins.
///   2. If any player just started playing or switched tracks (`just_activated`), it takes
///      over from stale background players (keeping `preferred` if it also changed).
///   3. Otherwise keep `preferred` so two concurrent players stay locked on ONE without
///      oscillating.
///   4. Deterministic min-by-name tie-break on initial pick.
fn pick_winner<'a>(
    candidates: &[&'a Reading],
    preferred: Option<&str>,
    just_activated: &HashSet<&str>,
    focused_tab: Option<&str>,
) -> Option<&'a Reading> {
    let valid: Vec<&Reading> = candidates
        .iter()
        .copied()
        .filter(|r| {
            interest(&r.status) > 0
                && (!r.title.trim().is_empty() || !r.artist.trim().is_empty())
        })
        .collect();
    let max_score = valid.iter().map(|r| interest(&r.status)).max()?;
    let tied: Vec<&Reading> = valid
        .into_iter()
        .filter(|r| interest(&r.status) == max_score)
        .collect();

    if max_score == 2
        && let Some(tab) = focused_tab
    {
        let tab_matches: Vec<&Reading> = tied
            .iter()
            .copied()
            .filter(|r| is_browser_player(&r.name) && matches_tab(r, tab))
            .collect();
        if tab_matches.len() == 1 {
            return Some(tab_matches[0]);
        }
    }

    let fresh: Vec<&Reading> = tied
        .iter()
        .copied()
        .filter(|r| just_activated.contains(r.name.as_str()))
        .collect();
    if !fresh.is_empty() {
        if let Some(pref) = preferred
            && let Some(&kept) = fresh.iter().find(|r| r.name == pref)
        {
            return Some(kept);
        }
        return fresh.into_iter().min_by(|a, b| a.name.cmp(&b.name));
    }

    if let Some(pref) = preferred
        && let Some(&kept) = tied.iter().find(|r| r.name == pref)
    {
        return Some(kept);
    }
    tied.into_iter().min_by(|a, b| a.name.cmp(&b.name))
}

/// The players on the bus, by well-known name.
fn players(bus: &mut Connection) -> Vec<String> {
    let Ok(reply) = bus.call(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ListNames",
        &[],
    ) else {
        return Vec::new();
    };
    reply
        .first()
        .map(|value| {
            value
                .items()
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| name.starts_with(PREFIX) && *name != "org.mpris.MediaPlayer2.playerctld")
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Ask one player everything the bar draws.
fn ask(bus: &mut Connection, name: &str) -> Option<Reading> {
    let reply = bus
        .call(name, OBJECT, PROPERTIES, "GetAll", &[Arg::Str(PLAYER)])
        .ok()?;
    let properties = reply.first()?;
    let metadata = properties.get("Metadata");
    let from = |key: &str| {
        metadata
            .and_then(|m| m.get(key))
            .and_then(Value::first_str)
            .map(str::to_string)
            .unwrap_or_default()
    };
    Some(Reading {
        name: name.to_string(),
        title: from("xesam:title"),
        artist: from("xesam:artist"),
        status: properties
            .get("PlaybackStatus")
            .and_then(Value::as_str)
            .unwrap_or("stopped")
            .to_lowercase(),
    })
}

/// The chosen player and its resolved track, or `None` when nothing is worth showing.
fn current(bus: &mut Connection, tracker: &mut Tracker) -> Option<Music> {
    let mut readings = Vec::new();
    for name in players(bus) {
        if let Some(reading) = ask(bus, &name) {
            readings.push(reading);
        }
    }
    let focused_tab = crate::sources::niri::youtube_tab_title();
    let browser_audio = crate::sources::audio::browser_audio_running();
    let Some(reading) = tracker.select(&readings, focused_tab.as_deref(), browser_audio) else {
        return None;
    };
    // The anti-ad rule applies only when the winning player is Chromium/Helium itself:
    // an open YouTube tab must never override Spotify, mpv, or another player.
    let tab_override = if reading.status == "playing" && is_browser_player(&reading.name) {
        focused_tab.as_deref()
    } else {
        None
    };
    let title = resolve_title(
        &reading.title,
        &reading.artist,
        reading.status == "playing",
        tab_override,
    );
    if title.is_empty() {
        return None;
    }
    Some(Music {
        title,
        playing: reading.status == "playing",
    })
}

/// Whether a signal may have changed the track or its state.
fn relevant(message: &crate::dbus::Message) -> bool {
    match message.member.as_deref() {
        Some("NameOwnerChanged") => true,
        Some("PropertiesChanged") => {
            let changed = message.body.get(1);
            match changed {
                // An empty change set is an invalidation: everything may be different.
                None => true,
                Some(value) => ["PlaybackStatus", "Metadata"]
                    .iter()
                    .any(|key| value.get(key).is_some())
                    || value.items().is_empty(),
            }
        }
        _ => false,
    }
}

pub fn spawn(tx: SyncSender<Event>) {
    thread("media", move || {
        let wake_fd = open_wake_fd();
        if let Some(ref fd) = wake_fd {
            WAKE_FD.store(fd.as_raw_fd(), Ordering::Release);
        }
        let raw_wake = wake_fd.as_ref().map(AsRawFd::as_raw_fd);
        loop {
            if let Err(e) = run(&tx, raw_wake) {
                log::debug!("the media source reconnecting: {e:#}");
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

fn run(tx: &SyncSender<Event>, wake_fd: Option<i32>) -> anyhow::Result<()> {
    let mut bus = Connection::session()?;
    bus.add_match(
        "type='signal',path='/org/mpris/MediaPlayer2',interface='org.freedesktop.DBus.Properties'",
    )?;
    bus.add_match(
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',\
         member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'",
    )?;

    let mut last: Option<Music> = None;
    let mut tracker = Tracker::default();
    let publish = |tx: &SyncSender<Event>, reading: Option<Music>, last: &mut Option<Music>| {
        if *last != reading {
            *last = reading.clone();
            let _ = tx.send(Event::Music(reading));
        }
    };
    publish(tx, current(&mut bus, &mut tracker), &mut last);

    loop {
        let mut woke_by_tab = false;
        if !bus.has_message() {
            let mut fds = [
                libc::pollfd {
                    fd: bus.fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: wake_fd.unwrap_or(-1),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let nfds = if wake_fd.is_some() { 2 } else { 1 };
            // Safety: valid pollfd array for the call's duration.
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), nfds, 30_000) };
            if ready < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                anyhow::bail!("poll on the session bus failed");
            }
            if ready == 0 {
                // Nothing for a while: a cheap safety net against a missed signal.
                publish(tx, current(&mut bus, &mut tracker), &mut last);
                continue;
            }
            if nfds == 2 && (fds[1].revents & libc::POLLIN) != 0 {
                if let Some(fd) = wake_fd {
                    drain_wake_fd(fd);
                }
                woke_by_tab = true;
            } else if nfds == 2
                && (fds[1].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0
            {
                // A wake handle that can no longer be polled reports itself ready for
                // ever, which is the same busy loop as a dead bus socket.
                anyhow::bail!("the wake handle is no longer usable");
            }
            if (fds[0].revents & libc::POLLIN) == 0 {
                // `poll` reports a closed socket as ready for ever, so following it round
                // this loop without asking why is a busy loop at 100 % CPU. Leave and let
                // `spawn` reconnect instead.
                if (fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0 {
                    anyhow::bail!("the session bus closed the connection");
                }
                if woke_by_tab {
                    publish(tx, current(&mut bus, &mut tracker), &mut last);
                }
                continue;
            }
        }
        let mut changed = woke_by_tab;
        // Drain everything that arrived in one go, then ask once.
        loop {
            match bus.receive() {
                Ok(message) => {
                    if relevant(&message) {
                        changed = true;
                    }
                }
                // A read that fails is a connection that is over, not a message to skip.
                // Swallowing it here is what turned a dropped session bus into a thread
                // polling a dead socket for ever.
                Err(e) => return Err(anyhow::anyhow!("reading a message from the session bus: {e:#}")),
            }
            if !bus.has_message() {
                break;
            }
        }
        if changed {
            publish(tx, current(&mut bus, &mut tracker), &mut last);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(name: &str, title: &str, status: &str) -> Reading {
        Reading {
            name: name.into(),
            title: title.into(),
            artist: String::new(),
            status: status.into(),
        }
    }

    #[test]
    fn playing_beats_paused_beats_stopped() {
        assert!(interest("playing") > interest("paused"));
        assert!(interest("paused") > interest("stopped"));
        assert_eq!(interest("stopped"), 0);
    }

    #[test]
    fn two_playing_players_stay_locked_on_the_preferred_one_when_neither_changes() {
        let mut tracker = Tracker::default();
        let a = reading("org.mpris.MediaPlayer2.chromium.instance1", "Song A", "playing");
        let b = reading("org.mpris.MediaPlayer2.spotify", "Song B", "playing");
        // Both start together -> deterministic pick chooses chromium (Song A).
        let list = [b.clone(), a.clone()];
        let first = tracker.select(&list, None, Some(true)).unwrap();
        assert_eq!(first.title, "Song A");
        // Subsequent polls with no changes stay locked on Song A without oscillating.
        let list2 = [a, b];
        let kept = tracker.select(&list2, None, Some(true)).unwrap();
        assert_eq!(kept.title, "Song A");
    }

    #[test]
    fn a_newly_started_video_takes_over_from_an_older_stale_playing_instance() {
        let mut tracker = Tracker::default();
        let old = reading(
            "org.mpris.MediaPlayer2.chromium.instance1138",
            "EPISODIO #14",
            "playing",
        );
        // Initially watching old video.
        let first_list = [old.clone()];
        assert_eq!(
            tracker.select(&first_list, None, Some(true)).unwrap().title,
            "EPISODIO #14"
        );

        // Now user starts playing a new video in a second instance while the old instance
        // still reports Playing.
        let newer = reading(
            "org.mpris.MediaPlayer2.chromium.instance2751",
            "EPISODIO #15",
            "playing",
        );
        let both = [old.clone(), newer.clone()];
        assert_eq!(
            tracker.select(&both, None, Some(true)).unwrap().title,
            "EPISODIO #15"
        );

        // Even after alt-tabbing away (focused_tab = None) with both still playing,
        // it stays locked on EPISODIO #15 and never jumps back to EPISODIO #14.
        let both2 = [old, newer];
        assert_eq!(
            tracker.select(&both2, None, Some(true)).unwrap().title,
            "EPISODIO #15"
        );
    }

    #[test]
    fn focused_youtube_tab_breaks_ties_between_two_playing_browser_instances() {
        let mut tracker = Tracker::default();
        let a = reading(
            "org.mpris.MediaPlayer2.chromium.instance1138",
            "EPISODIO #14",
            "playing",
        );
        let b = reading(
            "org.mpris.MediaPlayer2.chromium.instance2751",
            "EPISODIO #15",
            "playing",
        );
        let both = [a, b];
        // Both already playing at startup; focused Helium tab is EPISODIO #15 -> picks it!
        let winner = tracker
            .select(&both, Some("EPISODIO #15"), Some(true))
            .unwrap();
        assert_eq!(winner.title, "EPISODIO #15");
    }

    #[test]
    fn a_playing_player_takes_over_from_a_paused_preferred_player() {
        let mut tracker = Tracker::default();
        let paused = reading("org.mpris.MediaPlayer2.spotify", "Old Song", "paused");
        let playing = reading("org.mpris.MediaPlayer2.chromium", "New Song", "playing");
        let init = [paused.clone()];
        assert_eq!(tracker.select(&init, None, Some(false)).unwrap().title, "Old Song");
        let list = [paused, playing];
        let winner = tracker.select(&list, None, Some(true)).unwrap();
        assert_eq!(winner.title, "New Song");
    }

    #[test]
    fn muted_youtube_hover_previews_are_ignored_until_a_real_video_is_played() {
        let mut tracker = Tracker::default();
        // Hovering a thumbnail on the YouTube home feed: MPRIS reports Playing,
        // focused_tab is None (window is "(332) YouTube - Helium"), and PipeWire has no browser audio.
        let hover_playing = reading(
            "org.mpris.MediaPlayer2.chromium.instance1110",
            "Hice una LASAÑA en ESTADOS UNIDOS",
            "playing",
        );
        assert!(tracker.select(&[hover_playing], None, Some(false)).is_none());

        // Moving the mouse off the thumbnail leaves MPRIS Paused with the preview title -> still ignored!
        let hover_paused = reading(
            "org.mpris.MediaPlayer2.chromium.instance1110",
            "Hice una LASAÑA en ESTADOS UNIDOS",
            "paused",
        );
        assert!(tracker.select(&[hover_paused], None, Some(false)).is_none());

        // Clicking a real video produces live PipeWire audio -> shown immediately.
        let real_playing = reading(
            "org.mpris.MediaPlayer2.chromium.instance1110",
            "YOUNG MIKO || BZRP Music Sessions #58/66",
            "playing",
        );
        assert_eq!(
            tracker
                .select(&[real_playing], None, Some(true))
                .unwrap()
                .title,
            "YOUNG MIKO || BZRP Music Sessions #58/66"
        );

        // Pausing that real video keeps it visible (dimmed), because it was genuinely played.
        let real_paused = reading(
            "org.mpris.MediaPlayer2.chromium.instance1110",
            "YOUNG MIKO || BZRP Music Sessions #58/66",
            "paused",
        );
        assert_eq!(
            tracker
                .select(&[real_paused], None, Some(false))
                .unwrap()
                .title,
            "YOUNG MIKO || BZRP Music Sessions #58/66"
        );
    }
}
