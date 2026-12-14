//! ChromeOS quick-settings menu infrastructure. Port of `src/chromeos_menu.c`.

use crate::bar::apply_global_css;
use crate::chromeos_launcher::close_all_chromeos_launchers;
use crate::chromeos_menu_quick_settings::chromeos_menu_show_main;
use crate::icons::*;
use crate::model::{UpdateMsg, POPUP_AUTO_HIDE_TIMEOUT_MS, POPUP_COUNT};
use crate::state::{BarWindow, Gui};
use crate::util::{apply_css_from_string, apply_forcergbx_bypass, get_time_ms, setup_transparent_window};
use crate::widgets::update_widgets_idle;
use gtk::prelude::*;
use gtk_layer_shell::{Edge, LayerShell, KeyboardMode, Layer};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

pub const MENU_WIDTH: i32 = 420;
pub const MENU_HEIGHT: i32 = 380;
pub const MENU_CONTENT_WIDTH: i32 = 388;
pub const MENU_CONTENT_HEIGHT: i32 = 348;
pub const SLIDER_VISUAL_MIN_PX: f64 = 36.0;

pub type SliderChanged = Box<dyn Fn(&gtk::Range)>;
pub type ButtonClicked = Box<dyn Fn(&gtk::Button)>;
pub type Action = Box<dyn Fn()>;

pub struct PillParts {
    pub widget: gtk::Widget,
    pub icon: Option<gtk::Label>,
    pub subtitle: Option<gtk::Label>,
    pub arrow: Option<gtk::Button>,
}

/// Extra per-range state kept on the main thread. This replaces the C code's
/// `g_object_set_data` calls without using unsafe or `repr(C)` structs.
#[derive(Default)]
pub struct SliderState {
    pub visual_min: f64,
    pub updating: bool,
    pub muted: bool,
    pub icon: Option<gtk::Label>,
    pub right_btn: Option<gtk::Button>,
    pub recalc_src: Option<glib::SourceId>,
}

thread_local! {
    static SLIDERS: RefCell<HashMap<usize, SliderState>> = RefCell::new(HashMap::new());
}

fn range_key(range: &gtk::Range) -> usize {
    range.as_ptr() as usize
}

fn with_slider<T>(range: &gtk::Range, f: impl FnOnce(&mut SliderState) -> T, default: T) -> T {
    SLIDERS.with(|sliders| match sliders.borrow_mut().get_mut(&range_key(range)) {
        Some(state) => f(state),
        None => default,
    })
}

pub fn slider_icon(range: &gtk::Range) -> Option<gtk::Label> {
    with_slider(range, |s| s.icon.clone(), None)
}

fn slider_set_right_button(range: &gtk::Range, button: &gtk::Button) {
    SLIDERS.with(|sliders| {
        let mut map = sliders.borrow_mut();
        map.entry(range_key(range)).or_default().right_btn = Some(button.clone());
    });
}

pub fn slider_set_right_active(range: &gtk::Range, active: bool) {
    if let Some(button) = with_slider(range, |s| s.right_btn.clone(), None) {
        let btn_ctx = button.style_context();
        if active {
            btn_ctx.add_class("cb-menu-slider-btn-active");
        } else {
            btn_ctx.remove_class("cb-menu-slider-btn-active");
        }
    }
}

/// Keep the slider track and the mute button in sync with the real mute state.
pub fn sync_volume_mute_state(range: &gtk::Range, muted: bool) {
    slider_set_muted(range, muted);
    update_slider_minimum_state(range);
    let ctx = range.style_context();
    if muted {
        ctx.add_class("cb-menu-slider-muted");
    } else {
        ctx.remove_class("cb-menu-slider-muted");
    }
    slider_set_right_active(range, muted);
}

pub fn slider_get_visual_min(range: &gtk::Range) -> f64 {
    with_slider(range, |s| s.visual_min, 0.0)
}

pub fn slider_set_visual_min(range: &gtk::Range, visual_min: f64) {
    let visual_min = visual_min.clamp(0.0, 99.0);
    SLIDERS.with(|sliders| {
        let mut map = sliders.borrow_mut();
        map.entry(range_key(range)).or_default().visual_min = visual_min;
    });
}

pub fn slider_is_updating(range: &gtk::Range) -> bool {
    with_slider(range, |s| s.updating, false)
}

pub fn slider_set_updating(range: &gtk::Range, updating: bool) {
    SLIDERS.with(|sliders| {
        let mut map = sliders.borrow_mut();
        map.entry(range_key(range)).or_default().updating = updating;
    });
}

pub fn slider_set_muted(range: &gtk::Range, muted: bool) {
    SLIDERS.with(|sliders| {
        let mut map = sliders.borrow_mut();
        map.entry(range_key(range)).or_default().muted = muted;
    });
}

pub fn slider_get_actual_value(range: &gtk::Range) -> f64 {
    let display_val = range.value();
    let visual_min = slider_get_visual_min(range);
    if display_val <= visual_min {
        0.0
    } else {
        (((display_val - visual_min) * 100.0) / (100.0 - visual_min)).min(100.0)
    }
}

pub fn slider_get_display_value(range: &gtk::Range, actual_val: f64) -> f64 {
    let visual_min = slider_get_visual_min(range);
    if actual_val <= 0.0 {
        visual_min
    } else {
        let actual_val = actual_val.min(100.0);
        visual_min + (actual_val / 100.0) * (100.0 - visual_min)
    }
}

pub fn update_slider_minimum_state(range: &gtk::Range) {
    let (icon, muted) = with_slider(
        range,
        |s| (s.icon.clone(), s.muted),
        (None, false),
    );
    let minimum = slider_get_actual_value(range) <= 0.5 || muted;
    let scale_ctx = range.style_context();
    if minimum {
        scale_ctx.add_class("cb-menu-slider-minimum");
        if let Some(icon) = &icon {
            icon.style_context().add_class("cb-menu-slider-icon-minimum");
        }
    } else {
        scale_ctx.remove_class("cb-menu-slider-minimum");
        if let Some(icon) = &icon {
            icon.style_context().remove_class("cb-menu-slider-icon-minimum");
        }
    }
}

fn slider_cleanup(range: &gtk::Range) {
    let src = with_slider(range, |s| s.recalc_src.take(), None);
    if let Some(src) = src {
        src.remove();
    }
    SLIDERS.with(|sliders| {
        sliders.borrow_mut().remove(&range_key(range));
    });
}

pub fn chromeos_menu_clear(bw: &Rc<RefCell<BarWindow>>) {
    let main_box = bw.borrow().cb_menu_main_box.clone();
    let Some(main_box) = main_box else { return };
    for child in main_box.children() {
        // GTK marks gtk_widget_destroy unsafe only because the widget pointer
        // must not be used afterwards. We immediately drop our reference and
        // clear the fields that could still point at these children.
        unsafe { child.destroy() };
    }
    let mut b = bw.borrow_mut();
    b.cb_menu_volume_slider = None;
    b.cb_menu_brightness_slider = None;
    b.cb_menu_kb_label = None;
    b.cb_menu_bat_label = None;
    b.cb_menu_wifi_pill = None;
    b.cb_menu_wifi_icon = None;
    b.cb_menu_wifi_subtitle = None;
    b.cb_menu_wifi_arrow = None;
}

pub fn chromeos_menu_create_header_back_button() -> gtk::Button {
    let back_btn = gtk::Button::with_label(ICON_ARROW_LEFT);
    back_btn.style_context().add_class("cb-menu-header-btn");
    back_btn.set_size_request(36, 36);
    back_btn.set_halign(gtk::Align::Start);
    back_btn.set_valign(gtk::Align::Center);
    back_btn
}

pub fn chromeos_menu_create_subpage_header(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>, title: &str) -> gtk::Box {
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

    let title_lbl = gtk::Label::new(Some(title));
    title_lbl.style_context().add_class("cb-menu-header-title");
    header.pack_start(&title_lbl, false, false, 0);
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        main_box.pack_start(&header, false, false, 0);
    }
    header
}

pub fn chromeos_menu_ellipsize_label(label: &gtk::Label, max_width_chars: i32) {
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_single_line_mode(true);
    label.set_width_chars(1);
    label.set_max_width_chars(max_width_chars);
}

fn pill_hover_enter(_widget: &gtk::Widget, _event: &gdk::EventCrossing, pill: &glib::WeakRef<gtk::Box>) -> glib::Propagation {
    if let Some(pill) = pill.upgrade() {
        pill.style_context().add_class("cb-hover");
    }
    glib::Propagation::Proceed
}

fn pill_hover_leave(_widget: &gtk::Widget, _event: &gdk::EventCrossing, pill: &glib::WeakRef<gtk::Box>) -> glib::Propagation {
    if let Some(pill) = pill.upgrade() {
        pill.style_context().remove_class("cb-hover");
    }
    glib::Propagation::Proceed
}

fn pill_track_hover(button: &gtk::Widget, pill: &gtk::Box) {
    let weak = pill.downgrade();
    button.connect_enter_notify_event(move |w, e| match weak.upgrade() {
        Some(_) => pill_hover_enter(w, e, &weak),
        None => glib::Propagation::Proceed,
    });
    let weak = pill.downgrade();
    button.connect_leave_notify_event(move |w, e| match weak.upgrade() {
        Some(_) => pill_hover_leave(w, e, &weak),
        None => glib::Propagation::Proceed,
    });
}

pub fn chromeos_menu_create_pill(
    icon: &str,
    title: &str,
    subtitle: Option<&str>,
    active: bool,
    on_click: Option<Box<dyn Fn()>>,
    on_arrow_click: Option<Box<dyn Fn()>>,
) -> PillParts {
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bx.style_context().add_class("cb-menu-pill");
    if active {
        bx.style_context().add_class("cb-menu-pill-active");
    }

    let main_btn = gtk::Button::new();
    main_btn.style_context().add_class("cb-menu-pill-main");
    if let Some(on_click) = on_click {
        main_btn.connect_clicked(move |_| on_click());
    }
    pill_track_hover(main_btn.upcast_ref(), &bx);

    let inner_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let icon_lbl = gtk::Label::new(Some(icon));
    icon_lbl.style_context().add_class("icon");
    inner_box.pack_start(&icon_lbl, false, false, 0);

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    vbox.set_valign(gtk::Align::Center);

    let title_lbl = gtk::Label::new(Some(title));
    chromeos_menu_ellipsize_label(&title_lbl, 11);
    title_lbl.set_halign(gtk::Align::Start);
    vbox.pack_start(&title_lbl, false, false, 0);

    let subtitle_lbl = if let Some(subtitle) = subtitle {
        let sub = gtk::Label::new(Some(subtitle));
        sub.style_context().add_class("subtitle");
        chromeos_menu_ellipsize_label(&sub, 12);
        sub.set_halign(gtk::Align::Start);
        vbox.pack_start(&sub, false, false, 0);
        Some(sub)
    } else {
        None
    };

    inner_box.pack_start(&vbox, true, true, 0);
    main_btn.add(&inner_box);
    bx.pack_start(&main_btn, true, true, 0);

    let arrow_btn = if let Some(on_arrow_click) = on_arrow_click {
        let arrow = gtk::Button::with_label(ICON_CHEVRON_RIGHT);
        arrow.style_context().add_class("cb-menu-pill-arrow");
        arrow.connect_clicked(move |_| on_arrow_click());
        pill_track_hover(arrow.upcast_ref(), &bx);
        bx.pack_end(&arrow, false, false, 0);
        Some(arrow)
    } else {
        let arrow = gtk::Label::new(Some(ICON_CHEVRON_RIGHT));
        arrow.style_context().add_class("subtitle");
        arrow.set_margin_end(12);
        bx.pack_end(&arrow, false, false, 0);
        None
    };

    PillParts {
        widget: bx.upcast(),
        icon: Some(icon_lbl),
        subtitle: subtitle_lbl,
        arrow: arrow_btn,
    }
}

pub fn pointer_is_over_widget(widget: &gtk::Widget) -> bool {
    if !widget.is_realized() {
        return false;
    }
    let Some(window) = widget.window() else {
        return false;
    };
    let Some(display) = gdk::Display::default() else {
        return false;
    };
    let Some(seat) = display.default_seat() else {
        return false;
    };
    let Some(pointer) = seat.pointer() else {
        return false;
    };
    let (_, pointer_x, pointer_y) = pointer.position();
    let (_ok, widget_x, widget_y) = window.origin();
    let width = widget.allocated_width();
    let height = widget.allocated_height();
    pointer_x >= widget_x
        && pointer_x < widget_x + width
        && pointer_y >= widget_y
        && pointer_y < widget_y + height
}

fn on_focus_out(widget: &gtk::Window, _event: &gdk::EventFocus, weak_bw: &Weak<RefCell<BarWindow>>) -> glib::Propagation {
    let Some(bw) = weak_bw.upgrade() else {
        return glib::Propagation::Proceed;
    };
    let gui = bw.borrow().state.clone();
    let last_opened = {
        // The menu-open timestamp lives in Gui; callbacks created here are
        // always tied to one Gui through the bar window, so stash it on the
        // window object name side table.
        MENU_OPENED.with(|t| t.get())
    };
    if get_time_ms() - last_opened < 500 {
        return glib::Propagation::Stop;
    }
    let bar_window = bw.borrow().window.clone();
    if pointer_is_over_widget(widget.upcast_ref())
        || bar_window.as_ref().is_some_and(|w| pointer_is_over_widget(w.upcast_ref()))
    {
        return glib::Propagation::Stop;
    }
    if let Some(main_box) = &bw.borrow().cb_menu_main_box {
        if pointer_is_over_widget(main_box.upcast_ref()) {
            return glib::Propagation::Stop;
        }
    }
    let _ = gui;
    MENU_DESTROYED.with(|t| t.set(get_time_ms()));
    widget.close();
    glib::Propagation::Proceed
}

thread_local! {
    static MENU_OPENED: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    static MENU_DESTROYED: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    static LAST_SYS_BTN: RefCell<Option<gtk::Widget>> = const { RefCell::new(None) };
}

fn on_key_press(widget: &gtk::Window, event: &gdk::EventKey) -> glib::Propagation {
    if event.keyval() == gdk::keys::constants::Escape {
        MENU_DESTROYED.with(|t| t.set(get_time_ms()));
        widget.close();
        glib::Propagation::Stop
    } else {
        glib::Propagation::Proceed
    }
}

pub fn chromeos_menu_apply_css(gui: &Rc<Gui>) {
    let mut cache = gui.menu_css.borrow_mut();
    let cfg = &gui.shared.config;
    if cache.css.is_none() || cache.accent != cfg.chromeos.accent_color {
        let accent_light = crate::util::lighten_hex_color(&cfg.chromeos.accent_color, 0.15);
        let mut css = String::new();
        css.push_str("* { text-shadow: none; box-shadow: none; } ");
        css.push_str(".ebar-menu-window {   background-color: transparent;   background: none;   box-shadow: none;   border: none;   outline: none; } ");
        css.push_str("#menu-bg {   background-color: #2b2b2b;   border-radius: 24px;   border: 1px solid rgba(255,255,255,0.1); } ");
        css.push_str(".cb-menu {   padding: 16px; } ");
        css.push_str(".cb-menu-view {   min-width: 388px;   min-height: 348px; } ");
        css.push_str(".cb-menu-pill {   background-color: #3c3c3c;   color: #e8eaed;   border-radius: 16px;   min-height: 52px; } ");
        css.push_str(".cb-menu-pill label, .cb-menu-pill .icon {   color: #e8eaed;   text-shadow: none; } ");
        css.push_str(".cb-menu-pill.cb-hover {   background-color: #4c4c4c; } ");
        css.push_str(".cb-menu-pill-active {   background-color: ");
        css.push_str(&cfg.chromeos.accent_color);
        css.push_str("; } ");
        css.push_str(".cb-menu-pill-active label, .cb-menu-pill-active .icon {   color: #202124;   text-shadow: none; } ");
        css.push_str(".cb-menu-pill-active.cb-hover {   background-color: ");
        css.push_str(&accent_light);
        css.push_str("; } ");
        css.push_str(".cb-menu-pill-main {   padding: 12px;   border-radius: 16px 0 0 16px;   background: none; } ");
        css.push_str(".cb-menu-pill-arrow {   padding: 12px;   border-radius: 0 16px 16px 0;   background: none;   border-left: 1px solid rgba(255,255,255,0.1); } ");
        css.push_str(".cb-menu-pill-arrow:hover {   background-color: rgba(255,255,255,0.08); } ");
        css.push_str(".cb-menu-pill-active .cb-menu-pill-arrow:hover {   background-color: rgba(0,0,0,0.15); } ");
        css.push_str(".cb-menu-pill label {   font-weight: 600; } ");
        css.push_str(".cb-menu-pill .icon {   font-size: 20px;   margin-right: 12px;   font-family: \"JetBrainsMonoNerdFont\"; } ");
        css.push_str(".cb-menu-pill .subtitle {   font-size: 11px;   opacity: 0.8; } ");
        css.push_str(".cb-menu-grid {   margin-bottom: 12px; } ");
        css.push_str(".cb-menu-slider-box {   margin: 3px 0; } ");
        css.push_str(".cb-menu-slider-icon {   font-size: 18px;   color: #202124;   font-family: \"JetBrainsMonoNerdFont\";   margin-left: 22px; } ");
        css.push_str(".cb-menu-slider trough {   background-color: transparent;   background-image: linear-gradient(#3c3c3c, #3c3c3c);   background-size: 100% 4px;   background-repeat: no-repeat;   background-position: center;   border-radius: 18px;   min-height: 36px; } ");
        css.push_str(".cb-menu-slider:hover trough {   background-image: linear-gradient(#4c4c4c, #4c4c4c); } ");
        css.push_str(".cb-menu-slider highlight {   background-color: ");
        css.push_str(&cfg.chromeos.accent_color);
        css.push_str(";   border-radius: 18px;   min-height: 36px; } ");
        css.push_str(".cb-menu-slider-minimum highlight {   background-color: #5f6368; } ");
        css.push_str(".cb-menu-slider-muted highlight {   background-color: #5f6368; } ");
        css.push_str(".cb-menu-slider-icon-minimum {   color: #ffffff; } ");
        css.push_str(".cb-menu-slider slider {   all: unset; } ");
        css.push_str(".cb-menu-led-toggle {   min-width: 48px;   min-height: 26px; } ");
        css.push_str("switch.cb-menu-led-toggle {   background-color: #3c3c3c;   border-radius: 13px;   min-width: 48px;   min-height: 26px;   padding: 2px; } ");
        css.push_str("switch.cb-menu-led-toggle:hover {   background-color: #4c4c4c; } ");
        css.push_str("switch.cb-menu-led-toggle:checked {   background-color: ");
        css.push_str(&cfg.chromeos.accent_color);
        css.push_str("; } ");
        css.push_str("switch.cb-menu-led-toggle slider {   background-color: #e8eaed;   border-radius: 11px;   min-width: 22px;   min-height: 22px; } ");
        css.push_str(".cb-menu-led-channels {   font-size: 11px;   opacity: 0.8; } ");
        css.push_str("scrollbar, scrollbar slider {   background-color: transparent;   border: none; } ");
        css.push_str("scrollbar slider {   background-color: rgba(255,255,255,0.3);   border-radius: 9999px;   min-width: 6px;   min-height: 24px; } ");
        css.push_str("scrollbar slider:hover {   background-color: rgba(255,255,255,0.5); } ");
        css.push_str(".cb-menu-bottom {   margin-top: 16px; } ");
        css.push_str(".cb-menu-power {   background-color: #3c3c3c;   color: #e8eaed;   border-radius: 20px;   padding: 8px 16px; } ");
        css.push_str(".cb-menu-power:hover {   background-color: #4c4c4c; } ");
        css.push_str(".cb-menu-power label {   font-family: \"JetBrainsMonoNerdFont\";   font-size: 24px; } ");
        css.push_str("popover.background {   background-color: #3c3c3c;   border-radius: 16px; } ");
        css.push_str("popover.background separator {   background-color: rgba(255,255,255,0.12); } ");
        css.push_str(".cb-menu-settings {   background-color: #3c3c3c;   color: #e8eaed;   border-radius: 9999px;   min-width: 44px;   min-height: 44px;   padding: 0; } ");
        css.push_str(".cb-menu-settings:hover {   background-color: #4c4c4c; } ");
        css.push_str(".cb-menu-settings label {   font-family: \"JetBrainsMonoNerdFont\";   font-size: 22px;   margin-left: -4px; } ");
        css.push_str(".cb-menu-battery {   color: #e8eaed;   font-size: 13px; } ");
        css.push_str(".cb-menu-slider-arrow {   background: none;   color: #e8eaed;   border-radius: 9999px;   font-size: 16px;   margin-left: 6px;   min-width: 36px;   min-height: 36px;   padding: 0;   font-family: \"JetBrainsMonoNerdFont\"; } ");
        css.push_str(".cb-menu-slider-arrow:hover {   background-color: rgba(255,255,255,0.08); } ");
        css.push_str(".cb-menu-slider-arrow label {   font-family: \"JetBrainsMonoNerdFont\";   font-size: 16px;   margin-right: 6px; } ");
        css.push_str(".cb-menu-slider-btn {   background-color: #3c3c3c;   color: #e8eaed;   border-radius: 18px;   min-width: 36px;   min-height: 36px;   padding: 0;   font-size: 18px;   margin-left: 8px; } ");
        css.push_str(".cb-menu-slider-btn:hover {   background-color: #4c4c4c; } ");
        css.push_str(".cb-menu-slider-btn-active {   background-color: ");
        css.push_str(&cfg.chromeos.accent_color);
        css.push_str(";   color: #202124; } ");
        css.push_str(".cb-menu-slider-btn-active:hover {   background-color: ");
        css.push_str(&accent_light);
        css.push_str("; } ");
        css.push_str(".cb-menu-slider-btn label {   font-family: \"JetBrainsMonoNerdFont\"; } ");
        css.push_str(".cb-menu-wifi-list-btn {   background-color: #3c3c3c;   color: #e8eaed;   padding: 6px 18px 6px 10px;   border-radius: 16px;   margin: 4px 0;   font-size: 14px;   min-height: 40px; } ");
        css.push_str(".cb-menu-wifi-list-btn:hover {   background-color: #4c4c4c; } ");
        css.push_str(".cb-menu-wifi-list-btn label {   color: #e8eaed; } ");
        css.push_str(".cb-menu-wifi-list-btn .icon {   font-family: \"JetBrainsMonoNerdFont\";   font-size: 18px; } ");
        css.push_str(".cb-menu-wifi-list-btn .subtitle {   font-size: 11px;   opacity: 0.72; } ");
        css.push_str(".cb-menu-header {   margin-bottom: 12px;   min-height: 36px; } ");
        css.push_str(".cb-menu-header-btn {   background-color: #3c3c3c;   color: #e8eaed;   border-radius: 18px;   min-width: 36px;   min-height: 36px; } ");
        css.push_str(".cb-menu-header-btn:hover {   background-color: #4c4c4c; } ");
        css.push_str(".cb-menu-header-btn label {   font-family: \"JetBrainsMonoNerdFont\";   font-size: 18px; } ");
        css.push_str(".cb-menu-header-title {   color: #e8eaed;   font-weight: 600;   font-size: 16px; } ");
        css.push_str(".cb-menu-section-label {   color: #e8eaed;   font-size: 13px;   font-weight: 600;   margin-top: 4px;   margin-bottom: 2px; } ");
        css.push_str(".cb-menu-entry {   background-color: #3c3c3c;   color: #e8eaed;   border-radius: 18px;   padding: 0 12px;   border: 1px solid rgba(255,255,255,0.1);   min-height: 36px; } ");
        css.push_str(".cb-menu-password-row {   margin: 8px 0 14px 0; } ");
        css.push_str(".cb-menu-icon-btn {   background-color: #3c3c3c;   color: #e8eaed;   border-radius: 18px;   min-width: 36px;   min-height: 36px;   padding: 0;   margin-left: 8px; } ");
        css.push_str(".cb-menu-icon-btn:hover {   background-color: #4c4c4c; } ");
        css.push_str(".cb-menu-icon-btn label {   font-family: \"JetBrainsMonoNerdFont\";   font-size: 18px; } ");
        css.push_str(".cb-menu-eye-btn label {   margin-left: -4px; } ");
        css.push_str(".cb-menu-dialog-btn {   background-color: #3c3c3c;   color: #e8eaed;   border-radius: 18px;   padding: 0 18px;   min-height: 36px;   font-weight: 600; } ");
        css.push_str(".cb-menu-dialog-btn:hover {   background-color: #4c4c4c; } ");
        css.push_str(".cb-menu-dialog-btn-primary {   background-color: ");
        css.push_str(&cfg.chromeos.accent_color);
        css.push_str(";   color: #202124; } ");
        css.push_str(".cb-menu-dialog-btn-primary:hover {   background-color: ");
        css.push_str(&accent_light);
        css.push_str("; } ");
        css.push_str(".cb-menu-error {   color: #f28b82;   font-size: 12px;   padding: 8px 0 0 0; } ");
        css.push_str(".cb-menu-wifi-ssid {   color: #e8eaed;   font-size: 15px;   font-weight: 600;   margin-bottom: 8px; } ");

        cache.css = Some(css);
        cache.accent = cfg.chromeos.accent_color.clone();
    }
    if let Some(css) = &cache.css {
        apply_css_from_string(css, gtk::STYLE_PROVIDER_PRIORITY_USER);
    }
}

fn create_chromeos_menu(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Window {
    chromeos_menu_apply_css(gui);
    crate::bluetooth::fetch_bluetooth(&gui.shared);

    let win = gtk::Window::new(gtk::WindowType::Toplevel);
    win.set_title("ebar-menu");
    win.set_widget_name("ebar-menu-window");
    win.style_context().add_class("ebar-menu-window");
    setup_transparent_window(&win);

    let weak_bw = Rc::downgrade(bw);
    win.connect_focus_out_event(move |w, e| match weak_bw.upgrade() {
        Some(bw) => on_focus_out(w, e, &Rc::downgrade(&bw)),
        None => glib::Propagation::Proceed,
    });
    win.connect_key_press_event(on_key_press);

    win.init_layer_shell();
    win.set_monitor(&bw.borrow().monitor);
    win.set_namespace("ebar-menu");
    win.set_anchor(Edge::Top, false);
    win.set_anchor(Edge::Left, false);
    win.set_anchor(Edge::Bottom, true);
    win.set_anchor(Edge::Right, true);
    win.set_layer_shell_margin(Edge::Bottom, 48 + 6);
    win.set_layer_shell_margin(Edge::Right, 6);
    win.set_layer(Layer::Top);
    win.set_keyboard_mode(KeyboardMode::OnDemand);
    win.set_exclusive_zone(-1);
    apply_forcergbx_bypass("ebar-menu", "ebar-menu");

    win.set_decorated(false);
    win.set_resizable(false);
    win.set_default_size(MENU_WIDTH, MENU_HEIGHT);
    win.set_size_request(MENU_WIDTH, MENU_HEIGHT);
    let geometry = gdk::Geometry::new(
        MENU_WIDTH,
        MENU_HEIGHT,
        MENU_WIDTH,
        MENU_HEIGHT,
        0,
        0,
        0,
        0,
        0.0,
        0.0,
        gdk::Gravity::NorthWest,
    );
    win.set_geometry_hints(
        Some(&win.clone()),
        Some(&geometry),
        gdk::WindowHints::MIN_SIZE | gdk::WindowHints::MAX_SIZE,
    );

    let bg = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bg.set_widget_name("menu-bg");
    bg.set_size_request(MENU_WIDTH, MENU_HEIGHT);
    bg.set_halign(gtk::Align::End);
    bg.set_valign(gtk::Align::End);

    let main_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    main_box.style_context().add_class("cb-menu");
    main_box.style_context().add_class("cb-menu-view");
    main_box.set_size_request(MENU_CONTENT_WIDTH, MENU_CONTENT_HEIGHT);
    main_box.set_halign(gtk::Align::End);
    main_box.set_valign(gtk::Align::End);
    bw.borrow_mut().cb_menu_main_box = Some(main_box.clone());

    chromeos_menu_show_main(bw, gui);

    bg.add(&main_box);
    win.add(&bg);
    win
}

fn on_menu_destroy(bw: &Rc<RefCell<BarWindow>>) {
    MENU_DESTROYED.with(|t| t.set(get_time_ms()));
    let sys_label = bw.borrow().cb_sys_label.clone();
    if let Some(label) = sys_label {
        if let Some(btn) = label.parent().and_then(|p| p.downcast::<gtk::Button>().ok()) {
            btn.style_context().remove_class("active");
        }
    }
    let mut b = bw.borrow_mut();
    b.menu_window = None;
    b.cb_menu_kb_label = None;
    b.cb_menu_bat_label = None;
    b.cb_menu_wifi_pill = None;
    b.cb_menu_wifi_subtitle = None;
    b.cb_menu_main_box = None;
    b.cb_menu_brightness_slider = None;
    b.cb_menu_volume_slider = None;
    b.menu_view.clear();
}

pub fn toggle_chromeos_menu(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    let now = get_time_ms();
    let btn = bw
        .borrow()
        .cb_sys_label
        .clone()
        .and_then(|label| label.parent())
        .map(|p| p.upcast::<gtk::Widget>());

    if bw.borrow().menu_window.is_some() {
        MENU_DESTROYED.with(|t| t.set(get_time_ms()));
        if let Some(menu) = bw.borrow_mut().menu_window.take() {
            menu.close();
        }
        return;
    }

    let same_btn = {
        let last = LAST_SYS_BTN.with(|t| t.borrow().clone());
        match (&last, &btn) {
            (Some(a), Some(b)) => a == b,
            (None, None) => true,
            _ => false,
        }
    };
    if now - MENU_DESTROYED.with(|t| t.get()) < 500 && same_btn {
        return;
    }

    close_all_chromeos_launchers(gui);
    {
        let mut b = bw.borrow_mut();
        if let Some(popup) = &b.popup_window {
            popup.hide();
        }
        for id in b.popup_timer.iter_mut() {
            if let Some(id) = id.take() {
                id.remove();
            }
        }
    }

    let menu = create_chromeos_menu(bw, gui);
    bw.borrow_mut().menu_window = Some(menu.clone());
    MENU_OPENED.with(|t| t.set(get_time_ms()));
    LAST_SYS_BTN.with(|t| *t.borrow_mut() = btn.clone());

    let weak_bw = Rc::downgrade(bw);
    menu.connect_destroy(move |_| {
        if let Some(bw) = weak_bw.upgrade() {
            on_menu_destroy(&bw);
        }
    });

    if let Some(btn) = &btn {
        btn.style_context().add_class("active");
    }
    menu.show_all();
    menu.grab_focus();
    let _ = gui;
}

pub fn close_all_chromeos_menus(gui: &Rc<Gui>) {
    for bw in gui.windows_snapshot() {
        let menu = bw.borrow_mut().menu_window.take();
        if let Some(menu) = menu {
            MENU_DESTROYED.with(|t| t.set(get_time_ms()));
            menu.close();
        }
    }
}

pub fn chromeos_any_menu_open(gui: &Rc<Gui>) -> bool {
    gui.windows.borrow().iter().any(|bw| bw.borrow().menu_window.is_some())
}

fn on_sys_btn_clicked(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    toggle_chromeos_menu(bw, gui);
}

pub fn setup_chromeos_menu_toggle(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    let label = bw.borrow().cb_sys_label.clone();
    let Some(label) = label else { return };
    let Some(btn) = label.parent().and_then(|p| p.downcast::<gtk::Button>().ok()) else {
        return;
    };
    let weak_bw = Rc::downgrade(bw);
    let weak_gui = Rc::downgrade(gui);
    btn.connect_clicked(move |_| {
        if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
            on_sys_btn_clicked(&bw, &gui);
        }
    });
}

// ── slider construction ─────────────────────────────────────────────────────

fn on_slider_value_changed(range: &gtk::Range) {
    let visual_min = slider_get_visual_min(range);
    if !slider_is_updating(range) && range.value() < visual_min {
        slider_set_updating(range, true);
        range.set_value(visual_min);
        slider_set_updating(range, false);
    }
    update_slider_minimum_state(range);
}

fn on_menu_slider_recalc_idle(scale: &gtk::Scale) {
    {
        let key = scale.as_ptr() as usize;
        SLIDERS.with(|sliders| {
            if let Some(state) = sliders.borrow_mut().get_mut(&key) {
                state.recalc_src = None;
            }
        });
    }
    let width = scale.allocated_width() as f64;
    if width < SLIDER_VISUAL_MIN_PX {
        return;
    }
    let visual_min = (SLIDER_VISUAL_MIN_PX * 100.0 / width).min(99.0);
    let old_min = slider_get_visual_min(scale.upcast_ref());
    if (old_min * 100.0) as i32 == (visual_min * 100.0) as i32 {
        return;
    }
    let actual = slider_get_actual_value(scale.upcast_ref());
    slider_set_visual_min(scale.upcast_ref(), visual_min);
    slider_set_updating(scale.upcast_ref(), true);
    scale.set_value(slider_get_display_value(scale.upcast_ref(), actual));
    slider_set_updating(scale.upcast_ref(), false);
    update_slider_minimum_state(scale.upcast_ref());
}

pub fn create_menu_slider_overlay(
    icon: &str,
    initial_val: f64,
    on_changed: Option<SliderChanged>,
    scale_out: Option<&RefCell<Option<gtk::Range>>>,
) -> gtk::Widget {
    let overlay = gtk::Overlay::new();

    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
    if let Some(out) = scale_out {
        *out.borrow_mut() = Some(scale.clone().upcast());
    }
    scale.set_draw_value(false);
    SLIDERS.with(|sliders| {
        let mut map = sliders.borrow_mut();
        map.entry(scale.as_ptr() as usize).or_default().visual_min =
            SLIDER_VISUAL_MIN_PX * 100.0 / MENU_CONTENT_WIDTH as f64;
    });
    scale.set_value(slider_get_display_value(scale.upcast_ref(), initial_val));
    scale.style_context().add_class("cb-menu-slider");

    let icon_lbl = gtk::Label::new(Some(icon));
    icon_lbl.style_context().add_class("cb-menu-slider-icon");
    icon_lbl.set_halign(gtk::Align::Start);
    icon_lbl.set_valign(gtk::Align::Center);
    SLIDERS.with(|sliders| {
        let mut map = sliders.borrow_mut();
        map.entry(scale.as_ptr() as usize).or_default().icon = Some(icon_lbl.clone());
    });
    scale.connect_value_changed(|range| on_slider_value_changed(range.upcast_ref::<gtk::Range>()));
    scale.connect_size_allocate(|scale, _alloc| {
        let key = scale.as_ptr() as usize;
        let already = SLIDERS.with(|sliders| {
            sliders
                .borrow()
                .get(&key)
                .is_some_and(|s| s.recalc_src.is_some())
        });
        if already {
            return;
        }
        let scale_clone = scale.clone();
        let id = glib::idle_add_local_once(move || on_menu_slider_recalc_idle(&scale_clone));
        SLIDERS.with(|sliders| {
            if let Some(state) = sliders.borrow_mut().get_mut(&key) {
                state.recalc_src = Some(id);
            }
        });
    });
    scale.connect_destroy(|scale| slider_cleanup(scale.upcast_ref()));
    if let Some(on_changed) = on_changed {
        scale.connect_value_changed(move |range| on_changed(range.upcast_ref::<gtk::Range>()));
    }
    update_slider_minimum_state(scale.upcast_ref());

    overlay.add(&scale);
    overlay.add_overlay(&icon_lbl);
    overlay.upcast()
}

#[allow(clippy::too_many_arguments)]
pub fn create_menu_slider(
    icon: &str,
    right_icon: Option<&str>,
    initial_val: f64,
    on_changed: Option<SliderChanged>,
    on_right_clicked: Option<ButtonClicked>,
    on_arrow_clicked: Option<Action>,
    right_active: bool,
    scale_out: Option<&RefCell<Option<gtk::Range>>>,
) -> gtk::Widget {
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bx.style_context().add_class("cb-menu-slider-box");

    let overlay = create_menu_slider_overlay(icon, initial_val, on_changed, scale_out);
    bx.pack_start(&overlay, true, true, 0);

    if let Some(right_icon) = right_icon {
        let right_btn = gtk::Button::with_label(right_icon);
        right_btn.set_valign(gtk::Align::Center);
        right_btn.set_halign(gtk::Align::Center);
        right_btn.set_size_request(36, 36);
        right_btn.style_context().add_class("cb-menu-slider-btn");
        if right_active {
            right_btn.style_context().add_class("cb-menu-slider-btn-active");
        }
        if let Some(out) = scale_out {
            if let Some(range) = out.borrow().as_ref() {
                slider_set_right_button(range, &right_btn);
            }
        }
        if let Some(on_right_clicked) = on_right_clicked {
            right_btn.connect_clicked(move |btn| on_right_clicked(btn));
        }
        bx.pack_start(&right_btn, false, false, 0);
    }

    if let Some(on_arrow_clicked) = on_arrow_clicked {
        let arrow = gtk::Button::with_label(ICON_CHEVRON_RIGHT);
        arrow.set_valign(gtk::Align::Center);
        arrow.set_size_request(36, 36);
        arrow.style_context().add_class("cb-menu-slider-arrow");
        arrow.connect_clicked(move |_| on_arrow_clicked());
        bx.pack_start(&arrow, false, false, 0);
    }

    bx.upcast()
}

// Keep imports referenced that are part of the original module surface.
#[allow(dead_code)]
fn _parity(gui: &Rc<Gui>) {
    let _ = chromeos_any_menu_open(gui);
    let _ = apply_global_css;
    let _ = UpdateMsg::Widgets;
    let _ = POPUP_AUTO_HIDE_TIMEOUT_MS;
    let _ = POPUP_COUNT;
    let _ = update_widgets_idle;
}
