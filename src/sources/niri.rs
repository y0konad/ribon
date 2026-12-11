//! Workspaces and the focused monitor, read straight from niri's IPC socket.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use std::time::Duration;

use calloop::channel::SyncSender;
use serde_json::Value;

use crate::model::{Workspace, WsState};
use crate::sources::{Event, thread};

static STREAM_LIVE: AtomicBool = AtomicBool::new(false);
static FOCUSED_YT_TAB: Mutex<Option<String>> = Mutex::new(None);

#[derive(Clone, Debug)]
struct WindowInfo {
    app_id: String,
    title: String,
}

#[derive(Clone, Debug, Default)]
struct WindowTracker {
    windows: HashMap<i64, WindowInfo>,
    focused_id: Option<i64>,
}

impl WindowTracker {
    fn apply(&mut self, event: &Value) -> bool {
        let Some((key, body)) = event.as_object().and_then(|o| o.iter().next()) else {
            return false;
        };
        match key.as_str() {
            "WindowsChanged" => {
                self.windows.clear();
                self.focused_id = None;
                if let Some(list) = body.get("windows").and_then(Value::as_array) {
                    for w in list {
                        self.upsert(w);
                    }
                }
                true
            }
            "WindowOpenedOrChanged" => {
                if let Some(w) = body.get("window") {
                    self.upsert(w);
                    return true;
                }
                false
            }
            "WindowClosed" => {
                if let Some(id) = body.get("id").and_then(Value::as_i64) {
                    self.windows.remove(&id);
                    if self.focused_id == Some(id) {
                        self.focused_id = None;
                    }
                    return true;
                }
                false
            }
            "WindowFocusChanged" => {
                self.focused_id = body.get("id").and_then(Value::as_i64);
                true
            }
            _ => false,
        }
    }

    fn upsert(&mut self, w: &Value) {
        let Some(id) = w.get("id").and_then(Value::as_i64) else {
            return;
        };
        let app_id = w
            .get("app_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let title = w
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if w.get("is_focused").and_then(Value::as_bool) == Some(true) {
            self.focused_id = Some(id);
        } else if self.focused_id == Some(id)
            && w.get("is_focused").and_then(Value::as_bool) == Some(false)
        {
            self.focused_id = None;
        }
        self.windows.insert(id, WindowInfo { app_id, title });
    }

    fn focused_youtube_tab(&self) -> Option<String> {
        let id = self.focused_id?;
        let win = self.windows.get(&id)?;
        if win.app_id != "helium" {
            return None;
        }
        crate::model::youtube_tab(&win.title).map(str::to_string)
    }
}

fn set_focused_youtube_tab(next: Option<String>) {
    let mut guard = FOCUSED_YT_TAB.lock().unwrap_or_else(|e| e.into_inner());
    if *guard != next {
        *guard = next;
        drop(guard);
        crate::sources::media::wake();
    }
}

/// One workspace, as the event stream describes it.
#[derive(Clone, Debug)]
struct Row {
    id: i64,
    idx: u32,
    output: Option<String>,
    is_active: bool,
    is_focused: bool,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    workspaces: Vec<Row>,
}

impl State {
    /// Apply one event. Returns whether the visible workspace strip may have changed.
    pub fn apply(&mut self, event: &Value) -> bool {
        let Some((key, body)) = event.as_object().and_then(|o| o.iter().next()) else {
            return false;
        };
        match key.as_str() {
            "WorkspacesChanged" => {
                self.workspaces = body
                    .get("workspaces")
                    .and_then(Value::as_array)
                    .map(|list| list.iter().filter_map(row_of).collect())
                    .unwrap_or_default();
                true
            }
            "WorkspaceActivated" => {
                let id = body.get("id").and_then(Value::as_i64);
                let focused = body.get("focused").and_then(Value::as_bool).unwrap_or(false);
                let Some(id) = id else { return false };
                let output = self
                    .workspaces
                    .iter()
                    .find(|w| w.id == id)
                    .and_then(|w| w.output.clone());
                for w in &mut self.workspaces {
                    if w.output == output {
                        w.is_active = w.id == id;
                    }
                    if focused {
                        w.is_focused = w.id == id;
                    }
                }
                true
            }
            "WorkspaceUrgencyChanged" | "WorkspaceActiveWindowChanged" => false,
            _ => false,
        }
    }

    /// The 1..=count strip for the focused output, or for the first output found.
    pub fn view(&self, count: u32) -> Vec<Workspace> {
        let output = self
            .workspaces
            .iter()
            .find(|w| w.is_focused)
            .or_else(|| self.workspaces.iter().find(|w| w.is_active))
            .or_else(|| self.workspaces.first())
            .and_then(|w| w.output.clone());
        (1..=count)
            .map(|idx| {
                let here = self
                    .workspaces
                    .iter()
                    .find(|w| w.idx == idx && w.output == output);
                let state = match here {
                    Some(w) if w.is_active => WsState::Active,
                    Some(_) => WsState::Occupied,
                    None => WsState::Empty,
                };
                Workspace { idx, state }
            })
            .collect()
    }
}

fn row_of(value: &Value) -> Option<Row> {
    let id = value.get("id")?.as_i64()?;
    let idx = value.get("idx")?.as_u64()? as u32;
    Some(Row {
        id,
        idx,
        output: value
            .get("output")
            .and_then(Value::as_str)
            .map(str::to_string),
        is_active: value
            .get("is_active")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        is_focused: value
            .get("is_focused")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// How many workspace digits the config draws, which is what `view` reports.
pub fn count_from(config: &crate::config::Config) -> u32 {
    config
        .groups
        .iter()
        .flat_map(|g| &g.modules)
        .find(|m| m.kind == crate::config::ModuleKind::Workspaces)
        .and_then(|m| m.count)
        .unwrap_or(5)
}

/// Follow niri's event stream, reconnecting forever.
///
/// `counts` is read on every event rather than captured: the config can be reloaded while
/// this thread is running, and the strip is drawn again on the next workspace event.
pub fn spawn(counts: Arc<AtomicU32>, tx: SyncSender<Event>) {
    thread("niri-ipc", move || {
        loop {
            if let Err(e) = follow(&tx, &counts) {
                log::debug!("niri IPC ended: {e:#}");
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

/// The YouTube tab title of the currently focused Helium window.
///
/// Uses the live niri event stream cache when available (zero extra sockets) and falls
/// back to a one-shot IPC query if the workspaces source is disabled. Only a genuinely
/// focused Helium window counts: an unfocused background window never overrides what is
/// playing in another window or player.
pub fn youtube_tab_title() -> Option<String> {
    if STREAM_LIVE.load(Ordering::Acquire) {
        return FOCUSED_YT_TAB
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
    }
    query_focused_youtube_tab()
}

fn query_focused_youtube_tab() -> Option<String> {
    let path = std::env::var("NIRI_SOCKET").ok()?;
    let stream = UnixStream::connect(path).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut writer = stream.try_clone().ok()?;
    // niri's socket takes the request enum, whose unit variants are bare strings. The
    // `{"Action": ...}` shape is the `niri msg` CLI's, and the socket answers it with
    // `{"Err":"error parsing request"}` - verified against the live compositor.
    writer.write_all(b"\"Windows\"\n").ok()?;
    writer.flush().ok()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    let windows = value.get("Ok")?.get("Windows")?.as_array()?;
    for window in windows {
        if window.get("is_focused").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        if window.get("app_id").and_then(Value::as_str) != Some("helium") {
            return None;
        }
        let title = window.get("title").and_then(Value::as_str)?;
        return crate::model::youtube_tab(title).map(str::to_string);
    }
    None
}

fn follow(tx: &SyncSender<Event>, counts: &AtomicU32) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let path = std::env::var("NIRI_SOCKET")
        .context("NIRI_SOCKET is not set; is this a niri session?")?;
    let stream = UnixStream::connect(&path)
        .with_context(|| format!("connecting to {path}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut writer = stream.try_clone()?;
    writer.write_all(b"\"EventStream\"\n")?;
    writer.flush()?;
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    reader
        .read_line(&mut first)
        .context("reading the first reply")?;
    if let Ok(value) = serde_json::from_str::<Value>(first.trim())
        && let Some(err) = value.get("Err")
    {
        anyhow::bail!("niri refused the event stream: {err}");
    }
    // The stream is long lived: no more read timeouts, or a quiet desktop would look
    // like a dead socket.
    reader
        .get_ref()
        .set_read_timeout(None)?;
    let mut state = State::default();
    let mut windows = WindowTracker::default();
    let mut last = Vec::new();
    let mut line = String::new();
    STREAM_LIVE.store(true, Ordering::Release);
    let res = (|| -> anyhow::Result<()> {
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                anyhow::bail!("niri closed the event stream");
            }
            let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if windows.apply(&event) {
                set_focused_youtube_tab(windows.focused_youtube_tab());
            }
            if state.apply(&event) {
                let view = state.view(counts.load(Ordering::Relaxed));
                if view != last {
                    last = view.clone();
                    let _ = tx.send(Event::Workspaces(view));
                }
            }
        }
    })();
    STREAM_LIVE.store(false, Ordering::Release);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn the_initial_state_places_one_active_workspace_per_output() {
        // The real shape niri sends on connect (trimmed to the fields that matter).
        let mut state = State::default();
        state.apply(&event(
            r#"{"WorkspacesChanged":{"workspaces":[
                {"id":3,"idx":2,"output":"HDMI-A-1","is_active":false,"is_focused":false},
                {"id":1,"idx":1,"output":"eDP-1","is_active":true,"is_focused":false},
                {"id":4,"idx":2,"output":"eDP-1","is_active":false,"is_focused":false},
                {"id":2,"idx":1,"output":"HDMI-A-1","is_active":true,"is_focused":true}]}}"#,
        ));
        let view = state.view(5);
        // Focused output is HDMI-A-1: idx 1 active, idx 2 exists but is not active.
        assert_eq!(view[0], Workspace { idx: 1, state: WsState::Active });
        assert_eq!(view[1], Workspace { idx: 2, state: WsState::Occupied });
        for w in &view[2..] {
            assert_eq!(w.state, WsState::Empty);
        }
    }

    #[test]
    fn activating_a_workspace_moves_the_active_mark_within_its_output() {
        let mut state = State::default();
        state.apply(&event(
            r#"{"WorkspacesChanged":{"workspaces":[
                {"id":1,"idx":1,"output":"eDP-1","is_active":true,"is_focused":true},
                {"id":4,"idx":2,"output":"eDP-1","is_active":false,"is_focused":false}]}}"#,
        ));
        state.apply(&event(r#"{"WorkspaceActivated":{"id":4,"focused":true}}"#));
        let view = state.view(5);
        assert_eq!(view[0].state, WsState::Occupied);
        assert_eq!(view[1].state, WsState::Active);
    }

    #[test]
    fn a_workspace_on_another_output_is_not_shown() {
        let mut state = State::default();
        state.apply(&event(
            r#"{"WorkspacesChanged":{"workspaces":[
                {"id":1,"idx":1,"output":"eDP-1","is_active":false,"is_focused":false},
                {"id":2,"idx":3,"output":"HDMI-A-1","is_active":true,"is_focused":true}]}}"#,
        ));
        let view = state.view(5);
        assert_eq!(view[0].state, WsState::Empty);
        assert_eq!(view[2].state, WsState::Active);
    }

    #[test]
    fn only_a_focused_helium_youtube_window_reports_a_tab() {
        let mut tracker = WindowTracker::default();
        tracker.apply(&event(
            r#"{"WindowsChanged":{"windows":[
                {"id":1,"app_id":"helium","title":"(12) Old Video - YouTube - Helium","is_focused":false},
                {"id":2,"app_id":"phantty","title":"terminal","is_focused":true}]}}"#,
        ));
        // Unfocused Helium window must NOT override what is playing elsewhere.
        assert_eq!(tracker.focused_youtube_tab(), None);

        // Focusing Helium switches to its YouTube title.
        tracker.apply(&event(r#"{"WindowFocusChanged":{"id":1}}"#));
        assert_eq!(tracker.focused_youtube_tab().as_deref(), Some("Old Video"));

        // Navigating to a new video updates immediately.
        tracker.apply(&event(
            r#"{"WindowOpenedOrChanged":{"window":{"id":1,"app_id":"helium","title":"New Video - YouTube - Helium","is_focused":true}}}"#,
        ));
        assert_eq!(tracker.focused_youtube_tab().as_deref(), Some("New Video"));
    }
}
