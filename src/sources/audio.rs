//! Volume and mute, read from PipeWire's default output.
//!
//! Nothing here runs `wpctl` or `pactl`: the reading comes from the server itself, over
//! its own socket, and it is sent on only when it changes.
//!
//! The percentage is the one every other tool on the machine shows, which is the cube
//! root of the amplitude PipeWire stores - an amplitude of 0.614 reads as 85%, not 61%.
//! `wpctl get-volume` prints that cube root to two decimals, and the reference bar's
//! script multiplied the printed figure by 100 and truncated it. `percent_of` does the
//! same thing, intermediate rounding and float artefact included, so the two agree on
//! every value rather than on most of them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use calloop::channel::SyncSender;
use pipewire as pw;
use pw::spa::param::ParamType;
use pw::spa::pod::deserialize::PodDeserializer;
use pw::spa::pod::{Object, Pod, Value, ValueArray};
use pw::spa::utils::dict::DictRef;

use crate::model::Volume;
use crate::sources::{Event, thread};

/// Whether the PipeWire audio thread is connected and tracking browser output streams.
static BROWSER_AUDIO_READY: AtomicBool = AtomicBool::new(false);
/// Whether any browser `Stream/Output/Audio` node is currently in PipeWire `Running` state.
static BROWSER_AUDIO_RUNNING: AtomicBool = AtomicBool::new(false);

/// Reports whether a browser is currently producing live audio in PipeWire.
///
/// Returns `None` if PipeWire is not connected (fail-open), `Some(true)` when at least
/// one browser audio output stream is running, or `Some(false)` when browsers are silent
/// (e.g. muted YouTube hover previews on the home feed).
pub fn browser_audio_running() -> Option<bool> {
    if !BROWSER_AUDIO_READY.load(Ordering::Acquire) {
        return None;
    }
    Some(BROWSER_AUDIO_RUNNING.load(Ordering::Acquire))
}

fn is_browser_stream(props: &DictRef) -> bool {
    if props.get("media.class") != Some("Stream/Output/Audio") {
        return false;
    }
    for key in ["application.name", "application.process.binary", "node.name"] {
        if let Some(val) = props.get(key) {
            let lower = val.to_ascii_lowercase();
            if lower.contains("helium")
                || lower.contains("chromium")
                || lower.contains("chrome")
                || lower.contains("firefox")
                || lower.contains("brave")
                || lower.contains("vivaldi")
                || lower.contains("zen")
                || lower.contains("opera")
                || lower.contains("edge")
                || lower.contains("librewolf")
            {
                return true;
            }
        }
    }
    false
}

/// How long to wait before giving PipeWire another try.
const RETRY: Duration = Duration::from_secs(2);

/// Follow the default output sink for as long as the bar runs.
pub fn spawn(tx: SyncSender<Event>) {
    thread("audio", move || {
        // A connection that fails is not a bar without a volume: PipeWire may be starting,
        // restarting, or gone for a moment. Waiting and trying again is right until the
        // bar itself has gone, and that is what the send failing means.
        loop {
            if let Err(e) = run(&tx) {
                log::debug!("audio: {e:#}");
                // PipeWire being away is not the volume being zero: report nothing, so the
                // bar shows no volume instead of a number this thread made up.
                if tx.send(Event::Volume(None)).is_err() {
                    break;
                }
            }
            std::thread::sleep(RETRY);
        }
    });
}

/// The volume and mute an output is at, as PipeWire holds them.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Levels {
    /// The loudest channel's linear amplitude, which is what the percentage comes from.
    amplitude: f32,
    muted: bool,
}

/// One output PipeWire is listing.
struct Sink {
    name: String,
    levels: Option<Levels>,
    /// Kept because a proxy that is dropped stops delivering events, and the events are
    /// the only way this source hears about a volume change.
    #[allow(dead_code)]
    node: pw::node::Node,
}

/// Everything the callbacks share, and the last reading sent.
struct State {
    /// The node name the "default" metadata names, if it has said yet.
    default: Option<String>,
    by_id: HashMap<u32, Sink>,
    /// Active browser audio playback streams (`node_id -> is_running`), used to filter
    /// out muted hover-previews in YouTube/social feeds.
    browser_streams: HashMap<u32, bool>,
    /// The last reading sent, `Some(None)` meaning "there is no output to report".
    ///
    /// The outer `None` is "nothing has been sent yet": without it, an output that
    /// disappears before the first reading would be indistinguishable from one that was
    /// never reported.
    sent: Option<Option<(u32, bool)>>,
    tx: SyncSender<Event>,
    /// How the loop is stopped when nobody is listening any more.
    stop: pw::main_loop::MainLoopWeak,
}

impl State {
    fn sync_browser_audio(&self) {
        let running = self.browser_streams.values().any(|&r| r);
        let prev = BROWSER_AUDIO_RUNNING.swap(running, Ordering::AcqRel);
        if prev != running {
            crate::sources::media::wake();
        }
    }
    /// Work out the default output's reading and send it if it moved.
    fn publish(&mut self) {
        let reading = self
            .levels()
            .map(|levels| (percent_of(levels.amplitude), levels.muted));
        if self.sent == Some(reading) {
            return;
        }
        self.sent = Some(reading);
        // No output is not zero volume: reporting `None` lets the bar draw nothing rather
        // than leave the last sink's percentage there for the rest of the session.
        let volume = reading.map(|(percent, muted)| Volume { percent, muted });
        if self.tx.send(Event::Volume(volume)).is_err() {
            // There is nobody left to report to, so there is nothing to keep listening to.
            if let Some(main_loop) = self.stop.upgrade() {
                main_loop.quit();
            }
        }
    }

    /// The levels of the output the volume keys move.
    fn levels(&self) -> Option<Levels> {
        let chosen = self
            .default
            .as_ref()
            .and_then(|name| self.by_id.values().find(|sink| &sink.name == name))
            // With no default named yet, any output will do: the wrong sink's volume is
            // more use on a bar than none at all, and the default arrives a moment later.
            .or_else(|| self.by_id.values().next());
        chosen.and_then(|sink| sink.levels)
    }
}

/// A proxy with nowhere else to live, parked among the listeners so it lasts as long as
/// they do. Nothing ever writes to the metadata, so its proxy has no other home.
struct Kept<T>(T);

impl<T> pw::proxy::Listener for Kept<T> {}

/// The proxies and their listeners, kept alive for as long as the objects they stand for.
type Bound = Rc<RefCell<HashMap<u32, Vec<Box<dyn pw::proxy::Listener>>>>>;

fn run(tx: &SyncSender<Event>) -> anyhow::Result<()> {
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;

    // Nothing tells the loop that the server it is listening to has gone: an error on the
    // core is how a client learns that, and without one the thread would sit listening to
    // nothing for as long as the bar runs. Errors about other objects are not the
    // connection in trouble - a headset disconnecting destroys its node while an answer
    // of ours is still in flight - so only the core's own end the loop.
    let quit = {
        let main_loop = main_loop.downgrade();
        move |id: u32, _seq: i32, res: i32, message: &str| {
            if id != pw::core::PW_ID_CORE {
                log::debug!("audio: PipeWire reported {message} ({res}) about object {id}");
                return;
            }
            log::debug!("audio: PipeWire reported {message} ({res}); the connection is over");
            if let Some(main_loop) = main_loop.upgrade() {
                main_loop.quit();
            }
        }
    };
    let _core_listener = core.add_listener_local().error(quit).register();

    let state = Rc::new(RefCell::new(State {
        default: None,
        by_id: HashMap::new(),
        browser_streams: HashMap::new(),
        sent: None,
        tx: tx.clone(),
        stop: main_loop.downgrade(),
    }));
    let proxies: Bound = Rc::new(RefCell::new(HashMap::new()));
    BROWSER_AUDIO_RUNNING.store(false, Ordering::Release);
    BROWSER_AUDIO_READY.store(true, Ordering::Release);

    let registry_weak = registry.downgrade();
    let on_global = {
        let state = state.clone();
        let proxies = proxies.clone();
        move |global: &pw::registry::GlobalObject<&DictRef>| {
            let Some(registry) = registry_weak.upgrade() else {
                return;
            };
            match global.type_ {
                pw::types::ObjectType::Node => {
                    bind_sink(&registry, global, &state, &proxies);
                    bind_browser_stream(&registry, global, &state, &proxies);
                }
                pw::types::ObjectType::Metadata => bind_metadata(&registry, global, &state, &proxies),
                _ => {}
            }
        }
    };
    let on_remove = {
        let state = state.clone();
        let proxies = proxies.clone();
        move |id: u32| {
            proxies.borrow_mut().remove(&id);
            let mut state = state.borrow_mut();
            if state.by_id.remove(&id).is_some() {
                state.publish();
            }
            if state.browser_streams.remove(&id).is_some() {
                state.sync_browser_audio();
            }
        }
    };
    let _listener = registry
        .add_listener_local()
        .global(on_global)
        .global_remove(on_remove)
        .register();

    main_loop.run();
    BROWSER_AUDIO_READY.store(false, Ordering::Release);
    BROWSER_AUDIO_RUNNING.store(false, Ordering::Release);
    Ok(())
}

/// Follow a browser's `Stream/Output/Audio` node state so muted hover previews are ignored.
fn bind_browser_stream(
    registry: &pw::registry::RegistryRc,
    global: &pw::registry::GlobalObject<&DictRef>,
    state: &Rc<RefCell<State>>,
    proxies: &Bound,
) {
    let Some(props) = global.props else {
        return;
    };
    if !is_browser_stream(props) {
        return;
    }
    let Ok(node) = registry.bind::<pw::node::Node, _>(global) else {
        return;
    };
    let id = global.id;
    let listener = {
        let state = state.clone();
        node.add_listener_local()
            .info(move |info| {
                let running = matches!(info.state(), pw::node::NodeState::Running);
                let mut state = state.borrow_mut();
                let changed = state.browser_streams.insert(id, running) != Some(running);
                if changed {
                    state.sync_browser_audio();
                }
            })
            .register()
    };
    state.borrow_mut().browser_streams.insert(id, false);
    proxies
        .borrow_mut()
        .insert(id, vec![Box::new(Kept(node)), Box::new(listener)]);
}

/// Follow an output's volume, if this node is one.
fn bind_sink(
    registry: &pw::registry::RegistryRc,
    global: &pw::registry::GlobalObject<&DictRef>,
    state: &Rc<RefCell<State>>,
    proxies: &Bound,
) {
    let props = global.props;
    if props.and_then(|p| p.get("media.class")) != Some("Audio/Sink") {
        return;
    }
    let Some(name) = props.and_then(|p| p.get("node.name")) else {
        return;
    };
    let Ok(node) = registry.bind::<pw::node::Node, _>(global) else {
        return;
    };

    let id = global.id;
    let listener = {
        let state = state.clone();
        node.add_listener_local()
            .param(move |_seq, _type, _index, _next, param| {
                let Some(param) = param else { return };
                let Some(levels) = levels_of(param) else {
                    return;
                };
                let mut state = state.borrow_mut();
                if let Some(sink) = state.by_id.get_mut(&id) {
                    sink.levels = Some(levels);
                }
                state.publish();
            })
            .register()
    };
    // Asking to be told is not the same as being told once: the first values arrive
    // because the subscription itself replays them.
    node.subscribe_params(&[ParamType::Props]);

    state.borrow_mut().by_id.insert(
        id,
        Sink {
            name: name.to_string(),
            levels: None,
            node,
        },
    );
    proxies.borrow_mut().insert(id, vec![Box::new(listener)]);
}

/// Follow which output is the default one.
fn bind_metadata(
    registry: &pw::registry::RegistryRc,
    global: &pw::registry::GlobalObject<&DictRef>,
    state: &Rc<RefCell<State>>,
    proxies: &Bound,
) {
    // PipeWire keeps several metadata objects; the one that names the defaults is "default".
    if global.props.and_then(|p| p.get("metadata.name")) != Some("default") {
        return;
    }
    let Ok(metadata) = registry.bind::<pw::metadata::Metadata, _>(global) else {
        return;
    };

    let listener = {
        let state = state.clone();
        metadata
            .add_listener_local()
            .property(move |_subject, key, _type, value| {
                if key != Some("default.audio.sink") {
                    return 0;
                }
                // The value is JSON: {"name": "alsa_output.…"}.
                let name = value
                    .and_then(|v| serde_json::from_str::<serde_json::Value>(v).ok())
                    .and_then(|v| v.get("name")?.as_str().map(str::to_string));
                let mut state = state.borrow_mut();
                state.default = name;
                state.publish();
                0
            })
            .register()
    };

    // The proxy has to outlive this function or it stops delivering, and the listener has
    // to outlive the proxy, so both are kept.
    proxies
        .borrow_mut()
        .insert(global.id, vec![Box::new(Kept(metadata)), Box::new(listener)]);
}

/// The volume and mute a `Props` parameter carries, if it carries them.
fn levels_of(param: &Pod) -> Option<Levels> {
    let (_, value) = PodDeserializer::deserialize_any_from(param.as_bytes()).ok()?;
    let Value::Object(object) = value else {
        return None;
    };
    levels_in(&object)
}

/// The volume and mute inside a `Props` object.
fn levels_in(object: &Object) -> Option<Levels> {
    let mut amplitude = None;
    let mut muted = None;
    for property in &object.properties {
        match (property.key, &property.value) {
            (pw::spa::sys::SPA_PROP_channelVolumes, Value::ValueArray(ValueArray::Float(v))) => {
                // Every channel has its own volume and a person has one. The loudest is
                // what they would call the volume; the mean would report a muted right
                // channel as half.
                amplitude = v
                    .iter()
                    .copied()
                    .fold(None::<f32>, |max, v| Some(max.map_or(v, |m| m.max(v))));
            }
            (pw::spa::sys::SPA_PROP_mute, Value::Bool(m)) => muted = Some(*m),
            _ => {}
        }
    }
    Some(Levels {
        amplitude: amplitude?,
        muted: muted?,
    })
}

/// The percentage to show for this amplitude.
///
/// Faithful to the reference bar down to its arithmetic: PipeWire's amplitude is cube
/// rooted, printed to two decimals (which is what `wpctl get-volume` shows and what the
/// reference script then read back), multiplied by 100 and truncated. Two decimals is
/// enough that this agrees with `wpctl` on every value a person would set.
pub fn percent_of(amplitude: f32) -> u32 {
    let shown = (amplitude.max(0.0) as f64).cbrt();
    let printed: f64 = format!("{shown:.2}").parse().unwrap_or(shown);
    let scaled = printed * 100.0;
    if !(scaled > 0.0) {
        0
    } else if scaled >= 100.0 {
        100
    } else {
        // The reference printed this with `%d`, which truncates rather than rounds.
        scaled.trunc() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_volume_is_the_one_wpctl_reports() {
        // The amplitude PipeWire holds on this machine while `wpctl get-volume` prints
        // 0.85, and the value a sink at "40%" holds.
        assert_eq!(percent_of(0.614138), 85);
        assert_eq!(percent_of(0.063997), 40);
        assert_eq!(percent_of(1.0), 100);
        assert_eq!(percent_of(0.0), 0);
    }

    #[test]
    fn an_amplitude_outside_the_range_stays_inside_it() {
        assert_eq!(percent_of(-1.0), 0);
        assert_eq!(percent_of(8.0), 100);
    }

    #[test]
    fn the_truncation_the_reference_script_did_is_kept() {
        // 0.29 * 100 is 28.999999999999996, so the reference's `%d` printed 28 and so does
        // this. It is the reference's arithmetic, not a rounding rule worth inventing.
        assert_eq!(percent_of(0.29_f32.powi(3)), 28);
    }
}
