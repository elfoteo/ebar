//! ChromeOS date-button calendar popup with infinite month scrolling.

use crate::chromeos_launcher::close_all_chromeos_launchers;
use crate::chromeos_menu::{
    close_all_chromeos_menus, pointer_is_over_widget, MENU_HEIGHT, MENU_WIDTH,
};
use crate::state::{BarWindow, Gui};
use crate::util::{
    apply_css_from_string, apply_forcergbx_bypass, destroy_widget, get_time_ms, setup_transparent_window,
};
use gtk::prelude::*;
use gtk_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use std::time::Duration;

const ROW_HEIGHT: i32 = 38;
const MONTH_TITLE_HEIGHT: i32 = 34;
const WEEKDAY_HEIGHT: i32 = 30;
const MONTH_HEADER_HEIGHT: i32 = MONTH_TITLE_HEIGHT + WEEKDAY_HEIGHT;
const CELL_SIZE: i32 = 32;
const INITIAL_PAST_MONTHS: i32 = 5;
const INITIAL_FUTURE_MONTHS: i32 = 5;
const LOAD_CHUNK_MONTHS: i32 = 3;
const LOAD_THRESHOLD_PX: f64 = 700.0;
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
    SelectedWeek,
    MonthStart,
}

#[derive(Clone, Copy)]
struct CalendarSection {
    year: i32,
    month: u32,
    rows: u32,
}

impl CalendarSection {
    fn height(self) -> f64 {
        (MONTH_HEADER_HEIGHT + self.rows as i32 * ROW_HEIGHT) as f64
    }
}

pub struct CalendarUi {
    bw: Weak<RefCell<BarWindow>>,
    title_label: gtk::Label,
    body_box: gtk::Box,
    scroll: gtk::ScrolledWindow,
    selected: CalendarDate,
    sections: VecDeque<CalendarSection>,
    visible_year: i32,
    visible_month: u32,
    day_buttons: Vec<(CalendarDate, gtk::Button)>,
    suppress_scroll: bool,
    loading: bool,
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
    css.push_str("* { text-shadow: none; -gtk-icon-shadow: none; box-shadow: none; transition: none; } ");
    css.push_str(".calendar-window { background: none; } ");
    css.push_str("#calendar-bg { background-color: #2b2b2b; border-radius: 24px; border: 1px solid rgba(255,255,255,0.1); } ");
    css.push_str(".calendar-header { min-height: 54px; padding: 0 12px 0 20px; } ");
    css.push_str(".calendar-title { color: #e8eaed; font-size: 19px; font-weight: 600; } ");
    css.push_str(".calendar-icon-btn { background: transparent; color: #e8eaed; border-radius: 999px; min-width: 34px; min-height: 34px; padding: 0; font-size: 16px; font-weight: 400; font-family: \"JetBrainsMonoNerdFont\"; transition: background-color 150ms ease; } ");
    css.push_str(".calendar-icon-btn:hover { background-color: rgba(255,255,255,0.08); } ");
    css.push_str(".calendar-icon-btn:active { background-color: rgba(255,255,255,0.14); } ");
    css.push_str(".calendar-accent-line { min-height: 2px; background-color: ");
    css.push_str(accent);
    css.push_str("; } ");
    css.push_str(".calendar-weekday { color: #e8eaed; font-size: 12px; font-weight: 500; opacity: 0.8; } ");
    css.push_str(".calendar-month-title { color: #e8eaed; font-size: 18px; font-weight: 600; margin-left: 20px; } ");
    css.push_str(".calendar-day { background: transparent; color: #e8eaed; font-size: 14px; font-weight: 500; min-width: 32px; min-height: 32px; padding: 0; border-radius: 999px; transition: background-color 150ms ease; } ");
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
        label.set_size_request(-1, WEEKDAY_HEIGHT);
        grid.attach(&label, col as i32, 0, 1, 1);
    }
    grid
}

fn update_header_for_value(ui: &Rc<RefCell<CalendarUi>>, value: f64) {
    let (visible_year, visible_month, title, changed) = {
        let mut u = ui.borrow_mut();
        let mut acc = 0.0;
        let mut found = u
            .sections
            .back()
            .map(|s| (s.year, s.month))
            .unwrap_or((u.visible_year, u.visible_month));
        for section in &u.sections {
            let h = section.height();
            if value < acc + h {
                found = (section.year, section.month);
                break;
            }
            acc += h;
        }
        let changed = found != (u.visible_year, u.visible_month);
        if changed {
            u.visible_year = found.0;
            u.visible_month = found.1;
        }
        (found.0, found.1, u.title_label.clone(), changed)
    };
    if changed {
        title.set_text(&month_label(visible_year, visible_month));
    }
}

fn month_offset(sections: &VecDeque<CalendarSection>, year: i32, month: u32) -> Option<f64> {
    let mut acc = 0.0;
    for section in sections {
        if section.year == year && section.month == month {
            return Some(acc);
        }
        acc += section.height();
    }
    None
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

    grid.set_row_homogeneous(true);

    for row in 0..rows {
        for col in 0..7 {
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
                button.set_margin_top(3);
                button.set_margin_bottom(3);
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
                day_buttons.push((date, button.clone()));
                grid.attach(&button, col, row, 1, 1);
            } else {
                let blank = gtk::Box::new(gtk::Orientation::Vertical, 0);
                blank.set_size_request(1, ROW_HEIGHT);
                grid.attach(&blank, col, row, 1, 1);
            }
        }
    }
    grid
}

fn build_month_section(
    day_buttons: &mut Vec<(CalendarDate, gtk::Button)>,
    ui_weak: &Weak<RefCell<CalendarUi>>,
    year: i32,
    month: u32,
    selected: CalendarDate,
) -> (gtk::Box, CalendarSection) {
    let wrapper = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let title = gtk::Label::new(Some(&month_label(year, month)));
    title.style_context().add_class("calendar-month-title");
    title.set_halign(gtk::Align::Start);
    title.set_valign(gtk::Align::Center);
    title.set_size_request(-1, MONTH_TITLE_HEIGHT);
    wrapper.pack_start(&title, false, false, 0);
    wrapper.pack_start(&weekday_grid(), false, false, 0);

    let grid = build_month_grid(day_buttons, ui_weak, year, month, selected);
    wrapper.pack_start(&grid, false, false, 0);
    wrapper.show_all();

    let rows = month_row_count(year, month);
    (wrapper, CalendarSection { year, month, rows })
}

fn apply_scroll_later(ui_weak: Weak<RefCell<CalendarUi>>, target: f64, attempts_left: u32) {
    let Some(ui) = ui_weak.upgrade() else { return };
    let scroll = {
        let u = ui.borrow();
        u.scroll.clone()
    };
    let adjustment = scroll.vadjustment();
    let max_value = (adjustment.upper() - adjustment.page_size()).max(0.0);
    if max_value < target - 0.5 && attempts_left > 0 {
        let weak = Rc::downgrade(&ui);
        glib::timeout_add_local_once(Duration::from_millis(5), move || {
            apply_scroll_later(weak, target, attempts_left - 1);
        });
        return;
    }
    let clamped = target.clamp(0.0, max_value);
    {
        let mut u = ui.borrow_mut();
        u.suppress_scroll = false;
        u.loading = false;
    }
    adjustment.set_value(clamped);
    update_header_for_value(&ui, clamped);
}

fn rebuild_around(
    ui: &Rc<RefCell<CalendarUi>>,
    center_year: i32,
    center_month: u32,
    selected: CalendarDate,
    mode: ScrollMode,
) {
    let (body_box, ui_weak) = {
        let mut u = ui.borrow_mut();
        u.suppress_scroll = true;
        u.loading = true;
        u.selected = selected;
        (u.body_box.clone(), Rc::downgrade(ui))
    };

    for child in body_box.children() {
        destroy_widget(&child);
    }

    let mut sections = VecDeque::new();
    let mut day_buttons = Vec::new();

    let mut cursor = (center_year, center_month);
    for _ in 0..INITIAL_PAST_MONTHS {
        cursor = prev_month(cursor.0, cursor.1);
    }
    let total_months = INITIAL_PAST_MONTHS + 1 + INITIAL_FUTURE_MONTHS;
    for _ in 0..total_months {
        let (year, month) = cursor;
        let (wrapper, section) = build_month_section(&mut day_buttons, &ui_weak, year, month, selected);
        body_box.pack_start(&wrapper, false, false, 0);
        sections.push_back(section);
        cursor = next_month(year, month);
    }

    let center_offset = month_offset(&sections, center_year, center_month).unwrap_or(0.0);
    let week_offset = match mode {
        ScrollMode::SelectedWeek
            if selected.year == center_year && selected.month == center_month =>
        {
            week_index(center_year, center_month, selected.day) as f64 * ROW_HEIGHT as f64
        }
        _ => 0.0,
    };
    let target = center_offset + MONTH_HEADER_HEIGHT as f64 + week_offset;

    {
        let mut u = ui.borrow_mut();
        u.sections = sections;
        u.visible_year = center_year;
        u.visible_month = center_month;
        u.day_buttons = day_buttons;
    }
    let title_label = ui.borrow().title_label.clone();
    title_label.set_text(&month_label(center_year, center_month));
    body_box.show_all();

    let ui_for_scroll = Rc::downgrade(ui);
    glib::timeout_add_local_once(Duration::from_millis(5), move || {
        apply_scroll_later(ui_for_scroll, target, 20);
    });
}

fn prepend_months(ui: &Rc<RefCell<CalendarUi>>) {
    let (first_year, first_month, selected, body_box, old_value, ui_weak) = {
        let mut u = ui.borrow_mut();
        if u.loading || u.sections.is_empty() {
            return;
        }
        u.loading = true;
        u.suppress_scroll = true;
        let first = *u.sections.front().unwrap();
        (
            first.year,
            first.month,
            u.selected,
            u.body_box.clone(),
            u.scroll.vadjustment().value(),
            Rc::downgrade(ui),
        )
    };

    let mut cursor = (first_year, first_month);
    let mut new_months = Vec::with_capacity(LOAD_CHUNK_MONTHS as usize);
    for _ in 0..LOAD_CHUNK_MONTHS {
        cursor = prev_month(cursor.0, cursor.1);
        new_months.push(cursor);
    }
    new_months.reverse(); // oldest first

    let mut added_height = 0.0;
    let mut new_sections = Vec::with_capacity(new_months.len());
    let mut new_buttons = Vec::new();
    for (index, (year, month)) in new_months.into_iter().enumerate() {
        let (wrapper, section) =
            build_month_section(&mut new_buttons, &ui_weak, year, month, selected);
        body_box.pack_start(&wrapper, false, false, 0);
        body_box.reorder_child(&wrapper, index as i32);
        wrapper.show_all();
        added_height += section.height();
        new_sections.push(section);
    }

    {
        let mut u = ui.borrow_mut();
        for section in new_sections.into_iter().rev() {
            u.sections.push_front(section);
        }
        u.day_buttons.extend(new_buttons);
    }

    let target = old_value + added_height;
    let scroll = ui.borrow().scroll.clone();
    let adjustment = scroll.vadjustment();
    let max_now = (adjustment.upper() - adjustment.page_size()).max(0.0);
    if max_now >= target - 0.5 {
        {
            let mut u = ui.borrow_mut();
            u.suppress_scroll = false;
            u.loading = false;
        }
        let clamped = target.clamp(0.0, max_now);
        adjustment.set_value(clamped);
        update_header_for_value(ui, clamped);
    } else {
        let ui_for_scroll = Rc::downgrade(ui);
        glib::timeout_add_local_once(Duration::from_millis(5), move || {
            apply_scroll_later(ui_for_scroll, target, 20);
        });
    }
}

fn append_months(ui: &Rc<RefCell<CalendarUi>>) {
    let (last_year, last_month, selected, body_box, ui_weak) = {
        let mut u = ui.borrow_mut();
        if u.loading || u.sections.is_empty() {
            return;
        }
        u.loading = true;
        let last = *u.sections.back().unwrap();
        (
            last.year,
            last.month,
            u.selected,
            u.body_box.clone(),
            Rc::downgrade(ui),
        )
    };

    let mut cursor = (last_year, last_month);
    let mut new_sections = Vec::with_capacity(LOAD_CHUNK_MONTHS as usize);
    let mut new_buttons = Vec::new();
    for _ in 0..LOAD_CHUNK_MONTHS {
        cursor = next_month(cursor.0, cursor.1);
        let (year, month) = cursor;
        let (wrapper, section) =
            build_month_section(&mut new_buttons, &ui_weak, year, month, selected);
        body_box.pack_start(&wrapper, false, false, 0);
        wrapper.show_all();
        new_sections.push(section);
    }

    {
        let mut u = ui.borrow_mut();
        u.sections.extend(new_sections);
        u.day_buttons.extend(new_buttons);
        u.loading = false;
    }
}

fn go_today(ui: &Rc<RefCell<CalendarUi>>) {
    let today = today();
    let bw = ui.borrow().bw.upgrade();
    if let Some(bw) = bw {
        bw.borrow_mut().calendar_selected = Some(today);
    }
    rebuild_around(ui, today.year, today.month, today, ScrollMode::SelectedWeek);
}

fn scroll_to_offset(ui: &Rc<RefCell<CalendarUi>>, offset: f64) {
    let scroll = ui.borrow().scroll.clone();
    let adjustment = scroll.vadjustment();
    let max_value = (adjustment.upper() - adjustment.page_size()).max(0.0);
    let clamped = offset.clamp(0.0, max_value);
    adjustment.set_value(clamped);
    update_header_for_value(ui, clamped);
}

fn navigate_month(ui: &Rc<RefCell<CalendarUi>>, delta: i32) {
    let (year, month, selected) = {
        let u = ui.borrow();
        (u.visible_year, u.visible_month, u.selected)
    };
    let (target_year, target_month) = if delta < 0 {
        prev_month(year, month)
    } else {
        next_month(year, month)
    };
    let offset = {
        let u = ui.borrow();
        month_offset(&u.sections, target_year, target_month)
    };
    match offset {
        Some(section_offset) => {
            scroll_to_offset(ui, section_offset + MONTH_HEADER_HEIGHT as f64);
        }
        None => {
            rebuild_around(ui, target_year, target_month, selected, ScrollMode::MonthStart);
        }
    }
}

fn chevron_button(up: bool) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_relief(gtk::ReliefStyle::None);
    button.set_can_focus(false);
    button.set_valign(gtk::Align::Center);
    button.style_context().add_class("calendar-icon-btn");

    let area = gtk::DrawingArea::new();
    area.set_size_request(16, 16);
    area.set_halign(gtk::Align::Center);
    area.set_valign(gtk::Align::Center);
    area.connect_draw(move |_, cr| {
        cr.set_source_rgba(0xe8 as f64 / 255.0, 0xea as f64 / 255.0, 0xed as f64 / 255.0, 1.0);
        cr.set_line_width(1.6);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        if up {
            cr.move_to(3.0, 10.0);
            cr.line_to(8.0, 5.0);
            cr.line_to(13.0, 10.0);
        } else {
            cr.move_to(3.0, 6.0);
            cr.line_to(8.0, 11.0);
            cr.line_to(13.0, 6.0);
        }
        let _ = cr.stroke();
        glib::Propagation::Proceed
    });
    button.add(&area);
    button
}

fn calendar_icon_button() -> gtk::Button {
    let button = gtk::Button::new();
    button.set_relief(gtk::ReliefStyle::None);
    button.set_can_focus(false);
    button.set_valign(gtk::Align::Center);
    button.style_context().add_class("calendar-icon-btn");

    let area = gtk::DrawingArea::new();
    area.set_size_request(16, 16);
    area.set_halign(gtk::Align::Center);
    area.set_valign(gtk::Align::Center);
    area.connect_draw(|_, cr| {
        cr.set_source_rgba(0xe8 as f64 / 255.0, 0xea as f64 / 255.0, 0xed as f64 / 255.0, 1.0);
        cr.set_line_width(1.3);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_line_join(gtk::cairo::LineJoin::Round);

        let x0 = 3.0;
        let y0 = 4.5;
        let x1 = 13.0;
        let y1 = 13.5;
        let r = 1.5;

        cr.move_to(x0 + r, y0);
        cr.line_to(x1 - r, y0);
        cr.arc(x1 - r, y0 + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
        cr.line_to(x1, y1 - r);
        cr.arc(x1 - r, y1 - r, r, 0.0, std::f64::consts::FRAC_PI_2);
        cr.line_to(x0 + r, y1);
        cr.arc(x0 + r, y1 - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
        cr.line_to(x0, y0 + r);
        cr.arc(x0 + r, y0 + r, r, std::f64::consts::PI, 3.0 * std::f64::consts::FRAC_PI_2);
        cr.close_path();
        let _ = cr.stroke();

        cr.move_to(x0, y0 + 3.0);
        cr.line_to(x1, y0 + 3.0);
        cr.move_to(5.5, 2.5);
        cr.line_to(5.5, 5.5);
        cr.move_to(10.5, 2.5);
        cr.line_to(10.5, 5.5);
        let _ = cr.stroke();
        glib::Propagation::Proceed
    });
    button.add(&area);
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

    let today_btn = calendar_icon_button();
    let up_btn = chevron_button(true);
    let down_btn = chevron_button(false);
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
        sections: VecDeque::new(),
        visible_year: selected.year,
        visible_month: selected.month,
        day_buttons: Vec::new(),
        suppress_scroll: true,
        loading: true,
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

    rebuild_around(
        &ui,
        selected.year,
        selected.month,
        selected,
        ScrollMode::SelectedWeek,
    );

    {
        let weak = Rc::downgrade(&ui);
        scroll.vadjustment().connect_value_changed(move |adj| {
            let Some(ui) = weak.upgrade() else { return };
            let (suppress, loading, value, page, upper) = {
                let u = ui.borrow();
                (
                    u.suppress_scroll,
                    u.loading,
                    adj.value(),
                    adj.page_size(),
                    adj.upper(),
                )
            };
            if suppress {
                return;
            }
            update_header_for_value(&ui, value);
            if !loading {
                if value < LOAD_THRESHOLD_PX {
                    prepend_months(&ui);
                } else if value + page > upper - LOAD_THRESHOLD_PX {
                    append_months(&ui);
                }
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
