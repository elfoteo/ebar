//! ChromeOS main quick-settings page, Bluetooth and keyboard sub-pages.
//! Port of `src/chromeos_menu_quick_settings.c`.

use crate::bluetooth::{bluetooth_connect_device_async, bluetooth_disconnect_device_async, bluetooth_list_devices, bluetooth_set_powered, fetch_bluetooth};
use crate::chromeos_menu::{
    chromeos_menu_clear, chromeos_menu_create_header_back_button, chromeos_menu_create_pill,
    chromeos_menu_create_subpage_header, chromeos_menu_ellipsize_label,
};
use crate::chromeos_menu_brightness_nightlight::{
    chromeos_menu_create_brightness_nightlight_slider, chromeos_menu_create_volume_slider,
};
use crate::chromeos_menu_wifi::chromeos_menu_show_wifi_networks;
use crate::icons::*;
use crate::ipc;
use crate::model::{AsyncOutcome, SystemData, UpdateMsg};
use crate::state::{BarWindow, Gui};
use crate::util::{get_time_ms, json_str, spawn_async};
use crate::widgets::{get_battery_icon, get_wifi_icon, update_widgets_idle};
use gtk::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

pub fn get_battery_info_str(d: &SystemData) -> String {
    if d.bat_percent < 0 {
        return "Battery: N/A".to_string();
    }
    if !d.bat_time_remaining.is_empty() {
        return format!("{}% - {}", d.bat_percent, d.bat_time_remaining);
    }
    if d.bat_charging {
        return format!("{}% - Charging", d.bat_percent);
    }
    format!("{}%", d.bat_percent)
}

fn layout_code_label(layout: &str) -> String {
    layout.trim().to_uppercase()
}

fn get_keyboard_layouts() -> Option<Vec<String>> {
    let opt = ipc::hyprctl_request("j/getoption input:kb_layout")?;
    let layouts = json_str(&opt, "\"str\":", 256)?;
    if layouts.is_empty() {
        return None;
    }
    Some(layouts.split(',').map(str::to_string).collect())
}

fn on_keyboard_clicked(gui: &Rc<Gui>) {
    let _ = ipc::hyprctl_request("switchxkblayout all next");
    let weak = Rc::downgrade(gui);
    glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || {
        if let Some(gui) = weak.upgrade() {
            update_widgets_idle(&gui);
        }
    });
}

fn show_keyboard_menu(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    chromeos_menu_clear(bw);
    bw.borrow_mut().menu_view = "keyboard".to_string();

    chromeos_menu_create_subpage_header(bw, gui, "Keyboard");

    let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    content.style_context().add_class("cb-menu-content");
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&content, true, true, 0);
    }

    let Some(layouts) = get_keyboard_layouts() else {
        let fallback = gtk::Label::new(Some("No layouts configured"));
        fallback.set_halign(gtk::Align::Start);
        content.pack_start(&fallback, false, false, 0);
        if let Some(main_box) = &bw.borrow().cb_menu_main_box {
            main_box.show_all();
        }
        return;
    };

    let active = gui.shared.sys().kb_layout.clone();

    for (index, layout) in layouts.iter().enumerate() {
        let label = layout_code_label(layout);
        let btn = gtk::Button::new();
        btn.style_context().add_class("cb-menu-wifi-list-btn");

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let icon = gtk::Label::new(Some(ICON_KEYBOARD));
        icon.style_context().add_class("icon");
        row.pack_start(&icon, false, false, 0);

        let name = gtk::Label::new(Some(&label));
        name.set_halign(gtk::Align::Start);
        row.pack_start(&name, true, true, 0);

        if active.eq_ignore_ascii_case(&label) {
            let check = gtk::Label::new(Some(ICON_CHECK));
            check.style_context().add_class("icon");
            row.pack_end(&check, false, false, 0);
        }

        btn.add(&row);

        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        let label_for_cb = label.clone();
        let layout_for_cb = layout.clone();
        btn.connect_clicked(move |_| {
            let Some(bw) = weak_bw.upgrade() else { return };
            let Some(gui) = weak_gui.upgrade() else { return };
            let cmd = format!("switchxkblayout all {index}");
            let _ = ipc::hyprctl_request(&cmd);
            let _ = layout_for_cb;
            gui.shared.sys().kb_layout = layout_code_label(&label_for_cb);
            let weak = Rc::downgrade(&gui);
            glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || {
                if let Some(gui) = weak.upgrade() {
                    update_widgets_idle(&gui);
                }
            });
            show_keyboard_menu(&bw, &gui);
        });

        content.pack_start(&btn, false, false, 0);
    }

    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.show_all();
    }
}

// ── Bluetooth ───────────────────────────────────────────────────────────────

fn show_bluetooth_menu(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    chromeos_menu_clear(bw);
    bw.borrow_mut().menu_view = "bluetooth".to_string();

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    header.style_context().add_class("cb-menu-header");

    let back_btn = chromeos_menu_create_header_back_button();
    let weak_bw = Rc::downgrade(bw);
    let weak_gui = Rc::downgrade(gui);
    back_btn.connect_clicked(move |_| {
        if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
            chromeos_menu_show_main(&bw, &gui);
        }
    });
    header.pack_start(&back_btn, false, false, 0);

    let title = gtk::Label::new(Some("Bluetooth"));
    title.style_context().add_class("cb-menu-header-title");
    header.pack_start(&title, false, false, 0);

    let bt_on = gui.shared.sys().bluetooth_powered;

    let toggle = gtk::Switch::new();
    toggle.style_context().add_class("cb-menu-led-toggle");
    toggle.set_active(bt_on);
    toggle.set_halign(gtk::Align::Center);
    toggle.set_valign(gtk::Align::Center);
    {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        toggle.connect_notify_local(Some("active"), move |toggle, _| {
            let Some(bw) = weak_bw.upgrade() else { return };
            let Some(gui) = weak_gui.upgrade() else { return };
            let active = toggle.is_active();
            let _ = bluetooth_set_powered(active);
            fetch_bluetooth(&gui.shared);
            show_bluetooth_menu(&bw, &gui);
        });
    }
    header.pack_end(&toggle, false, false, 0);

    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&header, false, false, 0);
    }

    let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    content.style_context().add_class("cb-menu-content");
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&content, true, true, 0);
    }

    let (exists, powered, connecting) = {
        let sys = gui.shared.sys();
        (sys.bluetooth_adapter_exists, sys.bluetooth_powered, sys.bluetooth_connecting.clone())
    };

    if !exists || !powered {
        let empty_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        empty_box.set_valign(gtk::Align::Center);
        empty_box.set_halign(gtk::Align::Center);
        empty_box.set_vexpand(true);

        let empty_icon = gtk::Label::new(Some(ICON_BLUETOOTH_OFF));
        empty_icon.style_context().add_class("icon");
        empty_icon.set_margin_bottom(8);
        empty_box.pack_start(&empty_icon, false, false, 0);

        let empty_lbl = gtk::Label::new(Some(if !exists { "No adapter" } else { "Bluetooth is off" }));
        empty_lbl.style_context().add_class("subtitle");
        empty_box.pack_start(&empty_lbl, false, false, 0);

        content.pack_start(&empty_box, false, false, 0);
        if let Some(main_box) = &bw.borrow().cb_menu_main_box {
            main_box.show_all();
        }
        return;
    }

    let mut devices = bluetooth_list_devices();
    if devices.is_empty() {
        let fallback = gtk::Label::new(Some("No devices"));
        fallback.set_halign(gtk::Align::Start);
        content.pack_start(&fallback, false, false, 0);
        if let Some(main_box) = &bw.borrow().cb_menu_main_box {
            main_box.show_all();
        }
        return;
    }

    devices.sort_by(|a, b| {
        let pa = a.connected || a.paired;
        let pb = b.connected || b.paired;
        pb.cmp(&pa)
    });

    let mut show_paired = 1;
    for device in devices {
        let is_paired = device.connected || device.paired;

        if is_paired && show_paired == 1 {
            let lbl = gtk::Label::new(Some("Paired devices"));
            lbl.style_context().add_class("cb-menu-section-label");
            lbl.set_halign(gtk::Align::Start);
            content.pack_start(&lbl, false, false, 0);
            show_paired = 0;
        } else if !is_paired && show_paired == 0 {
            let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
            sep.set_margin_top(6);
            sep.set_margin_bottom(6);
            content.pack_start(&sep, false, false, 0);
            let lbl = gtk::Label::new(Some("Available devices"));
            lbl.style_context().add_class("cb-menu-section-label");
            lbl.set_halign(gtk::Align::Start);
            content.pack_start(&lbl, false, false, 0);
            show_paired = -1;
        } else if !is_paired && show_paired == 1 {
            let lbl = gtk::Label::new(Some("Available devices"));
            lbl.style_context().add_class("cb-menu-section-label");
            lbl.set_halign(gtk::Align::Start);
            content.pack_start(&lbl, false, false, 0);
            show_paired = -1;
        }

        let is_connecting = !connecting.is_empty() && device.path == connecting;
        let btn = gtk::Button::new();
        btn.style_context().add_class("cb-menu-wifi-list-btn");

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let icon = gtk::Label::new(Some(if device.icon.is_empty() { ICON_BLUETOOTH } else { &device.icon }));
        icon.style_context().add_class("icon");
        row.pack_start(&icon, false, false, 0);

        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let name = gtk::Label::new(Some(&device.name));
        chromeos_menu_ellipsize_label(&name, 48);
        name.set_halign(gtk::Align::Start);
        text.pack_start(&name, false, false, 0);

        let status = if is_connecting {
            if device.connected { "Disconnecting…" } else { "Connecting…" }
        } else if device.connected {
            "Connected"
        } else if device.paired {
            "Paired"
        } else {
            "Available"
        };

        let subtitle = gtk::Label::new(Some(status));
        subtitle.style_context().add_class("subtitle");
        subtitle.set_halign(gtk::Align::Start);
        text.pack_start(&subtitle, false, false, 0);
        row.pack_start(&text, true, true, 0);

        if device.connected && !is_connecting {
            let check = gtk::Label::new(Some(ICON_CHECK));
            check.style_context().add_class("icon");
            row.pack_end(&check, false, false, 0);
        }

        btn.add(&row);
        btn.set_sensitive(!is_connecting);

        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        let path = device.path.clone();
        let connected = device.connected;
        btn.connect_clicked(move |_| {
            let Some(bw) = weak_bw.upgrade() else { return };
            let Some(gui) = weak_gui.upgrade() else { return };
            {
                let mut sys = gui.shared.sys();
                sys.bluetooth_connecting = path.clone();
            }
            show_bluetooth_menu(&bw, &gui);

            let token = gui.shared.next_token();
            let weak_bw = Rc::downgrade(&bw);
            let weak_gui = Rc::downgrade(&gui);
            gui.async_callbacks.borrow_mut().insert(
                token,
                Box::new(move |outcome: AsyncOutcome| {
                    let AsyncOutcome::BluetoothDone { path, success } = outcome else { return };
                    let Some(bw) = weak_bw.upgrade() else { return };
                    let Some(gui) = weak_gui.upgrade() else { return };
                    gui.shared.sys().bluetooth_connecting.clear();
                    let alive = gui.windows.borrow().iter().any(|w| Rc::ptr_eq(w, &bw));
                    if alive {
                        fetch_bluetooth(&gui.shared);
                        if bw.borrow().menu_window.is_some() {
                            show_bluetooth_menu(&bw, &gui);
                        }
                    }
                    if !success {
                        eprintln!("Bluetooth: {} failed for {path}", if connected { "disconnect" } else { "connect" });
                    }
                }),
            );

            if connected {
                bluetooth_disconnect_device_async(std::sync::Arc::clone(&gui.shared), path.clone(), token);
            } else {
                bluetooth_connect_device_async(std::sync::Arc::clone(&gui.shared), path.clone(), token);
            }
        });

        content.pack_start(&btn, false, false, 0);
    }

    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.show_all();
    }
}

// ── Main page ───────────────────────────────────────────────────────────────

fn on_screenshot_clicked(gui: &Rc<Gui>) {
    let app = &gui.shared.config.chromeos.screenshot_app;
    let cmd = if let Some(rest) = app.strip_prefix('~') {
        match std::env::var("HOME") {
            Ok(home) => format!("{home}{rest}"),
            Err(_) => app.clone(),
        }
    } else {
        app.clone()
    };
    crate::chromeos_menu::close_all_chromeos_menus(gui);
    let weak = Rc::downgrade(gui);
    glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
        let _ = weak;
        spawn_async(&cmd);
    });
}

pub fn chromeos_menu_show_main(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    chromeos_menu_clear(bw);
    bw.borrow_mut().menu_view = "main".to_string();

    let grid = gtk::Grid::new();
    grid.style_context().add_class("cb-menu-grid");
    grid.set_column_homogeneous(true);
    grid.set_row_spacing(12);
    grid.set_column_spacing(12);

    let d = gui.shared.sys().clone();

    let mut w_icon = ICON_WIFI_OFF;
    let mut w_subtitle = "Off".to_string();
    let mut wifi_active = false;
    let mut wifi_pill_sensitive = true;
    let mut wifi_arrow_sensitive = false;

    if !d.wifi_adapter_exists {
        w_subtitle = "No adapter".to_string();
        wifi_pill_sensitive = false;
    } else {
        wifi_arrow_sensitive = true;
        if d.wifi_enabled {
            wifi_active = true;
            if d.wifi_connected {
                w_icon = get_wifi_icon(d.wifi_strength);
                w_subtitle = if d.wifi_ssid.is_empty() { "Connected".to_string() } else { d.wifi_ssid.clone() };
            } else {
                w_icon = ICON_WIFI_0;
                w_subtitle = "Disconnected".to_string();
            }
        }
    }

    let wifi_pill = chromeos_menu_create_pill(
        w_icon,
        "WiFi",
        Some(&w_subtitle),
        wifi_active,
        Some(Box::new({
            let weak_bw = Rc::downgrade(bw);
            let weak_gui = Rc::downgrade(gui);
            move || {
                let Some(bw) = weak_bw.upgrade() else { return };
                let Some(gui) = weak_gui.upgrade() else { return };
                let enabled = gui.shared.sys().wifi_enabled;
                crate::wifi::wifi_set_enabled(!enabled);
                chromeos_menu_show_main(&bw, &gui);
            }
        })),
        Some(Box::new({
            let weak_bw = Rc::downgrade(bw);
            let weak_gui = Rc::downgrade(gui);
            move || {
                if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                    chromeos_menu_show_wifi_networks(&bw, &gui);
                }
            }
        })),
    );
    wifi_pill.widget.set_sensitive(wifi_pill_sensitive);
    if let Some(arrow) = &wifi_pill.arrow {
        arrow.set_sensitive(wifi_arrow_sensitive);
    }
    {
        let mut b = bw.borrow_mut();
        b.cb_menu_wifi_pill = Some(wifi_pill.widget.clone());
        b.cb_menu_wifi_icon = wifi_pill.icon.clone();
        b.cb_menu_wifi_subtitle = wifi_pill.subtitle.clone();
        b.cb_menu_wifi_arrow = wifi_pill.arrow.clone();
    }
    grid.attach(&wifi_pill.widget, 0, 0, 2, 1);

    let screenshot = chromeos_menu_create_pill(
        ICON_CAMERA,
        "Screen capture",
        None,
        false,
        Some(Box::new({
            let weak_gui = Rc::downgrade(gui);
            move || {
                if let Some(gui) = weak_gui.upgrade() {
                    on_screenshot_clicked(&gui);
                }
            }
        })),
        None,
    );
    grid.attach(&screenshot.widget, 2, 0, 2, 1);

    let (bluetooth_exists, bluetooth_powered, bluetooth_connected, bluetooth_device) = {
        let sys = gui.shared.sys();
        (
            sys.bluetooth_adapter_exists,
            sys.bluetooth_powered,
            sys.bluetooth_connected,
            sys.bluetooth_device.clone(),
        )
    };

    let bluetooth_subtitle = if !bluetooth_exists {
        "No adapter".to_string()
    } else if !bluetooth_powered {
        "Off".to_string()
    } else if bluetooth_connected {
        if bluetooth_device.is_empty() { "Connected".to_string() } else { bluetooth_device }
    } else {
        "On".to_string()
    };

    let bt_pill = chromeos_menu_create_pill(
        ICON_BLUETOOTH,
        "Bluetooth",
        Some(&bluetooth_subtitle),
        bluetooth_exists && bluetooth_powered,
        Some(Box::new({
            let weak_bw = Rc::downgrade(bw);
            let weak_gui = Rc::downgrade(gui);
            move || {
                let Some(bw) = weak_bw.upgrade() else { return };
                let Some(gui) = weak_gui.upgrade() else { return };
                let (exists, powered) = {
                    let sys = gui.shared.sys();
                    (sys.bluetooth_adapter_exists, sys.bluetooth_powered)
                };
                if exists {
                    let _ = bluetooth_set_powered(!powered);
                }
                fetch_bluetooth(&gui.shared);
                chromeos_menu_show_main(&bw, &gui);
            }
        })),
        Some(Box::new({
            let weak_bw = Rc::downgrade(bw);
            let weak_gui = Rc::downgrade(gui);
            move || {
                if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                    show_bluetooth_menu(&bw, &gui);
                }
            }
        })),
    );
    grid.attach(&bt_pill.widget, 0, 1, 2, 1);

    let kb_layout = if d.kb_layout.is_empty() { "US".to_string() } else { d.kb_layout.clone() };
    let keyboard = chromeos_menu_create_pill(
        ICON_KEYBOARD,
        "Keyboard",
        Some(&kb_layout),
        false,
        Some(Box::new({
            let weak_gui = Rc::downgrade(gui);
            move || {
                if let Some(gui) = weak_gui.upgrade() {
                    on_keyboard_clicked(&gui);
                }
            }
        })),
        Some(Box::new({
            let weak_bw = Rc::downgrade(bw);
            let weak_gui = Rc::downgrade(gui);
            move || {
                if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                    show_keyboard_menu(&bw, &gui);
                }
            }
        })),
    );
    bw.borrow_mut().cb_menu_kb_label = keyboard.subtitle.clone();
    grid.attach(&keyboard.widget, 2, 1, 2, 1);

    let main_box = bw.borrow().cb_menu_main_box.clone();
    let Some(main_box) = main_box else { return };
    main_box.pack_start(&grid, false, false, 0);

    main_box.pack_start(&chromeos_menu_create_volume_slider(bw, gui), false, false, 0);
    main_box.pack_start(&chromeos_menu_create_brightness_nightlight_slider(bw, gui), false, false, 0);

    let bottom_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bottom_box.style_context().add_class("cb-menu-bottom");

    let power_btn = gtk::Button::new();
    power_btn.style_context().add_class("cb-menu-power");
    let power_label = gtk::Label::new(Some(&format!("{ICON_POWER} {ICON_POWER_PLUG}")));
    power_btn.add(&power_label);

    let power_popover = gtk::Popover::new(Some(&power_btn));
    power_popover.set_position(gtk::PositionType::Top);
    power_popover.set_modal(true);

    let power_menu_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    power_popover.add(&power_menu_box);

    let power_opts = [
        (ICON_POWER, "Shut down", "systemctl poweroff"),
        (ICON_SLEEP, "Suspend", "systemctl suspend"),
        (ICON_RESTART, "Restart", "systemctl reboot"),
    ];
    for (icon, label, cmd) in power_opts {
        let opt = gtk::Button::new();
        opt.style_context().add_class("cb-menu-wifi-list-btn");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let icon = gtk::Label::new(Some(icon));
        icon.style_context().add_class("icon");
        row.pack_start(&icon, false, false, 0);
        let lbl = gtk::Label::new(Some(label));
        lbl.set_halign(gtk::Align::Start);
        row.pack_start(&lbl, true, true, 0);
        opt.add(&row);
        opt.connect_clicked(move |_| spawn_async(cmd));
        power_menu_box.pack_start(&opt, false, false, 0);
    }

    {
        let popover = power_popover.clone();
        power_btn.connect_clicked(move |_| {
            if popover.is_visible() {
                popover.popdown();
            } else {
                popover.popup();
            }
        });
    }
    power_menu_box.show_all();
    bottom_box.pack_start(&power_btn, false, false, 0);

    let battery_lbl = gtk::Label::new(Some(&get_battery_info_str(&d)));
    bw.borrow_mut().cb_menu_bat_label = Some(battery_lbl.clone());
    battery_lbl.style_context().add_class("cb-menu-battery");
    chromeos_menu_ellipsize_label(&battery_lbl, 22);
    battery_lbl.set_halign(gtk::Align::End);
    bottom_box.pack_start(&battery_lbl, true, true, 12);

    let settings_btn = gtk::Button::new();
    settings_btn.style_context().add_class("cb-menu-settings");
    settings_btn.set_valign(gtk::Align::Center);
    let settings_icon = gtk::Label::new(Some(ICON_SETTINGS));
    settings_btn.add(&settings_icon);
    {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        settings_btn.connect_clicked(move |_| {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                crate::chromeos_menu_leds::chromeos_menu_show_leds(&bw, &gui);
            }
        });
    }
    bottom_box.pack_end(&settings_btn, false, false, 0);

    main_box.pack_start(&bottom_box, false, false, 0);
    main_box.show_all();

    let _ = get_battery_icon;
    let _ = UpdateMsg::Widgets;
    let _ = get_time_ms;
}
