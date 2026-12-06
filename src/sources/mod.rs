//! The native data sources: each runs on its own thread and reports over a channel.

pub mod audio;
pub mod clock;
pub mod media;
pub mod network;
pub mod niri;
pub mod notify;
pub mod tray;

use std::time::Duration;

use calloop::channel::SyncSender;

use crate::config::{Config, ModuleKind};
use crate::model::{Music, Volume, Workspace};

/// Everything a source can report.
#[derive(Debug)]
pub enum Event {
    Workspaces(Vec<Workspace>),
    Net(Option<bool>),
    Clock(i64),
    Volume(Volume),
    Music(Option<Music>),
    Notifications(u32),
    Tray(u32),
    ConfigChanged,
}

/// Start every source the config actually reads from.
pub fn spawn(config: &Config, tx: SyncSender<Event>) {
    let kinds: Vec<ModuleKind> = config
        .groups
        .iter()
        .flat_map(|g| &g.modules)
        .map(|m| m.kind)
        .collect();
    let wants = |kind: ModuleKind| kinds.contains(&kind);

    if wants(ModuleKind::Workspaces) {
        niri::spawn(niri::count_from(config), tx.clone());
    }
    if wants(ModuleKind::Net) {
        network::spawn(tx.clone());
    }
    if wants(ModuleKind::Clock) {
        let formats: Vec<String> = config
            .groups
            .iter()
            .flat_map(|g| &g.modules)
            .filter(|m| m.kind == ModuleKind::Clock)
            .map(|m| m.format.clone().unwrap_or_else(|| "%H:%M".to_string()))
            .collect();
        clock::spawn(formats, tx.clone());
    }
    if wants(ModuleKind::Volume) {
        audio::spawn(tx.clone());
    }
    if wants(ModuleKind::Music) {
        media::spawn(tx.clone());
    }
    if wants(ModuleKind::Notifications) {
        notify::spawn(tx.clone());
    }
    if wants(ModuleKind::Tray) {
        tray::spawn(tx.clone());
    }
    watch_config(config, tx);
}

/// Run `body` on a named thread. A panic there is logged and the thread is gone; every
/// source is optional, so the bar keeps drawing the rest.
pub fn thread(name: &str, body: impl FnOnce() + Send + 'static) {
    let name = name.to_string();
    let logged = name.clone();
    let _ = std::thread::Builder::new()
        .name(name)
        .spawn(move || {
            if let Err(e) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) {
                let what = e
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| e.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown panic".to_string());
                log::error!("the {logged} source stopped: {what}");
            }
        });
}

/// Watch the config's directory and report every save.
fn watch_config(config: &Config, tx: SyncSender<Event>) {
    /// How long one save's events are treated as one save.
    const SAVE_WINDOW: u64 = 300;
    // A bar running on the built-in theme has no file yet, so the default path's
    // directory is watched instead: creating the file there is how a person starts
    // customising, and it should take effect without a restart.
    let path = config.path.clone().or_else(crate::config::default_path);
    let Some(dir) = path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf()) else {
        return;
    };
    thread("config-watch", move || {
        use std::os::fd::FromRawFd;
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
        if fd < 0 {
            log::warn!("inotify is unavailable; hot reload is off");
            return;
        }
        let watch = std::ffi::CString::new(dir.to_string_lossy().as_bytes()).unwrap();
        // A save is usually a write to a temporary file and a rename over the target, so
        // both closing-for-write and moving-in count.
        let mask = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_ONLYDIR;
        if unsafe { libc::inotify_add_watch(fd, watch.as_ptr(), mask) } < 0 {
            log::warn!("could not watch {}; hot reload is off", dir.display());
            return;
        }
        log::info!("watching {} for config changes", dir.display());
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        let mut reader = std::io::BufReader::new(file);
        let mut buffer = [0u8; 4096];
        let mut last: Option<std::time::Instant> = None;
        loop {
            use std::io::Read as _;
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    // A save is often two events - a write, then a rename over the
                    // target - and one reload covers both. A second event this soon
                    // after the last is that same save, not a new one.
                    let now = std::time::Instant::now();
                    let fresh = last.is_none_or(|then| {
                        now.duration_since(then) > Duration::from_millis(SAVE_WINDOW)
                    });
                    last = Some(now);
                    if fresh {
                        let _ = tx.send(Event::ConfigChanged);
                    }
                }
            }
        }
    });
}
