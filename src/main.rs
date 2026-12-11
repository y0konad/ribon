//! Ribon — a fast, light, fully-customisable Wayland status bar for niri.

mod app;
mod clock;
mod color;
mod config;
mod dbus;
mod drum;
mod layout;
mod model;
mod render;
mod sources;
mod text;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use calloop::{EventLoop, LoopHandle};
use calloop_wayland_source::WaylandSource;
use wayland_client::{Connection, globals::registry_queue_init};

use crate::app::App;
use crate::config::Config;
use crate::sources::Event;

const USAGE: &str = "\
ribon - a Wayland status bar for niri

USAGE:
    ribon [OPTIONS]

OPTIONS:
    -c, --config <PATH>   Use this config file instead of the default
        --check-config    Read the config, report what is wrong with it, and exit
        --print-config    Write the built-in default theme to stdout
    -h, --help            Show this message
    -V, --version         Show the version

Without -c, ribon reads $XDG_CONFIG_HOME/ribon/config.toml and falls back to the
built-in default theme (the same file as themes/default.toml) when it is absent.
";

struct Args {
    config: Option<PathBuf>,
}

fn parse_args() -> Result<Option<Args>> {
    let mut config = None;
    let mut check = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("ribon {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--print-config" => {
                print!("{}", config::DEFAULT_TOML);
                return Ok(None);
            }
            "--check-config" => check = true,
            "-c" | "--config" => {
                let path = args.next().context("-c/--config needs a path")?;
                config = Some(PathBuf::from(path));
            }
            other => anyhow::bail!("unknown argument {other:?}\n\n{USAGE}"),
        }
    }
    if check {
        let config = Config::load(config.as_deref())?;
        let groups = config.groups.len();
        let modules: usize = config.groups.iter().map(|g| g.modules.len()).sum();
        println!("the config is good: {modules} modules in {groups} groups");
        return Ok(None);
    }
    Ok(Some(Args { config }))
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_timestamp(None)
        .init();

    let Some(args) = parse_args()? else {
        return Ok(());
    };
    let path = args.config.clone();
    let config = Config::load(path.as_deref())?;

    let conn = Connection::connect_to_env().context("connecting to the Wayland compositor")?;
    let (globals, mut queue) =
        registry_queue_init::<App>(&conn).context("initializing the Wayland registry")?;
    let qh = queue.handle();
    let mut app = App::new(&globals, &qh, config)?;
    // `Config::load` already recorded where the config came from - the file `-c` named,
    // or the default one it found - and that is what a reload reads again. It is not
    // `path`: that is only what was asked for on the command line, and it is empty when
    // the default file was used, which is the case a hot reload most needs to work in.

    let mut event_loop: EventLoop<App> = EventLoop::try_new().context("creating the event loop")?;
    let handle = event_loop.handle();

    let (tx, rx) = calloop::channel::sync_channel(64);
    crate::sources::install(tx);
    crate::sources::spawn(&app.config);
    handle
        .insert_source(rx, |event, _, app: &mut App| {
            if let calloop::channel::Event::Msg(event) = event {
                apply(app, event);
            }
        })
        .map_err(|e| anyhow::anyhow!("inserting the source channel: {e}"))?;

    // Two rounds with the compositor: the outputs, then what each of them is called.
    for _ in 0..2 {
        queue
            .roundtrip(&mut app)
            .context("asking the compositor what screens there are")?;
    }
    app.sync_outputs(&qh);
    app.choose_pixel_format();

    WaylandSource::new(conn, queue)
        .insert(handle.clone())
        .map_err(|e| anyhow::anyhow!("inserting the Wayland source: {e}"))?;

    let drum_handle = handle.clone();
    let hold_handle = handle.clone();
    loop {
        event_loop
            .dispatch(None, &mut app)
            .context("dispatching events")?;
        if let Some(delay) = app.take_music_hold_delay()
            && let Err(e) = schedule_music_hold(&hold_handle, delay)
        {
            log::error!("{e}");
            app.music_hold_stopped();
        }
        if app.needs_drum_timer() {
            let frame_ms = app.config.drum.frame_ms;
            if let Err(e) = schedule_drum(&drum_handle, frame_ms) {
                log::error!("{e}");
                app.drum_stopped();
            }
        }
        app.draw_if_needed(&qh);
    }
}

/// Start the one-shot timer that holds the previous track visible briefly during song changes.
fn schedule_music_hold(handle: &LoopHandle<'static, App>, delay: Duration) -> Result<()> {
    handle
        .insert_source(
            calloop::timer::Timer::from_duration(delay),
            |_, _, app: &mut App| match app.on_music_hold_tick() {
                Some(next) => calloop::timer::TimeoutAction::ToInstant(Instant::now() + next),
                None => calloop::timer::TimeoutAction::Drop,
            },
        )
        .map_err(|e| anyhow::anyhow!("inserting the music hold timer: {e}"))?;
    Ok(())
}

/// Start the one-shot timer that turns the drum, which drops itself when the last letter
/// lands. Its own timer on purpose: a bar nobody is changing never wakes for it.
fn schedule_drum(handle: &LoopHandle<'static, App>, frame_ms: u64) -> Result<()> {
    handle
        .insert_source(
            calloop::timer::Timer::from_duration(Duration::from_millis(frame_ms.max(1))),
            |_, _, app: &mut App| match app.on_drum_tick() {
                Some(next) => calloop::timer::TimeoutAction::ToInstant(Instant::now() + next),
                None => calloop::timer::TimeoutAction::Drop,
            },
        )
        .map_err(|e| anyhow::anyhow!("inserting the drum timer: {e}"))?;
    Ok(())
}

/// The name of a reading, for the log; the value is not what a reader wants.
fn event_name(event: &Event) -> &'static str {
    match event {
        Event::Workspaces(_) => "workspaces",
        Event::Net(_) => "net",
        Event::Clock(_) => "clock",
        Event::Volume(_) => "volume",
        Event::Music(_) => "music",
        Event::Notifications(_) => "notifications",
        Event::Tray(_) => "tray",
        Event::Sys(_) => "sys",
        Event::ConfigChanged => "config",
    }
}

/// Fold one source reading into the model, redrawing only when something changed.
fn apply(app: &mut App, event: Event) {
    let name = event_name(&event);
    match event {
        Event::Workspaces(ws) => {
            if app.model.workspaces != ws {
                app.model.workspaces = ws;
                log::debug!("{name} changed");
                app.changed();
            }
        }
        Event::Net(net) => {
            if app.model.net != net {
                app.model.net = net;
                log::debug!("{name} changed");
                app.changed();
            }
        }
        Event::Clock(now) => {
            if app.model.now != now {
                log::debug!("{name} changed");
                app.apply_clock(now);
            }
        }
        Event::Volume(v) => {
            if app.model.volume != v {
                app.model.volume = v;
                log::debug!("{name} changed");
                app.changed();
            }
        }
        Event::Music(music) => {
            log::debug!("{name} changed");
            app.apply_music(music);
        }
        Event::Notifications(n) => {
            if app.model.notifications != Some(n) {
                app.model.notifications = Some(n);
                log::debug!("{name} changed");
                app.changed();
            }
        }
        Event::Tray(n) => {
            if app.model.tray != Some(n) {
                app.model.tray = Some(n);
                log::debug!("{name} changed");
                app.changed();
            }
        }
        Event::Sys(s) => {
            if app.model.sys != Some(s) {
                app.model.sys = Some(s);
                log::debug!("{name} changed");
                app.changed();
            }
        }
        Event::ConfigChanged => match Config::load(app.config.path.as_deref()) {
            Ok(config) => {
                let path = app.config.path.clone();
                app.set_config(config);
                app.config.path = path;
                // A module the new config adds has no thread yet; this starts it and leaves
                // the ones already running alone.
                crate::sources::spawn(&app.config);
                log::info!("config reloaded");
            }
            Err(e) => log::error!("keeping the last good config: {e:#}"),
        },
    }
}
