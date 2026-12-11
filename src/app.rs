//! The Wayland side: one layer-shell surface per output, and a paint gated by the
//! compositor's frame callback.

use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{Capability, SeatHandler, SeatState, pointer::PointerHandler},
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use wayland_client::{
    Connection, QueueHandle,
    globals::GlobalList,
    protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};

use crate::config::Config;
use crate::drum::{self, Params};
use crate::layout;
use crate::model::{Model, Music};
use crate::render;
use crate::text::TextRenderer;

/// How long a bar waits for its frame callback before painting anyway.
///
/// The compositor normally answers in a frame or two. A callback that never arrives is a
/// bar that never repaints again, so the wait is bounded.
const FRAME_STALL: Duration = Duration::from_secs(2);

/// One output's bar.
pub struct Bar {
    pub output: wl_output::WlOutput,
    pub name: Option<String>,
    pub surface: LayerSurface,
    pub pool: SlotPool,
    pub width: u32,
    pub height: u32,
    pub scale: i32,
    /// The pixel format this bar's shm pool has already produced buffers in.
    ///
    /// A pool hands out buffers in whatever format the call names, so a pool that has
    /// already been used for one byte order and is then asked for another leaves a single
    /// surface mixing two of them - the state that left the bar frozen on its first frame.
    /// `draw` replaces the pool instead of reusing it.
    pub format: wl_shm::Format,
    pub configured: bool,
    pub frame_pending: bool,
    /// When the frame callback still owed to this bar was asked for.
    frame_sent: Option<Instant>,
    /// Something changed since this bar was last painted.
    ///
    /// Per bar rather than one flag for all of them: with two monitors, one bar is always
    /// waiting for its frame callback while the other is ready, so a single flag could
    /// never be cleared and the bar repainted on every frame the compositor offered.
    pub needs_draw: bool,
}

/// The drum effect while it is running.
struct Drum {
    target: String,
    started: Instant,
}

/// Pure outcome of a center-island state transition (music change, hold expiry, or clock tick).
#[derive(Debug, Default, PartialEq, Eq)]
struct CenterOutcome {
    dirty: bool,
    spin_to: Option<String>,
}

/// Manages track-transition hold and drum triggers for the center island without Wayland state.
#[derive(Debug, Default)]
struct CenterController {
    /// Keeps the last track visible briefly when MPRIS drops between songs so the bar
    /// never flashes an idle quote or placeholder text mid-transition.
    hold_until: Option<Instant>,
}

impl CenterController {
    fn hold_secs(config: &Config) -> u64 {
        config
            .groups
            .iter()
            .flat_map(|g| &g.modules)
            .find(|m| m.kind == crate::config::ModuleKind::Music)
            .and_then(|m| m.hold_secs)
            .unwrap_or(6)
    }

    fn apply_music(
        &mut self,
        config: &Config,
        model: &mut Model,
        incoming: Option<Music>,
        now: Instant,
    ) -> CenterOutcome {
        let prev_text = layout::center_text(config, model);
        match incoming {
            Some(music) => {
                self.hold_until = None;
                let changed = model.music.as_ref() != Some(&music);
                model.music = Some(music);
                let next_text = layout::center_text(config, model);
                // Pausing/resuming the same song keeps the same text -> no drum spin.
                // Starting music from an idle quote, or changing to a new song -> drum spins.
                let spin_to = if prev_text != next_text {
                    next_text
                } else {
                    None
                };
                CenterOutcome {
                    dirty: changed || spin_to.is_some(),
                    spin_to,
                }
            }
            None => {
                if model.music.is_none() {
                    return CenterOutcome::default();
                }
                let hold = Self::hold_secs(config);
                if hold == 0 {
                    self.hold_until = None;
                    model.music = None;
                    let next_text = layout::center_text(config, model);
                    let spin_to = if prev_text != next_text {
                        next_text
                    } else {
                        None
                    };
                    CenterOutcome {
                        dirty: true,
                        spin_to,
                    }
                } else {
                    // Keep the previous track displayed silently while waiting for the next track.
                    // Do not extend an already-armed hold if redundant `None` signals arrive.
                    if self.hold_until.is_none() {
                        self.hold_until = Some(now + Duration::from_secs(hold));
                    }
                    CenterOutcome::default()
                }
            }
        }
    }

    fn on_hold_tick(
        &mut self,
        config: &Config,
        model: &mut Model,
        now: Instant,
    ) -> (Option<Duration>, CenterOutcome) {
        let Some(until) = self.hold_until else {
            return (None, CenterOutcome::default());
        };
        if now < until {
            return (
                Some(until.saturating_duration_since(now)),
                CenterOutcome::default(),
            );
        }
        self.hold_until = None;
        if model.music.is_some() {
            let prev_text = layout::center_text(config, model);
            model.music = None;
            let next_text = layout::center_text(config, model);
            let spin_to = if prev_text != next_text {
                next_text
            } else {
                None
            };
            return (
                None,
                CenterOutcome {
                    dirty: true,
                    spin_to,
                },
            );
        }
        (None, CenterOutcome::default())
    }

    fn apply_clock(&mut self, config: &Config, model: &mut Model, now_secs: i64) -> CenterOutcome {
        if model.now == now_secs {
            return CenterOutcome::default();
        }
        let prev_idle = if model.music.is_none() {
            layout::center_text(config, model)
        } else {
            None
        };
        model.now = now_secs;
        let spin_to = if model.music.is_none() {
            let next_idle = layout::center_text(config, model);
            if prev_idle != next_idle {
                next_idle
            } else {
                None
            }
        } else {
            None
        };
        CenterOutcome {
            dirty: true,
            spin_to,
        }
    }
}

pub struct App {
    pub registry: RegistryState,
    pub outputs: OutputState,
    pub seats: SeatState,
    pub compositor: CompositorState,
    pub layer_shell: LayerShell,
    pub shm: Shm,
    pub format: wl_shm::Format,
    /// Whether the chosen format has been said out loud in the log yet.
    pub format_announced: bool,
    pub text: TextRenderer,
    pub config: Config,
    pub model: Model,
    pub bars: Vec<Bar>,
    pub dirty: bool,
    drum: Option<Drum>,
    drum_timer_active: bool,
    center: CenterController,
    music_hold_timer_active: bool,
}

impl App {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<App>, config: Config) -> Result<App> {
        let compositor = CompositorState::bind(globals, qh)
            .context("wl_compositor is not available")?;
        let layer_shell =
            LayerShell::bind(globals, qh).context("wlr-layer-shell is not available")?;
        let shm = Shm::bind(globals, qh).context("wl_shm is not available")?;
        let text = TextRenderer::new(
            &config.bar.font,
            config.bar.font_size,
            &config.bar.fallback,
            config.bar.fallback_size,
            config.bar.tracking,
        );
        let mut model = Model::default();
        model.user = whoami();
        model.host = hostname();
        model.now = now_secs();
        Ok(App {
            registry: RegistryState::new(globals),
            outputs: OutputState::new(globals, qh),
            seats: SeatState::new(globals, qh),
            compositor,
            layer_shell,
            shm,
            format: wl_shm::Format::Argb8888,
            format_announced: false,
            text,
            config,
            model,
            bars: Vec::new(),
            dirty: true,
            drum: None,
            drum_timer_active: false,
            center: CenterController::default(),
            music_hold_timer_active: false,
        })
    }

    /// The cheapest pixel format the compositor offers that matches tiny-skia's bytes.
    ///
    /// Called before every paint on purpose: the shm formats arrive with the registry, and
    /// the first `configure` can arrive before that and paint. Choosing late left the first
    /// frames in the platform's default ARGB order and the rest in ABGR, and niri stopped
    /// presenting the surface at that point - a bar that never updates again.
    pub fn choose_pixel_format(&mut self) {
        if self.shm.formats().is_empty() {
            // The registry has not listed the formats yet; the default stands.
            return;
        }
        let picked = pick_format(self.shm.formats());
        if picked != self.format {
            self.format = picked;
            self.format_announced = false;
        }
        if !self.format_announced {
            self.format_announced = true;
            log::info!("drawing in {picked:?}");
            if picked != wl_shm::Format::Abgr8888 {
                log::warn!(
                    "this compositor offers no Abgr8888, so the bar draws in the default \
                     byte order: red and blue will be swapped"
                );
            }
        }
    }

    /// Create a bar for every output that has a name, and drop those that went away.
    pub fn sync_outputs(&mut self, qh: &QueueHandle<App>) {
        let allowed = self.config.bar.outputs.clone();
        let outputs: Vec<wl_output::WlOutput> = self.outputs.outputs().collect();
        for output in outputs {
            let Some(info) = self.outputs.info(&output) else {
                continue;
            };
            let name = info.name.clone();
            if let Some(bar) = self.bars.iter_mut().find(|bar| bar.output == output) {
                bar.name = name;
                // A monitor moved to another scale is the same bar with a different buffer:
                // the next paint multiplies by the new scale, so it stops being stretched.
                let scale = info.scale_factor.max(1);
                if bar.scale != scale {
                    bar.scale = scale;
                    bar.needs_draw = true;
                }
                continue;
            }
            let show = allowed.is_empty()
                || name
                    .as_deref()
                    .is_some_and(|n| allowed.iter().any(|w| w == n));
            if !show {
                continue;
            }
            match self.create_bar(
                qh,
                &output,
                name.clone(),
                info.logical_size,
                info.scale_factor,
            ) {
                Ok(bar) => {
                    let label = bar.name.clone();
                    self.bars.push(bar);
                    log::info!("bar on {}", label.as_deref().unwrap_or("an unnamed output"));
                }
                Err(e) => log::error!("could not put a bar on {name:?}: {e:#}"),
            }
        }
    }

    fn create_bar(
        &mut self,
        qh: &QueueHandle<App>,
        output: &wl_output::WlOutput,
        name: Option<String>,
        logical: Option<(i32, i32)>,
        scale: i32,
    ) -> Result<Bar> {
        let height = (self.config.bar.height.max(1.0)) as u32;
        let top_margin = self.config.bar.top_margin.max(0.0) as i32;
        let scale = scale.max(1);
        let surface = self.compositor.create_surface(qh);
        let layer = self.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Top,
            Some("ribon"),
            Some(output),
        );
        layer.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        // The surface sits `top_margin` below the top edge, not the island inside it: a
        // surface that draws the offset itself has nowhere to put the bottom of the
        // island, and the compositor clips it.
        layer.set_margin(top_margin, 0, 0, 0);
        layer.set_exclusive_zone(height as i32 + top_margin);
        layer.set_size(0, height);
        layer.commit();
        let guess = logical.map(|(w, _)| w.max(1)).unwrap_or(1920) as u32;
        let physical = (guess * scale as u32, height * scale as u32);
        let pool = SlotPool::new((physical.0 as usize) * (physical.1 as usize) * 4, &self.shm)
            .context("creating the shm pool")?;
        Ok(Bar {
            output: output.clone(),
            name,
            surface: layer,
            pool,
            width: guess,
            height,
            scale,
            format: self.format,
            configured: false,
            frame_pending: false,
            frame_sent: None,
            needs_draw: true,
        })
    }

    /// The text the center island should show right now (the drum's frame while it runs).
    fn music_display(&self) -> Option<String> {
        let base = layout::center_text(&self.config, &self.model)?;
        match &self.drum {
            Some(drum) => {
                let params = self.drum_params();
                let elapsed = drum.started.elapsed().as_millis() as u64;
                let frame = (elapsed / params.frame_ms.max(1)) as usize;
                Some(drum::frame(&drum.target, frame, &params))
            }
            None => Some(base),
        }
    }

    fn drum_params(&self) -> Params {
        Params {
            frame_ms: self.config.drum.frame_ms,
            start_frame: self.config.drum.start_frame,
            step: self.config.drum.step,
            max_chars: self.config.drum.max_chars,
        }
    }

    fn apply_center_outcome(&mut self, outcome: CenterOutcome) {
        if let Some(text) = outcome.spin_to {
            self.start_drum(text);
        }
        if outcome.dirty {
            self.changed();
        }
    }

    /// Apply a new MPRIS reading with seamless track-transition hold and drum spin.
    pub fn apply_music(&mut self, incoming: Option<Music>) {
        let outcome =
            self.center
                .apply_music(&self.config, &mut self.model, incoming, Instant::now());
        self.apply_center_outcome(outcome);
    }

    /// Claim a one-shot hold timer if a track-transition hold is pending and no timer is running.
    pub fn take_music_hold_delay(&mut self) -> Option<Duration> {
        if self.music_hold_timer_active {
            return None;
        }
        let until = self.center.hold_until?;
        self.music_hold_timer_active = true;
        Some(until.saturating_duration_since(Instant::now()))
    }

    /// Fires when the track-transition hold timer wakes.
    pub fn on_music_hold_tick(&mut self) -> Option<Duration> {
        let (next_delay, outcome) =
            self.center
                .on_hold_tick(&self.config, &mut self.model, Instant::now());
        if next_delay.is_none() {
            self.music_hold_timer_active = false;
        }
        self.apply_center_outcome(outcome);
        next_delay
    }

    pub fn music_hold_stopped(&mut self) {
        self.music_hold_timer_active = false;
    }

    /// Update clock timestamp and rotate the idle quote with the drum when idle.
    pub fn apply_clock(&mut self, now: i64) {
        let outcome = self.center.apply_clock(&self.config, &mut self.model, now);
        self.apply_center_outcome(outcome);
    }

    /// A drum timer that could not be started leaves the effect off rather than stuck.
    pub fn drum_stopped(&mut self) {
        self.drum = None;
        self.drum_timer_active = false;
    }

    /// Replace the configuration after a reload, rebuilding what depends on it.
    pub fn set_config(&mut self, config: Config) {
        let old = self.config.bar.clone();
        let new = config.bar.clone();
        if old.font != new.font
            || old.font_size != new.font_size
            || old.fallback != new.fallback
            || old.fallback_size != new.fallback_size
            || old.tracking != new.tracking
        {
            self.text = TextRenderer::new(
                &new.font,
                new.font_size,
                &new.fallback,
                new.fallback_size,
                new.tracking,
            );
        }
        self.config = config;
        let height = self.config.bar.height.max(1.0) as u32;
        let top_margin = self.config.bar.top_margin.max(0.0) as i32;
        for bar in &mut self.bars {
            // The offset and the exclusive zone belong to the config as much as the height
            // does: a reload that changes them has to re-apply them, or the bar keeps the
            // old geometry until the next restart.
            bar.surface.set_margin(top_margin, 0, 0, 0);
            bar.surface
                .set_exclusive_zone(height as i32 + top_margin);
            if bar.height != height {
                bar.height = height;
                bar.surface.set_size(0, height);
            }
            bar.surface.commit();
        }
        self.dirty = true;
    }

    /// Begin the drum effect for a newly resolved title.
    pub fn start_drum(&mut self, text: String) {
        self.drum = Some(Drum {
            target: text,
            started: Instant::now(),
        });
    }

    /// Whether the drum effect is still drawing frames.
    pub fn drum_running(&self) -> bool {
        self.drum.is_some()
    }

    /// Advance the drum; returns the delay to the next frame, if it keeps going.
    pub fn on_drum_tick(&mut self) -> Option<Duration> {
        let drum = self.drum.as_ref()?;
        let params = self.drum_params();
        let elapsed = drum.started.elapsed().as_millis() as u64;
        let last = drum::last_frame(&drum.target, &params) as u64;
        let frame = elapsed / params.frame_ms.max(1);
        self.dirty = true;
        if frame > last {
            self.drum = None;
            self.drum_timer_active = false;
            None
        } else {
            Some(Duration::from_millis(params.frame_ms))
        }
    }

    /// Claim the drum timer, if the effect is running and none is going.
    pub fn needs_drum_timer(&mut self) -> bool {
        if self.drum.is_some() && !self.drum_timer_active {
            self.drum_timer_active = true;
            true
        } else {
            false
        }
    }

    /// Paint every bar that needs it.
    pub fn draw_if_needed(&mut self, qh: &QueueHandle<App>) {
        // The shm formats arrive with the registry, which is after the first configure on
        // some compositors: choosing the pixel format once in `main` left the first frames
        // in the platform's default ARGB order while later ones were ABGR, so the same bar
        // mixed two byte orders. This is a four-element check.
        self.choose_pixel_format();
        // The drum redraws the bar it animates, and a change redraws every bar.
        if self.dirty || self.drum_running() {
            self.dirty = false;
            for bar in &mut self.bars {
                bar.needs_draw = true;
            }
        }
        for i in 0..self.bars.len() {
            if !self.bars[i].needs_draw {
                continue;
            }
            if let Err(e) = self.draw(qh, i) {
                log::error!("drawing bar {i}: {e:#}");
            }
        }
    }

    /// Draw one bar, unless it is already waiting for its frame callback.
    fn draw(&mut self, qh: &QueueHandle<App>, i: usize) -> Result<()> {
        let display = self.music_display();
        let App {
            bars,
            text,
            config,
            model,
            format,
            shm,
            ..
        } = self;
        let bar = &mut bars[i];
        if !bar.configured {
            return Ok(());
        }
        if bar.frame_pending {
            // A frame callback that never comes would silence this bar for the rest of the
            // session, which is how a status bar hides a bug from its own log. Painting
            // anyway costs one wasted frame: the compositor keeps the newest buffer.
            let waited = bar.frame_sent.map(|sent| sent.elapsed()).unwrap_or_default();
            if waited < FRAME_STALL {
                return Ok(());
            }
            log::debug!("bar {i}: no frame callback for {waited:?}; painting anyway");
            bar.frame_pending = false;
        }
        let scale = bar.scale.max(1);
        // The compositor configured the surface in logical pixels; the buffer holds physical
        // ones, so the frame is built at the scale and the surface is told what it is.
        let width = bar.width * scale as u32;
        let height = bar.height * scale as u32;
        let frame = layout::build(
            config,
            model,
            text,
            width as f32,
            display.as_deref(),
            scale as f32,
        );
        let stride = width as i32 * 4;
        if bar.format != *format {
            // The compositor's answer changed after this bar had already drawn. Buffers in
            // two byte orders on one surface is what froze the bar once, so the pool is
            // replaced rather than added to.
            let bytes = (width as usize) * (height as usize) * 4;
            bar.pool = SlotPool::new(bytes, shm)
                .context("rebuilding the shm pool for a new pixel format")?;
            bar.format = *format;
            log::info!("bar {i} redrawn in {:?}", *format);
        }
        let (buffer, canvas) = bar
            .pool
            .create_buffer(width as i32, height as i32, stride, *format)
            .context("creating an shm buffer")?;
        render::paint(canvas, stride as usize, width, height, &frame, text)?;
        let surface = bar.surface.wl_surface();
        surface.set_buffer_scale(scale);
        surface.damage_buffer(0, 0, width as i32, height as i32);
        surface.frame(qh, FrameCallbackData(surface.clone()));
        bar.frame_pending = true;
        bar.frame_sent = Some(Instant::now());
        bar.needs_draw = false;
        buffer.attach_to(surface).context("attaching the buffer")?;
        bar.surface.commit();
        log::debug!("painted bar {i}");
        Ok(())
    }

    /// Note a changed model and queue a redraw.
    pub fn changed(&mut self) {
        self.dirty = true;
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _factor: i32,
    ) {
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        for bar in &mut self.bars {
            if bar.surface.wl_surface() == surface {
                bar.frame_pending = false;
                bar.frame_sent = None;
            }
        }
        self.draw_if_needed(qh);
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
        self.sync_outputs(qh);
    }

    fn update_output(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
        self.sync_outputs(qh);
    }

    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.bars.retain(|bar| bar.output != output);
        self.dirty = true;
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _conn: &Connection, qh: &QueueHandle<Self>, layer: &LayerSurface) {
        let Some(closing) = self
            .bars
            .iter()
            .find(|bar| bar.surface.wl_surface() == layer.wl_surface())
        else {
            return;
        };
        let output = closing.output.clone();
        // A closed surface can never be painted again. Keeping it in `bars` left the
        // monitor with a bar that silently stopped updating; dropping it and rebuilding it
        // on the same output is what keeps the screen honest.
        self.bars
            .retain(|bar| bar.surface.wl_surface() != layer.wl_surface());
        // The close is usually the output going away - niri closes the layer surfaces of
        // an output it is about to remove - and creating a surface on an output that is
        // gone is a protocol error. Rebuild only when the output is still listed.
        if self.outputs.outputs().any(|candidate| candidate == output) {
            log::info!("a bar surface was closed; rebuilding it");
            self.sync_outputs(qh);
        } else {
            log::info!("a bar surface was closed with its output");
        }
        self.dirty = true;
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let (mut width, height) = configure.new_size;
        for bar in &mut self.bars {
            if bar.surface.wl_surface() != layer.wl_surface() {
                continue;
            }
            if width == 0 {
                width = bar.width;
            }
            if height != 0 {
                bar.height = height;
            }
            bar.width = width.max(1);
            bar.configured = true;
            bar.frame_pending = false;
        }
        self.dirty = true;
        self.draw_if_needed(qh);
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        _: Capability,
    ) {
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        _: Capability,
    ) {
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _pointer: &wl_pointer::WlPointer,
        _events: &[smithay_client_toolkit::seat::pointer::PointerEvent],
    ) {
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }

    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
smithay_client_toolkit::delegate_dispatch2!(App);

/// The pixel format to draw in: tiny-skia writes R, G, B, A in memory, which is what
/// the compositors call `Abgr8888`. Anything else needs a channel swap this renderer does
/// not do, so the default order is the fallback and the log warns about it.
fn pick_format(available: &[wl_shm::Format]) -> wl_shm::Format {
    if available.contains(&wl_shm::Format::Abgr8888) {
        wl_shm::Format::Abgr8888
    } else {
        wl_shm::Format::Argb8888
    }
}

/// The login name, for `{user}`.
pub fn whoami() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_default()
}

/// The short host name, for `{host}`.
pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_string())
        .unwrap_or_default()
}

/// The current Unix time in seconds.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, playing: bool) -> Music {
        Music {
            title: title.to_string(),
            playing,
        }
    }

    #[test]
    fn the_pixel_format_is_the_one_tiny_skia_writes_when_it_is_offered() {
        assert_eq!(
            pick_format(&[wl_shm::Format::Argb8888, wl_shm::Format::Abgr8888]),
            wl_shm::Format::Abgr8888
        );
        assert_eq!(pick_format(&[wl_shm::Format::Abgr8888]), wl_shm::Format::Abgr8888);
        // A compositor with neither leaves the default order, which the bar warns about.
        assert_eq!(
            pick_format(&[wl_shm::Format::Xrgb8888]),
            wl_shm::Format::Argb8888
        );
        assert_eq!(pick_format(&[]), wl_shm::Format::Argb8888);
    }

    #[test]
    fn switching_songs_holds_the_previous_track_and_spins_directly_to_the_next() {
        let config = Config::parse(crate::config::DEFAULT_TOML).unwrap();
        let mut model = Model::default();
        let mut center = CenterController::default();
        let t0 = Instant::now();

        // Idle -> Song A spins the drum to Song A.
        let out = center.apply_music(&config, &mut model, Some(song("Song A", true)), t0);
        assert_eq!(out.spin_to.as_deref(), Some("Song A"));
        assert!(out.dirty);

        // Pausing the same song updates state (dim colour) without spinning the drum.
        let out = center.apply_music(&config, &mut model, Some(song("Song A", false)), t0);
        assert_eq!(out.spin_to, None);
        assert!(out.dirty);

        // Brief MPRIS drop between songs keeps Song A on screen with zero intermediate text.
        let out = center.apply_music(
            &config,
            &mut model,
            None,
            t0 + Duration::from_secs(1),
        );
        assert_eq!(out, CenterOutcome::default());
        assert_eq!(layout::center_text(&config, &model).as_deref(), Some("Song A"));
        let armed_until = center.hold_until.expect("hold timer armed");

        // A second redundant None does not extend the hold deadline.
        let _ = center.apply_music(
            &config,
            &mut model,
            None,
            t0 + Duration::from_secs(3),
        );
        assert_eq!(center.hold_until, Some(armed_until));

        // Song B arrives before hold expires -> cancels hold and spins directly into Song B.
        let out = center.apply_music(
            &config,
            &mut model,
            Some(song("Song B", true)),
            t0 + Duration::from_secs(4),
        );
        assert_eq!(center.hold_until, None);
        assert_eq!(out.spin_to.as_deref(), Some("Song B"));
        assert_eq!(layout::center_text(&config, &model).as_deref(), Some("Song B"));
    }

    #[test]
    fn hold_expiry_transitions_from_stopped_music_to_a_four_word_idle_quote_with_drum() {
        let config = Config::parse(crate::config::DEFAULT_TOML).unwrap();
        let mut model = Model::default();
        let mut center = CenterController::default();
        let t0 = Instant::now();

        let _ = center.apply_music(&config, &mut model, Some(song("Track One", true)), t0);
        let _ = center.apply_music(&config, &mut model, None, t0);

        // Before 6s: still holding Track One.
        let (delay, out) = center.on_hold_tick(&config, &mut model, t0 + Duration::from_secs(2));
        assert!(delay.is_some());
        assert_eq!(out, CenterOutcome::default());
        assert_eq!(
            layout::center_text(&config, &model).as_deref(),
            Some("Track One")
        );

        // At 6s: clears music and spins into a 4-word English coding quote.
        let (delay, out) = center.on_hold_tick(&config, &mut model, t0 + Duration::from_secs(6));
        assert!(delay.is_none());
        assert!(out.dirty);
        let quote = out.spin_to.expect("drum spins into idle quote");
        assert_eq!(quote.split_whitespace().count(), 4);
        assert_eq!(layout::center_text(&config, &model).as_deref(), Some(quote.as_str()));
    }

    #[test]
    fn clock_ticks_rotate_idle_quote_with_drum_only_when_idle() {
        let config = Config::parse(crate::config::DEFAULT_TOML).unwrap();
        let mut model = Model::default();
        let mut center = CenterController::default();

        // While idle, advancing across a 300s boundary spins to the next quote.
        let out = center.apply_clock(&config, &mut model, 300);
        assert!(out.dirty);
        assert!(out.spin_to.is_some());
        assert_eq!(out.spin_to.as_deref().unwrap().split_whitespace().count(), 4);

        // Within the same 300s window: dirty for the clock, no drum spin.
        let out = center.apply_clock(&config, &mut model, 360);
        assert!(out.dirty);
        assert_eq!(out.spin_to, None);

        // While music is playing, crossing a 300s boundary never triggers a quote spin.
        let _ = center.apply_music(&config, &mut model, Some(song("Playing Now", true)), Instant::now());
        let out = center.apply_clock(&config, &mut model, 600);
        assert!(out.dirty);
        assert_eq!(out.spin_to, None);
    }
}
