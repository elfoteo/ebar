//! ChromeOS keyboard-backlight LED page. Port of `src/chromeos_menu_leds.c`.

use crate::chromeos_menu::{
    chromeos_menu_clear, chromeos_menu_create_header_back_button, chromeos_menu_create_subpage_header,
    chromeos_menu_ellipsize_label, create_menu_slider_overlay, slider_get_actual_value, slider_icon, slider_is_updating,
};
use crate::icons::*;
use crate::state::{BarWindow, Gui};
use gtk::prelude::*;
use std::cell::RefCell;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;

const LEDS_SYSFS_DIR: &str = "/sys/class/leds";
const MAX_LEDS: usize = 16;
const MAX_CHANNELS: usize = 8;

#[derive(Debug, Clone, Default)]
struct LedInfo {
    name: String,
    sysfs_path: String,
    max_brightness: i32,
    num_channels: usize,
    channels: Vec<String>,
    channel_max: Vec<i32>,
    channel_val: Vec<i32>,
}

fn read_int(path: &PathBuf) -> Option<i32> {
    fs::read_to_string(path).ok()?.trim().parse::<i32>().ok()
}

fn scan_chromeos_leds() -> Vec<LedInfo> {
    let mut leds = Vec::new();
    let Ok(entries) = fs::read_dir(LEDS_SYSFS_DIR) else {
        return leds;
    };
    for entry in entries.flatten() {
        if leds.len() >= MAX_LEDS {
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !name.contains("chromeos") {
            continue;
        }
        let led_path = PathBuf::from(LEDS_SYSFS_DIR).join(&name);
        let mut led = LedInfo {
            name,
            sysfs_path: led_path.to_string_lossy().into_owned(),
            max_brightness: 100,
            ..Default::default()
        };
        if let Some(v) = read_int(&led_path.join("max_brightness")) {
            led.max_brightness = v;
        }

        if let Ok(data) = fs::read_to_string(led_path.join("multi_index")) {
            for tok in data.trim().split(' ').filter(|s| !s.is_empty()) {
                if led.num_channels >= MAX_CHANNELS {
                    break;
                }
                let mut ch_max = if led.max_brightness > 1 { led.max_brightness } else { 100 };
                if let Some(v) = read_int(&led_path.join(format!("max_brightness_{tok}"))) {
                    ch_max = v;
                }
                led.channels.push(tok.to_string());
                led.channel_max.push(ch_max);
                led.channel_val.push(0);
                led.num_channels += 1;
            }
        }
        leds.push(led);
    }
    leds
}

fn format_led_name(raw: &str) -> String {
    let name = raw
        .strip_prefix("chromeos::")
        .or_else(|| raw.strip_prefix("chromeos:"))
        .unwrap_or(raw);
    let mut out = String::new();
    let mut capitalize = true;
    for c in name.chars() {
        let c = if c == ':' || c == '_' {
            capitalize = true;
            ' '
        } else if capitalize && c.is_ascii_lowercase() {
            capitalize = false;
            c.to_ascii_uppercase()
        } else if c == ' ' {
            capitalize = true;
            c
        } else {
            capitalize = false;
            c
        };
        out.push(c);
    }
    out
}

fn read_led_brightness(sysfs_path: &str) -> i32 {
    read_int(&PathBuf::from(sysfs_path).join("brightness")).unwrap_or(0)
}

fn write_led_brightness(sysfs_path: &str, value: i32) {
    let path = PathBuf::from(sysfs_path).join("brightness");
    match fs::OpenOptions::new().write(true).open(&path) {
        Ok(mut f) => {
            let _ = write!(f, "{value}");
        }
        Err(e) => eprintln!("leds: cannot write {}: {e}", path.display()),
    }
}

fn read_multi_intensity(sysfs_path: &str, led: &mut LedInfo) {
    let Ok(data) = fs::read_to_string(PathBuf::from(sysfs_path).join("multi_intensity")) else {
        return;
    };
    for (idx, tok) in data.trim().split(' ').filter(|s| !s.is_empty()).enumerate() {
        if idx >= led.num_channels {
            break;
        }
        led.channel_val[idx] = tok.parse::<i32>().unwrap_or(0);
    }
}

fn write_multi_intensity(sysfs_path: &str, led: &LedInfo) {
    let path = PathBuf::from(sysfs_path).join("multi_intensity");
    match fs::OpenOptions::new().write(true).open(&path) {
        Ok(mut f) => {
            let mut buf = String::new();
            for (i, val) in led.channel_val.iter().take(led.num_channels).enumerate() {
                if i > 0 {
                    buf.push(' ');
                }
                buf.push_str(&val.to_string());
            }
            let _ = f.write_all(buf.as_bytes());
        }
        Err(e) => eprintln!("leds: cannot write {}: {e}", path.display()),
    }
}

struct LedDetailState {
    led: LedInfo,
    updating: bool,
}

fn set_bulb_icon(range: &gtk::Range, actual: i32) {
    if let Some(label) = slider_icon(range) {
        let current = label.text();
        if actual > 0 && current == ICON_LIGHTBULB_OFF {
            label.set_text(ICON_LIGHTBULB);
        } else if actual == 0 && current == ICON_LIGHTBULB {
            label.set_text(ICON_LIGHTBULB_OFF);
        }
    }
}

fn show_led_detail(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>, led_in: &LedInfo) {
    chromeos_menu_clear(bw);
    bw.borrow_mut().menu_view = "led-detail".to_string();

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    header.style_context().add_class("cb-menu-header");
    let back_btn = chromeos_menu_create_header_back_button();
    {
        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        back_btn.connect_clicked(move |_| {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                chromeos_menu_show_leds(&bw, &gui);
            }
        });
    }
    header.pack_start(&back_btn, false, false, 0);

    let display_name = format_led_name(&led_in.name);
    let title = gtk::Label::new(Some(&display_name));
    title.style_context().add_class("cb-menu-header-title");
    header.pack_start(&title, false, false, 0);
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&header, false, false, 0);
    }

    let scroll = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_overlay_scrolling(false);
    scroll.set_vexpand(true);
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&scroll, true, true, 0);
    }

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    scroll.add(&content);

    let state = Rc::new(RefCell::new(LedDetailState {
        led: led_in.clone(),
        updating: false,
    }));
    if led_in.num_channels > 1 {
        let mut s = state.borrow_mut();
        read_multi_intensity(&led_in.sysfs_path, &mut s.led);
    }

    let cur = read_led_brightness(&led_in.sysfs_path);

    if led_in.max_brightness <= 1 {
        let toggle_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        toggle_row.set_margin_start(8);
        toggle_row.set_margin_end(8);
        toggle_row.set_margin_top(6);
        toggle_row.set_margin_bottom(6);

        let lbl = gtk::Label::new(Some("Brightness"));
        lbl.set_halign(gtk::Align::Start);
        lbl.set_hexpand(true);
        toggle_row.pack_start(&lbl, true, true, 0);

        let toggle = gtk::Switch::new();
        toggle.style_context().add_class("cb-menu-led-toggle");
        toggle.set_active(cur > 0);
        {
            let state = Rc::clone(&state);
            toggle.connect_notify_local(Some("active"), move |toggle, _| {
                let s = state.borrow();
                write_led_brightness(
                    &s.led.sysfs_path,
                    if toggle.is_active() { s.led.max_brightness } else { 0 },
                );
                if s.led.num_channels > 1 {
                    write_multi_intensity(&s.led.sysfs_path, &s.led);
                }
            });
        }
        toggle_row.pack_end(&toggle, false, false, 0);
        content.pack_start(&toggle_row, false, false, 0);
    } else {
        let pct = (cur as f64 * 100.0 / led_in.max_brightness as f64 + 0.5) as i32;
        let start_icon = if pct > 0 { ICON_LIGHTBULB } else { ICON_LIGHTBULB_OFF };
        state.borrow_mut().updating = true;
        let slider = {
            let state = Rc::clone(&state);
            create_menu_slider_overlay(
                start_icon,
                pct as f64,
                Some(Box::new(move |range| {
                    if state.borrow().updating || slider_is_updating(range) {
                        return;
                    }
                    let actual = (slider_get_actual_value(range) + 0.5) as i32;
                    let mut s = state.borrow_mut();
                    let target = (actual as f64 / 100.0 * s.led.max_brightness as f64 + 0.5) as i32;
                    write_led_brightness(&s.led.sysfs_path, target);
                    if s.led.num_channels > 1 {
                        for i in 0..s.led.num_channels {
                            s.led.channel_val[i] = (actual as f64 / 100.0 * s.led.channel_max[i] as f64 + 0.5) as i32;
                        }
                        write_multi_intensity(&s.led.sysfs_path, &s.led);
                    }
                    drop(s);
                    set_bulb_icon(range, actual);
                })),
                None,
            )
        };
        state.borrow_mut().updating = false;
        content.pack_start(&slider, false, false, 0);
    }

    if led_in.num_channels > 1 {
        let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
        content.pack_start(&sep, false, false, 8);

        let ch_title = gtk::Label::new(Some("Channels"));
        ch_title.style_context().add_class("cb-menu-section-label");
        ch_title.set_halign(gtk::Align::Start);
        ch_title.set_margin_start(8);
        content.pack_start(&ch_title, false, false, 0);

        for ch in 0..led_in.num_channels {
            let ch_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            ch_row.set_margin_start(8);
            ch_row.set_margin_end(8);

            let raw = &led_in.channels[ch];
            let mut ch_name = String::new();
            if let Some(first) = raw.chars().next() {
                ch_name.push(first.to_ascii_uppercase());
                ch_name.extend(raw.chars().skip(1));
            }
            let ch_name_lbl = gtk::Label::new(Some(&ch_name));
            ch_name_lbl.style_context().add_class("cb-menu-led-channels");
            ch_name_lbl.set_halign(gtk::Align::Start);
            ch_name_lbl.set_size_request(50, -1);
            ch_row.pack_start(&ch_name_lbl, false, false, 0);

            let (ch_pct, ch_icon) = {
                let s = state.borrow();
                let ch_pct = (s.led.channel_val[ch] as f64 * 100.0 / s.led.channel_max[ch] as f64 + 0.5) as i32;
                (ch_pct, if ch_pct > 0 { ICON_LIGHTBULB } else { ICON_LIGHTBULB_OFF })
            };
            state.borrow_mut().updating = true;
            let ch_slider = {
                let state = Rc::clone(&state);
                let channel = ch;
                create_menu_slider_overlay(
                    ch_icon,
                    ch_pct as f64,
                    Some(Box::new(move |range| {
                        if state.borrow().updating || slider_is_updating(range) {
                            return;
                        }
                        let actual = (slider_get_actual_value(range) + 0.5) as i32;
                        let mut s = state.borrow_mut();
                        let target = (actual as f64 / 100.0 * s.led.channel_max[channel] as f64 + 0.5) as i32;
                        s.led.channel_val[channel] = target;
                        write_led_brightness(&s.led.sysfs_path, s.led.max_brightness);
                        write_multi_intensity(&s.led.sysfs_path, &s.led);
                        drop(s);
                        set_bulb_icon(range, actual);
                    })),
                    None,
                )
            };
            state.borrow_mut().updating = false;
            ch_row.pack_start(&ch_slider, true, true, 0);
            content.pack_start(&ch_row, false, false, 0);
        }
    }

    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.show_all();
    }
}

pub fn chromeos_menu_show_leds(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    chromeos_menu_clear(bw);
    bw.borrow_mut().menu_view = "leds".to_string();

    chromeos_menu_create_subpage_header(bw, gui, "LEDs");

    let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&sep, false, false, 8);
    }

    let scroller = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_overlay_scrolling(false);
    scroller.set_size_request(-1, 250);
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&scroller, true, true, 0);
    }

    let list_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    scroller.add(&list_box);

    let leds = scan_chromeos_leds();
    if leds.is_empty() {
        let empty_lbl = gtk::Label::new(Some("No ChromeOS LEDs found"));
        empty_lbl.set_halign(gtk::Align::Center);
        empty_lbl.set_margin_top(24);
        list_box.pack_start(&empty_lbl, false, false, 0);
        if let Some(main_box) = &bw.borrow().cb_menu_main_box {
            main_box.show_all();
        }
        return;
    }

    for led in leds {
        let btn = gtk::Button::new();
        btn.style_context().add_class("cb-menu-wifi-list-btn");
        let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);

        let text_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let display_name = format_led_name(&led.name);
        let name_lbl = gtk::Label::new(Some(&display_name));
        chromeos_menu_ellipsize_label(&name_lbl, 48);
        name_lbl.set_halign(gtk::Align::Start);
        text_box.pack_start(&name_lbl, false, false, 0);

        let subtitle = if led.num_channels > 1 {
            led.channels.join(" · ")
        } else if led.max_brightness <= 1 {
            "On / Off".to_string()
        } else {
            format!("0 – {}", led.max_brightness)
        };
        let sub_lbl = gtk::Label::new(Some(&subtitle));
        sub_lbl.style_context().add_class("subtitle");
        sub_lbl.set_halign(gtk::Align::Start);
        text_box.pack_start(&sub_lbl, false, false, 0);
        btn_box.pack_start(&text_box, true, true, 0);

        let arrow = gtk::Label::new(Some(ICON_CHEVRON_RIGHT));
        arrow.style_context().add_class("icon");
        btn_box.pack_end(&arrow, false, false, 0);
        btn.add(&btn_box);

        let weak_bw = Rc::downgrade(bw);
        let weak_gui = Rc::downgrade(gui);
        let led_for_cb = led.clone();
        btn.connect_clicked(move |_| {
            if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
                show_led_detail(&bw, &gui, &led_for_cb);
            }
        });
        list_box.pack_start(&btn, false, false, 0);
    }

    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.show_all();
    }
}
