//! ChromeOS date-button calendar popup.

use crate::chromeos_launcher::close_all_chromeos_launchers;
use crate::chromeos_menu::{
    close_all_chromeos_menus, pointer_is_over_widget, MENU_HEIGHT, MENU_WIDTH,
};
use crate::icons::{ICON_CALENDAR, ICON_CHEVRON_DOWN, ICON_CHEVRON_UP};
use crate::state::{BarWindow, Gui};
use crate::util::{
    apply_css_from_string, apply_forcergbx_bypass, destroy_widget, get_time_ms, setup_transparent_window,
};
use gtk::prelude::*;
use gtk_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

const ROW_HEIGHT: i32 = 38;
const CELL_SIZE: i32 = 32;
const MONTHS: [&str; 12] = [
    "january", "february", "march", "april", "may", "june", "july", "august", "september", "october",
    "november", "december",
];
const WEEKDAYS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];

thread_local! {
    static CALENDAR_OPENED: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    static CALENDAR_DESTROYED: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    static LAST_DATE_BTN: RefCell<Option<gtk::Widget>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

#[derive(Clone, Copy)]
enum ScrollMode {
    Top,
    SelectedWeek,
}

pub struct CalendarUi {
    bw: Weak<RefCell<BarWindow>>,
    title_label: gtk::Label,
    body_box: gtk::Box,
    scroll: gtk::ScrolledWindow,
    selected: CalendarDate,
    display_year: i32,
    display_month: u32,
    visible_year: i32,
    visible_month: u32,
    next_year: i32,
    next_month: u32,
    top_month_height: f64,
    day_buttons: Vec<(CalendarDate, gtk::Button)>,
    suppress_scroll: bool,
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Day of week for a date, Monday = 0 .. Sunday = 6 (Sakamoto's algorithm).
fn day_of_week_monday_first(year: i32, month: u32, day: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut y = year;
    if month < 3 {
        y -= 1;
    }
    let dow_sunday_zero =
        (y + y / 4 - y / 100 + y / 400 + T[(month - 1) as usize] + day as i32).rem_euclid(7);
    ((dow_sunday_zero + 6) % 7) as u32
}

fn first_weekday(year: i32, month: u32) -> u32 {
    day_of_week_monday_first(year, month, 1)
}

fn month_row_count(year: i32, month: u32) -> u32 {
    let cells = first_weekday(year, month) + days_in_month(year, month);
    cells.div_ceil(7)
}

fn week_index(year: i32, month: u32, day: u32) -> u32 {
    let first = first_weekday(year, month);
    (first + day - 1) / 7
}

fn prev_month(year: i32, month: u32) -> (i32, u32) {
    if month <= 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    }
}

fn next_month(year: i32, month: u32) -> (i32, u32) {
    if month >= 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

fn month_label(year: i32, month: u32) -> String {
    let name = MONTHS
        .get((month.saturating_sub(1)) as usize)
        .copied()
        .unwrap_or("month");
    format!("{name} {year}")
}

fn today() -> CalendarDate {
    if let Ok(dt) = glib::DateTime::now_local() {
        CalendarDate {
            year: dt.year(),
            month: dt.month().clamp(1, 12) as u32,
            day: dt.day_of_month().clamp(1, 31) as u32,
        }
    } else {
        CalendarDate {
            year: 2026,
            month: 1,
            day: 1,
        }
    }
}

fn apply_calendar_css(gui: &Rc<Gui>) {
    let accent = &gui.shared.config.chromeos.accent_color;
    let accent_light = crate::util::lighten_hex_color(accent, 0.18);
    let mut css = String::new();
    css.push_str(".calendar-window { background: none; } ");
    css.push_str("#calendar-bg { background-color: #2b2b2b; border-radius: 24px; border: 1px solid rgba(255,255,255,0.1); } ");
    css.push_str(".calendar-header { min-height: 54px; padding: 0 12px 0 20px; } ");
    css.push_str(".calendar-title { color: #e8eaed; font-size: 19px; font-weight: 600; } ");
    css.push_str(".calendar-icon-btn { background: transparent; color: #e8eaed; border-radius: 999px; min-width: 34px; min-height: 34px; padding: 0; font-size: 16px; font-weight: 400; font-family: \"JetBrainsMonoNerdFont\"; } ");
    css.push_str(".calendar-icon-btn:hover { background-color: rgba(255,255,255,0.08); } ");
    css.push_str(".calendar-icon-btn:active { background-color: rgba(255,255,255,0.14); } ");
    css.push_str(".calendar-accent-line { min-height: 2px; background-color: ");
    css.push_str(accent);
    css.push_str("; } ");
    css.push_str(".calendar-weekday { color: #e8eaed; font-size: 12px; font-weight: 500; min-height: 30px; opacity: 0.8; } ");
    css.push_str(".calendar-month-title { color: #e8eaed; font-size: 18px; font-weight: 600; margin: 12px 0 4px 20px; } ");
    css.push_str(".calendar-day { background: transparent; color: #e8eaed; font-size: 14px; font-weight: 500; min-width: 32px; min-height: 32px; padding: 0; border-radius: 999px; } ");
    css.push_str(".calendar-day:hover { background-color: rgba(255,255,255,0.08); } ");
    css.push_str(".calendar-day:active { background-color: rgba(255,255,255,0.14); } ");
    css.push_str(".calendar-day-selected, .calendar-day-selected:hover, .calendar-day-selected:active { background-color: ");
    css.push_str(accent);
    css.push_str("; color: #202124; font-weight: 700; } ");
    css.push_str(".calendar-day-selected:hover { background-color: ");
    css.push_str(&accent_light);
    css.push_str("; } ");
    css.push_str(".calendar-scroll, .calendar-scroll viewport { background: transparent; } ");
    css.push_str("scrollbar, scrollbar slider { background-color: transparent; border: none; min-width: 0; min-height: 0; opacity: 0; } ");
    apply_css_from_string(&css, gtk::STYLE_PROVIDER_PRIORITY_USER);
}

fn weekday_grid() -> gtk::Grid {
    let grid = gtk::Grid::new();
    grid.set_column_homogeneous(true);
    grid.set_margin_start(14);
    grid.set_margin_end(14);
    for (col, letter) in WEEKDAYS.iter().enumerate() {
        let label = gtk::Label::new(Some(letter));
        label.style_context().add_class("calendar-weekday");
        label.set_halign(gtk::Align::Center);
        label.set_valign(gtk::Align::Center);
        label.set_size_request(-1, 30);
        grid.attach(&label, col as i32, 0, 1, 1);
    }
    grid
}

fn select_date(ui: &Rc<RefCell<CalendarUi>>, date: CalendarDate) {
    let bw = {
        let mut u = ui.borrow_mut();
        u.selected = date;
        for (button_date, button) in &u.day_buttons {
            let ctx = button.style_context();
            if *button_date == date {
                ctx.add_class("calendar-day-selected");
            } else {
                ctx.remove_class("calendar-day-selected");
            }
        }
        u.bw.upgrade()
    };
    if let Some(bw) = bw {
        bw.borrow_mut().calendar_selected = Some(date);
    }
}

fn build_month_grid(
    day_buttons: &mut Vec<(CalendarDate, gtk::Button)>,
    ui_weak: &Weak<RefCell<CalendarUi>>,
    year: i32,
    month: u32,
    selected: CalendarDate,
) -> gtk::Grid {
    let grid = gtk::Grid::new();
    grid.set_column_homogeneous(true);
    grid.set_margin_start(14);
    grid.set_margin_end(14);

    let first = first_weekday(year, month) as i32;
    let days = days_in_month(year, month) as i32;
    let rows = month_row_count(year, month) as i32;

    for row in 0..rows {
        for col in 0..7 {
            let cell = gtk::Box::new(gtk::Orientation::Vertical, 0);
            cell.set_size_request(-1, ROW_HEIGHT);
            cell.set_halign(gtk::Align::Fill);
            cell.set_valign(gtk::Align::Fill);

            let index = row * 7 + col;
            if index >= first && index < first + days {
                let day = (index - first + 1) as u32;
                let date = CalendarDate { year, month, day };
                let button = gtk::Button::with_label(&day.to_string());
                button.set_relief(gtk::ReliefStyle::None);
                button.set_can_focus(false);
                button.set_halign(gtk::Align::Center);
                button.set_valign(gtk::Align::Center);
                button.set_size_request(CELL_SIZE, CELL_SIZE);
                button.style_context().add_class("calendar-day");
                if date == selected {
                    button.style_context().add_class("calendar-day-selected");
                }
                let ui_for_click = ui_weak.clone();
                button.connect_clicked(move |_| {
                    if let Some(ui) = ui_for_click.upgrade() {
                        select_date(&ui, date);
                    }
                });
                cell.add(&button);
                day_buttons.push((date, button));
            }
            grid.attach(&cell, col, row, 1, 1);
        }
    }
    grid
}

fn add_month_section(
    body: &gtk::Box,
    day_buttons: &mut Vec<(CalendarDate, gtk::Button)>,
    ui_weak: &Weak<RefCell<CalendarUi>>,
    year: i32,
    month: u32,
    selected: CalendarDate,
) {
    let title = gtk::Label::new(Some(&month_label(year, month)));
    title.style_context().add_class("calendar-month-title");
    title.set_halign(gtk::Align::Start);
    body.pack_start(&title, false, false, 0);
    body.pack_start(&weekday_grid(), false, false, 0);
    let grid = build_month_grid(day_buttons, ui_weak, year, month, selected);
    body.pack_start(&grid, false, false, 0);
}

fn rebuild_body(ui: &Rc<RefCell<CalendarUi>>, target_year: i32, target_month: u32, scroll_mode: ScrollMode) {
    let (body_box, title_label, selected, ui_weak) = {
        let mut u = ui.borrow_mut();
        u.suppress_scroll = true;
        (u.body_box.clone(), u.title_label.clone(), u.selected, Rc::downgrade(ui))
    };

    for child in body_box.children() {
        destroy_widget(&child);
    }

    let mut day_buttons = Vec::new();
    let top_grid = build_month_grid(&mut day_buttons, &ui_weak, target_year, target_month, selected);
    body_box.pack_start(&top_grid, false, false, 0);

    let (next_year, next_month) = next_month(target_year, target_month);
    add_month_section(
        &body_box,
        &mut day_buttons,
        &ui_weak,
        next_year,
        next_month,
        selected,
    );

    {
        let mut u = ui.borrow_mut();
        u.display_year = target_year;
        u.display_month = target_month;
        u.visible_year = target_year;
        u.visible_month = target_month;
        u.next_year = next_year;
        u.next_month = next_month;
        u.top_month_height = month_row_count(target_year, target_month) as f64 * ROW_HEIGHT as f64;
        u.day_buttons = day_buttons;
    }
    title_label.set_text(&month_label(target_year, target_month));
    body_box.show_all();

    let scroll_value = match scroll_mode {
        ScrollMode::Top => 0.0,
        ScrollMode::SelectedWeek => {
            if selected.year == target_year && selected.month == target_month {
                week_index(target_year, target_month, selected.day) as f64 * ROW_HEIGHT as f64
            } else {
                0.0
            }
        }
    };

    let ui_for_scroll = Rc::downgrade(ui);
    glib::timeout_add_local_once(Duration::from_millis(5), move || {
        apply_scroll_later(ui_for_scroll, scroll_value, 10);
    });
}

fn apply_scroll_later(ui: Weak<RefCell<CalendarUi>>, value: f64, attempts_left: u32) {
    let Some(ui_rc) = ui.upgrade() else { return };
    let (scroll, suppress) = {
        let u = ui_rc.borrow();
        (u.scroll.clone(), u.suppress_scroll)
    };
    if !suppress {
        return;
    }
    let adjustment = scroll.vadjustment();
    let max_value = (adjustment.upper() - adjustment.page_size()).max(0.0);
    if max_value <= 0.0 && attempts_left > 0 {
        let weak = Rc::downgrade(&ui_rc);
        glib::timeout_add_local_once(Duration::from_millis(5), move || {
            apply_scroll_later(weak, value, attempts_left - 1);
        });
        return;
    }
    ui_rc.borrow_mut().suppress_scroll = false;
    adjustment.set_value(value.clamp(0.0, max_value));
}

fn navigate_month(ui: &Rc<RefCell<CalendarUi>>, delta: i32) {
    let (year, month) = {
        let u = ui.borrow();
        (u.visible_year, u.visible_month)
    };
    let (target_year, target_month) = if delta < 0 {
        prev_month(year, month)
    } else {
        next_month(year, month)
    };
    rebuild_body(ui, target_year, target_month, ScrollMode::Top);
}

fn go_today(ui: &Rc<RefCell<CalendarUi>>) {
    let today = today();
    let bw = {
        let mut u = ui.borrow_mut();
        u.selected = today;
        for (button_date, button) in &u.day_buttons {
            let ctx = button.style_context();
            if *button_date == today {
                ctx.add_class("calendar-day-selected");
            } else {
                ctx.remove_class("calendar-day-selected");
            }
        }
        u.bw.upgrade()
    };
    if let Some(bw) = bw {
        bw.borrow_mut().calendar_selected = Some(today);
    }
    rebuild_body(ui, today.year, today.month, ScrollMode::SelectedWeek);
}

fn icon_button(icon: &str) -> gtk::Button {
    let button = gtk::Button::with_label(icon);
    button.set_relief(gtk::ReliefStyle::None);
    button.set_can_focus(false);
    button.set_valign(gtk::Align::Center);
    button.style_context().add_class("calendar-icon-btn");
    button
}

fn create_calendar_window(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> (gtk::Window, Rc<RefCell<CalendarUi>>) {
    apply_calendar_css(gui);

    let selected = bw.borrow().calendar_selected.unwrap_or_else(today);

    let win = gtk::Window::new(gtk::WindowType::Toplevel);
    win.set_title("ebar-calendar");
    win.style_context().add_class("calendar-window");
    setup_transparent_window(&win);

    win.init_layer_shell();
    let monitor = bw.borrow().monitor.clone();
    win.set_monitor(&monitor);
    win.set_namespace("ebar-calendar");
    win.set_anchor(Edge::Top, false);
    win.set_anchor(Edge::Left, false);
    win.set_anchor(Edge::Bottom, true);
    win.set_anchor(Edge::Right, true);
    win.set_layer_shell_margin(Edge::Bottom, 48 + 6);
    win.set_layer_shell_margin(Edge::Right, 6);
    win.set_layer(Layer::Top);
    win.set_keyboard_mode(KeyboardMode::OnDemand);
    win.set_exclusive_zone(-1);
    apply_forcergbx_bypass("ebar-calendar", "ebar-calendar");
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
    bg.set_widget_name("calendar-bg");
    bg.set_size_request(MENU_WIDTH, MENU_HEIGHT);
    bg.set_halign(gtk::Align::End);
    bg.set_valign(gtk::Align::End);

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    header.style_context().add_class("calendar-header");

    let title_label = gtk::Label::new(Some(&month_label(selected.year, selected.month)));
    title_label.style_context().add_class("calendar-title");
    title_label.set_halign(gtk::Align::Start);
    title_label.set_hexpand(true);
    header.pack_start(&title_label, true, true, 0);

    let today_btn = icon_button(ICON_CALENDAR);
    let up_btn = icon_button(ICON_CHEVRON_UP);
    let down_btn = icon_button(ICON_CHEVRON_DOWN);
    let icons = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    icons.pack_start(&today_btn, false, false, 0);
    icons.pack_start(&up_btn, false, false, 0);
    icons.pack_start(&down_btn, false, false, 0);
    header.pack_end(&icons, false, false, 0);
    bg.pack_start(&header, false, false, 0);

    let accent_line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    accent_line.style_context().add_class("calendar-accent-line");
    accent_line.set_size_request(-1, 2);
    bg.pack_start(&accent_line, false, false, 0);

    bg.pack_start(&weekday_grid(), false, false, 0);

    let scroll = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    scroll.style_context().add_class("calendar-scroll");
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_overlay_scrolling(true);
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    let body_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    scroll.add(&body_box);
    bg.pack_start(&scroll, true, true, 0);

    win.add(&bg);

    let ui = Rc::new(RefCell::new(CalendarUi {
        bw: Rc::downgrade(bw),
        title_label: title_label.clone(),
        body_box: body_box.clone(),
        scroll: scroll.clone(),
        selected,
        display_year: selected.year,
        display_month: selected.month,
        visible_year: selected.year,
        visible_month: selected.month,
        next_year: selected.year,
        next_month: selected.month,
        top_month_height: 0.0,
        day_buttons: Vec::new(),
        suppress_scroll: true,
    }));

    {
        let weak = Rc::downgrade(&ui);
        today_btn.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                go_today(&ui);
            }
        });
    }
    {
        let weak = Rc::downgrade(&ui);
        up_btn.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                navigate_month(&ui, -1);
            }
        });
    }
    {
        let weak = Rc::downgrade(&ui);
        down_btn.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                navigate_month(&ui, 1);
            }
        });
    }

    rebuild_body(&ui, selected.year, selected.month, ScrollMode::SelectedWeek);

    {
        let weak = Rc::downgrade(&ui);
        scroll.vadjustment().connect_value_changed(move |adj| {
            let Some(ui) = weak.upgrade() else { return };
            let mut u = ui.borrow_mut();
            if u.suppress_scroll {
                return;
            }
            let (visible_year, visible_month) = if adj.value() + 0.5 >= u.top_month_height {
                (u.next_year, u.next_month)
            } else {
                (u.display_year, u.display_month)
            };
            if visible_year != u.visible_year || visible_month != u.visible_month {
                u.visible_year = visible_year;
                u.visible_month = visible_month;
                let title = u.title_label.clone();
                drop(u);
                title.set_text(&month_label(visible_year, visible_month));
            }
        });
    }

    let weak_bw = Rc::downgrade(bw);
    win.connect_focus_out_event(move |widget, _| {
        let Some(bw) = weak_bw.upgrade() else {
            return glib::Propagation::Proceed;
        };
        if get_time_ms() - CALENDAR_OPENED.with(|t| t.get()) < 500 {
            return glib::Propagation::Stop;
        }
        let bar_window = bw.borrow().window.clone();
        if pointer_is_over_widget(widget.upcast_ref())
            || bar_window.as_ref().is_some_and(|w| pointer_is_over_widget(w.upcast_ref()))
        {
            return glib::Propagation::Stop;
        }
        CALENDAR_DESTROYED.with(|t| t.set(get_time_ms()));
        widget.close();
        glib::Propagation::Proceed
    });
    win.connect_key_press_event(|widget, event| {
        if event.keyval() == gdk::keys::constants::Escape {
            CALENDAR_DESTROYED.with(|t| t.set(get_time_ms()));
            widget.close();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });

    (win, ui)
}

fn on_calendar_destroy(bw: &Rc<RefCell<BarWindow>>) {
    CALENDAR_DESTROYED.with(|t| t.set(get_time_ms()));
    if let Some(label) = bw.borrow().cb_date_label.clone() {
        if let Some(btn) = label.parent().and_then(|p| p.downcast::<gtk::Button>().ok()) {
            btn.style_context().remove_class("active");
        }
    }
    let mut b = bw.borrow_mut();
    b.calendar_window = None;
    b.calendar_ui = None;
}

pub fn toggle_chromeos_calendar(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    let now = get_time_ms();
    let btn = bw
        .borrow()
        .cb_date_label
        .clone()
        .and_then(|label| label.parent())
        .map(|p| p.upcast::<gtk::Widget>());

    if bw.borrow().calendar_window.is_some() {
        CALENDAR_DESTROYED.with(|t| t.set(get_time_ms()));
        if let Some(window) = bw.borrow_mut().calendar_window.take() {
            window.close();
        }
        return;
    }

    let same_btn = {
        let last = LAST_DATE_BTN.with(|t| t.borrow().clone());
        match (&last, &btn) {
            (Some(a), Some(b)) => a == b,
            (None, None) => true,
            _ => false,
        }
    };
    if now - CALENDAR_DESTROYED.with(|t| t.get()) < 500 && same_btn {
        return;
    }

    close_all_chromeos_menus(gui);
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

    let (window, ui) = create_calendar_window(bw, gui);
    {
        let mut b = bw.borrow_mut();
        b.calendar_window = Some(window.clone());
        b.calendar_ui = Some(ui);
    }
    CALENDAR_OPENED.with(|t| t.set(get_time_ms()));
    LAST_DATE_BTN.with(|t| *t.borrow_mut() = btn.clone());

    let weak_bw = Rc::downgrade(bw);
    window.connect_destroy(move |_| {
        if let Some(bw) = weak_bw.upgrade() {
            on_calendar_destroy(&bw);
        }
    });

    if let Some(btn) = &btn {
        btn.style_context().add_class("active");
    }
    window.show_all();
    window.grab_focus();
}

pub fn close_all_chromeos_calendars(gui: &Rc<Gui>) {
    for bw in gui.windows_snapshot() {
        let window = bw.borrow_mut().calendar_window.take();
        if let Some(window) = window {
            CALENDAR_DESTROYED.with(|t| t.set(get_time_ms()));
            window.close();
        }
    }
}

pub fn setup_chromeos_calendar_toggle(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    let label = bw.borrow().cb_date_label.clone();
    let Some(label) = label else { return };
    let Some(btn) = label.parent().and_then(|p| p.downcast::<gtk::Button>().ok()) else {
        return;
    };
    let weak_bw = Rc::downgrade(bw);
    let weak_gui = Rc::downgrade(gui);
    btn.connect_clicked(move |_| {
        if let (Some(bw), Some(gui)) = (weak_bw.upgrade(), weak_gui.upgrade()) {
            toggle_chromeos_calendar(&bw, &gui);
        }
    });
}
