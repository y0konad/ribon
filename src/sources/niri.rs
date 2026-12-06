//! Workspaces and the focused monitor, read straight from niri's IPC socket.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use calloop::channel::SyncSender;
use serde_json::Value;

use crate::model::{Workspace, WsState};
use crate::sources::{Event, thread};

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
pub fn spawn(count: u32, tx: SyncSender<Event>) {
    thread("niri-ipc", move || {
        loop {
            if let Err(e) = follow(&tx, count) {
                log::debug!("niri IPC ended: {e:#}");
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

/// The YouTube tab title of a Helium window, asked of niri with a one-shot request.
///
/// Used by the media source to beat an advert's MPRIS title. Silent on any failure: no
/// niri, no windows or no YouTube tab all simply mean there is nothing to prefer.
pub fn youtube_tab_title() -> Option<String> {
    let path = std::env::var("NIRI_SOCKET").ok()?;
    let stream = UnixStream::connect(path).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut writer = stream.try_clone().ok()?;
    writer.write_all(b"{\"Action\":\"Windows\"}\n").ok()?;
    writer.flush().ok()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    let windows = value.get("Ok")?.get("Windows")?.as_array()?;
    let mut fallback = None;
    for window in windows {
        if window.get("app_id").and_then(Value::as_str) != Some("helium") {
            continue;
        }
        let Some(title) = window.get("title").and_then(Value::as_str) else {
            continue;
        };
        let Some(page) = crate::model::youtube_tab(title) else {
            continue;
        };
        if window.get("is_focused").and_then(Value::as_bool) == Some(true) {
            return Some(page.to_string());
        }
        fallback = fallback.or_else(|| Some(page.to_string()));
    }
    fallback
}

fn follow(tx: &SyncSender<Event>, count: u32) -> anyhow::Result<()> {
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
    let mut last = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            anyhow::bail!("niri closed the event stream");
        }
        let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if state.apply(&event) {
            let view = state.view(count);
            if view != last {
                last = view.clone();
                let _ = tx.send(Event::Workspaces(view));
            }
        }
    }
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
}
