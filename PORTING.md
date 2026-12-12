# Rust port plan and implementation notes

Status: **complete and runtime-verified**. Rust is the default and only
implementation; the C sources have been removed. The code lives in `src/` and
builds the `ebar` binary.

## Brief plan

1. Mirror the C module layout one file at a time (`config`, `util`, `bar`,
   `widgets`, `ipc`, `metrics`, `media`, `pulse`, `nightlight`, `wifi`,
   `bluetooth`, ChromeOS bar/menu/popup/launcher/LEDs).
2. Replace C-owned fixed buffers and `void *` state with owned Rust types while
   keeping the same defaults, parsing rules, CSS, geometry, IPC strings and CLI
   behaviour.
3. Split state into:
   - `Shared` (`Arc`, `Send + Sync`) for data worker threads need, plus a
     channel that asks the GTK thread to refresh.
   - `Gui` (`Rc`, GTK-thread only) for every widget handle.
4. Use gtk-rs + gtk-layer-shell for the UI, libpulse bindings for audio, and
   direct D-Bus for NetworkManager/UPower/BlueZ.
5. Compile, run, compare layer geometry and screenshots against the C bar, then
   fix runtime differences.

## Module mapping

| Original C source | Rust module |
| --- | --- |
| `main.c` | `main.rs` |
| `types.h` | `model.rs`, `state.rs` |
| `config.c` | `config.rs` |
| `util.c` | `util.rs` |
| `bar.c` | `bar.rs` |
| `widgets.c` | `widgets.rs` |
| `ipc.c` | `ipc.rs` |
| `extra_events.c` | `extra_events.rs` |
| `metrics.c` | `metrics.rs` |
| `media.c` | `media.rs` |
| `pulse.c` | `pulse.rs` |
| `nightlight.c` | `nightlight.rs` |
| `wifi.c` | `wifi.rs` |
| `bluetooth.c` | `bluetooth.rs` |
| `chromeos_bar.c` | `chromeos_bar.rs` |
| `chromeos_menu.c` | `chromeos_menu.rs` |
| `chromeos_menu_quick_settings.c` | `chromeos_menu_quick_settings.rs` |
| `chromeos_menu_wifi.c` | `chromeos_menu_wifi.rs` |
| `chromeos_menu_leds.c` | `chromeos_menu_leds.rs` |
| `chromeos_menu_brightness_nightlight.c` | `chromeos_menu_brightness_nightlight.rs` |
| `chromeos_popup.c` | `chromeos_popup.rs` |
| `chromeos_launcher.c` | `chromeos_launcher.rs` |

## Behaviour preserved

- Same config path, sections, defaults, comment stripping, relative launcher
  icon resolution, metric layout and brightness levels.
- Same CLI: `--togglefloat`, `--brightness raise|lower`.
- Same Hyprland socket1/socket2 protocol, extra-events socket and event strings.
- Same CSS, paddings, margins, layer namespaces, anchors and monitor handling.
- Same animation constants, ring drawing, island geometry, menu sizes and
  timings.
- Same runtime dependencies: `playerctl`, `brightnessctl`, `nmcli`, BlueZ,
  UPower, hyprsunset, network manager.

## Deliberate implementation differences

These do not change the visible behaviour:

- **NetworkManager**: libnm does not have maintained Rust bindings, so the
  equivalent NetworkManager D-Bus API is used. WiFi state is refreshed once per
  second (and whenever a menu is opened) instead of libnm signals; the bar shows
  changes within one poll tick.
- **UPower**: direct D-Bus (`EnumerateDevices` + properties) instead of
  `upower-glib`.
- **PulseAudio**: `libpulse-binding` / `libpulse-glib-binding`. The context is
  temporarily moved out of its `RefCell` around FFI calls, because libpulse can
  invoke callbacks re-entrantly.
- **Extra-events socket**: one thread per client (maximum 10) instead of one
  polling thread.
- **Launcher spawning**: `setsid /bin/sh -c ...` instead of `fork` + `setsid` +
  `execl`.
- **Media**: `std::process` instead of `popen`.
- Two invalid GTK3 CSS properties from the C stylesheet were dropped
  (`-gtk-outline-style`, `transform`); GTK3 ignored them anyway and the C build
  only printed parser warnings.
- One narrowly scoped `unsafe` block calls `gtk_widget_destroy`. gtk-rs marks
  this function unsafe because the widget must not be used afterwards; the
  surrounding menu code drops the reference and clears every field that could
  still point at it. Everything else is safe Rust.

## Build and run

```bash
cargo build --release
./target/release/ebar
```

Use `./launch.sh` to build, stop any running bar, and start the new binary in
the background. Configuration remains `~/.config/ebar/ebar.conf`.

## Verification performed

- `cargo check` and `cargo clippy`: no warnings.
- No `repr(C)` types; no unsafe except the single documented GTK destroy.
- Smoke-tested ChromeOS main menu, WiFi, Bluetooth, keyboard, LEDs, night-light,
  volume pages, passive volume/brightness popups, launcher, menu switching and
  all extra-events/IPC commands.
- Smoke-tested `normal`, `floating` and `island` modes.
- Layer-shell geometry matches the C bar exactly (`1366x48` at `y=720` on
  `eDP-1` in ChromeOS mode).
- Screenshot comparison against the C bar: the left/center 1000 px are
  pixel-identical; the only differing pixels are the clock digits.
