//! Miscellaneous helpers, ported from `src/util.c`.

use crate::icons;
use crate::ipc;
use crate::model::{BRIGHTNESS_TRANSITION_STEP_NS, BRIGHTNESSCTL_SET_FMT, COORD_FILE_PATH};
use gtk::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// Destroy a GTK widget that we no longer use.
///
/// gtk-rs marks `gtk_widget_destroy` unsafe because the widget pointer must
/// not be used after the call. Callers drop their references immediately.
pub fn destroy_widget(widget: &gtk::Widget) {
    unsafe { widget.destroy() };
}

/// Build the `(ssv)` argument tuple used by `org.freedesktop.DBus.Properties.Set`.
/// A `glib::Variant` inside a tuple is not automatically wrapped, so without
/// `from_variant` this would become `(ssb)`/`(sss)` and D-Bus would reject it.
pub fn property_set_params(interface: &str, property: &str, value: &glib::Variant) -> glib::Variant {
    let wrapped = glib::Variant::from_variant(value);
    glib::Variant::from((interface, property, wrapped))
}

/// C `strstr`-based JSON string extraction. Returns the first quoted string
/// following `key` (the key must include its trailing colon for exact matches).
pub fn json_str(haystack: &str, key: &str, outsz: usize) -> Option<String> {
    let p = haystack.find(key)? + key.len();
    let rest = &haystack[p..];
    let q1 = rest.find('"')?;
    let rest = &rest[q1 + 1..];
    let q2 = rest.find('"')?;
    let mut len = q2;
    if len >= outsz {
        len = outsz.saturating_sub(1);
    }
    Some(rest[..len].to_string())
}

pub fn get_time_ms() -> i64 {
    // CLOCK_MONOTONIC is what the C code uses.
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(Instant::now);
    start.elapsed().as_millis() as i64
}

pub fn setup_transparent_window(win: &impl IsA<gtk::Widget>) {
    let screen = gdk::Screen::default();
    if let Some(screen) = screen {
        if let Some(visual) = screen.rgba_visual() {
            if screen.is_composited() {
                win.as_ref().set_visual(Some(&visual));
            }
        }
    }
    win.as_ref().set_app_paintable(true);
}

pub fn get_volume_icon(vol: f32, muted: bool) -> &'static str {
    if muted || vol == 0.0 {
        icons::ICON_VOLUME_MUTE
    } else if vol <= 33.0 {
        icons::ICON_VOLUME_LOW
    } else if vol <= 66.0 {
        icons::ICON_VOLUME_MEDIUM
    } else {
        icons::ICON_VOLUME_HIGH
    }
}

/// Glob `/sys/class/backlight/*` manually. Returns the first entry joined with
/// `filename`, exactly like the C helper.
pub fn find_backlight_path(filename: &str) -> Option<String> {
    let mut entries: Vec<_> = fs::read_dir("/sys/class/backlight").ok()?.flatten().collect();
    entries.sort_by_key(|e| e.path());
    entries.first().map(|entry| format!("{}/{}", entry.path().display(), filename))
}

pub fn lighten_hex_color(hex: &str, factor: f32) -> String {
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    let parse = |s: &str| u8::from_str_radix(s, 16).ok();
    if hex.len() < 6 {
        return hex.to_string();
    }
    match (parse(&hex[0..2]), parse(&hex[2..4]), parse(&hex[4..6])) {
        (Some(r), Some(g), Some(b)) => {
            let r = (r as f32 + (255.0 - r as f32) * factor) as u32;
            let g = (g as f32 + (255.0 - g as f32) * factor) as u32;
            let b = (b as f32 + (255.0 - b as f32) * factor) as u32;
            format!("#{r:02x}{g:02x}{b:02x}")
        }
        _ => hex.to_string(),
    }
}

thread_local! {
    static CSS_PROVIDERS: RefCell<HashMap<u32, gtk::CssProvider>> = RefCell::new(HashMap::new());
}

/// Keep one provider per priority and reload it, matching `apply_css_from_string`.
pub fn apply_css_from_string(css: &str, priority: u32) {
    CSS_PROVIDERS.with(|providers| {
        let mut providers = providers.borrow_mut();
        let provider = providers.entry(priority).or_insert_with(|| {
            let provider = gtk::CssProvider::new();
            if let Some(screen) = gdk::Screen::default() {
                gtk::StyleContext::add_provider_for_screen(&screen, &provider, priority);
            }
            provider
        });
        if let Err(e) = provider.load_from_data(css.as_bytes()) {
            eprintln!("css: failed to parse stylesheet (priority {priority}): {e}");
        }
    });
}

pub fn apply_forcergbx_bypass(window_title: &str, layer_name: &str) {
    let cmd = format!("keyword windowrule forcergbx,title:^({window_title})$");
    let _ = ipc::hyprctl_request(&cmd);
    let cmd = format!("keyword layerrule forcergbx,{layer_name}");
    let _ = ipc::hyprctl_request(&cmd);
}

pub fn get_current_brightness() -> f32 {
    let actual = find_backlight_path("actual_brightness")
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0);
    let max = find_backlight_path("max_brightness")
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(1);

    if actual == 0 {
        return 0.0;
    }
    let pct = actual as f32 * 100.0 / max as f32;
    if pct < 1.0 {
        1.0
    } else {
        pct
    }
}

pub fn set_brightness(target_pct: f32, transition_ms: i32) {
    let Some(brightness_path) = find_backlight_path("brightness") else {
        eprintln!("CRITICAL: Could not find backlight sysfs paths");
        return;
    };
    let Some(max_path) = find_backlight_path("max_brightness") else {
        eprintln!("CRITICAL: Could not find backlight sysfs paths");
        return;
    };

    let max = fs::read_to_string(&max_path)
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(1);
    let start_raw = fs::read_to_string(&brightness_path)
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0);

    let mut target_raw = (target_pct * max as f32 / 100.0) as i64;
    if target_pct > 0.001 && target_raw == 0 {
        target_raw = 1;
    }

    let mut file = match OpenOptions::new().write(true).open(&brightness_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("FATAL: No write permission to {brightness_path}. Error: {e}");
            eprintln!("HINT: Ensure your user is in the 'video' or 'backlight' group or udev rules are set.");
            return;
        }
    };

    if transition_ms <= 0 {
        let _ = write!(file, "{target_raw}");
        return;
    }

    let my_pid = std::process::id();
    let coord_file: &Path = Path::new(COORD_FILE_PATH);
    if let Ok(mut cf) = File::create(coord_file) {
        let _ = write!(cf, "{my_pid}");
    }

    let start_time = Instant::now();
    let duration = Duration::from_millis(transition_ms as u64);
    let mut last_val = start_raw;

    loop {
        let elapsed = start_time.elapsed();
        if elapsed >= duration {
            break;
        }

        if let Ok(mut cf) = File::open(coord_file) {
            let mut buf = String::new();
            if cf.read_to_string(&mut buf).is_ok() {
                if let Ok(boss_pid) = buf.trim().parse::<u32>() {
                    if boss_pid != my_pid {
                        return;
                    }
                }
            }
        }

        let t = elapsed.as_secs_f64() / duration.as_secs_f64();
        let current_val = start_raw + ((target_raw - start_raw) as f64 * t) as i64;
        if current_val != last_val {
            let _ = file.seek(std::io::SeekFrom::Start(0));
            let _ = write!(file, "{current_val}");
            let _ = file.flush();
            last_val = current_val;
        }

        std::thread::sleep(Duration::from_nanos(BRIGHTNESS_TRANSITION_STEP_NS));
    }

    let _ = file.seek(std::io::SeekFrom::Start(0));
    let _ = write!(file, "{target_raw}");
}

/// Fire-and-forget shell command, equivalent to `g_spawn_command_line_async`.
pub fn spawn_async(cmd: &str) {
    if let Err(e) = glib::spawn_command_line_async(cmd) {
        eprintln!("spawn: failed to run {cmd:?}: {e}");
    }
}

pub fn brightnessctl_set(pct: f32) {
    let cmd = BRIGHTNESSCTL_SET_FMT.replace("{:.0}", &format!("{pct:.0}"));
    spawn_async(&cmd);
}

/// Slider-side effect shared by the quick-settings page and passive popup.
pub fn handle_volume_slider_changed(gui: &std::rc::Rc<crate::state::Gui>, range: &gtk::Range) {
    let val = crate::chromeos_menu::slider_get_actual_value(range) as f32;
    let was_muted = {
        let mut sys = gui.shared.sys();
        gui.shared.last_manual_vol_update.store(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0),
            std::sync::atomic::Ordering::SeqCst,
        );
        sys.vol = val;
        if val > 0.5 && sys.vol_muted {
            sys.vol_muted = false;
            true
        } else {
            false
        }
    };
    if was_muted {
        crate::pulse::pulse_set_mute(gui, false);
    }
    crate::pulse::pulse_set_volume(gui, val);
    crate::widgets::update_widgets_idle(gui);
}

pub fn handle_brightness_slider_changed(gui: &std::rc::Rc<crate::state::Gui>, range: &gtk::Range) {
    let val = crate::chromeos_menu::slider_get_actual_value(range) as f32;
    {
        let mut sys = gui.shared.sys();
        sys.brightness = val;
        gui.shared.last_manual_bright_update.store(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0),
            std::sync::atomic::Ordering::SeqCst,
        );
    }
    brightnessctl_set(val);
    crate::widgets::update_widgets_idle(gui);
}

/// `setsid`-detached launch used by the pinned launcher buttons.
pub fn launch_detached(action: &str) {
    if action.is_empty() {
        return;
    }
    match Command::new("setsid")
        .arg("/bin/sh")
        .arg("-c")
        .arg(action)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(_) => {}
        Err(e) => eprintln!("launcher: could not run {action:?}: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn property_set_params_have_ssv_signature() {
        let value = glib::Variant::from(false);
        let params = property_set_params("org.bluez.Adapter1", "Powered", &value);
        assert_eq!(params.type_().as_str(), "(ssv)");
    }
}
