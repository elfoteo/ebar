//! Volume and Night Light sub-pages and their sliders.
//! Port of `src/chromeos_menu_brightness_nightlight.c`.

use crate::chromeos_menu::{
    chromeos_menu_clear, chromeos_menu_create_subpage_header, create_menu_slider, slider_get_actual_value,
    slider_is_updating, sync_volume_mute_state,
};
use crate::icons::*;
use crate::nightlight::nightlight_set_level;
use crate::pulse::pulse_set_mute;
use crate::state::{BarWindow, Gui};
use crate::util::{handle_brightness_slider_changed, handle_volume_slider_changed};
use crate::widgets::update_widgets_idle;
use gtk::prelude::*;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

fn on_vol_scale_changed(range: &gtk::Range, weak_gui: &Weak<Gui>) {
    if slider_is_updating(range) {
        return;
    }
    if let Some(gui) = weak_gui.upgrade() {
        handle_volume_slider_changed(&gui, range);
    }
}

fn on_mute_clicked(button: &gtk::Button, weak_gui: &Weak<Gui>) {
    let Some(gui) = weak_gui.upgrade() else { return };
    let muted = {
        let mut sys = gui.shared.sys();
        gui.shared.last_manual_vol_update.store(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0),
            std::sync::atomic::Ordering::SeqCst,
        );
        let muted = sys.vol_muted;
        sys.vol_muted = !muted;
        !muted
    };
    pulse_set_mute(&gui, muted);
    let style = button.style_context();
    if muted {
        style.add_class("cb-menu-slider-btn-active");
    } else {
        style.remove_class("cb-menu-slider-btn-active");
    }
    update_widgets_idle(&gui);
}

fn on_bright_scale_changed(range: &gtk::Range, weak_gui: &Weak<Gui>) {
    if slider_is_updating(range) {
        return;
    }
    if let Some(gui) = weak_gui.upgrade() {
        handle_brightness_slider_changed(&gui, range);
    }
}

fn on_nightlight_scale_changed(range: &gtk::Range, weak_gui: &Weak<Gui>) {
    if slider_is_updating(range) {
        return;
    }
    if let Some(gui) = weak_gui.upgrade() {
        let level = (slider_get_actual_value(range) + 0.5) as i32;
        nightlight_set_level(&gui, level);
    }
}

pub fn chromeos_menu_on_nightlight_clicked(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    let (level, mut last) = {
        let sys = gui.shared.sys();
        (sys.nightlight_level, sys.nightlight_last_level)
    };
    if level > 0 {
        nightlight_set_level(gui, 0);
    } else {
        if last <= 0 {
            let (_, loaded) = crate::nightlight::nightlight_load_state();
            last = loaded;
        }
        if last <= 0 {
            last = 15;
        }
        nightlight_set_level(gui, last);
    }
    if let Some(range) = bw.borrow().cb_menu_brightness_slider.clone() {
        let active = gui.shared.sys().nightlight_level > 0;
        crate::chromeos_menu::slider_set_right_active(&range, active);
    }
}

pub fn chromeos_menu_create_volume_slider(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Widget {
    let (vol, muted) = {
        let sys = gui.shared.sys();
        (sys.vol as f64, sys.vol_muted)
    };
    let scale_out = RefCell::new(None);
    let weak_gui = Rc::downgrade(gui);
    let weak_gui_mute = Rc::downgrade(gui);
    let weak_bw = Rc::downgrade(bw);
    let weak_gui_arrow = Rc::downgrade(gui);
    let widget = create_menu_slider(
        ICON_VOLUME_HIGH,
        Some(ICON_VOLUME_MUTE),
        vol,
        Some(Box::new(move |range| on_vol_scale_changed(range, &weak_gui))),
        Some(Box::new(move |btn| on_mute_clicked(btn, &weak_gui_mute))),
        Some(Box::new(move || {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui_arrow.upgrade()) {
                chromeos_menu_show_volume(&bw, &gui);
            }
        })),
        muted,
        Some(&scale_out),
    );
    if let Some(scale) = scale_out.into_inner() {
        sync_volume_mute_state(&scale, muted);
        bw.borrow_mut().cb_menu_volume_slider = Some(scale);
    }
    widget
}

pub fn chromeos_menu_create_brightness_nightlight_slider(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Widget {
    let (nightlight_active, bright) = {
        let sys = gui.shared.sys();
        (sys.nightlight_level > 0, sys.brightness as f64)
    };
    let scale_out = RefCell::new(None);
    let weak_gui = Rc::downgrade(gui);
    let weak_gui_nl = Rc::downgrade(gui);
    let weak_bw_nl = Rc::downgrade(bw);
    let weak_bw = Rc::downgrade(bw);
    let weak_gui_arrow = Rc::downgrade(gui);
    let widget = create_menu_slider(
        ICON_BRIGHTNESS,
        Some(ICON_NIGHTLIGHT),
        bright,
        Some(Box::new(move |range| on_bright_scale_changed(range, &weak_gui))),
        Some(Box::new(move |_| {
            if let (Some(bw), Some(gui)) = (weak_bw_nl.upgrade(), weak_gui_nl.upgrade()) {
                chromeos_menu_on_nightlight_clicked(&bw, &gui);
            }
        })),
        Some(Box::new(move || {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui_arrow.upgrade()) {
                chromeos_menu_show_nightlight(&bw, &gui);
            }
        })),
        nightlight_active,
        Some(&scale_out),
    );
    if let Some(scale) = scale_out.into_inner() {
        bw.borrow_mut().cb_menu_brightness_slider = Some(scale);
    }
    widget
}

pub fn chromeos_menu_show_nightlight(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    chromeos_menu_clear(bw);
    bw.borrow_mut().menu_view = "nightlight".to_string();

    chromeos_menu_create_subpage_header(bw, gui, "Night Light");

    let (level, bright) = {
        let sys = gui.shared.sys();
        (sys.nightlight_level as f64, sys.brightness as f64)
    };

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.style_context().add_class("cb-menu-content");
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&content, true, true, 0);
    }

    let bright_scale = RefCell::new(None);
    let weak_gui_b = Rc::downgrade(gui);
    let bright_widget = create_menu_slider(
        ICON_BRIGHTNESS,
        None,
        bright,
        Some(Box::new(move |range| on_bright_scale_changed(range, &weak_gui_b))),
        None,
        None,
        false,
        Some(&bright_scale),
    );
    content.pack_start(&bright_widget, false, false, 0);
    if let Some(scale) = bright_scale.into_inner() {
        bw.borrow_mut().cb_menu_brightness_slider = Some(scale);
    }

    let weak_gui_nl = Rc::downgrade(gui);
    let nl_widget = create_menu_slider(
        ICON_NIGHTLIGHT_ON,
        None,
        level,
        Some(Box::new(move |range| on_nightlight_scale_changed(range, &weak_gui_nl))),
        None,
        None,
        false,
        None,
    );
    content.pack_start(&nl_widget, false, false, 0);

    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.show_all();
    }
}

pub fn chromeos_menu_show_volume(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    chromeos_menu_clear(bw);
    bw.borrow_mut().menu_view = "volume".to_string();

    chromeos_menu_create_subpage_header(bw, gui, "Volume");

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.style_context().add_class("cb-menu-content");
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&content, true, true, 0);
    }

    let (vol, muted) = {
        let sys = gui.shared.sys();
        (sys.vol as f64, sys.vol_muted)
    };

    let scale_out = RefCell::new(None);
    let weak_gui = Rc::downgrade(gui);
    let weak_gui_mute = Rc::downgrade(gui);
    let vol_widget = create_menu_slider(
        ICON_VOLUME_HIGH,
        Some(ICON_VOLUME_MUTE),
        vol,
        Some(Box::new(move |range| on_vol_scale_changed(range, &weak_gui))),
        Some(Box::new(move |btn| on_mute_clicked(btn, &weak_gui_mute))),
        None,
        muted,
        Some(&scale_out),
    );
    content.pack_start(&vol_widget, false, false, 0);
    if let Some(scale) = scale_out.into_inner() {
        sync_volume_mute_state(&scale, muted);
        bw.borrow_mut().cb_menu_volume_slider = Some(scale);
    }

    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.show_all();
    }
}

