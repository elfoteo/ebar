//! Passive volume/brightness popups in ChromeOS mode.
//! Port of `src/chromeos_popup.c`.

use crate::chromeos_menu::{
    chromeos_menu_apply_css, create_menu_slider_overlay, slider_get_display_value, slider_is_updating,
    slider_set_muted, slider_set_updating, slider_set_visual_min, slider_get_visual_min, update_slider_minimum_state,
};
use crate::icons::*;
use crate::model::{BarMode, UpdateMsg, POPUP_AUTO_HIDE_TIMEOUT_MS, POPUP_COUNT, POPUP_FADE_STEP, POPUP_TYPE_BRIGHTNESS, POPUP_TYPE_VOLUME};
use crate::state::{BarWindow, Gui};
use crate::util::{apply_forcergbx_bypass, get_volume_icon, handle_brightness_slider_changed, handle_volume_slider_changed, setup_transparent_window};
use gtk::prelude::*;
use gtk_layer_shell::{Edge, LayerShell, Layer};
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

fn update_popup_visibility(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    let (has_popup, any_visible, hovered, fade_running) = {
        let b = bw.borrow();
        if b.popup_window.is_none() {
            return;
        }
        let mut any_visible = false;
        for i in 0..POPUP_COUNT {
            let visible = b.popup_timer[i].is_some()
                || (b.popup_hovered && b.popup_slider_box[i].as_ref().is_some_and(|w| w.is_visible()));
            if let Some(box_widget) = &b.popup_slider_box[i] {
                if visible {
                    box_widget.show();
                    any_visible = true;
                } else {
                    box_widget.hide();
                }
            }
        }
        (true, any_visible, b.popup_hovered, b.popup_fade_timer.is_some())
    };
    if !has_popup {
        return;
    }

    let (window, show) = {
        let b = bw.borrow();
        (b.popup_window.clone(), any_visible || hovered)
    };
    if let Some(window) = window {
        if show {
            window.show();
        }
    }
    let _ = gui;

    if !fade_running {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        let id = glib::timeout_add_local(Duration::from_millis(16), move || {
            let Some(bw) = weak_bw.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let Some(gui) = weak_gui.upgrade() else {
                return glib::ControlFlow::Break;
            };
            popup_fade_tick(&bw, &gui)
        });
        bw.borrow_mut().popup_fade_timer = Some(id);
    }
}

fn popup_fade_tick(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> glib::ControlFlow {
    let (showing, mut opacity, window) = {
        let b = bw.borrow();
        let showing = b.popup_timer.iter().any(Option::is_some) || b.popup_hovered;
        (showing, b.popup_opacity, b.popup_window.clone())
    };
    let Some(window) = window else {
        return glib::ControlFlow::Break;
    };

    if showing {
        opacity += POPUP_FADE_STEP;
        if opacity >= 1.0 {
            window.set_opacity(1.0);
            let mut b = bw.borrow_mut();
            b.popup_opacity = 1.0;
            b.popup_fade_timer = None;
            let _ = gui;
            return glib::ControlFlow::Break;
        }
    } else {
        opacity -= POPUP_FADE_STEP;
        if opacity <= 0.0 {
            window.set_opacity(0.0);
            window.hide();
            let mut b = bw.borrow_mut();
            b.popup_opacity = 0.0;
            b.popup_fade_timer = None;
            return glib::ControlFlow::Break;
        }
    }
    window.set_opacity(opacity);
    bw.borrow_mut().popup_opacity = opacity;
    glib::ControlFlow::Continue
}

fn popup_timeout(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>, kind: usize) -> glib::ControlFlow {
    bw.borrow_mut().popup_timer[kind] = None;
    update_popup_visibility(bw, gui);
    glib::ControlFlow::Break
}

fn on_popup_enter(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> glib::Propagation {
    {
        let mut b = bw.borrow_mut();
        b.popup_hovered = true;
        for id in b.popup_timer.iter_mut() {
            if let Some(id) = id.take() {
                id.remove();
            }
        }
    }
    update_popup_visibility(bw, gui);
    glib::Propagation::Proceed
}

fn on_popup_leave(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> glib::Propagation {
    let (bright_visible, vol_visible) = {
        let b = bw.borrow();
        (
            b.popup_slider_box[POPUP_TYPE_BRIGHTNESS]
                .as_ref()
                .is_some_and(|w| w.is_visible()),
            b.popup_slider_box[POPUP_TYPE_VOLUME]
                .as_ref()
                .is_some_and(|w| w.is_visible()),
        )
    };

    if bright_visible {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        let id = glib::timeout_add_local(Duration::from_millis(POPUP_AUTO_HIDE_TIMEOUT_MS as u64), move || {
            match (weak_bw.upgrade(), weak_gui.upgrade()) {
                (Some(bw), Some(gui)) => popup_timeout(&bw, &gui, POPUP_TYPE_BRIGHTNESS),
                _ => glib::ControlFlow::Break,
            }
        });
        bw.borrow_mut().popup_timer[POPUP_TYPE_BRIGHTNESS] = Some(id);
    }
    if vol_visible {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        let id = glib::timeout_add_local(Duration::from_millis(POPUP_AUTO_HIDE_TIMEOUT_MS as u64), move || {
            match (weak_bw.upgrade(), weak_gui.upgrade()) {
                (Some(bw), Some(gui)) => popup_timeout(&bw, &gui, POPUP_TYPE_VOLUME),
                _ => glib::ControlFlow::Break,
            }
        });
        bw.borrow_mut().popup_timer[POPUP_TYPE_VOLUME] = Some(id);
    }

    bw.borrow_mut().popup_hovered = false;
    update_popup_visibility(bw, gui);
    glib::Propagation::Proceed
}

fn create_popup_slider(
    icon: &str,
    initial_val: f64,
    on_changed: Box<dyn Fn(&gtk::Range)>,
    scale_out: &RefCell<Option<gtk::Range>>,
) -> gtk::Widget {
    let overlay = create_menu_slider_overlay(icon, initial_val, Some(on_changed), Some(scale_out));
    let scale = scale_out.borrow().clone();
    if let Some(scale) = scale {
        slider_set_visual_min(&scale, (36.0 * 100.0) / 260.0);
        slider_set_updating(&scale, true);
        scale.set_value(slider_get_display_value(&scale, initial_val));
        slider_set_updating(&scale, false);
    }
    let _ = slider_get_visual_min;
    overlay
}

fn trigger_popup_generic(
    bw: &Rc<RefCell<BarWindow>>,
    gui: &Rc<Gui>,
    kind: usize,
    val: f64,
    icon: &str,
    muted: bool,
) {
    if gui.shared.config.mode != BarMode::ChromeOs {
        return;
    }
    if bw.borrow().menu_window.is_some() || bw.borrow().calendar_window.is_some() {
        if let Some(popup) = &bw.borrow().popup_window {
            popup.hide();
        }
        return;
    }

    chromeos_menu_apply_css(gui);
    let needs_create = bw.borrow().popup_window.is_none();
    if needs_create {
        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        win.set_title("ebar-popup");
        win.set_widget_name("ebar-passive-popup-window");
        win.style_context().add_class("ebar-menu-window");
        setup_transparent_window(&win);

        win.init_layer_shell();
        let monitor = bw.borrow().monitor.clone();
        win.set_monitor(&monitor);
        win.set_namespace("ebar-popup");
        win.set_layer(Layer::Overlay);
        win.set_anchor(Edge::Bottom, true);
        win.set_anchor(Edge::Right, true);
        win.set_layer_shell_margin(Edge::Bottom, 6);
        win.set_layer_shell_margin(Edge::Right, 6);
        win.set_decorated(false);
        win.set_resizable(false);
        win.set_default_size(284, -1);
        win.set_opacity(0.0);
        bw.borrow_mut().popup_opacity = 0.0;
        apply_forcergbx_bypass("ebar-popup", "ebar-popup");

        let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bx.set_widget_name("menu-bg");
        win.add(&bx);

        let inner = gtk::Box::new(gtk::Orientation::Vertical, 8);
        inner.set_margin_top(8);
        inner.set_margin_bottom(8);
        inner.set_margin_start(12);
        inner.set_margin_end(12);
        inner.set_size_request(260, 40);
        bx.add(&inner);

        let b_scale = RefCell::new(None);
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        let b_box = create_popup_slider(
            ICON_BRIGHTNESS,
            0.0,
            Box::new(move |range| {
                if slider_is_updating(range) {
                    return;
                }
                if let (Some(_), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                    handle_brightness_slider_changed(&gui, range);
                }
            }),
            &b_scale,
        );
        bw.borrow_mut().popup_slider_box[POPUP_TYPE_BRIGHTNESS] = Some(b_box.clone());
        bw.borrow_mut().popup_slider_range[POPUP_TYPE_BRIGHTNESS] = b_scale.borrow().clone();
        inner.pack_start(&b_box, false, false, 0);

        let v_scale = RefCell::new(None);
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        let v_box = create_popup_slider(
            ICON_VOLUME_HIGH,
            0.0,
            Box::new(move |range| {
                if slider_is_updating(range) {
                    return;
                }
                if let (Some(_), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                    handle_volume_slider_changed(&gui, range);
                }
            }),
            &v_scale,
        );
        bw.borrow_mut().popup_slider_box[POPUP_TYPE_VOLUME] = Some(v_box.clone());
        bw.borrow_mut().popup_slider_range[POPUP_TYPE_VOLUME] = v_scale.borrow().clone();
        inner.pack_start(&v_box, false, false, 0);

        win.add_events(gdk::EventMask::ENTER_NOTIFY_MASK | gdk::EventMask::LEAVE_NOTIFY_MASK);
        {
            let weak_bw = Rc::downgrade(bw);
            let weak_gui = Rc::downgrade(gui);
            win.connect_enter_notify_event(move |_, _| match (weak_bw.upgrade(), weak_gui.upgrade()) {
                (Some(bw), Some(gui)) => on_popup_enter(&bw, &gui),
                _ => glib::Propagation::Proceed,
            });
        }
        {
            let weak_bw = Rc::downgrade(bw);
            let weak_gui = Rc::downgrade(gui);
            win.connect_leave_notify_event(move |_, _| match (weak_bw.upgrade(), weak_gui.upgrade()) {
                (Some(bw), Some(gui)) => on_popup_leave(&bw, &gui),
                _ => glib::Propagation::Proceed,
            });
        }

        bw.borrow_mut().popup_window = Some(win.clone());
        win.show_all();
        if let Some(w) = &bw.borrow().popup_slider_box[POPUP_TYPE_BRIGHTNESS] {
            w.hide();
        }
        if let Some(w) = &bw.borrow().popup_slider_box[POPUP_TYPE_VOLUME] {
            w.hide();
        }
    }

    if let Some(id) = bw.borrow_mut().popup_timer[kind].take() {
        id.remove();
    }
    let weak_bw = Rc::downgrade(bw);
    let weak_gui = Rc::downgrade(gui);
    let id = glib::timeout_add_local(Duration::from_millis(POPUP_AUTO_HIDE_TIMEOUT_MS as u64), move || {
        match (weak_bw.upgrade(), weak_gui.upgrade()) {
            (Some(bw), Some(gui)) => popup_timeout(&bw, &gui, kind),
            _ => glib::ControlFlow::Break,
        }
    });
    bw.borrow_mut().popup_timer[kind] = Some(id);

    let range = bw.borrow().popup_slider_range[kind].clone();
    if let Some(range) = range {
        slider_set_muted(&range, muted);
        slider_set_updating(&range, true);
        range.set_value(slider_get_display_value(&range, val));
        slider_set_updating(&range, false);
        update_slider_minimum_state(&range);
        if kind == POPUP_TYPE_VOLUME {
            if let Some(icon_lbl) = crate::chromeos_menu::slider_icon(&range) {
                icon_lbl.set_text(icon);
            }
        }
    }

    update_popup_visibility(bw, gui);
}

pub fn trigger_brightness_popup_idle(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    let b = {
        let b = bw.borrow();
        let visible = b.popup_window.as_ref().is_some_and(|w| w.is_visible()) && b.popup_opacity > 0.5;
        drop(b);
        if visible {
            gui.shared.sys().visual_brightness as f64
        } else {
            gui.shared.sys().brightness as f64
        }
    };
    trigger_popup_generic(bw, gui, POPUP_TYPE_BRIGHTNESS, b, ICON_BRIGHTNESS, false);
    if let Some(window) = &bw.borrow().popup_window {
        window.show_now();
        if let Some(display) = gdk::Display::default() {
            display.flush();
        }
    }
    let _ = UpdateMsg::Widgets;
}

pub fn trigger_volume_popup_idle(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    let (v, muted) = {
        let sys = gui.shared.sys();
        (sys.visual_volume as f64, sys.vol_muted)
    };
    let icon = get_volume_icon(v as f32, muted);
    trigger_popup_generic(bw, gui, POPUP_TYPE_VOLUME, v, icon, muted);
}

const _: Option<Weak<BarWindow>> = None;
