//! Link state, read from `/sys/class/net` — no `nmcli`, no netlink daemon.

use std::path::Path;
use std::time::Duration;

use calloop::channel::SyncSender;

use crate::sources::{Event, thread};

/// Whether any real interface is up.
///
/// A loopback, a bridge or a virtual interface does not count: only an entry that has a
/// `device` directory under it is hardware, which is the same test `dbar` uses.
pub fn link_up_in(base: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(base) else {
        return false;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.join("device").exists() {
            continue;
        }
        let Ok(state) = std::fs::read_to_string(dir.join("operstate")) else {
            continue;
        };
        if state.trim() == "up" {
            return true;
        }
    }
    false
}

pub fn spawn(tx: SyncSender<Event>) {
    thread("network", move || {
        let mut last: Option<bool> = None;
        loop {
            let up = link_up_in(Path::new("/sys/class/net"));
            if last != Some(up) {
                last = Some(up);
                if tx.send(Event::Net(Some(up))).is_err() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(2000));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_up_interface_with_a_device_counts() {
        let dir = std::env::temp_dir().join(format!("ribon-net-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("eth0/device")).unwrap();
        std::fs::write(dir.join("eth0/operstate"), "up\n").unwrap();
        assert!(link_up_in(&dir));
        std::fs::write(dir.join("eth0/operstate"), "down\n").unwrap();
        assert!(!link_up_in(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_virtual_interface_does_not_count() {
        let dir = std::env::temp_dir().join(format!("ribon-net2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("docker0")).unwrap();
        std::fs::write(dir.join("docker0/operstate"), "up\n").unwrap();
        assert!(!link_up_in(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
