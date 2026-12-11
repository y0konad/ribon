//! How many notifications mako is showing, asked of mako itself.
//!
//! mako answers `ListNotifications` on `/fr/emersion/Mako`, and says when the list moves
//! by emitting `PropertiesChanged` for its `Notifications` property. So the count is read
//! once and after that only when the server says it changed. Nothing here runs `makoctl`.

use std::time::Duration;

use calloop::channel::SyncSender;

use crate::dbus::{Connection, Message, Value};
use crate::sources::{Event, thread};

/// mako holds the standard notification name; its own control interface lives under it.
const SERVICE: &str = "org.freedesktop.Notifications";
const OBJECT: &str = "/fr/emersion/Mako";
const INTERFACE: &str = "fr.emersion.Mako";

/// How many notifications the server is showing.
///
/// Unreachable counts as none, which is what the reference bar showed when `makoctl`
/// could not be run either: a bar that has no count to show shows zero, never a stale
/// number from the last time it could.
fn count(bus: &mut Connection) -> u32 {
    let Ok(reply) = bus.call(SERVICE, OBJECT, INTERFACE, "ListNotifications", &[]) else {
        return 0;
    };
    reply
        .first()
        .map_or(0, |value| value.items().len() as u32)
}

/// Whether a signal may have changed the list.
fn relevant(message: &Message) -> bool {
    match message.member.as_deref() {
        // mako arriving or leaving is the whole count changing.
        Some("NameOwnerChanged") => true,
        Some("PropertiesChanged") => message.body.get(1).is_none_or(|changed| match changed {
            // An empty change set is an invalidation: mako says "everything", and the
            // property name it invalidates carries the answer.
            Value::Map(entries) => entries.is_empty() || changed.get("Notifications").is_some(),
            _ => true,
        }),
        _ => false,
    }
}

pub fn spawn(tx: SyncSender<Event>) {
    thread("notify", move || loop {
        if let Err(e) = run(&tx) {
            log::debug!("the notify source reconnecting: {e:#}");
        }
        std::thread::sleep(Duration::from_secs(2));
    });
}

fn run(tx: &SyncSender<Event>) -> anyhow::Result<()> {
    let mut bus = Connection::session()?;
    bus.add_match(
        "type='signal',path='/fr/emersion/Mako',\
         interface='org.freedesktop.DBus.Properties',member='PropertiesChanged'",
    )?;
    bus.add_match(
        "type='signal',interface='org.freedesktop.DBus',member='NameOwnerChanged',\
         arg0='org.freedesktop.Notifications'",
    )?;

    let mut last: Option<u32> = None;
    let publish = |tx: &SyncSender<Event>, now: u32, last: &mut Option<u32>| {
        if *last != Some(now) {
            *last = Some(now);
            let _ = tx.send(Event::Notifications(now));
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
    use crate::dbus::{Kind, Value};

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
    fn a_new_notification_daemon_is_worth_asking_about() {
        assert!(relevant(&signal("NameOwnerChanged", Vec::new())));
        assert!(!relevant(&signal("SomethingElse", Vec::new())));
    }

    #[test]
    fn an_invalidation_says_the_list_moved() {
        // mako emits the property as invalidated, so the change set comes through empty.
        assert!(relevant(&signal(
            "PropertiesChanged",
            vec![Value::Str("fr.emersion.Mako".into()), Value::Map(Vec::new())],
        )));
        assert!(relevant(&signal("PropertiesChanged", Vec::new())));
    }

    #[test]
    fn a_change_to_another_property_is_not_the_list() {
        let entry = |key: &str, value: Value| (Value::Str(key.to_string()), value);
        let other = Value::Map(vec![entry("SomethingElse", Value::Int(1))]);
        let ours = Value::Map(vec![entry("Notifications", Value::Seq(Vec::new()))]);
        let interface = Value::Str("fr.emersion.Mako".into());
        assert!(!relevant(&signal(
            "PropertiesChanged",
            vec![interface.clone(), other],
        )));
        assert!(relevant(&signal(
            "PropertiesChanged",
            vec![interface, ours],
        )));
    }
}
