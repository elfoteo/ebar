//! WiFi menu pages. Port of `src/chromeos_menu_wifi.c`.

use crate::chromeos_menu::{
    chromeos_menu_clear, chromeos_menu_create_header_back_button,
    chromeos_menu_ellipsize_label,
};
use crate::icons::*;
use crate::model::{AsyncOutcome, UpdateMsg};
use crate::state::{BarWindow, Gui};
use crate::wifi::{
    wifi_connect, wifi_disconnect, wifi_has_saved_connection, wifi_list_networks, wifi_set_enabled, WifiNetwork,
};
use gtk::prelude::*;
use std::cell::RefCell;
use std::process::Command;
use std::thread;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub fn wifi_signal_icon(strength: i32, secured: bool) -> &'static str {
    let level = if strength >= 75 {
        4
    } else if strength >= 50 {
        3
    } else if strength >= 25 {
        2
    } else if strength > 0 {
        1
    } else {
        0
    };
    if secured {
        [ICON_WIFI_SEC_0, ICON_WIFI_SEC_1, ICON_WIFI_SEC_2, ICON_WIFI_SEC_3, ICON_WIFI_SEC_4][level]
    } else {
        [ICON_WIFI_0, ICON_WIFI_1, ICON_WIFI_2, ICON_WIFI_3, ICON_WIFI_4][level]
    }
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            while let Some(&n) = chars.peek() {
                chars.next();
                if n == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn nmcli_connect_hidden(ssid: &str, passphrase: &str) -> Result<(), String> {
    let output = Command::new("nmcli")
        .args(["device", "wifi", "connect", ssid, "password", passphrase, "hidden", "yes"])
        .output();
    match output {
        Ok(output) => {
            if output.status.success() {
                Ok(())
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let msg = if !stderr.trim().is_empty() {
                    stderr.to_string()
                } else if !stdout.trim().is_empty() {
                    stdout.to_string()
                } else {
                    "Unknown error".to_string()
                };
                Err(strip_ansi(&msg))
            }
        }
        Err(e) => Err(strip_ansi(&e.to_string())),
    }
}

fn show_wifi_password_entry(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>, ssid: &str) {
    chromeos_menu_clear(bw);
    bw.borrow_mut().menu_view = "wifi-password".to_string();

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    header.style_context().add_class("cb-menu-header");
    let back_btn = chromeos_menu_create_header_back_button();
    {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        back_btn.connect_clicked(move |_| {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                chromeos_menu_show_wifi_networks(&bw, &gui);
            }
        });
    }
    header.pack_start(&back_btn, false, false, 0);
    let title = gtk::Label::new(Some("Connect to WiFi"));
    title.style_context().add_class("cb-menu-header-title");
    header.pack_start(&title, false, false, 0);
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&header, false, false, 0);
    }

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.style_context().add_class("cb-menu-content");
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&content, true, true, 0);
    }

    let ssid_lbl = gtk::Label::new(Some(ssid));
    ssid_lbl.style_context().add_class("cb-menu-wifi-ssid");
    ssid_lbl.set_halign(gtk::Align::Start);
    content.pack_start(&ssid_lbl, false, false, 0);

    let password_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    password_row.style_context().add_class("cb-menu-password-row");

    let entry = gtk::Entry::new();
    entry.style_context().add_class("cb-menu-entry");
    entry.set_visibility(false);
    entry.set_placeholder_text(Some("Password"));
    password_row.pack_start(&entry, true, true, 0);

    let visibility_btn = gtk::Button::with_label(ICON_EYE);
    visibility_btn.style_context().add_class("cb-menu-icon-btn");
    visibility_btn.style_context().add_class("cb-menu-eye-btn");
    visibility_btn.set_halign(gtk::Align::Center);
    visibility_btn.set_valign(gtk::Align::Center);
    {
        let entry = entry.clone();
        let visibility_btn_cb = visibility_btn.clone();
        visibility_btn.connect_clicked(move |_| {
            let visible = gtk::prelude::EntryExt::is_visible(&entry);
            entry.set_visibility(!visible);
            visibility_btn_cb.set_label(if visible { ICON_EYE } else { ICON_EYE_OFF });
        });
    }
    password_row.pack_start(&visibility_btn, false, false, 0);
    content.pack_start(&password_row, false, false, 0);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    actions.set_halign(gtk::Align::Fill);
    actions.set_hexpand(true);

    let cancel_btn = gtk::Button::with_label("Cancel");
    cancel_btn.style_context().add_class("cb-menu-dialog-btn");
    cancel_btn.set_hexpand(true);
    {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        cancel_btn.connect_clicked(move |_| {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                chromeos_menu_show_wifi_networks(&bw, &gui);
            }
        });
    }
    actions.pack_start(&cancel_btn, true, true, 0);

    let connect_btn = gtk::Button::with_label("Connect");
    connect_btn.style_context().add_class("cb-menu-dialog-btn");
    connect_btn.style_context().add_class("cb-menu-dialog-btn-primary");
    connect_btn.set_hexpand(true);
    {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        let entry = entry.clone();
        let ssid = ssid.to_string();
        connect_btn.connect_clicked(move |_| {
            let Some(bw) = weak_bw.upgrade() else { return };
            let Some(gui) = weak_gui.upgrade() else { return };
            let password = entry.text().to_string();
            wifi_connect(&gui.shared, &ssid, Some(&password));
            chromeos_menu_show_wifi_networks(&bw, &gui);
        });
    }
    actions.pack_start(&connect_btn, true, true, 0);

    content.pack_start(&actions, false, false, 0);
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.show_all();
    }
}

struct HiddenDialogWidgets {
    ssid_entry: gtk::Entry,
    password_entry: gtk::Entry,
    error_label: gtk::Label,
    spinner: gtk::Spinner,
    connect_btn: gtk::Button,
    cancel_btn: gtk::Button,
    connecting: bool,
}

fn show_wifi_hidden_network_dialog(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>, preset_ssid: Option<&str>) {
    chromeos_menu_clear(bw);
    bw.borrow_mut().menu_view = "wifi-hidden".to_string();

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    header.style_context().add_class("cb-menu-header");
    let back_btn = chromeos_menu_create_header_back_button();
    {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        back_btn.connect_clicked(move |_| {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                chromeos_menu_show_wifi_networks(&bw, &gui);
            }
        });
    }
    header.pack_start(&back_btn, false, false, 0);
    let title = gtk::Label::new(Some("Hidden Network"));
    title.style_context().add_class("cb-menu-header-title");
    header.pack_start(&title, false, false, 0);
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&header, false, false, 0);
    }

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.style_context().add_class("cb-menu-content");
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&content, true, true, 0);
    }

    let ssid_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    ssid_row.style_context().add_class("cb-menu-password-row");
    let ssid_entry = gtk::Entry::new();
    ssid_entry.style_context().add_class("cb-menu-entry");
    ssid_entry.set_placeholder_text(Some("Network name (SSID)"));
    if let Some(preset) = preset_ssid {
        if !preset.is_empty() {
            ssid_entry.set_text(preset);
            ssid_entry.set_editable(false);
        }
    }
    ssid_row.pack_start(&ssid_entry, true, true, 0);
    content.pack_start(&ssid_row, false, false, 0);

    let password_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    password_row.style_context().add_class("cb-menu-password-row");
    let password_entry = gtk::Entry::new();
    password_entry.style_context().add_class("cb-menu-entry");
    password_entry.set_visibility(false);
    password_entry.set_placeholder_text(Some("Password"));
    if preset_ssid.is_some_and(|s| !s.is_empty()) {
        password_entry.grab_focus();
    }
    password_row.pack_start(&password_entry, true, true, 0);

    let visibility_btn = gtk::Button::with_label(ICON_EYE);
    visibility_btn.style_context().add_class("cb-menu-icon-btn");
    visibility_btn.style_context().add_class("cb-menu-eye-btn");
    visibility_btn.set_halign(gtk::Align::Center);
    visibility_btn.set_valign(gtk::Align::Center);
    {
        let entry = password_entry.clone();
        let button = visibility_btn.clone();
        visibility_btn.connect_clicked(move |_| {
            let visible = gtk::prelude::EntryExt::is_visible(&entry);
            entry.set_visibility(!visible);
            button.set_label(if visible { ICON_EYE } else { ICON_EYE_OFF });
        });
    }
    password_row.pack_start(&visibility_btn, false, false, 0);
    content.pack_start(&password_row, false, false, 0);

    let error_label = gtk::Label::new(None);
    error_label.style_context().add_class("cb-menu-error");
    error_label.set_line_wrap(true);
    error_label.set_no_show_all(true);
    content.pack_start(&error_label, false, false, 0);

    let spinner = gtk::Spinner::new();
    spinner.set_halign(gtk::Align::Center);
    spinner.set_no_show_all(true);
    content.pack_start(&spinner, false, false, 8);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    actions.set_halign(gtk::Align::Fill);
    actions.set_hexpand(true);

    let cancel_btn = gtk::Button::with_label("Cancel");
    cancel_btn.style_context().add_class("cb-menu-dialog-btn");
    cancel_btn.set_hexpand(true);
    {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        cancel_btn.connect_clicked(move |_| {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                chromeos_menu_show_wifi_networks(&bw, &gui);
            }
        });
    }
    actions.pack_start(&cancel_btn, true, true, 0);

    let connect_btn = gtk::Button::with_label("Connect");
    connect_btn.style_context().add_class("cb-menu-dialog-btn");
    connect_btn.style_context().add_class("cb-menu-dialog-btn-primary");
    connect_btn.set_hexpand(true);
    actions.pack_start(&connect_btn, true, true, 0);
    content.pack_start(&actions, false, false, 0);

    let dialog = Rc::new(RefCell::new(HiddenDialogWidgets {
        ssid_entry,
        password_entry,
        error_label,
        spinner,
        connect_btn: connect_btn.clone(),
        cancel_btn: cancel_btn.clone(),
        connecting: false,
    }));

    {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        let dialog = Rc::clone(&dialog);
        connect_btn.connect_clicked(move |_| {
            let Some(bw) = weak_bw.upgrade() else { return };
            let Some(gui) = weak_gui.upgrade() else { return };
            let (ssid, password) = {
                let d = dialog.borrow();
                if d.connecting {
                    return;
                }
                (d.ssid_entry.text().to_string(), d.password_entry.text().to_string())
            };
            if ssid.is_empty() {
                return;
            }
            {
                let mut d = dialog.borrow_mut();
                d.connecting = true;
                d.error_label.hide();
                d.spinner.start();
                d.spinner.show();
                d.connect_btn.set_sensitive(false);
                d.cancel_btn.set_sensitive(false);
                d.ssid_entry.set_sensitive(false);
                d.password_entry.set_sensitive(false);
            }

            let token = gui.shared.next_token();
            let weak_gui = Rc::downgrade(&gui);
            let weak_bw = Rc::downgrade(&bw);
            let dialog_for_cb = Rc::clone(&dialog);
            gui.async_callbacks.borrow_mut().insert(
                token,
                Box::new(move |outcome: AsyncOutcome| {
                    let AsyncOutcome::WifiDone { success, error } = outcome else { return };
                    let mut d = dialog_for_cb.borrow_mut();
                    d.spinner.stop();
                    d.spinner.hide();
                    d.connect_btn.set_sensitive(true);
                    d.cancel_btn.set_sensitive(true);
                    d.ssid_entry.set_sensitive(true);
                    d.password_entry.set_sensitive(true);
                    d.connecting = false;

                    if let Some(error) = error {
                        d.error_label.set_text(&format!("Connection failed: {error}"));
                        d.error_label.show();
                    } else if success {
                        drop(d);
                        if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                            if bw.borrow().menu_view == "wifi-hidden" {
                                chromeos_menu_show_wifi_networks(&bw, &gui);
                            }
                        }
                    }
                }),
            );

            let shared_for_thread = Arc::clone(&gui.shared);
            thread::spawn(move || {
                let result = nmcli_connect_hidden(&ssid, &password);
                shared_for_thread.request(UpdateMsg::AsyncDone {
                    token,
                    outcome: AsyncOutcome::WifiDone {
                        success: result.is_ok(),
                        error: result.err(),
                    },
                });
            });
        });
    }

    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.show_all();
    }
}

fn show_wifi_networks_impl(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    chromeos_menu_clear(bw);
    bw.borrow_mut().menu_view = "wifi-networks".to_string();

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    header.style_context().add_class("cb-menu-header");

    let back_btn = chromeos_menu_create_header_back_button();
    {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        back_btn.connect_clicked(move |_| {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                crate::chromeos_menu_quick_settings::chromeos_menu_show_main(&bw, &gui);
            }
        });
    }
    header.pack_start(&back_btn, false, false, 0);

    let title = gtk::Label::new(Some("WiFi"));
    title.style_context().add_class("cb-menu-header-title");
    header.pack_start(&title, false, false, 0);

    let wifi_on = gui.shared.sys().wifi_enabled;

    let toggle = gtk::Switch::new();
    toggle.style_context().add_class("cb-menu-led-toggle");
    toggle.set_active(wifi_on);
    toggle.set_halign(gtk::Align::Center);
    toggle.set_valign(gtk::Align::Center);
    {
        let weak_gui = Rc::downgrade(gui);
        toggle.connect_notify_local(Some("active"), move |toggle, _| {
            let _ = &weak_gui;
            wifi_set_enabled(toggle.is_active());
        });
    }
    header.pack_end(&toggle, false, false, 0);

    let hidden_btn = gtk::Button::with_label("+");
    hidden_btn.style_context().add_class("cb-menu-icon-btn");
    hidden_btn.set_halign(gtk::Align::Center);
    hidden_btn.set_valign(gtk::Align::Center);
    {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        hidden_btn.connect_clicked(move |_| {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                show_wifi_hidden_network_dialog(&bw, &gui, None);
            }
        });
    }
    header.pack_end(&hidden_btn, false, false, 0);

    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&header, false, false, 0);
    }

    let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&sep, false, false, 8);
    }

    let scroll = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_size_request(-1, 250);
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&scroll, true, true, 0);
    }

    let list_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    scroll.add(&list_box);

    let networks: Vec<WifiNetwork> = if wifi_on { wifi_list_networks(&gui.shared) } else { Vec::new() };
    for network in &networks {
        let btn = gtk::Button::new();
        btn.style_context().add_class("cb-menu-wifi-list-btn");
        let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);

        let icon_lbl = gtk::Label::new(Some(wifi_signal_icon(network.strength, network.secured)));
        icon_lbl.style_context().add_class("icon");
        btn_box.pack_start(&icon_lbl, false, false, 0);

        let text_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let name_lbl = gtk::Label::new(Some(&network.ssid));
        chromeos_menu_ellipsize_label(&name_lbl, 64);
        name_lbl.set_halign(gtk::Align::Start);
        text_box.pack_start(&name_lbl, false, false, 0);

        let security_text = if network.hidden {
            "Hidden"
        } else if network.secured {
            "Protected"
        } else {
            "Open"
        };
        let subtitle = if network.active {
            format!("<span foreground=\"#7fd88f\">{security_text}</span> - Connected")
        } else if network.secured || network.hidden {
            format!("<span foreground=\"#7fd88f\">{security_text}</span>")
        } else {
            security_text.to_string()
        };
        let security_lbl = gtk::Label::new(None);
        security_lbl.set_markup(&subtitle);
        security_lbl.style_context().add_class("subtitle");
        security_lbl.set_halign(gtk::Align::Start);
        text_box.pack_start(&security_lbl, false, false, 0);
        btn_box.pack_start(&text_box, true, true, 0);

        if network.active {
            let check = gtk::Label::new(Some(ICON_CHECK));
            check.style_context().add_class("icon");
            btn_box.pack_end(&check, false, false, 0);
        }

        btn.add(&btn_box);

        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        let ssid = network.ssid.clone();
        let security = network.security.clone();
        let active = network.active;
        let hidden = network.hidden;
        btn.connect_clicked(move |_| {
            let Some(bw) = weak_bw.upgrade() else { return };
            let Some(gui) = weak_gui.upgrade() else { return };
            if active {
                wifi_disconnect(&gui.shared);
                chromeos_menu_show_wifi_networks(&bw, &gui);
            } else if hidden {
                show_wifi_hidden_network_dialog(&bw, &gui, Some(&ssid));
            } else if !security.is_empty() && security != "--" {
                if wifi_has_saved_connection(&gui.shared, &ssid) {
                    wifi_connect(&gui.shared, &ssid, None);
                } else {
                    show_wifi_password_entry(&bw, &gui, &ssid);
                }
            } else {
                wifi_connect(&gui.shared, &ssid, None);
            }
        });

        list_box.pack_start(&btn, false, false, 0);
    }

    if !wifi_on {
        let empty_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        empty_box.set_valign(gtk::Align::Center);
        empty_box.set_halign(gtk::Align::Center);
        empty_box.set_vexpand(true);

        let empty_icon = gtk::Label::new(Some(ICON_WIFI_OFF));
        empty_icon.style_context().add_class("icon");
        empty_icon.set_margin_bottom(8);
        empty_box.pack_start(&empty_icon, false, false, 0);
        let empty_lbl = gtk::Label::new(Some("WiFi is disabled"));
        empty_lbl.style_context().add_class("subtitle");
        empty_box.pack_start(&empty_lbl, false, false, 0);
        list_box.pack_start(&empty_box, false, false, 0);
    }

    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.show_all();
    }
}

pub fn chromeos_menu_show_wifi_networks(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    show_wifi_networks_impl(bw, gui);
}

pub fn chromeos_menu_refresh_wifi_list_if_open(gui: &Rc<Gui>) {
    for bw in gui.windows_snapshot() {
        if bw.borrow().menu_view == "wifi-networks" {
            if let Some(id) = gui.wifi_refresh_pending.borrow_mut().take() {
                id.remove();
            }
            let weak_bw = Rc::downgrade(&bw);
            let weak_gui = Rc::downgrade(gui);
            let id = glib::timeout_add_local(Duration::from_millis(500), move || {
                if let Some(gui) = weak_gui.upgrade() {
                    *gui.wifi_refresh_pending.borrow_mut() = None;
                }
                let Some(bw) = weak_bw.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let Some(gui) = weak_gui.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if bw.borrow().menu_view != "wifi-networks" {
                    return glib::ControlFlow::Break;
                }
                chromeos_menu_show_wifi_networks(&bw, &gui);
                glib::ControlFlow::Break
            });
            *gui.wifi_refresh_pending.borrow_mut() = Some(id);
        }
    }
}
