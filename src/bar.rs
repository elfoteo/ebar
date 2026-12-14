//! Bar window creation, island drawing and global CSS. Port of `src/bar.c`.

use crate::chromeos_bar::{apply_chromeos_css, create_chromeos_bar_window};
use crate::model::{BarMode, BarPosition, UpdateMsg};
use crate::state::{BarWindow, Gui};
use crate::util::setup_transparent_window;
use crate::widgets::{
    widget_bluetooth, widget_brightness, widget_clock, widget_launcher, widget_media, widget_metrics,
    widget_nightlight, widget_volume, widget_workspaces,
};
use gtk::prelude::*;
use gtk_layer_shell::{Edge, LayerShell};
use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::{Rc, Weak};
use std::time::Duration;

fn on_island_draw(widget: &gtk::Widget, cr: &gtk::cairo::Context, gui: &Rc<Gui>, pos: i32) -> glib::Propagation {
    let alloc = widget.allocation();
    let w = alloc.width() as f64;
    let h = alloc.height() as f64;
    let r = gui.shared.config.border_radius as f64;

    cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    cr.set_operator(gtk::cairo::Operator::Source);
    let _ = cr.paint();
    cr.set_operator(gtk::cairo::Operator::Over);

    let color = gdk::RGBA::parse(&gui.shared.config.colors.background)
        .unwrap_or_else(|_| gdk::RGBA::new(0.0, 0.0, 0.0, 0.2));
    cr.set_source_rgba(color.red(), color.green(), color.blue(), color.alpha());

    cr.new_path();

    if gui.shared.config.mode == BarMode::Floating {
        cr.arc(r, r, r, PI, 3.0 * PI / 2.0);
        cr.arc(w - r, r, r, 3.0 * PI / 2.0, 2.0 * PI);
        cr.arc(w - r, h - r, r, 0.0, PI / 2.0);
        cr.arc(r, h - r, r, PI / 2.0, PI);
    } else {
        if gui.shared.config.position == BarPosition::Top {
            cr.save().ok();
            cr.translate(0.0, h);
            cr.scale(1.0, -1.0);
        }

        if pos == 1 {
            cr.move_to(0.0, 0.0);
        } else {
            cr.move_to(2.0 * r, 0.0);
        }

        if pos == 3 {
            cr.line_to(w, 0.0);
            cr.line_to(w, h);
        } else {
            cr.line_to(w - 2.0 * r, 0.0);
            cr.arc(w - 2.0 * r, r, r, -PI / 2.0, 0.0);
            cr.line_to(w - r, h - r);
            cr.arc_negative(w, h - r, r, PI, PI / 2.0);
        }

        if pos == 1 {
            cr.line_to(0.0, h);
            cr.line_to(0.0, 0.0);
        } else {
            cr.line_to(0.0, h);
            cr.arc_negative(0.0, h - r, r, PI / 2.0, 0.0);
            cr.line_to(r, r);
            cr.arc(2.0 * r, r, r, PI, 3.0 * PI / 2.0);
        }

        if gui.shared.config.position == BarPosition::Top {
            cr.restore().ok();
        }
    }

    cr.close_path();
    let _ = cr.fill();
    glib::Propagation::Proceed
}

pub fn apply_global_css(gui: &Rc<Gui>) {
    let cfg = &gui.shared.config;

    if cfg.mode == BarMode::ChromeOs {
        apply_chromeos_css(gui);
        return;
    }

    let bar_radius = if cfg.mode == BarMode::Floating { cfg.border_radius } else { 0 };
    let bar_bg = if cfg.mode == BarMode::Island { "transparent" } else { &cfg.colors.background };
    let vol_label_size = if cfg.volume.show_percent { "14px" } else { "22px" };

    let mut css = String::new();
    css.push_str("* { font-family: \"");
    css.push_str(&cfg.font.family);
    css.push_str("\"; background: none; box-shadow: none; border: none; } ");
    css.push_str("window, .background { background-color: transparent; } ");
    css.push_str("#main-container { background-color: ");
    css.push_str(bar_bg);
    css.push_str("; border-radius: ");
    css.push_str(&bar_radius.to_string());
    css.push_str("px; } ");

    css.push_str(".workspace-label { font-size: 8px; padding: 8px; min-width: 24px; min-height: 24px;   margin-left: 0px; margin-right: 0px; color: ");
    css.push_str(&cfg.colors.foreground);
    css.push_str("; border-radius: 999px; } ");
    css.push_str(".workspace-label:first-child { margin-left: 10px; } ");
    css.push_str(".workspace-occupied { color: ");
    css.push_str(&cfg.colors.foreground);
    css.push_str("; } ");
    css.push_str(".workspace-active { background-color: rgba(255,255,255,0.2); color: ");
    css.push_str(&cfg.colors.foreground);
    css.push_str("; } ");

    css.push_str("#clock-time { font-size: 14px; font-weight: normal; color: ");
    css.push_str(&cfg.colors.foreground);
    css.push_str("; } ");
    css.push_str("#clock-date { font-size: 14px; font-weight: normal; color: ");
    css.push_str(&cfg.colors.foreground);
    css.push_str("; } ");

    css.push_str(".metric-icon { font-size: 14px; color: rgba(255,255,255,0.7);   margin: 0px 0px 0px 6px; padding: 0; } ");
    css.push_str(".metric-scale { padding: 0; margin: 0; } ");
    css.push_str(".metric-scale slider { all: unset; min-width: 0; min-height: 0; opacity: 0; } ");
    css.push_str(".metric-scale trough highlight { background-color: ");
    css.push_str(&cfg.colors.accent);
    css.push_str("; border-radius: 10px;   min-height: 3px; margin: 0; padding: 0; } ");
    css.push_str(".metric-scale trough { background-color: #4e4e4e; border-radius: 50px;   min-height: 3px; min-width: 55px; margin: 2px 12px; padding: 0; } ");
    css.push_str(".metric-label { font-size: 12px; color: ");
    css.push_str(&cfg.colors.foreground);
    css.push_str("; margin: 0 8px; } ");

    css.push_str(".volume-btn { background-color: transparent; border-radius: 999px;   padding: 0; margin: 0 10px; font-size: ");
    css.push_str(vol_label_size);
    css.push_str("; color: ");
    css.push_str(&cfg.colors.foreground);
    css.push_str("; } ");
    css.push_str(".volume-btn.vol-high { margin-left: 6px; } ");

    css.push_str(".nightlight-btn { background-color: transparent; border-radius: 999px;   padding: 0; margin: 0 6px; font-size: 20px; color: ");
    css.push_str(&cfg.colors.foreground);
    css.push_str("; } ");
    css.push_str(".nightlight-btn.nightlight-on { margin-left: 4px; margin-top: -1px; } ");
    css.push_str(".nightlight-btn.nightlight-off { margin-left: 3px; margin-top: -1px; } ");
    css.push_str(".nightlight-btn.nightlight-error { color: #e05555; margin-left: 4px; margin-top: -1px; } ");
    css.push_str(".nightlight-btn.nightlight-retrying { color: #e08855; margin-left: 4px; margin-top: -1px; } ");

    css.push_str(".bluetooth-btn { background-color: transparent; border-radius: 999px;   padding: 0; margin: 0 6px; font-size: 20px; color: ");
    css.push_str(&cfg.colors.foreground);
    css.push_str("; } ");
    css.push_str(".bluetooth-btn.bluetooth-on { } ");
    css.push_str(".bluetooth-btn.bluetooth-off { } ");

    css.push_str(".media-box { background-color: ");
    css.push_str(if cfg.media.background { "rgba(0,0,0,0.2)" } else { "transparent" });
    css.push_str(";   padding: 0 ");
    css.push_str(if cfg.media.background { "5px" } else { "0px" });
    css.push_str("; border-radius: 20px; } ");
    css.push_str(".media-box button { color: ");
    css.push_str(&cfg.colors.foreground);
    css.push_str("; background: none; font-size: 22px;   padding: 0 4px; margin: 0 8px; min-height: 24px; } ");
    css.push_str(".media-box button:hover, .media-box button:hover label { color: ");
    css.push_str(&cfg.colors.accent);
    css.push_str("; } ");
    css.push_str(".media-title-label { font-size: 12px; color: ");
    css.push_str(&cfg.colors.foreground);
    css.push_str(";   margin-right: 12px; margin-left: 4px; } ");
    css.push_str(".media-artist-label { font-size: 10px; color: ");
    css.push_str(&cfg.colors.dim_foreground);
    css.push_str(";   margin-right: 12px; margin-left: 4px; } ");
    css.push_str(".media-sep { background-color: rgba(255,255,255,0.2); min-width: 1px; margin: 4px 8px; } ");

    crate::util::apply_css_from_string(&css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

fn add_widgets_to_box(bx: &gtk::Box, csv: &str, bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    for token in csv.split(',') {
        let token = token.trim_matches(|c| c == ' ' || c == '\n' || c == '\r');
        if token.is_empty() {
            continue;
        }
        let widget: Option<gtk::Widget> = match token {
            "workspaces" => Some(widget_workspaces(bw, gui)),
            "clock" => Some(widget_clock(bw)),
            "media" => Some(widget_media(bw, gui)),
            "volume" => Some(widget_volume(bw, gui)),
            "metrics" => Some(widget_metrics(bw, gui)),
            "nightlight" => Some(widget_nightlight(bw, gui)),
            "bluetooth" => Some(widget_bluetooth(bw, gui)),
            "brightness" => Some(widget_brightness(bw, gui)),
            "launcher" => Some(widget_launcher(bw, gui)),
            _ => None,
        };
        if let Some(widget) = widget {
            bx.pack_start(&widget, false, false, 0);
        }
    }
}

pub fn create_bar_window(monitor: &gdk::Monitor, gui: &Rc<Gui>) {
    if gui.shared.config.mode == BarMode::ChromeOs {
        create_chromeos_bar_window(monitor, gui);
        return;
    }

    let win = gtk::Window::new(gtk::WindowType::Toplevel);
    setup_transparent_window(&win);

    win.init_layer_shell();
    win.set_monitor(monitor);
    win.set_namespace("ebar");

    let v_edge = if gui.shared.config.position == BarPosition::Top {
        Edge::Top
    } else {
        Edge::Bottom
    };
    win.set_anchor(v_edge, true);
    win.set_anchor(Edge::Left, true);
    win.set_anchor(Edge::Right, true);

    if gui.shared.config.mode == BarMode::Floating {
        win.set_layer_shell_margin(v_edge, gui.shared.config.margin);
        win.set_layer_shell_margin(Edge::Left, gui.shared.config.margin);
        win.set_layer_shell_margin(Edge::Right, gui.shared.config.margin);
    }
    win.auto_exclusive_zone_enable();

    let bw = Rc::new(RefCell::new(BarWindow::new(win.clone(), monitor.clone(), std::sync::Arc::clone(&gui.shared))));

    let hbox = gtk::Box::new(gtk::Orientation::Horizontal, gui.shared.config.spacing);
    if gui.shared.config.mode != BarMode::Island {
        hbox.set_margin_top(gui.shared.config.padding_v);
        hbox.set_margin_bottom(gui.shared.config.padding_v);
        hbox.set_margin_start(gui.shared.config.padding_h);
        hbox.set_margin_end(gui.shared.config.padding_h);
    }

    let left_box = gtk::Box::new(gtk::Orientation::Horizontal, gui.shared.config.spacing);
    let center_box = gtk::Box::new(gtk::Orientation::Horizontal, gui.shared.config.spacing);
    let right_box = gtk::Box::new(gtk::Orientation::Horizontal, gui.shared.config.spacing);

    add_widgets_to_box(&left_box, &gui.shared.config.left.widgets, &bw, gui);
    add_widgets_to_box(&center_box, &gui.shared.config.center.widgets, &bw, gui);
    add_widgets_to_box(&right_box, &gui.shared.config.right.widgets, &bw, gui);

    {
        let mut b = bw.borrow_mut();
        b.left_box = Some(left_box.clone());
        b.center_box = Some(center_box.clone());
        b.right_box = Some(right_box.clone());
    }

    if gui.shared.config.mode == BarMode::Island {
        let dh = gui.shared.config.padding_h;
        let br = gui.shared.config.border_radius;
        let sections: [(gtk::Box, i32, i32, i32); 3] = [
            (left_box, 1, dh, dh + br),
            (center_box, 2, dh + br, dh + br),
            (right_box, 3, dh + br, dh),
        ];

        let mut wraps: [Option<gtk::Box>; 3] = [None, None, None];
        for (index, (bx, pos, start_pad, end_pad)) in sections.into_iter().enumerate() {
            if bx.children().is_empty() {
                continue;
            }
            let wrap = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            wrap.set_app_paintable(true);
            bx.set_margin_top(gui.shared.config.padding_v);
            bx.set_margin_bottom(gui.shared.config.padding_v);
            bx.set_margin_start(start_pad);
            bx.set_margin_end(end_pad);
            let g = Rc::downgrade(gui);
            wrap.connect_draw(move |w, cr| match g.upgrade() {
                Some(gui) => on_island_draw(w.upcast_ref(), cr, &gui, pos),
                None => glib::Propagation::Proceed,
            });
            wrap.add(&bx);
            wraps[index] = Some(wrap);
        }

        if let Some(wrap) = &wraps[0] {
            hbox.pack_start(wrap, false, false, 0);
        }
        if let Some(wrap) = &wraps[1] {
            hbox.set_center_widget(Some(wrap));
        }
        if let Some(wrap) = &wraps[2] {
            hbox.pack_end(wrap, false, false, 0);
        }

        win.add(&hbox);
    } else {
        let main_container = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        main_container.set_widget_name("main-container");

        hbox.pack_start(&left_box, false, false, 0);
        hbox.set_center_widget(Some(&center_box));
        hbox.pack_end(&right_box, false, false, 0);

        main_container.pack_start(&hbox, true, true, 0);
        win.add(&main_container);
    }

    gui.windows.borrow_mut().push(Rc::clone(&bw));
    connect_bar_destroy(&win, &bw, gui);

    win.show_all();
}

/// Wire the destroy handler shared by normal and ChromeOS bars.
pub fn connect_bar_destroy(win: &gtk::Window, bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    let weak_bw = Rc::downgrade(bw);
    let weak_gui = Rc::downgrade(gui);
    win.connect_destroy(move |_| {
        if let Some(bw) = weak_bw.upgrade() {
            if let Some(gui) = weak_gui.upgrade() {
                gui.windows.borrow_mut().retain(|w| !Rc::ptr_eq(w, &bw));
            }
            let (popup, menu, launcher, calendar) = {
                let mut b = bw.borrow_mut();
                b.cb_sys_label = None;
                b.cb_launcher_btn = None;
                (
                    b.popup_window.take(),
                    b.menu_window.take(),
                    b.launcher_window.take(),
                    b.calendar_window.take(),
                )
            };
            if let Some(popup) = popup {
                popup.close();
            }
            if let Some(menu) = menu {
                menu.close();
            }
            if let Some(launcher) = launcher {
                launcher.close();
            }
            if let Some(calendar) = calendar {
                calendar.close();
            }
            bw.borrow_mut().clear();
        }
    });
}

pub fn fullscreen_css(gui: &Rc<Gui>) {
    let monitors = crate::ipc::hyprctl_request("j/monitors");
    let clients = crate::ipc::hyprctl_request("j/clients");
    for bw in gui.windows_snapshot() {
        let geom = bw.borrow().monitor.geometry();
        let fs = crate::ipc::check_fullscreen_on_monitor_with_data(
            geom.x(),
            geom.y(),
            monitors.as_deref(),
            clients.as_deref(),
        );
        bw.borrow_mut().has_fullscreen = fs;
    }
    apply_global_css(gui);
}

pub fn update_ws_idle(gui: &Rc<Gui>) {
    crate::widgets::update_workspace_display(gui);
    fullscreen_css(gui);
}

pub fn ensure_anim_timer(gui: &Rc<Gui>) {
    if gui.anim_timer_id.borrow().is_some() {
        return;
    }
    let needs = {
        let sys = gui.shared.sys();
        sys.visual_brightness != sys.brightness || sys.visual_volume != sys.vol
    };
    if !needs {
        return;
    }
    let weak = Rc::downgrade(gui);
    let id = glib::timeout_add_local(Duration::from_millis(ANIM_TIMER_INTERVAL_MS as u64), move || {
        match weak.upgrade() {
            Some(gui) => crate::widgets::anim_timer_tick(&gui),
            None => glib::ControlFlow::Break,
        }
    });
    *gui.anim_timer_id.borrow_mut() = Some(id);
}

// Keep `Weak` imported for the callback type documentation.
#[allow(dead_code)]
fn _weak_marker(_: Weak<Gui>) {}

const _: Option<UpdateMsg> = None;

use crate::model::ANIM_TIMER_INTERVAL_MS;
