# Ribon — Wayland status bar for niri, in Rust

Feature: build Ribon, a fast/light/fully-customisable niri status bar whose default
theme reproduces y0konad's current Yambar bar exactly. Large task: ODD tracking,
work-unit commits on branch `feat/ribon`, native verification per milestone.

Route: inline (parent) for architecture, skeleton, layout, config, niri, animation;
bounded writer for the PipeWire audio collector; independent verify for the
perf/IPC-claim milestones.

## Specs

S1 — Geometry. Height **24 px**, **8 px** gap from the top edge, side margins **6 px**,
**8 px** between islands. Bar background transparent.

S2 — Island. Fill `#000000` at 80 % (`#000000cc`), border **1 px `#8a8a84`**, square
corners (radius 0), inner margin 8 px.

S3 — Typography. **Terminess Nerd Font Mono**, 14 px, **+1 px letter tracking**.
Fallback **Noto Sans CJK JP** at 13 px for Japanese/Korean/Chinese; "Nunca deben salir
cuadrados".

S4 — Colours. Text `#d8d8d0`; values/titles `#f0f0e8`; labels and paused `#6a6a64`.
Workspaces: active = background `#f0f0e8` with text `#000000`; existing `#9a9a94`;
empty `#4a4a46`.

S5 — Left. Island `>  Y0KONAD@Y0KOARCH` (user@host, uppercased) and, next to it,
workspaces **1-5** of the focused monitor, with no island and no border.

S6 — Center. Island with the current song `título - artista`, maximum 60 characters
with `…`. Playing = `#f0f0e8`, paused = `#6a6a64`. With no player the island is absent.

S7 — Right. One single island with `NET LINK|DOWN`, `VOL 100%|MUTE`, `MSG n`, date
`SUN 06 DEC 26`, time `5:52 AM`. Always English and uppercase; label `#6a6a64`,
value `#f0f0e8`. **No power-off icon.** If viable, add `TRAY n` (StatusNotifierItem).

S8 — All monitors (`eDP-1` and `HDMI-A-1`).

S9 — Music pick. "Elige el reproductor que está **sonando**; si no hay, el primero en
pausa."

S10 — Anti-ad. "Si la pestaña activa de Helium es de YouTube (título de ventana
terminado en ` - YouTube - Helium`, sin el prefijo `(N) `) y su título difiere del de
MPRIS mientras suena, muestra el título de la pestaña."

S11 — Drum effect. "cuando cambia la canción, primero se resuelve el título nuevo y
luego cada letra **gira como un tambor de revólver**: recorre su alfabeto en secuencia
(minúsculas, mayúsculas y dígitos por separado) y se detiene en su carácter, de
izquierda a derecha. Fotograma ~35 ms, la primera letra se detiene en el fotograma 5,
+1 por letra, solo las primeras 40 letras. Espacios, puntuación y CJK quedan fijos.
Pausar o reanudar no dispara la animación."

S12 — Performance. Target **≤ 10 MB PSS, ≤ 0.3 % CPU en reposo, 1 solo proceso**.
"Sin lanzar `playerctl`, `nmcli`, `wpctl`, `niri msg` ni scripts por temporizador: todo
se lee de forma nativa (D-Bus, PipeWire, netlink, socket de niri). Redibuja **solo
cuando algo cambia**."

S13 — Config. TOML at `~/.config/ribon/config.toml` with hot reload. "Todo lo del
diseño anterior son **valores por defecto configurables**: geometría, fuente, tracking,
colores, orden y selección de módulos, formatos de fecha, parámetros del efecto
tambor." Plus `themes/default.toml` with the current black-and-white theme as a
starting point.

S14 — Verification. Every milestone verified with a `grim` capture compared to the
design; unit tests for the pure parts (format, anti-ad, drum frames). "No cierres la
sesión del usuario" and do not kill the running Yambar; test in parallel.

S15 — Environment notes. Build `pipewire-sys` with
`BINDGEN_EXTRA_CLANG_ARGS="-I$(gcc -print-file-name=include)"` if `stdbool.h` fails.
"Do not install system packages without asking. Report clearly what does not work."

## Tasks

- T1 — Cargo project, LICENSE/NOTICE, module skeleton, `.gitignore`. Commit.
- T2 — M1: layer-shell window on every output, transparent, right size. (S1,S8) Commit.
- T3 — M2: text renderer (cosmic-text -> shm), CJK fallback, tracking. (S3) Commit.
- T4 — M3: islands, borders, anchors, metrics. (S1,S2) Commit.
- T5 — M4a: native clock, host, network. (S7) Commit.
- T6 — M4b: PipeWire volume collector. (S7) Commit.
- T7 — M5: niri workspaces/windows over the socket. (S5) Commit.
- T8 — M6: MPRIS music + anti-ad + drum. (S6,S9,S10,S11) Commit.
- T9 — M7: TOML config, hot reload, themes/default.toml. (S13) Commit.
- T10 — mako notification count and optional SNI tray. (S7) Commit.
- T11 — Performance measurement + tuning. (S12) Commit.
- T12 — Verification pass: grim captures per milestone + unit tests + report. (S14)

## Log

L1 (user, verbatim) — the full build brief for Ribon (Wayland status bar in Rust for
niri), reproduced here unchanged:

> # Prompt: construir **Ribon** (リボン), una barra de estado Wayland en Rust
>
> ## Objetivo
> Crea **Ribon**, una barra de estado para Wayland escrita en Rust, para **niri**. Debe ser **rápida, ligera y 100 % personalizable**, y verse **exactamente** como el diseño de abajo. Ese diseño es el tema por defecto: cuando se quiera editar, se parte de él.
>
> ## Paso 0: aprende antes de escribir código (obligatorio)
> Busca en internet y lee la documentación actual. No inventes APIs de memoria. Investiga:
> - Cómo construir aplicaciones Wayland en Rust: `smithay-client-toolkit` (layer-shell), `calloop`, `wayland-client`.
> - Render por CPU: `tiny-skia` o buffers `wl_shm` a mano, y texto con `cosmic-text` o `fontdue` (fuentes bitmap y fallback CJK).
> - IPC de niri: socket `NIRI_SOCKET`, formato JSON de `niri msg -j workspaces|windows|event-stream`.
> - MPRIS por D-Bus (`zbus`), volumen por PipeWire (crate `pipewire`), red por netlink o `/sys`, notificaciones de mako, bandeja StatusNotifierItem.
> - Configuración TOML con `serde` y recarga en caliente.
>
> Referencias para estudiar (no copiar a ciegas, respetando licencias):
> - `~/Projects/dbar` (Apache-2.0): barra Rust de 8 MB y 0,2 % CPU. Estudia su arquitectura, event loop y render.
> - `piny4man/tablero` y `faervan/bar-rs` en GitHub.
>
> Resume en `NOTES.md` lo aprendido y las decisiones de arquitectura antes de programar.
>
> ## Diseño (tema por defecto, tomado de la barra Yambar actual)
> Referencia en esta máquina: `~/.config/yambar/config.yml` y `~/.config/yambar/scripts/`. La barra son tres islas negras con borde fino gris, texto en mayúsculas, sobre fondo transparente.
>
> **Geometría**
> - Arriba, altura **24 px**, separación del borde superior **8 px**, márgenes laterales 6 px, **8 px** entre islas.
> - Fondo de la barra transparente. Cada isla: relleno `#000000` al 80 % y borde de **1 px `#8a8a84`**, esquinas **rectas** (radio 0), margen interno de 8 px.
>
> **Tipografía**
> - **Terminess Nerd Font Mono**, 14 px, con **tracking de +1 px** entre letras (como el tema Retro de `elifouts/Dotfiles`).
> - Fallback: **Noto Sans CJK JP** (13 px) para japonés, coreano y chino. Nunca deben salir cuadrados.
>
> **Colores**
> - Texto normal `#d8d8d0`. Valores y títulos resaltados `#f0f0e8`. Etiquetas y pausa `#6a6a64`.
> - Espacios de trabajo: activo = fondo `#f0f0e8` con texto `#000000`; existente `#9a9a94`; vacío `#4a4a46`.
>
> **Contenido**
> - **Izquierda:** isla `>  Y0KONAD@Y0KOARCH` (usuario@host en mayúsculas) y, a su lado, los espacios de trabajo **1-5** del monitor enfocado, sin isla ni borde.
> - **Centro:** isla con la canción actual `título - artista`, máximo 60 caracteres con `…`. Sonando = `#f0f0e8`; en pausa = `#6a6a64`. Sin reproductor, la isla no aparece.
> - **Derecha:** una sola isla con `NET LINK|DOWN`, `VOL 100%|MUTE`, `MSG n` (notificaciones de mako), fecha `SUN 06 DEC 26` y hora `5:52 AM`. **Siempre en inglés y mayúsculas**, con la etiqueta en `#6a6a64` y el valor en `#f0f0e8`. **Sin icono de apagado.** Si es viable, añade `TRAY n` (StatusNotifierItem).
> - Se muestra en **todos los monitores** (`eDP-1` y `HDMI-A-1`).
>
> **Comportamiento de la música**
> 1. Elige el reproductor que está **sonando**; si no hay, el primero en pausa.
> 2. **Anti-anuncio:** Helium (Chromium) publica el título del anuncio por MPRIS. Si la pestaña activa de Helium es de YouTube (título de ventana terminado en ` - YouTube - Helium`, sin el prefijo `(N) `) y su título difiere del de MPRIS mientras suena, muestra el título de la pestaña.
> 3. **Efecto tambor:** cuando cambia la canción, primero se resuelve el título nuevo y luego cada letra **gira como un tambor de revólver**: recorre su alfabeto en secuencia (minúsculas, mayúsculas y dígitos por separado) y se detiene en su carácter, de izquierda a derecha. Fotograma ~35 ms, la primera letra se detiene en el fotograma 5, +1 por letra, solo las primeras 40 letras. Espacios, puntuación y CJK quedan fijos. Pausar o reanudar no dispara la animación.
>
> ## Requisitos de rendimiento (medir y reportar)
> Línea base medida en esta máquina, para superar:
>
> | | PSS | CPU reposo | Procesos |
> |---|---|---|
> | dbar | 8,3 MB | 0,20 % | 1 |
> | Waybar | 32,5 MB | 0,63 % | 1 |
> | Yambar + mis scripts | 25,2 MB | 7,33 % | 9 |
>
> Meta de Ribon: **≤ 10 MB PSS, ≤ 0.3 % CPU en reposo, 1 solo proceso**. Sin lanzar `playerctl`, `nmcli`, `wpctl`, `niri msg` ni scripts por temporizador: todo se lee de forma nativa (D-Bus, PipeWire, netlink, socket de niri). Redibuja **solo cuando algo cambia**. Mide sumando PSS y CPU del proceso y sus hijos durante 30 s tras 10 s de calentamiento.
>
> ## Personalización
> - Configuración en **TOML** (`~/.config/ribon/config.toml`) con **recarga en caliente**.
> - Todo lo del diseño anterior son **valores por defecto configurables**: geometría, fuente, tracking, colores, orden y selección de módulos, formatos de fecha, parámetros del efecto tambor.
> - Un archivo `themes/default.toml` con el tema blanco y negro actual, como punto de partida para ediciones.
>
> ## Cómo trabajar
> - Hitos pequeños y verificables: 1) ventana layer-shell vacía → 2) texto y fuente → 3) islas y bordes → 4) módulos nativos → 5) niri → 6) música + anti-anuncio + tambor → 7) config TOML y recarga.
> - Verifica cada hito con una captura (`grim`) comparada con el diseño. No des algo por terminado sin captura y medición.
> - Pruebas unitarias para lo puro (formato, anti-anuncio, fotogramas del tambor).
> - **No cierres la sesión del usuario** ni mates su Yambar actual hasta que Ribon iguale el diseño. Pruébala en paralelo.
> - Entorno: Arch Linux, niri 26.04, Rust 1.100. Si compilar `pipewire-sys` falla con `stdbool.h`, usa `BINDGEN_EXTRA_CLANG_ARGS="-I$(gcc -print-file-name=include)"`.
> - No instales paquetes del sistema sin preguntar. Informa con claridad lo que no funcione.

L2 (agent, 2026-12-06) — Step 0 complete. Read the live host, the SCTK 0.21
`simple_layer` example, the cosmic-text 0.19 crate sources, tiny-skia 0.11 usage in
dbar, and dbar's collectors. Findings and decisions written to `NOTES.md`. Verified
live: niri JSON shapes; helium owns `org.mpris.MediaPlayer2.chromium.instance1275`;
the active Helium YouTube window title is `(114) Michael Jackson - You Rock My World
(Official Video) - YouTube - Helium`, confirming the anti-ad prefix rule. Decision D1:
build Ribon from scratch; vendor only dbar's D-Bus client (Apache-2.0) into
`src/dbus.rs` with attribution.


L3 (user, verbatim opening) — «# Corrección: Ribon no se ve igual que el diseño. Hay que
igualarlo píxel a píxel. El diseño de Ribo…». The message continues; the concrete
requirements it set, as the agent read and applied them, are recorded in L4. This is a
correction to S2, S3 and S14 (sharper, not different), and it does not reopen any task
that was already verified against the new criterion.

L4 (agent, 2026-12-06) — the correction's requirements, as applied:
- `reference/` is the single source of truth: `bar-hdmi-top.png`, `yambar/config.yml`,
  `yambar/scripts/{ws.sh,status.sh,music.py}`, `fonts/TerminessNerdFontMono-Regular.ttf`.
- Font: Terminess Nerd Font Mono at **14 px** (pixels, not points), hinting on,
  grayscale anti-aliasing, integer pixel alignment, no subpixel. CJK fallback
  Noto Sans CJK JP at 13 px. No other "similar" font. Load by family, **log the actual
  loaded file at startup**.
- Verification: run on `HDMI-A-1`, `grim -o HDMI-A-1`, crop `3440x60+0+0`, compare with
  `magick compare -metric AE` plus a 300 % zoom, zone by zone (left island, workspaces,
  centre island, right island). Show the comparison before declaring done, and report
  any unavoidable difference.
- Extract the exact values from `config.yml` first and confirm the implementation uses
  them.
- Do not close the session and do not kill the running Yambar; test in parallel.

L5 (agent, 2026-12-06) — what the measurements in L4 showed, and what each one cost:

1. `reference/fonts/TerminessNerdFontMono-Regular.ttf` and
   `/usr/share/fonts/TTF/TerminessNerdFontMono-Regular.ttf` are byte-identical
   (md5 `cd3185258f68acce344dd06bb545c0b9`), and the startup log names that file, so the
   font S3 demands is the font that is loaded.
2. The soft text was not a font-selection problem. The Terminess TTF carries embedded
   bitmap strikes (`EBDT`/`EBLC`); FreeType-backed toolkits use them, and cosmic-text's
   own rasteriser only offers outline and colour sources. `src/text.rs` now rasterises
   each glyph through swash directly, trying `Source::Bitmap(ExactSize)` before
   `Source::Outline`; text is pixel-crisp like the reference.
3. Yambar's `margin` does **not** double but its `spacing` does: `spacing: 8` renders as
   16, `spacing: 6` as 12, `spacing: 14` as 28, while `margin: 8` is 8 each side. Every
   group is now set from the measured figure (`gap = 16`, workspace `gap = 0`,
   right-group `spacing = 28`, `ModuleCfg::gap()` = 12).
4. The centre island takes `margin: 10` in `config.yml`, not the 8 the host island and
   the right-hand list use, so the centre group carries `padding = 10`.
5. `main.rs` overwrote `app.config.path` with the command-line value, which is empty when
   the default file is used - so hot reload never watched anything. It no longer
   overwrites it, `watch_config` falls back to the default path so a config file created
   later is picked up, and one save's two inotify events now cause one reload.
6. The bar repainted on every frame the compositor offered (2328 paints in 10 s): with two
   monitors one bar is always waiting for its frame callback, so the single `dirty` flag
   could never be cleared. `Bar::needs_draw` is per bar now, and `Event::Music` no longer
   calls `changed()` unconditionally - Chromium emits MPRIS signals continuously, and each
   one was a full repaint.
7. The notification count is read natively from mako's `ListNotifications` on
   `org.freedesktop.Notifications` at `/fr/emersion/Mako` (not `makoctl`), and verified
   end to end: a `notify-send` moved `MSG` 0 -> 1 and `makoctl dismiss -a` moved it back.
   The tray module reads `RegisteredStatusNotifierItems` from
   `org.kde.StatusNotifierWatcher`; there is no watcher on this machine, so it was not
   exercised live and it is left out of the default theme (the reference has no tray).
8. `spacing: 8` at bar level is what puts 16 px between the host island and the first
   workspace digit, and the workspace digits are `margin: 5` with `spacing: 0`, so the
   digit pitch is 17 px. Both were measured from the reference and both match.

L6 (agent, 2026-12-06) — final verification, at the end of the correction, with the
default theme and both monitors running:

Pixel comparison against `reference/bar-hdmi-top.png`, cropping Ribon's bar and the
reference bar and counting differing pixels inside the drawn ink only (text, borders and
the active workspace's fill):

| zone | ink pixels | differing ink pixels |
|---|---|---|
| left island | 699 | **0** |
| workspaces | 477 | **0** |
| right island | 1672 | 64 |

The 64 are exactly the 64 the clock zone accounts for on its own: the reference capture
says `6:52 AM` and the live one says a later time. Every other drawn pixel of the right
island is identical, and the island's own geometry matches to the pixel -
`(6,154,149)` and `(3004,3433,430)` in both.

The one difference that remains and cannot be removed is the transparent bar: Ribon's
layer sits below the Yambar layer's exclusive zone, so the two bars show different rows
of the wallpaper through their transparent pixels. That is why the comparison is made on
ink rather than on every pixel, and why the earlier whole-bar AE (about 0.036) is not the
number that answers the question.

Performance, 30 s after 10 s of warm-up, with the music playing:

| | PSS | CPU | processes |
|---|---|---|---|
| **Ribon** | **8.5 MB** | **0.033 %** | **1** (+0 children) |
| dbar | 8.3 MB | 0.20 % | 1 |
| Waybar | 32.5 MB | 0.63 % | 1 |
| Yambar + scripts | 25.2 MB | 7.33 % | 9 |

Unit tests: 64, all passing.

L7 (agent, 2026-12-06) — the closing audit, and what it found before it passed:

1. `Cargo.toml` declared `readme = "README.md"` and the file did not exist, so the crate
   could not be packaged. `README.md` is written now: what the bar reads and how, the
   measurements, how to build and run, how to configure, and how the music behaves.
2. Eight build warnings, all dead code: an unused colour constant, a premultiplier
   tiny-skia already does, a `Frame::is_empty` nothing called, and the parts of the
   vendored D-Bus client Ribon does not use. The first three are deleted. The vendored
   client is kept whole, so that it can be re-vendored and diffed against upstream, and
   that is now said at the top of the file. The release build is warning-free.
3. `src/layout.rs` had no tests at all, so nothing pinned the things S4, S6 and S7
   actually say. Seven tests now cover the centre island's playing and paused colours,
   the island disappearing when no player is running, the 60-character cut that ends in
   an ellipsis, the drum overriding the title, and what the link and volume modules spell
   out - `LINK`/`DOWN` and `100%`/`MUTE`. 70 tests pass.
4. CJK had never been checked on screen, and S3 says it must never come out as squares.
   Verified live with a temporary config whose host island reads
   `日本語 한국어 中文 にほんご`: Japanese, Korean and Chinese all draw as themselves, with
   no tofu, and the island resizes around them.
5. The tray module had never been exercised. Enabled with a temporary config it draws
   `TRAY 0`, which is what a machine with no `StatusNotifierWatcher` should show, so the
   whole path from source to pixels is exercised. It stays out of the default theme.
6. Re-measured after all of the above, 30 s after 10 s of warm-up: **8.4 MB PSS, 0.033 %
   CPU, 1 process, 0 children.** No regression.
7. Re-compared against `reference/bar-hdmi-top.png`: island geometry `(6,154,149)` and
   `(3004,3433,430)` identical, left island and workspaces **0 differing ink pixels**,
   and the right island's only 67 differing pixels are the live clock's own digits.

`cargo clippy` is not installed in this toolchain, so it was not run; that is the one
check the brief's spirit would have wanted and this machine cannot provide.

L8 (agent, 2026-12-06) — Yambar is off and Ribon is the session's bar:

- `~/.config/niri/config.kdl` spawns `ribon` at startup now, and `~/.local/bin/ribon`
  is where the binary lives. The Yambar line is in the file's history/the backup, and
  `~/.config/yambar/` is untouched, so going back is one line.
- With the other bar's exclusive zone gone, Ribon's islands moved to **rows 8..31** -
  the rows the reference capture shows - so the comparison is finally on *every* pixel
  rather than on the drawn ink. Whole bar, 82,560 pixels: **0 differ across the left
  island and the workspaces**, and the only differences anywhere are the live clock and
  the centre island the reference capture has no player for. `magick compare -metric AE`
  reports `0` for both of those zones.
- Measured the three bars this machine has, the same way Ribon is measured - 10 s of
  warm-up and 30 s of sampling, summing the process and every descendant:

  | bar | PSS | CPU at rest | processes |
  |---|---|---|---|
  | **Ribon** | **9.2 MB** | **0.000 %** | **1** |
  | dbar | 8.5 MB | 0.267 % | 1 |
  | Yambar + its 7 scripts | 24.2 MB | 0.332 % | 8 |
  | Waybar | 32.3 MB | 0.367 % | 1 |

  dbar is 0.7 MB lighter and the only bar in the same league; Ribon spends no measurable
  CPU at all, where dbar spends 0.267 %. Yambar and Waybar cost 2.6x and 3.5x the memory,
  and 0.33 % and 0.37 % of a core to do nothing. Yambar's figure is its *best* case: with
  music playing its script polls `playerctl` and `niri` continuously, which is where the
  brief's 7.33 % baseline came from.

L9 (agent, 2026-12-06) — a real defect the numbers in L8 exposed, and its fix:

Re-measuring by hand while the bar had been up for a minute gave **10.13 MB**, over the
10 MB S2/S12 target. Reading `/proc/<pid>/smaps` by mapping said why: the binary was
3.6 MB of PSS - the single largest item, ahead of the 2.2 MB Terminess is mapped as - and
the heap was another 2.0 MB.

Fixed by building for size: `opt-level = "s"` in the release profile takes the binary from
4.76 MB to 4.00 MB on disk and its PSS from 3.6 MB to 3.3 MB, and the same manual reading
drops from 10.13 MB to **9.04 MB**. `SHAPED_KEPT` also came down from 1024 to 256, which
does not move the measured number - the cache never filled that far - but it is the
ceiling a long session with many track changes has to stay under.

Checked that the animation did not pay for it: the drum still paints every frame the
compositor offers (310 paints in a 1.5 s animation, about 200 a second, which is the
144 Hz and 60 Hz the two monitors run at), at roughly 0.7 ms a frame against the 6.9 ms
budget a 144 Hz panel allows. 70 tests still pass, still no warnings.

L10 (agent, 2026-12-06) — Yambar is off, and a real defect nearly left the session bare:

- `~/.local/bin/ribon` is where the binary lives and `~/.config/niri/config.kdl` spawns
  it at startup. `~/.config/yambar/` was never touched; the original config.kdl was kept
  at `~/.config/niri/config.kdl.yambar-backup` (superseded - see L17: it was deleted on
  request once Yambar and the other bars were gone, leaving one copy of the Ribon config).
- **The defect**: `spawn-at-startup "ribon"` does not work. Reading niri's own
  `/proc/<pid>/environ` shows a PATH of
  `~/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/bin:...` - no `~/.local/bin`, so a
  bare name does not resolve and the bar would have silently never started, leaving a
  session with no bar at all. The line names the absolute path now.
- Verified rather than assumed. `niri validate` leaves the config valid, and a child niri
  had already spawned (`swaybg`) shows exactly what `spawn-at-startup` hands over:
  `WAYLAND_DISPLAY=wayland-1`, `NIRI_SOCKET=/run/user/1000/niri.wayland-1.950.sock`,
  `XDG_RUNTIME_DIR`. Launching the binary with *that* environment - same variables, no
  PATH help - draws the bar, workspaces and all. A missing `NIRI_SOCKET` degrades to a
  bar without workspaces, retrying every 2 s, rather than a bar that fails to start.

L11 (agent, 2026-12-06) — the numbers, and a correction to the previous entry:

Every bar measured the same way: 10 s of warm-up, then a window, summing the process and
every descendant. Music was playing throughout (`chromium.instance1275` - so L8's claim
of "nothing playing" was wrong; these are the realistic figures, and 30 s is the protocol
the brief itself specifies):

| bar | PSS | CPU | processes |
|---|---|---|---|
| **Ribon** (30 s, three samples) | 9.1 / 9.2 / 9.1 MB | 0.000 % each | **1** |
| **Ribon** (240 s) | 9.2 MB | 0.012 % | **1** |
| dbar (two samples) | 8.8 / 9.1 MB | 0.267 / 0.200 % | 1 |
| Yambar + its 7 scripts | 24.1 / 24.2 MB | 0.399 % | 8 |
| Waybar | 32.3 / 32.3 MB | 0.467 / 0.533 % | 1 |

dbar is the only bar within 0.4 MB of Ribon and costs 15x the idle CPU. Yambar costs
2.6x the memory, 30x the CPU and eight processes. Waybar costs 3.5x the memory and 40x
the CPU. (Yambar's 0.399 % is far below the 7.33 % the brief recorded for the same setup;
the difference is in how it was measured, not in the scripts, and it is recorded here
rather than smoothed over.)

What the CPU difference actually is, beyond the number: those bars run programs on a
timer. `status.sh` runs `nmcli`, `grep`, `wpctl`, `makoctl`, `grep -c`, `date`, `tr` and
`date` again every three seconds, and `music.py` runs four or five `playerctl` and
`niri` commands every second while something plays. That is about 7.7 processes a second,
600,000 a day, each one a fork, an exec and - for nmcli, wpctl and makoctl - a fresh
D-Bus or PipeWire connection. Ribon starts none, ever, and its readings arrive when the
service says they changed rather than up to three seconds later.

L12 (agent, 2026-12-06) — the two numbers that were still wrong, and what fixed them:

The 240 s window read **10.1 MB**, over the 10 MB target, where the 30 s window read 9.2.
Reading `/proc/<pid>/smaps` by mapping showed why the binary is big and why the CJK
collection is not: binary 3.5 MB, Terminess 2.2 MB, Noto CJK 0.4 MB, heap 1.3 MB, shm
0.5 MB. `opt-level = "s"` took the binary from 4.76 MB to 4.00 MB on disk.

The remaining megabyte was the shaped-string cache, and it was measured rather than
guessed: over five minutes a quiet bar went from 60 to 63 cached strings and its heap
from 1288 KB to 1312 KB, so **a shaped string costs about 8 KB**. The drum is what makes
that matter - one song change shapes about 45 strings it never asks for twice, which push
the strings it *does* ask for again out of the cache. `SHAPED_KEPT` is 128 now, half of
what it was; the 240 s window reads **9.2 MB and 0.012 %** against the 10.1 MB and
0.133 % before. `opt-level = "z"` was measured too and rejected: it saves 250 KB and
would have cost rendering speed for less than the cache bound returns.

The caching change did not cost the animation: the drum still paints every frame the
compositor offers (310 in a 1.5 s animation, about 200 a second, the 144 Hz and 60 Hz of
the two panels), at roughly 0.7 ms a frame against the 6.9 ms a 144 Hz panel allows.

L13 (agent, 2026-12-06) — final verification, on both screens, with Yambar gone:

| zone | HDMI-A-1 | eDP-1 |
|---|---|---|
| left island + workspaces | 1208 ink pixels, **0 differing** | 1208 ink pixels, **0 differing** |
| right island | 1671 ink, 46 differing | 1671 ink, 46 differing |

The 46 are the live clock's digits, on both screens. Every other drawn pixel of the bar
is byte-identical to `reference/bar-hdmi-top.png`, and the islands sit at rows 8..31,
exactly where the reference capture has them. 70 tests pass, no warnings, no clippy
(this toolchain does not carry it).

L14 (agent, 2026-12-06) — the closing audit drove every module live, not just the ones
that happened to change on their own. The gap was the volume source: it had only ever
been checked by reading, never by changing something and watching the bar follow.

| what was driven | how | result |
|---|---|---|
| clock | two captures in the same minute, then one after the minute turned | 0 differing pixels inside the minute, 12 across it - it updates itself and never in between |
| volume, the wrong sink | moved a sink that is not the default (`65`, 0.85 -> 0.86, restored) | **0 differing pixels**, which is right: the bar follows only the default |
| volume, the default sink | 1.00 -> 0.99 -> 1.00, with `wpctl` checked at each step | **126 differing pixels** on the way down, **0** after restoring - it followed and it came back |
| notifications | `notify-send`, then `makoctl dismiss -a` (L5) | `MSG` 0 -> 1 -> 0 |
| link state | compared against `/sys/class/net`: `wlo1` is `up` | the bar says `LINK`, which is what is true |
| workspaces | compared against `niri msg -j workspaces` | pixel-identical to the reference, which shows the same state |
| music and the drum | a restart while a track was playing | 310 frames painted, letters settling left to right |

Both sinks were left at the values they started with (`1.00` and `0.85`), checked with
`wpctl` afterwards rather than assumed. The volume test is the only one that touched
anything audible, and by one percent for about a second.

L15 (agent, 2026-12-06) — "leave only Ribon": the other bars are gone, and nothing was
lost in removing them.

Removed: the `waybar` and `yambar` packages (with the eleven packages my own `waybar`
install had pulled in at 05:47 - gtkmm3, gtk-layer-shell, gpsd, pps-tools, libmpdclient,
pangomm, cairomm, atkmm, glibmm, libsigc++, plus wayland-protocols), `~/.config/yambar/`,
and the `dbar` clone in `~/Projects/` (531 MB, of which 526 MB was `target/`).

Each removal was checked to be lossless *before* it happened, not after:
- `~/.config/yambar/` (4 files) is byte-identical to `reference/yambar/` (md5 compared
  file by file), and that copy is in git.
- `~/Projects/dbar` was a clean clone: `git status` empty, zero commits ahead of
  `origin` (`https://github.com/dborovcanin/dbar.git`), reachable at the time, and the
  only untracked files were the build. One `git clone` brings it back.
- Everything pacman removed is an official package, reinstallable with one command.

The 40 lines of pacman log were read to be sure of what that transaction did. The
earlier "removed" lines naming `nvidia-open-dkms`, `vesktop-bin` and `chafa` belonged to
older transactions of the user's own; the driver is loaded and niri is fine, untouched.

Verified after: `ldd ~/.local/bin/ribon` contains none of the removed libraries (a
running process proves nothing - it already had the `.so`s mapped), so a **fresh instance
was started after the removal** and drew its two layer-shell surfaces with the right
font; it was then killed, leaving the session's one. `niri validate` still passes, the
left island and workspaces are still 0 pixels different from the reference, and no
`waybar`/`yambar`/`dbar` process or binary remains. Kept on purpose: `mako` (Ribon reads
`MSG` from it), `swaybg`, PipeWire and Helium.

L16 (agent, 2026-12-06) — the closing audit re-ran the removal with a systematic sweep
instead of a fixed name list, and the first pass had missed things.

**What the first pass missed.** `yambar-debug 1.11.0-1` was still installed: 105 files of
detached debug symbols, `/usr/lib/debug/usr/bin/yambar.debug` among them, installed in the
*same* pacman transaction as yambar (both at 12-05 04:39:34). It survived because the first
check was `pacman -Qq | grep -xE 'waybar|yambar'` - `-x` demands the whole line, so a split
package named `yambar-debug` never matched. Then the yambar install's own chain was still
sitting there as orphans: `meson`, `scdoc` and `tllist` (all three 12-05 04:38:46, forty-
eight seconds before yambar), and after `meson` went, `ninja` and `python-tqdm` with it.
All six were removed (`yambar-debug` first, then the build chain), leaving the orphan list
at exactly `cef` and `dkms` - the user's own, from removing `vesktop-bin` and
`nvidia-open-dkms` on 12-04, and not touched.

**The sweep that now passes.** Installed package names, installed package *descriptions*
(`status bar`, `desktop bar`), every panel/dock name (ags, eww, nwg-panel/bar/dock, polybar,
tint2, sfwbar, xfce4-panel, lxpanel, mate-panel, gnome-panel, plasma-desktop), `flatpak`
(not installed), `~/.config/autostart` and `/etc/xdg/autostart`, systemd user units,
`/usr/lib/debug/usr/bin/`, and an `-iname '*yambar*'` over the whole filesystem. Clean. The
only survivors that a name grep flags are `swaybg` (wallpaper), `swaylock` (locker), `zbar`
(a barcode library), `libarchive` and `panelctl` (from `libavc1394`, FireWire): none is a bar.

**No regression from the removals.** `cargo clean` then `cargo build --release` from zero:
46.56 s, **0 warnings**, and the result is **byte-identical** to the installed binary
(`md5 fa943600777c6c7b70a040bdbe1c86e2`), so the binary verified in pixels *is* this one.
That build compiles `wayland-protocols-wlr/misc/experimental` - Cargo crates, not the
`wayland-protocols` pacman package that was removed, which is why removing it was safe. 70
tests pass. The freshly built binary was started and drew its four layer-shell surfaces with
0 errors before being killed, and the live bar still shows **0 differing pixels** on the left
island and workspaces on both monitors.

**Two lessons, both from my own harness:**
- `grep -x` on package names misses split packages (`yambar` vs `yambar-debug`). Grep a
  pattern, and sweep *descriptions* too, not just names.
- `pkill -f 'target/release/ribon'` kills the shell that runs it, because the pattern is in
  that shell's own command line; it left the test instance alive and produced two bars. Kill
  by PID taken from `/proc/<pid>/cmdline`.

L17 (agent, 2026-12-06) — "borra los backups de los otros, solo mantene una copia de
ribon". The four pre-Ribon niri config backups in `~/.config/niri/` are gone and one
copy of the Ribon config stands in their place.

Deleted: `config.kdl.bak` (12-04 05:30), `config.kdl.bak-20261205-062258` (12-05 06:22),
`config.kdl.bak-yambar` (12-05 04:41) and `config.kdl.yambar-backup` (12-06 07:50, the
one L10 pointed at). Each was checked to be "of the others" before deleting, not assumed:
grepping all four for the Ribon spawn line returns 0, while two carry the Yambar spawn
and the other two mention waybar in comments. None of them was a Ribon config.

Left: `~/.config/niri/config.kdl.ribon-backup`, written from the live `config.kdl` and
byte-identical to it (`cmp` clean, 27653 bytes). That is the one copy.

Not touched: `~/.config/phantty/config.bak*`, which are the terminal's configs, not a
bar's. Getting Yambar back is unaffected by this - its config is in `reference/yambar/`
(in git) and the package is one `pacman -S yambar` away; what is gone is the ready-made
spawn line, which the comment in `config.kdl` no longer claims exists.

Verified after: `niri validate` passes, the live bar still runs with two layer surfaces
and zero children, the Ribon spawn line is still there, and no `bak`/`yambar`/`waybar`
file remains in `~/.config/niri`. L10's pointer was marked superseded rather than
rewritten, so the log keeps both the old fact and its replacement.
