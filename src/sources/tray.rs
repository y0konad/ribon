//! How many status notifier items are registered, over D-Bus.
//!
//! The items themselves are owned by whatever tray host is running - waybar, snixembed, a
//! desktop shell - and that host answers for them on `org.kde.StatusNotifierWatcher`. So
//! the count is read from the host's own property rather than by talking to each item, and
//! it is read again only when the host says the list moved.
//!
//! The default theme does not show this module, because the bar it reproduces does not
//! have one: adding `{ type = "tray", label = "TRAY" }` to a group is how it is turned on.
//! With no host on the bus the count is zero, which is what a machine without a tray
//! should show.

use std::time::Duration;

use calloop::channel::SyncSender;

use crate::dbus::{Arg, Connection, Message, Value};
use crate::sources::{Event, thread};

/// The well-known name every tray host answers to.
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const OBJECT: &str = "/StatusNotifierWatcher";
const INTERFACE: &str = "org.kde.StatusNotifierWatcher";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// The property the host keeps the registered items in.
const ITEMS: &str = "RegisteredStatusNotifierItems";

/// How many items are registered.
///
/// An unreachable host counts as none: a bar with no tray to read shows no items, never a
/// stale count from the last time the host answered.
fn count(bus: &mut Connection) -> u32 {
    let Ok(reply) = bus.call(
        WATCHER,
        OBJECT,
        PROPERTIES,
        "Get",
        &[Arg::Str(INTERFACE), Arg::Str(ITEMS)],
    ) else {
        return 0;
    };
    items_in(&reply)
}

/// The number of items in the property answer.
///
/// Split out so it can be checked without a bus: the answer is a variant holding an array
/// of object paths, and the reader unwraps the variant, so what arrives here is the array.
fn items_in(reply: &[Value]) -> u32 {
    reply.first().map_or(0, |v| v.items().len() as u32)
}

/// Whether a signal may have changed the count.
fn relevant(message: &Message) -> bool {
    match message.member.as_deref() {
        // The host arriving or leaving is the whole count changing.
        Some("NameOwnerChanged") => true,
        Some("PropertiesChanged") => match message.body.get(1) {
            // An empty change set is an invalidation: the host says "everything".
            Some(Value::Map(entries)) => {
                entries.is_empty() || entries.iter().any(|(k, _)| k.as_str() == Some(ITEMS))
            }
            _ => true,
        },
        _ => false,
    }
}

pub fn spawn(tx: SyncSender<Event>) {
    thread("tray", move || loop {
        if let Err(e) = run(&tx) {
            log::debug!("the tray source reconnecting: {e:#}");
        }
        std::thread::sleep(Duration::from_secs(2));
    });
}

fn run(tx: &SyncSender<Event>) -> anyhow::Result<()> {
    let mut bus = Connection::session()?;
    bus.add_match(
        "type='signal',path='/StatusNotifierWatcher',\
         interface='org.freedesktop.DBus.Properties',member='PropertiesChanged'",
    )?;
    bus.add_match(
        "type='signal',interface='org.freedesktop.DBus',member='NameOwnerChanged',\
         arg0='org.kde.StatusNotifierWatcher'",
    )?;

    let mut last: Option<u32> = None;
    let publish = |tx: &SyncSender<Event>, now: u32, last: &mut Option<u32>| {
        if *last != Some(now) {
            *last = Some(now);
            let _ = tx.send(Event::Tray(now));
        }
    };
    publish(tx, count(&mut bus), &mut last);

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
                publish(tx, count(&mut bus), &mut last);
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
                // A read that fails means the connection is over. Swallowing it left the
                // loop polling a socket `poll` reports ready for ever: 100 % CPU and no
                // reconnect.
                Err(e) => {
                    return Err(anyhow::anyhow!("reading a message from the session bus: {e:#}"));
                }
            }
            if !bus.has_message() {
                break;
            }
        }
        if changed {
            publish(tx, count(&mut bus), &mut last);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbus::Kind;

    fn signal(member: &str, body: Vec<Value>) -> Message {
        Message {
            kind: Kind::Signal,
            size: 0,
            serial: 0,
            path: None,
            interface: None,
            member: Some(member.to_string()),
            sender: None,
            error: None,
            reply_serial: None,
            body,
        }
    }

    #[test]
    fn the_count_is_the_items_the_host_listed() {
        let names = |n: usize| {
            Value::Seq((0..n).map(|i| Value::Str(format!("/StatusNotifierItem{i}"))).collect())
        };
        assert_eq!(items_in(&[names(3)]), 3);
        assert_eq!(items_in(&[names(0)]), 0);
        // A host that did not answer, or answered with something else entirely.
        assert_eq!(items_in(&[]), 0);
        assert_eq!(items_in(&[Value::Str("unexpected".into())]), 0);
    }

    #[test]
    fn a_host_appearing_or_leaving_is_worth_recounting() {
        assert!(relevant(&signal("NameOwnerChanged", Vec::new())));
        assert!(!relevant(&signal("SomethingElse", Vec::new())));
    }

    #[test]
    fn only_a_change_to_the_items_or_an_invalidation_recounts() {
        let entry = |key: &str| (Value::Str(key.to_string()), Value::Int(1));
        let ours = Value::Map(vec![entry("RegisteredStatusNotifierItems")]);
        let other = Value::Map(vec![entry("SomethingElse")]);
        let empty = Value::Map(Vec::new());
        let iface = Value::Str("org.kde.StatusNotifierWatcher".into());
        assert!(relevant(&signal("PropertiesChanged", vec![iface.clone(), ours])));
        assert!(!relevant(&signal("PropertiesChanged", vec![iface.clone(), other])));
        assert!(relevant(&signal("PropertiesChanged", vec![iface, empty])));
    }
}
