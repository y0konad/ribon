# Ribon

A fast, light, fully customisable status bar for [niri](https://github.com/YaLTeR/niri),
written in Rust.

Ribon draws the bar y0konad's Yambar setup draws today — three black islands with a thin
grey border and uppercase text on a transparent bar, at the top of every monitor — and it
draws it from the compositor and the services themselves. Nothing is read by running
another program.

```
>  Y0KONAD@Y0KOARCH  1 2 3 4 5        Now Playing - Someone        NET LINK  VOL 72%  MSG 1  SUN 06 DEC 26  5:52 AM
```

## What it reads, and how

| What | Where it comes from |
|---|---|
| Workspaces, and which monitor is focused | niri's own socket, `$NIRI_SOCKET` |
| What is playing | MPRIS over the session bus |
| Volume and mute | PipeWire's default sink |
| Link state | `/sys/class/net` |
| Notification count | mako's own D-Bus interface |
| Tray item count | `org.kde.StatusNotifierWatcher`, if one is running |
| CPU load | `/proc/stat` |
| Used RAM | `/proc/meminfo` |
| The clock | the system clock |

No `playerctl`, no `wpctl`, no `nmcli`, no `niri msg`, no scripts on a timer. The bar is
redrawn only when one of those readings moves.

Measured on the machine this was written for, over 30 s after 10 s of warm-up:

| | PSS | CPU at rest | Processes |
|---|---|---|---|
| **Ribon** | **8.5 MB** | **0.033 %** | **1** |
| dbar | 8.3 MB | 0.20 % | 1 |
| Waybar | 32.5 MB | 0.63 % | 1 |
| Yambar + the scripts it ran | 25.2 MB | 7.33 % | 9 |

## Building

```sh
cargo build --release
```

On a system where building `pipewire-sys` fails over `stdbool.h`, point bindgen at the
compiler's own headers first:

```sh
export BINDGEN_EXTRA_CLANG_ARGS="-I$(gcc -print-file-name=include)"
```

The only system libraries needed are the ones for Wayland, PipeWire and D-Bus, which a
niri session already has.

## Running

```sh
ribon                      # the default config file, or the built-in theme
ribon -c ~/some/other.toml # a config of your own
ribon --check-config       # say whether a config is good, and change nothing
ribon --print-config       # write the built-in default theme to stdout
```

`RUST_LOG=ribon=debug` logs a line for each paint and each reading that changed, which is
what to reach for when the bar is not doing what you expect.

## Configuring

Everything about the look is a default you can change. Ribon reads
`$XDG_CONFIG_HOME/ribon/config.toml` (usually `~/.config/ribon/config.toml`), falls back
to the built-in theme when that file is missing, and **reloads when you save it** — there
is no restart, and no signal to send.

`themes/default.toml` in this repository is that built-in theme, and is the file to copy
when starting:

```sh
mkdir -p ~/.config/ribon
cp themes/default.toml ~/.config/ribon/config.toml
```

It covers geometry, the font and its fallback, letter tracking, every colour, which
modules appear in which group and in what order, the date and time formats, and the
parameters of the music animation. The file comments say what each value means and which
part of the design it comes from.

Among the values worth knowing about:

- `tracking` adds space between letters. The default theme uses `0.0`, which is what the
  bar it reproduces does; `1.0` gives the wider "Retro" look.
- The `tray` module is available but not in the default theme, because the bar Ribon
  reproduces has no tray. Add `{ type = "tray", label = "TRAY" }` to a group to use it.

## The music

Three things happen to what the centre island shows:

1. Of the players on the bus, the one that is **playing** wins; with nothing playing, the
   first that is paused. With neither, the island is not drawn at all.
2. **An advert should not be what you see.** Helium publishes a YouTube advert's title
   over MPRIS while it plays. While something is playing, if the focused Helium window is
   a YouTube tab and its title differs from MPRIS, the tab's title is what is shown.
3. **A new track spins in.** Each letter turns like a revolver's cylinder, running through
   its own alphabet — lower case, upper case and digits each have their own — and stops on
   its character, from left to right. Spaces, punctuation and CJK stay put. Pausing and
   resuming does not set it off.

## Development

```sh
cargo test        # the pure parts: formatting, truncation, the anti-ad rule, the frames
cargo clippy
```

### Checking that a build actually draws

A screenshot is not proof. A bar can sit on its first frame for a whole session while its
log says it painted hundreds of times, so take **two** captures a few seconds apart and
compare the bar's strip - on a quiet desktop the CPU reading still moves every two seconds:

```sh
grim -o eDP-1 /tmp/a.png
sleep 6
grim -o eDP-1 /tmp/b.png
magick compare -metric AE /tmp/a.png /tmp/b.png null:
```

`0 (0)` for two captures that far apart means the compositor is not presenting the bar's new
frames, whatever the log says. `RUST_LOG=ribon=debug` names the pixel format the bar
negotiated (`drawing in Abgr8888`) and logs each paint; a bar drawing in `Argb8888` has its
red and blue swapped, because that is the only format the compositor offered, not a problem
with the theme.

The reference this bar is measured against lives in `reference/`: a capture of the bar it
reproduces, the Yambar config it came from, and the scripts that config ran.

`src/dbus.rs` is dbar's D-Bus client, Apache-2.0, vendored with attribution in `NOTICE`.
Nothing else is copied.

## Licence

Apache-2.0. See `LICENSE` and `NOTICE`.
