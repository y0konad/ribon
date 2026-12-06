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
use crate::model::Model;
use crate::render;
use crate::text::TextRenderer;

/// One output's bar.
pub struct Bar {
    pub output: wl_output::WlOutput,
    pub name: Option<String>,
    pub surface: LayerSurface,
    pub pool: SlotPool,
    pub width: u32,
    pub height: u32,
    pub scale: i32,
    pub configured: bool,
    pub frame_pending: bool,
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

pub struct App {
    pub registry: RegistryState,
    pub outputs: OutputState,
    pub seats: SeatState,
    pub compositor: CompositorState,
    pub layer_shell: LayerShell,
    pub shm: Shm,
    pub format: wl_shm::Format,
    pub text: TextRenderer,
    pub config: Config,
    pub model: Model,
    pub bars: Vec<Bar>,
    pub exit: bool,
    pub dirty: bool,
    drum: Option<Drum>,
    drum_timer_active: bool,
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
            text,
            config,
            model,
            bars: Vec::new(),
            exit: false,
            dirty: true,
            drum: None,
            drum_timer_active: false,
        })
    }

    /// The cheapest pixel format the compositor offers that matches tiny-skia's bytes.
    pub fn choose_pixel_format(&mut self) {
        if self.shm.formats().contains(&wl_shm::Format::Abgr8888) {
            self.format = wl_shm::Format::Abgr8888;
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
        let height = self.config.bar.height as u32;
        let top_margin = self.config.bar.top_margin as i32;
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
        let pool = SlotPool::new((guess * height * 4) as usize, &self.shm)
            .context("creating the shm pool")?;
        Ok(Bar {
            output: output.clone(),
            name,
            surface: layer,
            pool,
            width: guess,
            height,
            scale: scale.max(1),
            configured: false,
            frame_pending: false,
            needs_draw: true,
        })
    }

    /// The text the center island should show right now (the drum's frame while it runs).
    fn music_display(&self) -> Option<String> {
        let base = layout::music_text(&self.model, self.music_max())?;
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

    /// Longest the music title may be before it is truncated.
    pub fn music_max(&self) -> usize {
        self.config
            .groups
            .iter()
            .flat_map(|g| &g.modules)
            .find(|m| m.kind == crate::config::ModuleKind::Music)
            .and_then(|m| m.max)
            .unwrap_or(60)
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
        for bar in &mut self.bars {
            if bar.height != height {
                bar.height = height;
                bar.surface.set_size(0, height);
                bar.surface.commit();
            }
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
            ..
        } = self;
        let bar = &mut bars[i];
        if !bar.configured || bar.frame_pending {
            // Still waiting for the compositor; the paint happens when its callback
            // arrives, and `needs_draw` stays set until then.
            return Ok(());
        }
        let frame = layout::build(config, model, text, bar.width as f32, display.as_deref());
        let width = bar.width;
        let height = bar.height;
        let stride = width as i32 * 4;
        let (buffer, canvas) = bar
            .pool
            .create_buffer(width as i32, height as i32, stride, *format)
            .context("creating an shm buffer")?;
        render::paint(canvas, stride as usize, width, height, &frame, text)?;
        let surface = bar.surface.wl_surface();
        surface.set_buffer_scale(bar.scale);
        surface.damage_buffer(0, 0, width as i32, height as i32);
        surface.frame(qh, FrameCallbackData(surface.clone()));
        bar.frame_pending = true;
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
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        if self
            .bars
            .iter()
            .any(|bar| bar.surface.wl_surface() == layer.wl_surface())
        {
            log::info!("a bar surface was closed by the compositor");
        }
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
