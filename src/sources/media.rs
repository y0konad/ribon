//! What is playing: MPRIS over the session bus, with the Helium/YouTube anti-ad rule.
//!
//! Event driven: the bar subscribes to `PropertiesChanged` and `NameOwnerChanged` and
//! asks the players again when one of the things it draws may have moved.

use std::time::Duration;

use calloop::channel::SyncSender;

use crate::dbus::{Arg, Connection, Value};
use crate::model::{Music, resolve_title};
use crate::sources::{Event, thread};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const OBJECT: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// How interesting a player is: what is playing beats what is paused.
fn interest(status: &str) -> u8 {
    match status {
        "playing" => 2,
        "paused" => 1,
        _ => 0,
    }
}

struct Reading {
    title: String,
    artist: String,
    status: String,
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
                .filter(|name| name.starts_with(PREFIX))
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
pub fn current(bus: &mut Connection) -> Option<Music> {
    let mut best: Option<(Reading, u8)> = None;
    for name in players(bus) {
        let Some(reading) = ask(bus, &name) else {
            continue;
        };
        let score = interest(&reading.status);
        if best.as_ref().is_none_or(|(_, best)| score > *best) {
            best = Some((reading, score));
        }
    }
    let (reading, score) = best?;
    if score == 0 {
        return None;
    }
    // The anti-ad rule: while playing, a focused Helium YouTube tab whose title differs
    // from MPRIS wins, so an advert's metadata is not what gets shown.
    let tab = if reading.status == "playing" {
        crate::sources::niri::youtube_tab_title()
    } else {
        None
    };
    let title = resolve_title(&reading.title, &reading.artist, reading.status == "playing", tab.as_deref());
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
    thread("media", move || loop {
        if let Err(e) = run(&tx) {
            log::debug!("the media source reconnecting: {e:#}");
        }
        std::thread::sleep(Duration::from_secs(2));
    });
}

fn run(tx: &SyncSender<Event>) -> anyhow::Result<()> {
    let mut bus = Connection::session()?;
    bus.add_match(
        "type='signal',path='/org/mpris/MediaPlayer2',interface='org.freedesktop.DBus.Properties'",
    )?;
    bus.add_match(
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',\
         member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'",
    )?;

    let mut last: Option<Music> = None;
    let publish = |tx: &SyncSender<Event>, reading: Option<Music>, last: &mut Option<Music>| {
        if *last != reading {
            *last = reading.clone();
            let _ = tx.send(Event::Music(reading));
        }
    };
    publish(tx, current(&mut bus), &mut last);

    loop {
        if !bus.has_message() {
            let mut fds = [libc::pollfd {
                fd: bus.fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            // Safety: one valid pollfd for the call's duration.
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), 1, 30_000) };
            if ready < 0 {
                anyhow::bail!("poll on the session bus failed");
            }
            if ready == 0 {
                // Nothing for a while: a cheap safety net against a missed signal.
                publish(tx, current(&mut bus), &mut last);
                continue;
            }
        }
        let mut changed = false;
        // Drain everything that arrived in one go, then ask once.
        loop {
            match bus.receive() {
                Ok(message) => {
                    if relevant(&message) {
                        changed = true;
                    }
                }
                Err(_) => break,
            }
            if !bus.has_message() {
                break;
            }
        }
        if changed {
            publish(tx, current(&mut bus), &mut last);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playing_beats_paused_beats_stopped() {
        assert!(interest("playing") > interest("paused"));
        assert!(interest("paused") > interest("stopped"));
        assert_eq!(interest("stopped"), 0);
    }
}
