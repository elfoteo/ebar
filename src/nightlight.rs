//! hyprsunset IPC and persistent night-light state. Port of `src/nightlight.c`.

use crate::model::{
    UpdateMsg, NIGHTLIGHT_DEFAULT_LEVEL, NIGHTLIGHT_STATE_FILE_PATH,
};
use crate::state::Gui;
use crate::widgets::update_widgets_idle;
use glib::ControlFlow;
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::time::Duration;

pub fn nightlight_save_state(active: bool, level: i32) {
    let content = format!("{} {}", active as i32, level);
    if let Err(e) = fs::write(NIGHTLIGHT_STATE_FILE_PATH, content) {
        eprintln!("nightlight: cannot save state: {e}");
    }
}

/// Returns `(active, level)`.
pub fn nightlight_load_state() -> (bool, i32) {
    let Ok(data) = fs::read_to_string(NIGHTLIGHT_STATE_FILE_PATH) else {
        return (false, 0);
    };
    let mut it = data.split_whitespace();
    let first = it.next().and_then(|s| s.parse::<i32>().ok());
    let second = it.next().and_then(|s| s.parse::<i32>().ok());
    match (first, second) {
        (Some(act), Some(level)) => (act != 0, level),
        (Some(level), None) => (false, level),
        _ => (false, 0),
    }
}

fn nightlight_ipc(cmd: &str) -> bool {
    let Some(sig) = env::var("HYPRLAND_INSTANCE_SIGNATURE").ok() else {
        return false;
    };
    let run = env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/run/user/1000".to_string());
    let path = format!("{run}/hypr/{sig}/.hyprsunset.sock");

    let mut stream = match UnixStream::connect(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("nightlight: cannot connect to hyprsunset socket: {e}");
            return false;
        }
    };
    let msg = format!("{cmd}\n");
    if let Err(e) = stream.write_all(msg.as_bytes()) {
        eprintln!("nightlight: write failed: {e}");
        return false;
    }
    let mut buf = [0u8; 64];
    let _ = stream.read(&mut buf);
    true
}

fn schedule_retry(gui: &Rc<Gui>) {
    if gui.nightlight_retry_tag.borrow().is_some() {
        return;
    }
    gui.nightlight_retries.set(0);
    let weak = Rc::downgrade(gui);
    let id = glib::timeout_add_local(Duration::from_millis(2000), move || {
        let Some(gui) = weak.upgrade() else {
            return ControlFlow::Break;
        };
        nightlight_retry_cb(&gui)
    });
    *gui.nightlight_retry_tag.borrow_mut() = Some(id);
}

fn nightlight_handle_ipc_result(gui: &Rc<Gui>, ok1: bool, ok2: bool) {
    let err = !(ok1 && ok2);
    {
        let mut sys = gui.shared.sys();
        sys.nightlight_error = err;
        sys.nightlight_retrying = err;
    }
    if err {
        schedule_retry(gui);
    } else {
        gui.nightlight_retries.set(0);
    }
}

pub fn nightlight_apply(gui: &Rc<Gui>) {
    let (level, t_max, t_min, g_max, g_min, curve) = {
        let sys = gui.shared.sys();
        let cfg = &gui.shared.config.nightlight;
        (
            sys.nightlight_level,
            cfg.temp_max,
            cfg.temp_min,
            cfg.gamma_max,
            cfg.gamma_min,
            cfg.curve.clone(),
        )
    };

    let mut t = level as f64 / 100.0;
    if curve != "linear" {
        t = t * t * (3.0 - 2.0 * t);
    }

    let temp = (t_max as f64 - (t_max - t_min) as f64 * t) as i32;
    let gamma = g_max - (g_max - g_min) * t;

    let ok1 = nightlight_ipc(&format!("temperature {temp}"));
    let ok2 = nightlight_ipc(&format!("gamma {gamma:.0}"));
    nightlight_handle_ipc_result(gui, ok1, ok2);
}

pub fn nightlight_reset(gui: &Rc<Gui>) {
    let ok1 = nightlight_ipc("temperature 6500");
    let ok2 = nightlight_ipc("gamma 100");
    nightlight_handle_ipc_result(gui, ok1, ok2);
}

fn nightlight_retry_cb(gui: &Rc<Gui>) -> ControlFlow {
    let active = gui.shared.sys().nightlight_on;
    if active {
        nightlight_apply(gui);
    } else {
        nightlight_reset(gui);
    }

    let err = gui.shared.sys().nightlight_error;
    if !err {
        gui.shared.sys().nightlight_retrying = false;
        *gui.nightlight_retry_tag.borrow_mut() = None;
        gui.nightlight_retries.set(0);
        update_widgets_idle(gui);
        return ControlFlow::Break;
    }

    let retries = gui.nightlight_retries.get() + 1;
    gui.nightlight_retries.set(retries);
    if retries >= 5 {
        gui.shared.sys().nightlight_retrying = false;
        *gui.nightlight_retry_tag.borrow_mut() = None;
        gui.nightlight_retries.set(0);
        update_widgets_idle(gui);
        return ControlFlow::Break;
    }
    ControlFlow::Continue
}

pub fn nightlight_init(gui: &Rc<Gui>) {
    let (active, mut level) = nightlight_load_state();
    if level <= 0 {
        level = NIGHTLIGHT_DEFAULT_LEVEL;
    }

    {
        let mut sys = gui.shared.sys();
        sys.nightlight_last_level = level;
        sys.nightlight_on = active;
        sys.nightlight_level = if active { level } else { 0 };
    }

    if active {
        nightlight_apply(gui);
    } else {
        nightlight_reset(gui);
    }
}

pub fn nightlight_set_level(gui: &Rc<Gui>, level: i32) {
    let level = level.clamp(0, 100);
    let last;
    {
        let mut sys = gui.shared.sys();
        sys.nightlight_level = level;
        sys.nightlight_on = level > 0;
        if level > 0 {
            sys.nightlight_last_level = level;
            last = level;
        } else {
            last = sys.nightlight_last_level;
        }
        drop(sys);
        if level > 0 {
            nightlight_save_state(true, last);
        } else {
            nightlight_save_state(false, last);
        }
    }

    if level > 0 {
        nightlight_apply(gui);
    } else {
        nightlight_reset(gui);
    }
    update_widgets_idle(gui);
}

/// Used by widgets when the user scrolls the nightlight icon.
pub fn nightlight_scroll(gui: &Rc<Gui>, old_level: i32, new_level: i32) {
    if new_level > 0 {
        nightlight_save_state(true, new_level);
        nightlight_apply(gui);
    } else if old_level > 0 {
        nightlight_save_state(false, gui.shared.sys().nightlight_last_level);
        nightlight_reset(gui);
    }
    update_widgets_idle(gui);
}

// Keep the enum import used even if the compiler cannot see it through the
// module boundary.
const _: Option<UpdateMsg> = None;
