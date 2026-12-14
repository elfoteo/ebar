//! ebar - Rust port of the Hyprland bar. Entry point and application wiring.

mod bar;
mod bluetooth;
mod chromeos_bar;
mod chromeos_calendar;
mod chromeos_launcher;
mod chromeos_menu;
mod chromeos_menu_brightness_nightlight;
mod chromeos_menu_leds;
mod chromeos_menu_quick_settings;
mod chromeos_menu_wifi;
mod chromeos_popup;
mod config;
mod extra_events;
mod icons;
mod ipc;
mod media;
mod metrics;
mod model;
mod nightlight;
mod pulse;
mod state;
mod util;
mod widgets;
mod wifi;

use crate::config::{config_load, c_atof};
use crate::model::{
    BarMode, UpdateMsg, BRIGHTNESS_LAST_FILE_PATH, COORD_FILE_PATH, EXTRA_EVENTS_SOCK_PATH,
};
use crate::state::{Gui, Shared};
use gtk::prelude::*;
use std::fs;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

fn cli_brightness(args: &[String]) -> i32 {
    let cfg = config_load();
    let mut cur = util::get_current_brightness();

    if let Ok(meta) = fs::metadata(BRIGHTNESS_LAST_FILE_PATH) {
        if let Ok(modified) = meta.modified() {
            if SystemTime::now()
                .duration_since(modified)
                .map(|d| d < Duration::from_secs(2))
                .unwrap_or(false)
            {
                if let Ok(text) = fs::read_to_string(BRIGHTNESS_LAST_FILE_PATH) {
                    cur = c_atof(&text) as f32;
                }
            }
        }
    }

    if cfg.brightness.levels.is_empty() {
        eprintln!("No brightness levels configured");
        return 1;
    }
    let target = match args.get(2).map(String::as_str) {
        Some("raise") => {
            let mut target = cfg.brightness.levels[0];
            for i in 0..cfg.brightness.levels.len() {
                if cur >= cfg.brightness.levels[i] - 0.1 {
                    target = cfg.brightness.levels[if i > 0 { i - 1 } else { 0 }];
                    break;
                }
            }
            target
        }
        Some("lower") => {
            let mut target = *cfg.brightness.levels.last().unwrap();
            for i in 0..cfg.brightness.levels.len() {
                if cur > cfg.brightness.levels[i] + 0.5 {
                    target = cfg.brightness.levels[i];
                    break;
                }
            }
            target
        }
        _ => {
            eprintln!("Usage: ebar --togglefloat | ebar --brightness raise|lower");
            return 1;
        }
    };

    if let Err(e) = fs::write(BRIGHTNESS_LAST_FILE_PATH, format!("{target:.2}")) {
        eprintln!("brightness: cannot save logical target: {e}");
    }

    ipc::send_to_ebar(&format!("brightness>>{target:.2}\n"));
    util::set_brightness(target, cfg.brightness.transition_ms);
    0
}

fn handle_update(gui: &Rc<Gui>, msg: UpdateMsg) {
    match msg {
        UpdateMsg::Widgets => widgets::update_widgets_idle(gui),
        UpdateMsg::Workspace => bar::update_ws_idle(gui),
        UpdateMsg::Fullscreen => bar::fullscreen_css(gui),
        UpdateMsg::Layout => {
            ipc::fetch_layout_into(&gui.shared);
            widgets::update_widgets_idle(gui);
        }
        UpdateMsg::VolumePopup => {
            for bw in gui.windows_snapshot() {
                chromeos_popup::trigger_volume_popup_idle(&bw, gui);
            }
        }
        UpdateMsg::BrightnessPopup => {
            for bw in gui.windows_snapshot() {
                chromeos_popup::trigger_brightness_popup_idle(&bw, gui);
            }
        }
        UpdateMsg::WifiMenuRefresh => chromeos_menu_wifi::chromeos_menu_refresh_wifi_list_if_open(gui),
        UpdateMsg::CloseMenus => {
            chromeos_menu::close_all_chromeos_menus(gui);
            chromeos_launcher::close_all_chromeos_launchers(gui);
            chromeos_calendar::close_all_chromeos_calendars(gui);
        }
        UpdateMsg::AsyncDone { token, outcome } => {
            let callback = gui.async_callbacks.borrow_mut().remove(&token);
            if let Some(callback) = callback {
                callback(outcome);
            }
        }
    }
}

fn run_gui() {
    if let Err(e) = gtk::init() {
        eprintln!("ebar: failed to initialize GTK: {e}");
        std::process::exit(1);
    }

    let mut cfg = config_load();
    if cfg.mode == BarMode::ChromeOs {
        cfg.font.family = "Noto Sans".to_string();
    }

    let (tx, rx) = async_channel::unbounded::<UpdateMsg>();
    let shared = Arc::new(Shared {
        config: cfg,
        sys: Mutex::new(model::SystemData::default()),
        active_workspace: AtomicI32::new(0),
        ws_win_count: Mutex::new([0; model::MAX_WORKSPACES + 1]),
        window_map: Mutex::new(std::collections::HashMap::new()),
        has_fullscreen: AtomicBool::new(false),
        last_manual_vol_update: AtomicI64::new(0),
        last_manual_bright_update: AtomicI64::new(0),
        tx,
        nm: Mutex::new(None),
        shutdown: AtomicBool::new(false),
        next_token: AtomicU64::new(0),
    });

    ipc::sync_initial_state(&shared);
    let gui = Gui::new(Arc::clone(&shared));
    *gui.app_list.borrow_mut() = gio::AppInfo::all();

    nightlight::nightlight_init(&gui);
    bar::apply_global_css(&gui);
    {
        let (brightness, vol) = {
            let sys = shared.sys();
            (sys.brightness, sys.vol)
        };
        let mut sys = shared.sys();
        sys.visual_brightness = brightness;
        sys.visual_volume = vol;
    }

    if let Some(display) = gdk::Display::default() {
        for i in 0..display.n_monitors() {
            if let Some(monitor) = display.monitor(i) {
                bar::create_bar_window(&monitor, &gui);
            }
        }

        {
            let weak = Rc::downgrade(&gui);
            display.connect_monitor_added(move |_display, monitor| {
                if let Some(gui) = weak.upgrade() {
                    bar::create_bar_window(monitor, &gui);
                    widgets::update_widgets_idle_reset(&gui);
                    let weak = Rc::downgrade(&gui);
                    glib::idle_add_local_once(move || {
                        if let Some(gui) = weak.upgrade() {
                            widgets::update_widgets_idle(&gui);
                        }
                    });
                }
            });
        }
        {
            let weak = Rc::downgrade(&gui);
            display.connect_monitor_removed(move |_display, monitor| {
                if let Some(gui) = weak.upgrade() {
                    for bw in gui.windows_snapshot() {
                        if bw.borrow().monitor == *monitor {
                            if let Some(window) = bw.borrow().window.clone() {
                                window.close();
                            }
                            break;
                        }
                    }
                }
            });
        }
    } else {
        eprintln!("ebar: no GDK display available");
    }

    if shared.config.mode == BarMode::ChromeOs {
        chromeos_menu::chromeos_menu_apply_css(&gui);
        chromeos_bar::apply_chromeos_css(&gui);
    }

    wifi::wifi_init(&shared);
    pulse::pulse_init(&gui);
    widgets::update_widgets_idle(&gui);
    bar::ensure_anim_timer(&gui);

    {
        let gui = Rc::clone(&gui);
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                handle_update(&gui, msg);
            }
        });
    }

    {
        let shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("ipc".into())
            .spawn(move || ipc::ipc_thread_func(shared))
            .ok();
    }
    {
        let shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("metrics".into())
            .spawn(move || metrics::metrics_thread_func(shared))
            .ok();
    }
    {
        let shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("media".into())
            .spawn(move || media::media_thread_func(shared))
            .ok();
    }
    {
        let shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("extra-events".into())
            .spawn(move || extra_events::extra_events_thread_func(shared))
            .ok();
    }

    gtk::main();

    shared.shutdown.store(true, Ordering::SeqCst);
    pulse::pulse_cleanup(&gui);
    wifi::wifi_cleanup(&shared);
    let _ = fs::remove_file(EXTRA_EVENTS_SOCK_PATH);
    let _ = fs::remove_file(COORD_FILE_PATH);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 {
        if args[1] == "--togglefloat" {
            let _ = Command::new("sh")
                .arg("-c")
                .arg("hyprctl dispatch \"hl.dsp.window.float({ action = 'toggle' })\"")
                .status();
            ipc::send_to_ebar("togglefloating\n");
            return;
        } else if args[1] == "--brightness" && args.len() > 2 {
            std::process::exit(cli_brightness(&args));
        } else {
            eprintln!("Usage: ebar --togglefloat | ebar --brightness raise|lower");
            std::process::exit(1);
        }
    }

    run_gui();
}
