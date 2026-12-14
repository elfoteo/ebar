//! Bar widgets + update loop. Port of `src/widgets.c`.

use crate::bar::ensure_anim_timer;
use crate::chromeos_bar::chromeos_update_tray;
use crate::chromeos_popup::{trigger_brightness_popup_idle, trigger_volume_popup_idle};
use crate::config::{c_atoi, c_atof};
use crate::icons::*;
use crate::ipc;
use crate::model::*;
use crate::nightlight;
use crate::pulse::{pulse_set_mute, pulse_set_volume};
use crate::state::{BarWindow, Gui, MetricWidget};
use crate::util::{brightnessctl_set, get_time_ms, get_volume_icon, launch_detached, spawn_async};
use gtk::prelude::*;
use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::{Rc, Weak};

// ── small helpers ───────────────────────────────────────────────────────────

fn cursor_for(widget: &impl IsA<gtk::Widget>, name: &str, event: &gdk::EventCrossing) {
    if let Some(window) = event.window() {
        let display = widget.as_ref().display();
        if let Some(cursor) = gdk::Cursor::from_name(&display, name) {
            window.set_cursor(Some(&cursor));
        }
    }
}

fn on_btn_enter(_widget: &gtk::Widget, event: &gdk::EventCrossing) -> glib::Propagation {
    cursor_for(_widget, "pointer", event);
    glib::Propagation::Proceed
}

fn on_btn_leave(widget: &gtk::Widget, event: &gdk::EventCrossing) -> glib::Propagation {
    cursor_for(widget, "default", event);
    glib::Propagation::Proceed
}

fn compute_scroll_delta(event: &gdk::EventScroll, step: f64) -> f64 {
    match event.direction() {
        gdk::ScrollDirection::Up => step,
        gdk::ScrollDirection::Down => -step,
        gdk::ScrollDirection::Smooth => -event.delta().1 * step,
        _ => 0.0,
    }
}

fn draw_ring(cr: &gtk::cairo::Context, alloc: &gdk::Rectangle, pct: f64, ring: &gdk::RGBA) {
    let cx = alloc.width() as f64 / 2.0;
    let cy = alloc.height() as f64 / 2.0;
    let radius = (alloc.width().min(alloc.height()) as f64 / 2.0) - RING_THICKNESS / 2.0 - RING_PADDING;
    let start = -PI / 2.0;

    cr.set_line_width(RING_THICKNESS);
    cr.set_line_cap(gtk::cairo::LineCap::Round);

    cr.set_source_rgba(ring.red(), ring.green(), ring.blue(), 0.15);
    cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
    let _ = cr.stroke();

    if pct > 0.5 {
        let end = start + (pct / 100.0) * 2.0 * PI;
        cr.set_source_rgba(ring.red(), ring.green(), ring.blue(), ring.alpha());
        cr.arc(cx, cy, radius, start, end);
        let _ = cr.stroke();
    }
}

fn on_ring_draw_generic(widget: &gtk::DrawingArea, cr: &gtk::cairo::Context, pct: f64, state: &crate::state::Shared) {
    let alloc = widget.allocation();
    let ring = gdk::RGBA::parse(&state.config.colors.ring_color)
        .unwrap_or_else(|_| gdk::RGBA::new(1.0, 1.0, 1.0, 0.9));
    draw_ring(cr, &alloc, pct, &ring);
}

// ── workspace ───────────────────────────────────────────────────────────────

pub fn widget_workspaces(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Widget {
    let state = &gui.shared;
    let count = state.config.workspaces.count.max(0) as usize;
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    bx.set_valign(gtk::Align::Center);
    let mut labels = Vec::with_capacity(count);
    for _ in 0..count {
        let label = gtk::Label::new(None);
        label.style_context().add_class("workspace-label");
        bx.pack_start(&label, false, false, 0);
        labels.push(label);
    }
    bw.borrow_mut().ws_labels = labels;
    bx.upcast()
}

pub fn widget_clock(bw: &Rc<RefCell<BarWindow>>) -> gtk::Widget {
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bx.set_valign(gtk::Align::Center);
    let time = gtk::Label::new(Some(""));
    time.set_widget_name("clock-time");
    let date = gtk::Label::new(Some(""));
    date.set_widget_name("clock-date");
    bx.pack_start(&time, false, false, 0);
    bx.pack_start(&date, false, false, 0);
    let mut b = bw.borrow_mut();
    b.clock_time_label = Some(time);
    b.clock_date_label = Some(date);
    bx.upcast()
}

pub fn widget_media(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Widget {
    let _ = gui;
    let media_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    media_box.style_context().add_class("media-box");
    media_box.set_valign(gtk::Align::Center);

    let prev = gtk::Button::with_label(ICON_MEDIA_PREV);
    let play = gtk::Button::with_label(ICON_MEDIA_PLAY);
    let next = gtk::Button::with_label(ICON_MEDIA_NEXT);
    for button in [&prev, &play, &next] {
        button.set_can_focus(false);
        button.set_valign(gtk::Align::Center);
        button.connect_enter_notify_event(|w, e| on_btn_enter(w.upcast_ref(), e));
        button.connect_leave_notify_event(|w, e| on_btn_leave(w.upcast_ref(), e));
    }
    prev.connect_clicked(|_| spawn_async("playerctl previous || playerctl -p %any previous"));
    play.connect_clicked(|_| spawn_async("playerctl play-pause"));
    next.connect_clicked(|_| spawn_async("playerctl next || playerctl -p %any next"));

    media_box.pack_start(&prev, false, false, 0);
    media_box.pack_start(&play, false, false, 0);
    media_box.pack_start(&next, false, false, 0);

    let sep = gtk::Separator::new(gtk::Orientation::Vertical);
    sep.style_context().add_class("media-sep");
    media_box.pack_start(&sep, false, false, 0);

    let text_vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text_vbox.set_valign(gtk::Align::Center);

    let title = gtk::Label::new(Some(""));
    title.style_context().add_class("media-title-label");
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_xalign(0.0);
    title.set_size_request(1, -1);
    text_vbox.pack_start(&title, false, false, 0);

    let artist = gtk::Label::new(Some(""));
    artist.style_context().add_class("media-artist-label");
    artist.set_ellipsize(gtk::pango::EllipsizeMode::End);
    artist.set_xalign(0.0);
    artist.set_size_request(1, -1);
    text_vbox.pack_start(&artist, false, false, 0);

    media_box.pack_start(&text_vbox, false, false, 0);

    {
        let mut b = bw.borrow_mut();
        b.media_play_btn = Some(play);
        b.media_title_label = Some(title);
        b.media_artist_label = Some(artist);
        b.media_sep = Some(sep.upcast());
    }
    media_box.upcast()
}

// ── volume ──────────────────────────────────────────────────────────────────

fn on_volume_scroll(_widget: &gtk::EventBox, event: &gdk::EventScroll, gui: &Rc<Gui>) -> glib::Propagation {
    let delta = compute_scroll_delta(event, VOLUME_SCROLL_STEP);
    if delta == 0.0 {
        return glib::Propagation::Stop;
    }
    let shared = &gui.shared;
    {
        let mut sys = shared.sys();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        shared
            .last_manual_vol_update
            .store(now, std::sync::atomic::Ordering::SeqCst);
        sys.vol = (sys.vol as f64 + delta).clamp(0.0, 100.0) as f32;
    }
    let vol = shared.sys().vol;
    pulse_set_volume(gui, vol);
    shared.request(UpdateMsg::VolumePopup);
    update_widgets_idle(gui);
    glib::Propagation::Stop
}

fn on_volume_click(_widget: &gtk::EventBox, event: &gdk::EventButton, gui: &Rc<Gui>) -> glib::Propagation {
    let shared = &gui.shared;
    match event.button() {
        1 => spawn_async(&shared.config.volume.app),
        3 => {
            let muted = {
                let mut sys = shared.sys();
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                shared
                    .last_manual_vol_update
                    .store(now, std::sync::atomic::Ordering::SeqCst);
                sys.vol_muted = !sys.vol_muted;
                sys.vol_muted
            };
            pulse_set_mute(gui, muted);
            update_widgets_idle(gui);
        }
        _ => {}
    }
    glib::Propagation::Stop
}

pub fn widget_volume(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Widget {
    let evbox = gtk::EventBox::new();
    evbox.set_above_child(true);
    evbox.set_valign(gtk::Align::Center);
    evbox.add_events(
        gdk::EventMask::SCROLL_MASK
            | gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::ENTER_NOTIFY_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK,
    );
    let g = Rc::downgrade(gui);
    evbox.connect_scroll_event(move |w, e| match g.upgrade() {
        Some(gui) => on_volume_scroll(w, e, &gui),
        None => glib::Propagation::Proceed,
    });
    let g = Rc::downgrade(gui);
    evbox.connect_button_press_event(move |w, e| match g.upgrade() {
        Some(gui) => on_volume_click(w, e, &gui),
        None => glib::Propagation::Proceed,
    });
    evbox.connect_enter_notify_event(|w, e| on_btn_enter(w.upcast_ref(), e));
    evbox.connect_leave_notify_event(|w, e| on_btn_leave(w.upcast_ref(), e));

    let overlay = gtk::Overlay::new();
    let ring = gtk::DrawingArea::new();
    ring.set_size_request(RING_SIZE, RING_SIZE);
    ring.set_halign(gtk::Align::Center);
    ring.set_valign(gtk::Align::Center);
    let shared_for_draw = std::sync::Arc::clone(&gui.shared);
    ring.connect_draw(move |w, cr| {
        let (pct, muted) = {
            let sys = shared_for_draw.sys();
            (sys.visual_volume as f64, sys.vol_muted)
        };
        on_ring_draw_generic(w, cr, if muted { 0.0 } else { pct }, &shared_for_draw);
        glib::Propagation::Proceed
    });
    overlay.add(&ring);

    let label = gtk::Label::new(Some(""));
    label.set_halign(gtk::Align::Center);
    label.set_valign(gtk::Align::Center);
    label.style_context().add_class("volume-btn");
    overlay.add_overlay(&label);

    evbox.add(&overlay);
    {
        let mut b = bw.borrow_mut();
        b.volume_btn = Some(label);
        b.volume_ring = Some(ring);
    }
    evbox.upcast()
}

// ── brightness ──────────────────────────────────────────────────────────────

fn on_brightness_scroll(_widget: &gtk::EventBox, event: &gdk::EventScroll, bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> glib::Propagation {
    let delta = compute_scroll_delta(event, BRIGHTNESS_SCROLL_STEP);
    if delta == 0.0 {
        return glib::Propagation::Stop;
    }
    let bright = {
        let mut sys = gui.shared.sys();
        sys.brightness = (sys.brightness as f64 + delta).clamp(0.0, 100.0) as f32;
        sys.brightness
    };
    brightnessctl_set(bright);
    let g = Rc::downgrade(gui);
    let b = bw.clone();
    glib::idle_add_local_once(move || {
        if let Some(gui) = g.upgrade() {
            trigger_brightness_popup_idle(&b, &gui);
        }
    });
    update_widgets_idle(gui);
    glib::Propagation::Stop
}

fn on_brightness_click() -> glib::Propagation {
    glib::Propagation::Stop
}

pub fn widget_brightness(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Widget {
    let overlay = gtk::Overlay::new();
    let btn = gtk::Label::new(Some(ICON_BRIGHTNESS));
    btn.style_context().add_class("nightlight-btn");
    let ring = gtk::DrawingArea::new();
    ring.set_size_request(RING_SIZE, RING_SIZE);
    let shared_for_draw = std::sync::Arc::clone(&gui.shared);
    ring.connect_draw(move |w, cr| {
        let bright = shared_for_draw.sys().visual_brightness as f64;
        on_ring_draw_generic(w, cr, bright, &shared_for_draw);
        glib::Propagation::Proceed
    });

    let ev = gtk::EventBox::new();
    ev.set_visible_window(false);
    ev.add(&overlay);
    ev.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::BUTTON_PRESS_MASK);
    let b = bw.clone();
    let g = Rc::downgrade(gui);
    ev.connect_scroll_event(move |w, e| match g.upgrade() {
        Some(gui) => on_brightness_scroll(w, e, &b, &gui),
        None => glib::Propagation::Proceed,
    });
    ev.connect_button_press_event(|_, _| on_brightness_click());

    overlay.add(&btn);
    overlay.add_overlay(&ring);

    {
        let mut b = bw.borrow_mut();
        b.brightness_btn = Some(btn);
        b.brightness_ring = Some(ring);
    }
    ev.upcast()
}

// ── nightlight ──────────────────────────────────────────────────────────────

fn on_nightlight_scroll(_widget: &gtk::EventBox, event: &gdk::EventScroll, gui: &Rc<Gui>) -> glib::Propagation {
    let step = gui.shared.config.nightlight.step as f64;
    let delta = compute_scroll_delta(event, step);

    let (old_level, new_level, last) = {
        let mut sys = gui.shared.sys();
        let old_level = sys.nightlight_level;
        let new_level = ((old_level as f64 + delta).clamp(0.0, 100.0)) as i32;
        sys.nightlight_level = new_level;
        sys.nightlight_on = new_level > 0;
        if new_level > 0 {
            sys.nightlight_last_level = new_level;
        }
        (old_level, new_level, sys.nightlight_last_level)
    };

    if new_level > 0 {
        nightlight::nightlight_save_state(true, new_level);
    } else {
        nightlight::nightlight_save_state(false, last);
    }
    nightlight::nightlight_scroll(gui, old_level, new_level);
    glib::Propagation::Stop
}

fn on_nightlight_click(_widget: &gtk::EventBox, event: &gdk::EventButton, gui: &Rc<Gui>) -> glib::Propagation {
    if event.button() != 1 {
        return glib::Propagation::Stop;
    }
    let level = gui.shared.sys().nightlight_level;
    if level > 0 {
        {
            let mut sys = gui.shared.sys();
            sys.nightlight_level = 0;
            sys.nightlight_on = false;
        }
        let last = gui.shared.sys().nightlight_last_level;
        nightlight::nightlight_save_state(false, last);
        nightlight::nightlight_reset(gui);
    } else {
        let mut last = gui.shared.sys().nightlight_last_level;
        if last <= 0 {
            let (_, loaded) = nightlight::nightlight_load_state();
            last = loaded;
        }
        if last <= 0 {
            last = NIGHTLIGHT_DEFAULT_LEVEL;
        }
        {
            let mut sys = gui.shared.sys();
            sys.nightlight_level = last;
            sys.nightlight_on = true;
        }
        nightlight::nightlight_save_state(true, last);
        nightlight::nightlight_apply(gui);
    }
    update_widgets_idle(gui);
    glib::Propagation::Stop
}

pub fn widget_nightlight(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Widget {
    if gui.shared.sys().nightlight_last_level <= 0 {
        let (_, loaded) = nightlight::nightlight_load_state();
        gui.shared.sys().nightlight_last_level = loaded;
    }

    let evbox = gtk::EventBox::new();
    evbox.set_above_child(true);
    evbox.set_valign(gtk::Align::Center);
    evbox.add_events(
        gdk::EventMask::SCROLL_MASK
            | gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::ENTER_NOTIFY_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK,
    );
    let g = Rc::downgrade(gui);
    evbox.connect_scroll_event(move |w, e| match g.upgrade() {
        Some(gui) => on_nightlight_scroll(w, e, &gui),
        None => glib::Propagation::Proceed,
    });
    let g = Rc::downgrade(gui);
    evbox.connect_button_press_event(move |w, e| match g.upgrade() {
        Some(gui) => on_nightlight_click(w, e, &gui),
        None => glib::Propagation::Proceed,
    });
    evbox.connect_enter_notify_event(|w, e| on_btn_enter(w.upcast_ref(), e));
    evbox.connect_leave_notify_event(|w, e| on_btn_leave(w.upcast_ref(), e));

    let overlay = gtk::Overlay::new();
    let ring = gtk::DrawingArea::new();
    ring.set_size_request(RING_SIZE, RING_SIZE);
    ring.set_halign(gtk::Align::Center);
    ring.set_valign(gtk::Align::Center);
    let shared_for_draw = std::sync::Arc::clone(&gui.shared);
    ring.connect_draw(move |w, cr| {
        let level = shared_for_draw.sys().nightlight_level as f64;
        on_ring_draw_generic(w, cr, level, &shared_for_draw);
        glib::Propagation::Proceed
    });
    overlay.add(&ring);

    let btn = gtk::Label::new(Some("\u{f0599}")); // sun, off by default
    btn.set_halign(gtk::Align::Center);
    btn.set_valign(gtk::Align::Center);
    btn.style_context().add_class("nightlight-btn");
    overlay.add_overlay(&btn);

    evbox.add(&overlay);
    {
        let mut b = bw.borrow_mut();
        b.nightlight_ring = Some(ring);
        b.nightlight_btn = Some(btn);
    }
    evbox.upcast()
}

// ── bluetooth ───────────────────────────────────────────────────────────────

fn on_bluetooth_click(_widget: &gtk::EventBox, event: &gdk::EventButton, gui: &Rc<Gui>) -> glib::Propagation {
    if event.button() != 1 {
        return glib::Propagation::Stop;
    }
    let powered = gui.shared.sys().bluetooth_powered;
    let _ = crate::bluetooth::bluetooth_set_powered(!powered);
    crate::bluetooth::fetch_bluetooth(&gui.shared);
    update_widgets_idle(gui);
    glib::Propagation::Stop
}

pub fn widget_bluetooth(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Widget {
    let evbox = gtk::EventBox::new();
    evbox.set_above_child(true);
    evbox.set_valign(gtk::Align::Center);
    evbox.add_events(
        gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::ENTER_NOTIFY_MASK | gdk::EventMask::LEAVE_NOTIFY_MASK,
    );
    let g = Rc::downgrade(gui);
    evbox.connect_button_press_event(move |w, e| match g.upgrade() {
        Some(gui) => on_bluetooth_click(w, e, &gui),
        None => glib::Propagation::Proceed,
    });
    evbox.connect_enter_notify_event(|w, e| on_btn_enter(w.upcast_ref(), e));
    evbox.connect_leave_notify_event(|w, e| on_btn_leave(w.upcast_ref(), e));

    let overlay = gtk::Overlay::new();
    let ring = gtk::DrawingArea::new();
    ring.set_size_request(RING_SIZE, RING_SIZE);
    ring.set_halign(gtk::Align::Center);
    ring.set_valign(gtk::Align::Center);
    let shared_for_draw = std::sync::Arc::clone(&gui.shared);
    ring.connect_draw(move |w, cr| {
        let powered = shared_for_draw.sys().bluetooth_powered;
        on_ring_draw_generic(w, cr, if powered { 100.0 } else { 0.0 }, &shared_for_draw);
        glib::Propagation::Proceed
    });
    overlay.add(&ring);

    let btn = gtk::Label::new(Some(ICON_BLUETOOTH_OFF));
    btn.set_halign(gtk::Align::Center);
    btn.set_valign(gtk::Align::Center);
    btn.style_context().add_class("bluetooth-btn");
    overlay.add_overlay(&btn);

    evbox.add(&overlay);
    {
        let mut b = bw.borrow_mut();
        b.bluetooth_ring = Some(ring);
        b.bluetooth_btn = Some(btn);
    }
    evbox.upcast()
}

// ── launcher (pinned apps) ──────────────────────────────────────────────────

pub fn widget_launcher(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Widget {
    let _ = bw;
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    bx.style_context().add_class("launcher");

    for app in &gui.shared.config.launcher.apps {
        let btn = gtk::Button::new();
        btn.set_relief(gtk::ReliefStyle::None);
        btn.style_context().add_class("cb-app-btn");

        let pix = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&app.icon_path, 36, 36, true);
        let img = match pix {
            Ok(pix) => gtk::Image::from_pixbuf(Some(&pix)),
            Err(e) => {
                eprintln!("launcher: cannot load icon {}: {e}", app.icon_path);
                gtk::Image::from_icon_name(Some("application-x-executable"), gtk::IconSize::Dnd)
            }
        };
        img.set_halign(gtk::Align::Center);
        img.set_valign(gtk::Align::Center);
        btn.add(&img);

        let action = app.action.clone();
        btn.connect_clicked(move |_| launch_detached(&action));
        bx.pack_start(&btn, false, false, 0);
    }
    bx.upcast()
}

// ── metrics ─────────────────────────────────────────────────────────────────

fn create_metric_box(icon_str: &str, use_bars: bool) -> (gtk::Widget, MetricWidget) {
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bx.set_valign(gtk::Align::Center);
    let icon = gtk::Label::new(Some(icon_str));
    icon.set_valign(gtk::Align::Center);
    icon.style_context().add_class("metric-icon");

    let widget = if use_bars {
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        scale.set_draw_value(false);
        scale.set_can_focus(false);
        scale.set_size_request(55, 10);
        scale.style_context().add_class("metric-scale");
        scale.set_valign(gtk::Align::Center);
        let mw = MetricWidget::Scale(scale.clone());
        (scale.upcast::<gtk::Widget>(), mw)
    } else {
        let label = gtk::Label::new(Some("0%"));
        label.style_context().add_class("metric-label");
        label.set_valign(gtk::Align::Center);
        (label.clone().upcast::<gtk::Widget>(), MetricWidget::Label(label))
    };

    bx.pack_start(&icon, false, false, 0);
    bx.pack_start(&widget.0, false, false, 0);
    (bx.upcast(), widget.1)
}

pub fn widget_metrics(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Widget {
    let grid = gtk::Grid::new();
    grid.set_valign(gtk::Align::Center);
    let icons = [
        ICON_METRIC_RAM,
        ICON_METRIC_CPU,
        ICON_METRIC_GPU,
        ICON_METRIC_DISK,
        ICON_METRIC_TEMP,
        ICON_METRIC_TEMP,
    ];
    for r in 0..2 {
        for c in 0..3 {
            let metric = gui.shared.config.metrics.layout[r][c];
            let cell = r * 3 + c;
            if metric != MetricType::None {
                let (widget, mw) = create_metric_box(icons[metric as usize], gui.shared.config.metrics.use_bars);
                grid.attach(&widget, c as i32, r as i32, 1, 1);
                bw.borrow_mut().metrics_widgets[cell] = Some(mw);
            }
        }
    }
    grid.style_context().add_class("metrics");
    grid.upcast()
}

// ── updates ─────────────────────────────────────────────────────────────────

fn format_now(fmt: &str) -> String {
    glib::DateTime::now_local()
        .ok()
        .and_then(|dt| dt.format(fmt).ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

pub fn update_workspace_display(gui: &Rc<Gui>) {
    let shared = &gui.shared;
    let active = shared.active_workspace();
    let counts = *shared.ws_win_count.lock().unwrap();
    let cfg = &shared.config.workspaces;

    for bw in gui.windows_snapshot() {
        let b = bw.borrow_mut();
        if let Some(label) = &b.cb_desk_label {
            label.set_text(&format!("Desk {active}"));
            label.queue_draw();
        }
        for i in 0..cfg.count.max(0) as usize {
            let Some(label) = b.ws_labels.get(i) else { continue };
            let ws_id = (i + 1) as i32;
            let occupied = counts.get(ws_id as usize).copied().unwrap_or(0) > 0;
            let symbol = if occupied { &cfg.icon_occupied } else { &cfg.icon_empty };
            label.set_text(symbol);
            let ctx = label.style_context();
            ctx.remove_class("workspace-active");
            ctx.remove_class("workspace-occupied");
            if ws_id == active {
                ctx.add_class("workspace-active");
            } else if occupied {
                ctx.add_class("workspace-occupied");
            }

            if !occupied && !cfg.show_empty && ws_id != active {
                label.hide();
            } else {
                label.show();
            }
            label.queue_draw();
        }
        if let Some(window) = &b.window {
            window.queue_draw();
        }
    }
}

fn update_metric_widget(widget: &MetricWidget, metric: MetricType, d: &SystemData, use_bars: bool) {
    if use_bars {
        let val = match metric {
            MetricType::Ram => d.ram_val,
            MetricType::Cpu => d.cpu_val,
            MetricType::Gpu => d.gpu_val,
            MetricType::Disk => d.disk_val,
            MetricType::Temp => d.temp_val,
            MetricType::GpuTemp => d.gpu_temp_val,
            MetricType::None => return,
        };
        if let MetricWidget::Scale(scale) = widget {
            scale.set_value(val);
            scale.queue_draw();
        }
    } else {
        let text = match metric {
            MetricType::Ram => format!("{:.1}/{:.1}", d.ram_total - d.ram_avail, d.ram_total),
            MetricType::Cpu => format!("{:.0}%", d.cpu_val),
            MetricType::Gpu => format!("{:.0}%", d.gpu_val),
            MetricType::Disk => format!("{:.0}%", d.disk_val),
            MetricType::Temp => format!("{:.0}°C", d.temp_val),
            MetricType::GpuTemp => format!("{:.0}°C", d.gpu_temp_val),
            MetricType::None => return,
        };
        if let MetricWidget::Label(label) = widget {
            label.set_text(&text);
            label.queue_draw();
        }
    }
}

pub fn get_wifi_icon(q: i32) -> &'static str {
    if q <= 0 {
        ICON_WIFI_0
    } else if q < 25 {
        ICON_WIFI_1
    } else if q < 50 {
        ICON_WIFI_2
    } else if q < 75 {
        ICON_WIFI_3
    } else {
        ICON_WIFI_4
    }
}

pub fn get_battery_icon(cap: i32, charging: bool) -> &'static str {
    const DISCHARGING: [&str; 10] = [
        ICON_BATTERY_10,
        ICON_BATTERY_20,
        ICON_BATTERY_30,
        ICON_BATTERY_40,
        ICON_BATTERY_50,
        ICON_BATTERY_60,
        ICON_BATTERY_70,
        ICON_BATTERY_80,
        ICON_BATTERY_90,
        ICON_BATTERY_100,
    ];
    const CHARGING: [&str; 10] = [
        ICON_BATTERY_CHG_10,
        ICON_BATTERY_CHG_20,
        ICON_BATTERY_CHG_30,
        ICON_BATTERY_CHG_40,
        ICON_BATTERY_CHG_50,
        ICON_BATTERY_CHG_60,
        ICON_BATTERY_CHG_70,
        ICON_BATTERY_CHG_80,
        ICON_BATTERY_CHG_90,
        ICON_BATTERY_CHG_100,
    ];
    if cap < 0 {
        return ICON_BATTERY_UNKNOWN;
    }
    let mut idx = (cap + 5) / 10 - 1;
    if idx >= 10 {
        idx = 9;
    }
    if idx < 0 {
        idx = 0;
    }
    if charging {
        CHARGING[idx as usize]
    } else {
        DISCHARGING[idx as usize]
    }
}

pub fn update_widgets_idle_reset(gui: &Rc<Gui>) {
    let mut cache = gui.update_cache.borrow_mut();
    cache.last_d_init = false;
    cache.last_ws_count_init = false;
}

pub fn update_widgets_idle(gui: &Rc<Gui>) {
    let shared = &gui.shared;
    let d = shared.sys().clone();
    let active_workspace = shared.active_workspace();
    let ws_win_count = *shared.ws_win_count.lock().unwrap();

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let mut cache = gui.update_cache.borrow_mut();
    let first = !cache.last_d_init;
    if first {
        cache.last_d = SystemData::default();
        cache.last_d.vol = -1.0;
        cache.last_d.vol_muted = false;
        cache.last_d.visual_brightness = -1.0;
        cache.last_d.nightlight_level = -1;
        cache.last_d.is_playing = false;
        cache.last_d_init = true;
    }
    if !cache.last_ws_count_init {
        cache.last_ws_count = [-1; MAX_WORKSPACES + 1];
        cache.last_ws_count_init = true;
    }

    let time_changed = first || now / 60 != cache.last_time / 60;
    cache.last_time = now;
    let last = &cache.last_d;

    let bat_changed = first
        || d.bat_percent != last.bat_percent
        || d.bat_charging != last.bat_charging
        || d.bat_time_remaining != last.bat_time_remaining;
    let wifi_changed = first
        || d.wifi_enabled != last.wifi_enabled
        || d.wifi_connected != last.wifi_connected
        || d.wifi_strength != last.wifi_strength
        || d.wifi_ssid != last.wifi_ssid
        || d.wifi_adapter_exists != last.wifi_adapter_exists;
    let kb_changed = first || d.kb_layout != last.kb_layout;
    let metrics_changed = first
        || d.ram_val != last.ram_val
        || d.cpu_val != last.cpu_val
        || d.disk_val != last.disk_val
        || d.temp_val != last.temp_val
        || d.gpu_val != last.gpu_val
        || d.gpu_temp_val != last.gpu_temp_val;
    let vol_changed = first || d.vol != last.vol || d.vol_muted != last.vol_muted || d.visual_volume != last.visual_volume;
    let brightness_changed = first || d.visual_brightness != last.visual_brightness;
    let nightlight_changed = first
        || d.nightlight_level != last.nightlight_level
        || d.nightlight_error != last.nightlight_error
        || d.nightlight_retrying != last.nightlight_retrying;
    let bluetooth_changed = first || d.bluetooth_powered != last.bluetooth_powered || d.bluetooth_connected != last.bluetooth_connected;
    let media_changed = first || d.is_playing != last.is_playing || d.media_title != last.media_title || d.media_artist != last.media_artist;

    let tstr = if time_changed { format_now(&shared.config.clock.time_format) } else { String::new() };
    let dstr = if time_changed { format_now(&shared.config.clock.date_format) } else { String::new() };

    for bw in gui.windows_snapshot() {
        let b = bw.borrow_mut();

        if time_changed {
            if let Some(label) = &b.clock_time_label {
                label.set_text(&tstr);
            }
            if let Some(label) = &b.clock_date_label {
                label.set_text(&dstr);
            }
        }

        if metrics_changed {
            for r in 0..2 {
                for c in 0..3 {
                    let cell = r * 3 + c;
                    let metric = shared.config.metrics.layout[r][c];
                    if let Some(widget) = &b.metrics_widgets[cell] {
                        update_metric_widget(widget, metric, &d, shared.config.metrics.use_bars);
                    }
                }
            }
        }

        if vol_changed {
            let icon = get_volume_icon(d.vol, d.vol_muted);
            let text = if d.vol_muted {
                format!("{}{}", icon, if shared.config.volume.show_percent { " Muted" } else { "" })
            } else if shared.config.volume.show_percent {
                format!("{} {:.0}%", icon, d.vol)
            } else {
                icon.to_string()
            };
            if let Some(label) = &b.volume_btn {
                label.set_text(&text);
                let ctx = label.style_context();
                if d.vol > 66.0 && !d.vol_muted {
                    ctx.add_class("vol-high");
                } else {
                    ctx.remove_class("vol-high");
                }
            }
            if let Some(ring) = &b.volume_ring {
                ring.queue_draw();
            }
        }

        if brightness_changed {
            if let Some(ring) = &b.brightness_ring {
                ring.queue_draw();
            }
        }

        if nightlight_changed {
            let active = d.nightlight_level > 0 || d.nightlight_on;
            let icon = if active { ICON_NIGHTLIGHT_ON } else { ICON_NIGHTLIGHT_OFF };
            if let Some(label) = &b.nightlight_btn {
                label.set_text(icon);
                let ctx = label.style_context();
                if active && !d.nightlight_error {
                    ctx.add_class("nightlight-on");
                    ctx.remove_class("nightlight-off");
                } else {
                    ctx.remove_class("nightlight-on");
                    ctx.add_class("nightlight-off");
                }
                if d.nightlight_retrying {
                    ctx.add_class("nightlight-retrying");
                    ctx.remove_class("nightlight-error");
                } else if d.nightlight_error {
                    ctx.add_class("nightlight-error");
                    ctx.remove_class("nightlight-retrying");
                } else {
                    ctx.remove_class("nightlight-error");
                    ctx.remove_class("nightlight-retrying");
                }
            }
            if let Some(ring) = &b.nightlight_ring {
                ring.queue_draw();
            }
            if let Some(range) = b.cb_menu_brightness_slider.clone() {
                crate::chromeos_menu::slider_set_right_active(&range, active);
            }
        }

        if bluetooth_changed {
            let icon = if d.bluetooth_powered { ICON_BLUETOOTH_ON } else { ICON_BLUETOOTH_OFF };
            if let Some(label) = &b.bluetooth_btn {
                label.set_text(icon);
                let ctx = label.style_context();
                if d.bluetooth_powered {
                    ctx.add_class("bluetooth-on");
                    ctx.remove_class("bluetooth-off");
                } else {
                    ctx.remove_class("bluetooth-on");
                    ctx.add_class("bluetooth-off");
                }
            }
            if let Some(ring) = &b.bluetooth_ring {
                ring.queue_draw();
            }
        }

        if media_changed {
            if let Some(button) = &b.media_play_btn {
                button.set_label(if d.is_playing { ICON_MEDIA_PAUSE } else { ICON_MEDIA_PLAY });
            }
            let has_media = !d.media_title.is_empty();
            let show_title = has_media && shared.config.media.show_title;
            let show_artist = has_media && shared.config.media.show_artist && !d.media_artist.is_empty();
            if let Some(sep) = &b.media_sep {
                sep.set_visible(show_title || show_artist);
            }
            if let Some(label) = &b.media_title_label {
                label.set_text(&d.media_title);
                label.set_visible(show_title);
                label.set_max_width_chars(shared.config.media.max_title_width / 8);
            }
            if let Some(label) = &b.media_artist_label {
                label.set_text(&d.media_artist);
                label.set_visible(show_artist);
            }
        }

        drop(b);
        chromeos_update_tray(gui, &bw, &d, time_changed, wifi_changed, bat_changed, kb_changed, vol_changed, brightness_changed, now);
    }

    let ws_changed = first
        || active_workspace != cache.last_active_ws
        || ws_win_count != cache.last_ws_count;
    if ws_changed {
        drop(cache);
        update_workspace_display(gui);
        let mut cache = gui.update_cache.borrow_mut();
        cache.last_active_ws = active_workspace;
        cache.last_ws_count = ws_win_count;
        cache.last_d = d;
        drop(cache);
    } else {
        cache.last_d = d;
        drop(cache);
    }

    ensure_anim_timer(gui);
}

// ── animation timer ─────────────────────────────────────────────────────────

pub fn anim_timer_tick(gui: &Rc<Gui>) -> glib::ControlFlow {
    let shared = &gui.shared;
    let mut changed = false;
    {
        let mut sys = shared.sys();
        let b_target = sys.brightness;
        let b_diff = b_target - sys.visual_brightness;
        if b_diff.abs() > ANIM_DEADZONE {
            sys.visual_brightness += b_diff * ANIM_BRIGHTNESS_LERP;
            changed = true;
        } else if sys.visual_brightness != b_target {
            sys.visual_brightness = b_target;
            changed = true;
        }

        let v_target = sys.vol;
        let v_diff = v_target - sys.visual_volume;
        if v_diff.abs() > ANIM_DEADZONE {
            sys.visual_volume += v_diff * ANIM_VOLUME_LERP;
            changed = true;
        } else if sys.visual_volume != v_target {
            sys.visual_volume = v_target;
            changed = true;
        }
    }

    if !changed {
        *gui.anim_timer_id.borrow_mut() = None;
        return glib::ControlFlow::Break;
    }
    update_widgets_idle(gui);
    glib::ControlFlow::Continue
}

// ── silence unused imports kept for parity ──────────────────────────────────
#[allow(dead_code)]
fn _unused(_: &gtk::Widget, _: &gdk::EventCrossing) {
    let _ = get_time_ms();
    let _ = c_atoi("0");
    let _ = c_atof("0");
    let _ = ipc::hyprctl_request("j/monitors");
    let _ = trigger_volume_popup_idle;
    let _: Option<Weak<Gui>> = None;
}
