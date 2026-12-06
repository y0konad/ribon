# Ribon — research notes and architecture decisions

Step 0 of the brief. Everything here was checked against the actual machine, the
actual crate sources in `~/.cargo/registry`, the live compositor, and
`~/Projects/dbar` (Apache-2.0) as a working reference. Anything not verified is
marked *(unverified)*.

Environment verified on this host: Arch Linux, `rustc 1.100.1`, `niri 26.04`,
`NIRI_SOCKET=/run/user/1000/niri.wayland-1.950.sock`, Wayland session, outputs
`eDP-1` 1920x1080@144 and `HDMI-A-1` 3440x1440, scale 1. Fonts verified present:
`Terminess Nerd Font Mono`, `Noto Sans CJK JP`. Tools: `grim`, `slurp`, `jq`.

## 1. Wayland / layer-shell (smithay-client-toolkit 0.21.1)

Read from the crate's own `examples/simple_layer.rs` (master) and dbar's
`src/app.rs`. The 0.21 flow:

```rust
let conn = Connection::connect_to_env()?;
let (globals, mut event_queue) = registry_queue_init::<App>(&conn)?;
let qh = event_queue.handle();
let compositor = CompositorState::bind(&globals, &qh)?;
let layer_shell = LayerShell::bind(&globals, &qh)?;
let shm = Shm::bind(&globals, &qh)?;
let surface = compositor.create_surface(&qh);
let layer = layer_shell.create_layer_surface(
    &qh, surface, Layer::Top, Some("ribon"), Some(&output));
layer.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
layer.set_keyboard_interactivity(KeyboardInteractivity::None);
layer.set_exclusive_zone(height + top_margin);
layer.set_size(0, height);          // 0 width => compositor stretches
layer.commit();                     // no buffer yet: ask to be configured
```

Key facts:

- Configure arrives via `LayerShellHandler::configure(..., LayerSurfaceConfigure, serial)`.
  0.21 **acks internally** — no `ack_configure` call exists in dbar's repo. On the
  first configure we draw.
- Per-output: `OutputState::new(globals, qh)`; `create_layer_surface` takes an
  `Option<&wl_output::WlOutput>`, so one surface per output gives the bar on every
  monitor. `OutputHandler::new_output` fires for hotplug.
- Buffer: `SlotPool::create_buffer(w, h, stride, format) -> (Buffer, &mut [u8])`.
  Then `surface.set_buffer_scale(scale)`, `surface.damage_buffer(0,0,w,h)`,
  `surface.frame(qh, FrameCallbackData(surface.clone()))`, `buffer.attach_to(surface)`,
  `layer.commit()`.
- Throttling: `CompositorHandler::frame()` is the gate — keep `frame_pending`,
  set `dirty`, and draw only when a frame callback arrives and `dirty` is set.
- Pixel format: prefer `wl_shm::Format::Abgr8888`. That is the wlr/DRM name for
  `0xAABBGGRR`, i.e. **bytes R,G,B,A** in memory on little-endian, which is exactly
  tiny-skia's premultiplied native layout. Fall back to `Argb8888` and swap R/B.

## 2. CPU rendering (tiny-skia 0.11.4)

- Wrap the shm slice: `PixmapMut::from_bytes(canvas: &mut [u8], w: u32, h: u32)`.
  `Pixmap::from_vec` is **not** used anywhere in dbar; `from_bytes` is the entry.
- Fill a rect / island: `PathBuilder` -> `Rect::from_xywh` (straight corners, our
  case) or `move_to/line_to/close` -> `Pixmap::fill_path(&path, &Paint, FillRule::Winding, Transform, Option<&Mask>)`.
  `paint.set_color(Color::from_rgba8(...)); paint.anti_alias = true`.
- Alpha: shm buffer holds **premultiplied** RGBA, so translucent island fills must be
  premultiplied. tiny-skia premultiplies for us via `fill_path` on a transparent
  pixmap, so an island drawn as `#000000cc` is fine.
- Images/emoji: `PixmapRef::from_bytes(&pixels, w, h)` + `pixmap.draw_pixmap(...)`.

## 3. Text (cosmic-text 0.19.0)

Verified against the crate source at
`~/.cargo/registry/src/.../cosmic-text-0.19.0/src/{buffer,attrs,render,swash}.rs`.

- Shaping: `FontSystem::new()`, `Buffer::new(&mut fonts, Metrics::new(px, line_h))`,
  `buffer.set_size(None, None)`, `buffer.set_text(text, &attrs, Shaping::Advanced, None)`,
  `buffer.shape_until_scroll(&mut fonts, false)`.
- **Letter spacing / tracking is native**: `Attrs::new().letter_spacing(f32)`
  (`attrs.rs:371`, `LetterSpacing` at `:197`). Confirmed the +1 px verification
  tracking can use the real API, no per-glyph hacking.
- Font fallback: `Attrs::new().family(Family::Name("Terminess Nerd Font Mono"))`.
  CJK comes from cosmic-text's own fallback, but we make it deterministic:
  set the generic Sans family to a real family
  (`fonts.db_mut().set_sans_serif_family(name)`) and keep `Noto Sans CJK JP` in the
  db. dbar additionally prunes faces to a small keep-set to bound memory
  (`text.rs:355`); we adopt that idea so a bar that shows one Japanese title does
  not map every CJK face.
- Pixel extraction: `buffer.draw(&mut fonts, &mut swash, color, |x, y, w, h, c| ...)`
  calls back **per pixel** (w=h=1; it goes through `LegacyRenderer::glyph` ->
  `with_pixels`, `render.rs:140-155`). For an outline glyph `c` is the requested
  colour with the glyph **coverage in alpha**; for a colour glyph (emoji) `c` is the
  glyph's own RGBA. Colours are **straight**, not premultiplied, so blending is
  `dst = src*a + dst*(1-a)` with `src` premultiplied first (dbar's `over`).
- `SwashCache` is unbounded: reset it (`SwashCache::new()`) once
  `image_cache.len()` passes a cap (dbar uses 2048) or a long session leaks glyphs.

Ribon decision: shape **one buffer per coloured segment** (label vs value vs each
workspace digit), because the design needs different colours on the same line.
Positions come from `layout_runs()[0].line_w` measured per segment; the whole bar is
measured with the same font system so digits line up.

## 4. Compositor IPC (niri 26.04)

Verified live: `niri msg -j workspaces|windows|outputs` and `niri msg event-stream`.

- Connect to `$NIRI_SOCKET` (a `UnixStream`) directly — **no subprocess**.
- Request is one line of JSON + `\n`; reply is one line, `{"Ok": ...}` or
  `{"Err": "..."}`. The event stream is `{"Action":"EventStream"}` and then one
  JSON object per line, keys PascalCase:
  `WorkspacesChanged`, `WindowsChanged`, `WindowOpenedOrChanged`, `WindowClosed`,
  `WorkspaceActivated`, `WorkspaceActiveWindowChanged`, `WorkspaceUrgencyChanged`,
  `WindowFocusChanged`, `KeyboardLayoutsChanged`, ...
- Workspace fields (live): `id, idx, name, output, is_urgent, is_active, is_focused,
  active_window_id`.
- Window fields (live): `id, title, app_id, pid, workspace_id, is_focused, ...`.
  Focused monitor = output of the workspace with `is_focused: true`.
- Clicking a workspace: separate one-shot connection, request
  `{"Action":{"FocusWorkspace":{"reference":{"Id":<u64>}}}}`.

## 5. Audio / volume (pipewire 0.10.1)

Read from dbar `src/collect/audio.rs`. The crate drives a `MainLoopRc` +
`ContextRc` + `core.connect_rc` + `get_registry_rc`, then binds:

- Node with `media.class == "Audio/Sink"` -> volume/mute from `Param::Props`
  (`SPA_PROP_channelVolumes` float array, `SPA_PROP_mute` bool), subscribing
  `node.subscribe_params(&[ParamType::Props])`.
- Device `Audio/Device` -> default route/port, `Param::Route`.
- Metadata whose `metadata.name == "default"` -> `default.audio.sink` (a JSON
  string `{"name": "..."}`) tells which sink is default.
- Volume percent is the cubic (perceptual) mapping: `pct = cbrt(amp)*100`.
- Everything arrives from PipeWire's own thread via events; no polling, no `wpctl`.

Risk noted in the brief: `pipewire-sys` bindgen can fail on `stdbool.h`; the known
workaround is `BINDGEN_EXTRA_CLANG_ARGS="-I$(gcc -print-file-name=include)"`.
To be checked at first build.

## 6. D-Bus (MPRIS, mako count, tray)

- MPRIS: name prefix `org.mpris.MediaPlayer2.`, object `/org/mpris/MediaPlayer2`,
  interface `org.mpris.MediaPlayer2.Player`. Read `PlaybackStatus` and `Metadata`
  (`xesam:title`, `xesam:artist`). Watch `PropertiesChanged` and
  `NameOwnerChanged(arg0namespace=...)` — event-driven, no polling.
  Live check: `org.mpris.MediaPlayer2.chromium.instance1275` is owned by **helium**,
  which is why ads leak into the title.
- mako: owns `org.freedesktop.Notifications`, process `mako`. The bar is **not** the
  notification daemon; to count visible notifications we ask mako over its own
  control interface (mako's `fr.emersion.Mako` / `makoctl list`) rather than claiming
  the name. Exact method shape to confirm against the running mako during M4.
- Tray: the StatusNotifierItem spec (`org.kde.StatusNotifierWatcher`,
  `org.kde.StatusNotifierItem`). Optional (`TRAY n`), implemented last.

D-Bus client decision: **do not pull a D-Bus crate.** `zbus` drags in an async
runtime; `dbus` binds libdbus. dbar proves a ~1.5k-line synchronous client over the
session `UnixStream` is enough for a bar (connect, call, subscribe, read variants).
Ribon vendors dbar's client (`src/dbus.rs`, Apache-2.0) with attribution in `NOTICE`,
and writes its own MPRIS / notification / tray layers on top. This is the one file
reused rather than re-derived, and it is infrastructure, not behaviour.

## 7. Configuration (toml + serde, hot reload)

- Default path `~/.config/ribon/config.toml` (`$XDG_CONFIG_HOME` honoured).
- `themes/default.toml` ships the exact white-on-black theme from the brief; the
  built-in default the binary carries is identical, so a config that is deleted still
  yields the brief's design.
- Hot reload: watch the config's parent directory with `inotify`
  (`libc::inotify_init1` + `IN_CLOSE_WRITE|IN_MOVED_TO`), no inotify crate. Re-read,
  re-parse and rebuild the frame; a parse error keeps the last good config and logs.

## Architecture decisions

- **D1 — From scratch, not a fork.** Ribon has its own app/render/layout/config
  model. Only the D-Bus wire client is vendored from dbar (Apache-2.0, credited).
- **D2 — Event-driven, one shared timer.** No polling loop, no animation tick.
  Wayland events, compositor IPC, PipeWire, D-Bus signals and inotify each wake the
  loop only when something changed. Redraw is throttled by the Wayland frame
  callback; `dirty` gates the paint. A one-shot ~35 ms timer exists **only** while a
  drum animation is running and drops itself when the last letter lands.
- **D3 — One process, no child processes.** Every reading comes from a socket, a
  sysfs/proc file, D-Bus or PipeWire. No `playerctl`, `wpctl`, `nmcli`, `niri msg`,
  no timer scripts. (Target: 1 process.)
- **D4 — CPU rendering with tiny-skia into `wl_shm`.** No GPU, no EGL. Text is
  cosmic-text coverage blended straight into the shm bytes.
- **D5 — Islands are a small, explicit layout model.** A group is an island (or a
  bare run) holding modules left to right with internal padding; three anchors
  (left/center/right) are laid out on the bar with a gap; center is clamped so it
  never overlaps its neighbours.
- **D6 — Bounded caches.** Shaped buffers, measured widths and rasterised glyphs are
  cached and bounded (generations + a glyph cap), so memory stays flat over a session.
- **D7 — Pure logic is testable.** Formatting, truncation, anti-ad resolution and the
  drum frames are pure functions with unit tests; the socket/sysfs readers are thin.

## Performance target

dbar 8.3 MB / 0.20% / 1 proc; Waybar 32.5 MB / 0.63% / 1; Yambar + scripts
25.2 MB / 7.33% / 9. Ribon must land at **<= 10 MB PSS, <= 0.3% CPU idle, 1 process**.
Measured by summing PSS and CPU of the process and its children over 30 s after a
10 s warm-up (`/proc/<pid>/smaps_rollup`, `/proc/<pid>/stat`).
