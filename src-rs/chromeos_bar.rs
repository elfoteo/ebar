//! ChromeOS shelf bar and its CSS. Port of `src/chromeos_bar.c`.

use crate::bar::{connect_bar_destroy, apply_global_css};
use crate::chromeos_launcher::toggle_chromeos_launcher;
use crate::chromeos_menu::{setup_chromeos_menu_toggle, slider_get_display_value, slider_is_updating, slider_set_updating};
use crate::chromeos_popup::{trigger_brightness_popup_idle, trigger_volume_popup_idle};
use crate::icons::*;
use crate::ipc;
use crate::model::SystemData;
use crate::state::{BarWindow, Gui};
use crate::util::{setup_transparent_window, spawn_async};
use crate::widgets::{get_battery_icon, get_wifi_icon, widget_launcher};
use gtk::prelude::*;
use gtk_layer_shell::{Edge, LayerShell};
use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;

fn format_now(fmt: &str) -> String {
    glib::DateTime::now_local()
        .ok()
        .and_then(|dt| dt.format(fmt).ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

pub fn apply_chromeos_css(gui: &Rc<Gui>) {
    let n_bars = gui.windows.borrow().len() as u32;
    let mut cache = gui.chromeos_css.borrow_mut();
    let cfg = &gui.shared.config;
    if cache.css.is_none() || cache.font != cfg.font.family || cache.accent != cfg.chromeos.accent_color || cache.n_bars != n_bars {
        let mut css = String::new();
        css.push_str("* { font-family: \"");
        css.push_str(&cfg.font.family);
        css.push_str("\"; font-weight: 600; background: none; box-shadow: none; border: none; outline: none; -GtkWidget-focus-line-width: 0; -GtkWidget-focus-padding: 0; } ");
        css.push_str("window, .background { background-color: transparent; } ");
        css.push_str("GtkButton { -GtkWidget-focus-padding: 0; -GtkWidget-focus-line-width: 0; } ");

        css.push_str(".cb-pill { background-color: #505153; color: #E8EAED; border-radius: 18px;   padding: 0 8px; font-size: 14px; font-weight: 600; min-height: 36px; } ");
        css.push_str(".cb-pill:hover { background-color: #616264; } ");
        css.push_str(".cb-pill.active { background-color: ");
        css.push_str(&cfg.chromeos.accent_color);
        css.push_str("; color: #202124; } ");
        css.push_str(".cb-pill.active label { color: #202124; } ");
        css.push_str("#cb-date { border-radius: 18px 6px 6px 18px; } ");
        css.push_str("#cb-sys  { border-radius: 6px 18px 18px 6px; } ");

        css.push_str(".cb-circle { background-color: #505153; color: #E8EAED; border-radius: 18px;   min-width: 36px; min-height: 36px; padding: 0; font-size: 14px; font-weight: 600; } ");
        css.push_str(".cb-circle:hover { background-color: #616264; } ");
        css.push_str(".cb-circle-icon { font-size: 16px; } ");
        css.push_str("button { box-shadow: none; outline: none; border-image: none; border: 0px; background-image: none; padding: 0; } ");
        css.push_str("button:hover, button:active, button:checked, button:checked:hover, button:active:hover {   box-shadow: none; outline: none; border-image: none; border: 0px; background-image: none; } ");
        css.push_str(".cb-launcher-btn.active { background-color: ");
        css.push_str(&cfg.chromeos.accent_color);
        css.push_str("; color: #202124; } ");
        css.push_str(".cb-launcher-btn image { box-shadow: none; padding: 0; margin: 0; } ");

        css.push_str(".cb-app-btn { background: transparent; border-radius: 18px;   min-width: 36px; min-height: 36px; padding: 0; margin: 0;   border: none; outline: none; box-shadow: none; transition: none; } ");
        css.push_str(".cb-app-btn image { padding: 0; margin: 0; -gtk-icon-style: requested; } ");
        css.push_str(".cb-app-btn:hover { background-color: #616264; border: none; outline: none; -GtkWidget-focus-line-width: 0; -GtkWidget-focus-padding: 0; } ");
        css.push_str(".cb-app-btn:active { background-color: #616264; border: none; outline: none; -GtkWidget-focus-line-width: 0; -GtkWidget-focus-padding: 0; } ");

        css.push_str(".cb-desk-pill { background-color: #505153; color: #E8EAED; border-radius: 18px;   padding: 0 4px; min-height: 36px; } ");
        css.push_str(".cb-desk-name { background-color: #616264; color: #E8EAED; border-radius: 14px;   font-size: 13px; font-weight: 600; padding: 0 10px; min-height: 28px; } ");
        css.push_str(".cb-desk-arrow { background: transparent; color: #E8EAED; border-radius: 8px;   min-width: 15px; min-height: 20px; margin: 0 0px; padding: 0; font-size: 11px;   border: none; box-shadow: none; font-family: \"JetBrainsMonoNerdFont\"; } ");
        css.push_str(".cb-desk-arrow:hover { background-color: rgba(255,255,255,0.12); } ");
        for bw in gui.windows_snapshot() {
            let b = bw.borrow();
            let geom = b.monitor.geometry();
            css.push_str(&format!(
                "#chromebook-bar-{}-{} {{ background-color: #424348; border-radius: 24px 24px 0 0; padding: 6px; transition: border-radius 200ms ease; }} ",
                geom.x(),
                geom.y()
            ));
            css.push_str(&format!(
                "#chromebook-bar-{}-{}.fullscreen-mode {{ border-radius: 0; }} ",
                geom.x(),
                geom.y()
            ));
        }

        cache.css = Some(css);
        cache.font = cfg.font.family.clone();
        cache.accent = cfg.chromeos.accent_color.clone();
        cache.n_bars = n_bars;
    }

    if let Some(css) = &cache.css {
        crate::util::apply_css_from_string(css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    drop(cache);

    for bw in gui.windows_snapshot() {
        let b = bw.borrow();
        if let Some(cb_box) = &b.cb_box {
            let ctx = cb_box.style_context();
            if b.has_fullscreen {
                ctx.add_class("fullscreen-mode");
            } else {
                ctx.remove_class("fullscreen-mode");
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn chromeos_update_tray(
    gui: &Rc<Gui>,
    bw: &Rc<RefCell<BarWindow>>,
    d: &SystemData,
    time_changed: bool,
    wifi_changed: bool,
    bat_changed: bool,
    kb_changed: bool,
    vol_changed: bool,
    brightness_changed: bool,
    now: i64,
) {
    if time_changed {
        if let Some(label) = bw.borrow().cb_date_label.clone() {
            label.set_text(&format_now("%b %-d"));
        }
    }

    if time_changed || wifi_changed || bat_changed {
        if let Some(label) = bw.borrow().cb_sys_label.clone() {
            let t_buf = format_now("%-I:%M");
            let b_icon = get_battery_icon(d.bat_percent, d.bat_charging);
            let w_icon = if d.wifi_enabled && d.wifi_adapter_exists {
                if d.wifi_connected {
                    get_wifi_icon(d.wifi_strength)
                } else {
                    ICON_WIFI_0
                }
            } else {
                ICON_WIFI_OFF
            };
            let sys_buf = if d.bat_percent >= 0 && d.bat_percent < 20 && !d.bat_charging {
                format!("{t_buf} {w_icon}  <span foreground=\"orange\">{b_icon}</span>")
            } else {
                format!("{t_buf} {w_icon}  {b_icon}")
            };
            label.set_markup(&sys_buf);
        }
    }

    if kb_changed {
        if let Some(label) = bw.borrow().cb_layout_label.clone() {
            if !d.kb_layout.is_empty() {
                label.set_text(&d.kb_layout);
            }
        }
        if let Some(label) = bw.borrow().cb_menu_kb_label.clone() {
            if !d.kb_layout.is_empty() {
                label.set_text(&d.kb_layout);
            }
        }
    }

    if bat_changed {
        if let Some(label) = bw.borrow().cb_menu_bat_label.clone() {
            let text = if d.bat_percent >= 0 {
                let remaining = if !d.bat_time_remaining.is_empty() {
                    d.bat_time_remaining.clone()
                } else if d.bat_charging {
                    "Charging".to_string()
                } else {
                    "Discharging".to_string()
                };
                format!("{}% - {}", d.bat_percent, remaining)
            } else {
                "Battery: N/A".to_string()
            };
            label.set_text(&text);
        }
    }

    if wifi_changed {
        let mut w_icon = ICON_WIFI_OFF;
        let mut w_subtitle = "Off";
        let mut active = false;
        let mut pill_sensitive = true;
        let mut arrow_sensitive = false;

        if !d.wifi_adapter_exists {
            w_subtitle = "No adapter";
            pill_sensitive = false;
        } else {
            arrow_sensitive = true;
            if d.wifi_enabled {
                active = true;
                if d.wifi_connected {
                    w_icon = get_wifi_icon(d.wifi_strength);
                    w_subtitle = if d.wifi_ssid.is_empty() { "Connected" } else { &d.wifi_ssid };
                } else {
                    w_icon = ICON_WIFI_0;
                    w_subtitle = "Disconnected";
                }
            }
        }

        if let Some(pill) = bw.borrow().cb_menu_wifi_pill.clone() {
            let ctx = pill.style_context();
            if active {
                ctx.add_class("cb-menu-pill-active");
            } else {
                ctx.remove_class("cb-menu-pill-active");
            }
            pill.set_sensitive(pill_sensitive);
            if let Some(arrow) = bw.borrow().cb_menu_wifi_arrow.clone() {
                arrow.set_sensitive(arrow_sensitive);
            }
            if let Some(label) = bw.borrow().cb_menu_wifi_subtitle.clone() {
                label.set_text(w_subtitle);
            }
            if let Some(label) = bw.borrow().cb_menu_wifi_icon.clone() {
                label.set_text(w_icon);
            }
        }
    }

    if vol_changed {
        let popup_visible = bw
            .borrow()
            .popup_window
            .as_ref()
            .is_some_and(|p| p.is_visible());
        if popup_visible {
            trigger_volume_popup_idle(bw, gui);
        }
        if let Some(range) = bw.borrow().cb_menu_volume_slider.clone() {
            let ctx = range.style_context();
            if d.vol_muted {
                ctx.add_class("cb-menu-slider-muted");
            } else {
                ctx.remove_class("cb-menu-slider-muted");
            }
            let last_manual = gui.shared.last_manual_vol_update.load(std::sync::atomic::Ordering::SeqCst);
            if !slider_is_updating(&range) && now - last_manual > 1 {
                slider_set_updating(&range, true);
                range.set_value(slider_get_display_value(&range, d.visual_volume as f64));
                slider_set_updating(&range, false);
            }
        }
    }

    if brightness_changed {
        let popup_visible = bw
            .borrow()
            .popup_window
            .as_ref()
            .is_some_and(|p| p.is_visible());
        if popup_visible {
            trigger_brightness_popup_idle(bw, gui);
        }
        if let Some(range) = bw.borrow().cb_menu_brightness_slider.clone() {
            let last_manual = gui.shared.last_manual_bright_update.load(std::sync::atomic::Ordering::SeqCst);
            if !slider_is_updating(&range) && now - last_manual > 1 {
                slider_set_updating(&range, true);
                range.set_value(slider_get_display_value(&range, d.visual_brightness as f64));
                slider_set_updating(&range, false);
            }
        }
    }
}

pub fn chromeos_launcher_set_circle_color(bw: &Rc<RefCell<BarWindow>>, r: f64, g: f64, b: f64) {
    let image = {
        let b = bw.borrow();
        match &b.cb_launcher_circle_img {
            Some(img) => img.clone(),
            None => return,
        }
    };
    let size = 15;
    let surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, size, size);
    let Ok(surface) = surface else {
        eprintln!("chromeos: cannot create launcher circle surface: {surface:?}");
        return;
    };
    let cr = gtk::cairo::Context::new(&surface);
    let Ok(cr) = cr else {
        eprintln!("chromeos: cannot create launcher circle context: {cr:?}");
        return;
    };
    cr.set_operator(gtk::cairo::Operator::Clear);
    let _ = cr.paint();
    cr.set_operator(gtk::cairo::Operator::Over);
    cr.set_line_width(2.0);
    cr.set_source_rgb(r, g, b);
    cr.arc(size as f64 / 2.0, size as f64 / 2.0, (size as f64 - 2.0) / 2.0, 0.0, 2.0 * PI);
    let _ = cr.stroke();

    if let Some(pix) = gdk::pixbuf_get_from_surface(&surface, 0, 0, size, size) {
        image.set_from_pixbuf(Some(&pix));
    }
}

fn make_circle_image(r: f64, g: f64, b: f64) -> Option<gtk::Image> {
    let size = 15;
    let surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, size, size).ok()?;
    let cr = gtk::cairo::Context::new(&surface).ok()?;
    cr.set_operator(gtk::cairo::Operator::Clear);
    let _ = cr.paint();
    cr.set_operator(gtk::cairo::Operator::Over);
    cr.set_source_rgb(r, g, b);
    cr.set_line_width(2.0);
    cr.arc(size as f64 / 2.0, size as f64 / 2.0, (size as f64 - 2.0) / 2.0, 0.0, 2.0 * PI);
    let _ = cr.stroke();
    let pix = gdk::pixbuf_get_from_surface(&surface, 0, 0, size, size)?;
    Some(gtk::Image::from_pixbuf(Some(&pix)))
}

pub fn create_chromeos_bar_window(monitor: &gdk::Monitor, gui: &Rc<Gui>) {
    let win = gtk::Window::new(gtk::WindowType::Toplevel);
    setup_transparent_window(&win);

    win.init_layer_shell();
    win.set_monitor(monitor);
    win.set_namespace("ebar");
    win.set_anchor(Edge::Bottom, true);
    win.set_anchor(Edge::Left, true);
    win.set_anchor(Edge::Right, true);
    win.auto_exclusive_zone_enable();

    let geom = monitor.geometry();
    let bw = Rc::new(RefCell::new(BarWindow::new(
        win.clone(),
        monitor.clone(),
        std::sync::Arc::clone(&gui.shared),
    )));
    bw.borrow_mut().has_fullscreen = ipc::check_fullscreen_on_monitor(geom.x(), geom.y());

    let cb_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    cb_box.set_widget_name(&format!("chromebook-bar-{}-{}", geom.x(), geom.y()));
    cb_box.set_halign(gtk::Align::Fill);
    bw.borrow_mut().cb_box = Some(cb_box.clone());

    // Far-left launcher button.
    let btn_o = gtk::Button::new();
    btn_o.set_relief(gtk::ReliefStyle::None);
    btn_o.style_context().add_class("cb-circle");
    btn_o.style_context().add_class("cb-launcher-btn");
    {
        let img = make_circle_image(0xe8 as f64 / 255.0, 0xea as f64 / 255.0, 0xed as f64 / 255.0)
            .unwrap_or_else(|| gtk::Image::from_icon_name(Some("application-x-executable"), gtk::IconSize::Dnd));
        img.set_halign(gtk::Align::Center);
        img.set_valign(gtk::Align::Center);
        btn_o.add(&img);
        bw.borrow_mut().cb_launcher_circle_img = Some(img);
    }
    {
        let weak_bw = Rc::downgrade(&bw);
        let weak_gui = Rc::downgrade(gui);
        btn_o.connect_clicked(move |_| {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                toggle_chromeos_launcher(&bw, &gui);
            }
        });
    }
    bw.borrow_mut().cb_launcher_btn = Some(btn_o.clone());

    // Left: desk switcher.
    let desk_pill = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    desk_pill.style_context().add_class("cb-desk-pill");

    let desk_name = gtk::Label::new(Some("Desk 1"));
    desk_name.style_context().add_class("cb-desk-name");
    desk_name.set_valign(gtk::Align::Center);
    bw.borrow_mut().cb_desk_label = Some(desk_name.clone());

    let btn_prev = gtk::Button::with_label(ICON_CHEVRON_LEFT);
    btn_prev.set_relief(gtk::ReliefStyle::None);
    btn_prev.set_valign(gtk::Align::Center);
    btn_prev.style_context().add_class("cb-desk-arrow");
    btn_prev.connect_clicked(|_| {
        if let Some(res) = ipc::hyprctl_request("dispatch workspace e-1") {
            drop(res);
        }
    });

    let btn_next = gtk::Button::with_label(ICON_CHEVRON_RIGHT);
    btn_next.set_relief(gtk::ReliefStyle::None);
    btn_next.set_valign(gtk::Align::Center);
    btn_next.style_context().add_class("cb-desk-arrow");
    btn_next.connect_clicked(|_| {
        if let Some(res) = ipc::hyprctl_request("dispatch workspace e+1") {
            drop(res);
        }
    });

    desk_pill.pack_start(&desk_name, false, false, 0);
    desk_pill.pack_start(&btn_prev, false, false, 0);
    desk_pill.pack_start(&btn_next, false, false, 0);

    // Center: app launcher.
    let c_box = widget_launcher(&bw, gui);

    // Right: system tray.
    let r_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let btn_clip = gtk::Button::with_label(ICON_CLIPBOARD);
    btn_clip.style_context().add_class("cb-circle");
    btn_clip.style_context().add_class("cb-circle-icon");

    let btn_us = gtk::Button::with_label("US");
    btn_us.style_context().add_class("cb-circle");
    bw.borrow_mut().cb_layout_label = btn_us.child().and_then(|w| w.downcast::<gtk::Label>().ok());

    let btn_pen = gtk::Button::with_label(ICON_PEN);
    btn_pen.style_context().add_class("cb-circle");
    btn_pen.style_context().add_class("cb-circle-icon");

    let btn_date = gtk::Button::with_label("May 14");
    btn_date.style_context().add_class("cb-pill");
    btn_date.set_widget_name("cb-date");
    bw.borrow_mut().cb_date_label = btn_date.child().and_then(|w| w.downcast::<gtk::Label>().ok());

    let btn_sys = gtk::Button::with_label(&format!("9:29 {ICON_WIFI_4}  {ICON_BATTERY_100}"));
    btn_sys.style_context().add_class("cb-pill");
    btn_sys.set_widget_name("cb-sys");
    bw.borrow_mut().cb_sys_label = btn_sys.child().and_then(|w| w.downcast::<gtk::Label>().ok());

    let date_sys_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    date_sys_box.pack_start(&btn_date, false, false, 0);
    date_sys_box.pack_start(&btn_sys, false, false, 0);

    r_box.pack_start(&btn_clip, false, false, 0);
    r_box.pack_start(&btn_us, false, false, 0);
    r_box.pack_start(&btn_pen, false, false, 0);
    r_box.pack_start(&date_sys_box, false, false, 0);

    // Assemble.
    let l_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    cb_box.pack_start(&btn_o, false, false, 0);
    cb_box.pack_start(&l_spacer, true, true, 0);
    cb_box.pack_start(&desk_pill, false, false, 0);
    cb_box.set_center_widget(Some(&c_box));
    cb_box.pack_end(&r_box, false, false, 0);

    win.add(&cb_box);
    gui.windows.borrow_mut().push(Rc::clone(&bw));
    connect_bar_destroy(&win, &bw, gui);

    setup_chromeos_menu_toggle(&bw, gui);
    win.show_all();

    // Keep the global CSS function referenced from here as in the C file.
    let _ = apply_global_css;
    let _ = spawn_async;
}
