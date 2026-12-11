//! The native data sources: each runs on its own thread and reports over a channel.

pub mod audio;
pub mod clock;
pub mod media;
pub mod network;
pub mod niri;
pub mod notify;
pub mod sysinfo;
pub mod tray;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use std::time::Duration;

use calloop::channel::SyncSender;

use crate::config::{Config, ModuleKind};
use crate::model::{Music, NetState, Sys, Volume, Workspace};

/// Everything a source can report.
#[derive(Debug)]
pub enum Event {
    Workspaces(Vec<Workspace>),
    Net(Option<NetState>),
    Clock(i64),
    /// `None` when there is no output sink to read: the bar then shows no volume rather
    /// than a percentage from a sink that has gone.
    Volume(Option<Volume>),
    Music(Option<Music>),
    Notifications(u32),
    Tray(u32),
    Sys(Sys),
    ConfigChanged,
}

/// The knobs a reload can turn without restarting a thread.
#[derive(Clone, Default)]
pub struct Knobs {
    /// How many workspace digits the config draws.
    pub workspaces: Arc<AtomicU32>,
    /// Whether any clock format shows seconds, which is what sets its wake-up rate.
    pub clock_seconds: Arc<AtomicBool>,
}

/// What has already been started, so a reload starts only what is new.
#[derive(Default)]
struct Started {
    niri: bool,
    network: bool,
    clock: bool,
    audio: bool,
    media: bool,
    notify: bool,
    sysinfo: bool,
    tray: bool,
    watching: bool,
}

/// The one supervisor: where the readings go, what is running, and the knobs a running
/// thread reads instead of the config it was started with.
struct Supervisor {
    tx: Option<SyncSender<Event>>,
    started: Started,
    knobs: Knobs,
}

static SUPERVISOR: Mutex<Option<Supervisor>> = Mutex::new(None);

/// Hand the bar's channel to the supervisor. Called once, before the first `spawn`.
pub fn install(tx: SyncSender<Event>) {
    let mut guard = SUPERVISOR.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_mut() {
        Some(supervisor) => supervisor.tx = Some(tx),
        None => {
            *guard = Some(Supervisor {
                tx: Some(tx),
                started: Started::default(),
                knobs: Knobs::default(),
            })
        }
    }
}

/// Start every source the config reads from.
///
/// Called at startup and again after every reload. A source that is already running is only
/// given the new knobs - never started twice, which would double its readings - and a module
/// the reload added starts here. A module the reload removed keeps its thread and its
/// readings keep arriving, which costs a repaint until the next restart: stopping one would
/// need a shutdown signal into every source.
pub fn spawn(config: &Config) {
    let mut guard = SUPERVISOR.lock().unwrap_or_else(|e| e.into_inner());
    let Some(supervisor) = guard.as_mut() else {
        log::error!("a source was asked for before the channel was installed");
        return;
    };
    let Some(tx) = supervisor.tx.clone() else {
        return;
    };
    let Supervisor {
        started, knobs, ..
    } = supervisor;
    let mut starting: Vec<&'static str> = Vec::new();

    let kinds: Vec<ModuleKind> = config
        .groups
        .iter()
        .flat_map(|g| &g.modules)
        .map(|m| m.kind)
        .collect();
    let wants = |kind: ModuleKind| kinds.contains(&kind);

    if wants(ModuleKind::Workspaces) {
        knobs
            .workspaces
            .store(niri::count_from(config), Ordering::Relaxed);
        if !started.niri {
            started.niri = true;
            starting.push("workspaces");
            niri::spawn(knobs.workspaces.clone(), tx.clone());
        }
    }
    if wants(ModuleKind::Net) && !started.network {
        started.network = true;
        starting.push("net");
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
        knobs
            .clock_seconds
            .store(clock::wants_seconds(&formats), Ordering::Relaxed);
        if !started.clock {
            started.clock = true;
            starting.push("clock");
            clock::spawn(knobs.clock_seconds.clone(), tx.clone());
        }
    }
    if wants(ModuleKind::Volume) && !started.audio {
        started.audio = true;
        starting.push("volume");
        audio::spawn(tx.clone());
    }
    if wants(ModuleKind::Music) && !started.media {
        started.media = true;
        starting.push("music");
        media::spawn(tx.clone());
    }
    if wants(ModuleKind::Notifications) && !started.notify {
        started.notify = true;
        starting.push("notifications");
        notify::spawn(tx.clone());
    }
    if (wants(ModuleKind::Cpu) || wants(ModuleKind::Ram)) && !started.sysinfo {
        started.sysinfo = true;
        starting.push("sysinfo");
        sysinfo::spawn(tx.clone());
    }
    if wants(ModuleKind::Tray) && !started.tray {
        started.tray = true;
        starting.push("tray");
        tray::spawn(tx.clone());
    }
    if !started.watching {
        started.watching = true;
        starting.push("config-watch");
        watch_config(config, tx);
    }
    if !starting.is_empty() {
        log::debug!("started the {} sources", starting.join(", "));
    }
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
