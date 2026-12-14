//! ChromeOS application launcher. Port of `src/chromeos_launcher.c`.

use crate::chromeos_bar::chromeos_launcher_set_circle_color;
use crate::chromeos_menu::{close_all_chromeos_menus, pointer_is_over_widget};
use crate::state::{BarWindow, Gui};
use crate::util::{apply_css_from_string, apply_forcergbx_bypass, get_time_ms, setup_transparent_window};
use gtk::prelude::*;
use gtk_layer_shell::{Edge, LayerShell, KeyboardMode};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

const LAUNCHER_WIDTH: i32 = 540;
const LAUNCHER_HEIGHT: i32 = 580;

thread_local! {
    static APP_NAMES: RefCell<HashMap<usize, String>> = RefCell::new(HashMap::new());
}

fn on_focus_out(widget: &gtk::Window, _event: &gdk::EventFocus, weak_bw: &Weak<RefCell<BarWindow>>) -> glib::Propagation {
    let Some(bw) = weak_bw.upgrade() else {
        return glib::Propagation::Proceed;
    };
    let gui = bw.borrow().state.clone();
    let _ = gui;
    // The opened timestamp lives in a thread-local because the launcher
    // callbacks are short-lived and all run on the GTK thread.
    let opened = LAUNCHER_OPENED.with(|t| t.get());
    if get_time_ms() - opened < 300 {
        return glib::Propagation::Stop;
    }
    let bar_window = bw.borrow().window.clone();
    if pointer_is_over_widget(widget.upcast_ref())
        || bar_window.as_ref().is_some_and(|w| pointer_is_over_widget(w.upcast_ref()))
    {
        return glib::Propagation::Stop;
    }
    widget.close();
    glib::Propagation::Proceed
}

thread_local! {
    static LAUNCHER_OPENED: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    static LAUNCHER_DESTROYED: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

fn on_key_press(widget: &gtk::Window, event: &gdk::EventKey) -> glib::Propagation {
    if event.keyval() == gdk::keys::constants::Escape {
        widget.close();
        glib::Propagation::Stop
    } else {
        glib::Propagation::Proceed
    }
}

fn on_app_clicked(button: &gtk::Button, info: &gio::AppInfo) {
    if let Err(e) = info.launch(&[], None::<&gio::AppLaunchContext>) {
        eprintln!("launcher: failed to launch {:?}: {e}", info.id());
    }
    if let Some(win) = button.toplevel().and_then(|w| w.downcast::<gtk::Window>().ok()) {
        win.close();
    }
}

fn find_grid_app<'a>(info: &gio::AppInfo, cfg: &'a crate::config::Config) -> Option<&'a crate::model::LauncherGridApp> {
    let id = info.id()?;
    if cfg.launcher.grid_apps.is_empty() {
        return None;
    }
    cfg.launcher.grid_apps.iter().find(|app| id.contains(&app.desktop_id))
}

fn create_app_item(info: &gio::AppInfo, cfg: &crate::config::Config) -> gtk::Widget {
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    vbox.set_size_request(100, 120);

    let btn = gtk::Button::new();
    btn.set_halign(gtk::Align::Center);
    btn.style_context().add_class("launcher-app-btn");

    let btn_vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let grid_app = find_grid_app(info, cfg);
    let img = if let Some(grid_app) = grid_app {
        if !grid_app.icon_path.is_empty() {
            match gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&grid_app.icon_path, 40, 40, true) {
                Ok(pix) => gtk::Image::from_pixbuf(Some(&pix)),
                Err(e) => {
                    eprintln!("launcher: cannot load icon {}: {e}", grid_app.icon_path);
                    gtk::Image::from_icon_name(Some("application-x-executable"), gtk::IconSize::Dialog)
                }
            }
        } else if let Some(icon) = info.icon() {
            gtk::Image::from_gicon(&icon, gtk::IconSize::Dialog)
        } else {
            gtk::Image::from_icon_name(Some("application-x-executable"), gtk::IconSize::Dialog)
        }
    } else if let Some(icon) = info.icon() {
        gtk::Image::from_gicon(&icon, gtk::IconSize::Dialog)
    } else {
        gtk::Image::from_icon_name(Some("application-x-executable"), gtk::IconSize::Dialog)
    };
    img.set_pixel_size(40);

    let icon_wrapper = gtk::Box::new(gtk::Orientation::Vertical, 0);
    icon_wrapper.set_size_request(64, 64);
    icon_wrapper.set_halign(gtk::Align::Center);
    icon_wrapper.set_valign(gtk::Align::Center);
    icon_wrapper.style_context().add_class("launcher-app-icon");
    icon_wrapper.pack_start(&img, true, true, 0);
    btn_vbox.pack_start(&icon_wrapper, false, false, 0);

    btn.add(&btn_vbox);
    {
        let info = info.clone();
        btn.connect_clicked(move |btn| on_app_clicked(btn, &info));
    }

    let name = grid_app
        .and_then(|g| if g.name.is_empty() { None } else { Some(g.name.clone()) })
        .unwrap_or_else(|| info.name().to_string());
    let lbl = gtk::Label::new(Some(&name));
    lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    lbl.set_max_width_chars(11);
    lbl.style_context().add_class("launcher-app-label");
    lbl.set_halign(gtk::Align::Center);
    lbl.set_margin_top(8);

    vbox.pack_start(&btn, false, false, 0);
    vbox.pack_start(&lbl, false, false, 0);

    APP_NAMES.with(|names| {
        names.borrow_mut().insert(btn.as_ptr() as usize, name);
    });

    vbox.upcast()
}

fn app_name_for_child(child: &gtk::FlowBoxChild) -> Option<String> {
    let vbox = child.child()?.downcast::<gtk::Box>().ok()?;
    let btn = vbox.children().first()?.clone();
    APP_NAMES.with(|names| names.borrow().get(&(btn.as_ptr() as usize)).cloned())
}

fn apply_launcher_css(gui: &Rc<Gui>) {
    let accent = &gui.shared.config.chromeos.accent_color;
    let mut css = String::new();
    css.push_str("* { text-shadow: none; -gtk-icon-shadow: none; box-shadow: none; transition: none; } ");
    css.push_str("button, button:hover, button:active, button:checked, button:focus { text-shadow: none; -gtk-icon-shadow: none; box-shadow: none; background-image: none; transition: none; } ");
    css.push_str(".launcher-window { background: none; } ");
    css.push_str("#launcher-bg {   background-color: #2b2b2b;   border-radius: 24px;   border: 1px solid rgba(255,255,255,0.1);   padding: 16px; } ");
    css.push_str(".launcher-search {   background-color: #3c3c3c;   border-radius: 24px;   padding: 8px 16px;   margin-bottom: 24px;   color: white;   font-size: 16px;   border: 1px solid transparent; } ");
    css.push_str(".launcher-search:focus-within {   border: 1px solid ");
    css.push_str(accent);
    css.push_str("; } ");
    css.push_str(".launcher-search entry {   background: none;   border: none;   box-shadow: none;   color: white; } ");
    css.push_str(".launcher-app-btn {   background: none;   border: none;   outline: none;   box-shadow: none;   text-shadow: none;   -gtk-icon-shadow: none;   padding: 0;   margin: 0;   transition: none; } ");
    css.push_str(".launcher-app-btn:hover, .launcher-app-btn:active {   background: none;   border: none;   outline: none;   box-shadow: none;   text-shadow: none;   -gtk-icon-shadow: none;   transition: none; } ");
    css.push_str(".launcher-app-btn label, .launcher-app-btn:hover label {   text-shadow: none;   transition: none; } ");
    css.push_str(".launcher-app-icon {   background: none;   border-radius: 32px;   padding: 0;   -gtk-icon-shadow: none;   transition: none; } ");
    css.push_str(".launcher-app-btn:hover .launcher-app-icon {   -gtk-icon-shadow: none;   transition: none; } ");
    css.push_str(".launcher-app-label {   color: #bfbac6;   font-size: 12px;   font-weight: 500;   text-shadow: none;   transition: none; } ");
    css.push_str(".launcher-app-label:hover {   text-shadow: none; } ");
    css.push_str(".launcher-search, .launcher-search entry, .launcher-scroll {   transition: none; } ");
    css.push_str(".launcher-scroll {   background: none;   border: none; } ");
    apply_css_from_string(&css, gtk::STYLE_PROVIDER_PRIORITY_USER);
}

fn on_launcher_destroy(bw: &Rc<RefCell<BarWindow>>) {
    LAUNCHER_DESTROYED.with(|t| t.set(get_time_ms()));
    let launcher_btn = bw.borrow().cb_launcher_btn.clone();
    if let Some(btn) = launcher_btn {
        btn.style_context().remove_class("active");
        chromeos_launcher_set_circle_color(bw, 0xe8 as f64 / 255.0, 0xea as f64 / 255.0, 0xed as f64 / 255.0);
    }
    bw.borrow_mut().launcher_window = None;
}

fn create_launcher_window(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) -> gtk::Window {
    apply_launcher_css(gui);

    let win = gtk::Window::new(gtk::WindowType::Toplevel);
    win.set_title("ebar-launcher");
    setup_transparent_window(&win);
    win.set_widget_name("launcher-window");
    win.style_context().add_class("launcher-window");
    win.set_resizable(false);
    win.set_default_size(LAUNCHER_WIDTH + 32, LAUNCHER_HEIGHT + 32);
    let geometry = gdk::Geometry::new(
        LAUNCHER_WIDTH + 32,
        LAUNCHER_HEIGHT + 32,
        LAUNCHER_WIDTH + 32,
        LAUNCHER_HEIGHT + 32,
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

    win.init_layer_shell();
    win.set_monitor(&bw.borrow().monitor);
    win.set_namespace("ebar-launcher");
    win.set_anchor(Edge::Bottom, true);
    win.set_anchor(Edge::Left, true);
    win.set_layer_shell_margin(Edge::Bottom, 6);
    win.set_layer_shell_margin(Edge::Left, 6);
    win.set_keyboard_mode(KeyboardMode::OnDemand);
    apply_forcergbx_bypass("ebar-launcher", "ebar-launcher");

    let weak_bw = Rc::downgrade(bw);
    win.connect_focus_out_event(move |w, e| match weak_bw.upgrade() {
        Some(bw) => on_focus_out(w, e, &Rc::downgrade(&bw)),
        None => glib::Propagation::Proceed,
    });
    win.connect_key_press_event(on_key_press);
    {
        let weak_bw = Rc::downgrade(bw);
        win.connect_destroy(move |_| {
            if let Some(bw) = weak_bw.upgrade() {
                on_launcher_destroy(&bw);
            }
        });
    }

    let bg = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bg.set_widget_name("launcher-bg");
    bg.set_size_request(LAUNCHER_WIDTH, LAUNCHER_HEIGHT);
    win.add(&bg);

    let search = gtk::SearchEntry::new();
    search.set_widget_name("launcher-search");
    search.style_context().add_class("launcher-search");
    search.set_placeholder_text(Some("Search your images, files, apps and more..."));
    bg.pack_start(&search, false, false, 0);

    let scroll = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    scroll.style_context().add_class("launcher-scroll");
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    bg.pack_start(&scroll, true, true, 0);

    let flowbox = gtk::FlowBox::new();
    flowbox.set_valign(gtk::Align::Start);
    flowbox.set_max_children_per_line(5);
    flowbox.set_min_children_per_line(5);
    flowbox.set_selection_mode(gtk::SelectionMode::None);
    scroll.add(&flowbox);

    let search_text = Rc::new(RefCell::new(String::new()));
    {
        let search_text = Rc::clone(&search_text);
        let flowbox_cb = flowbox.clone();
        search.connect_search_changed(move |entry| {
            *search_text.borrow_mut() = entry.text().to_string();
            flowbox_cb.invalidate_filter();
        });
    }
    {
        let search_text = Rc::clone(&search_text);
        flowbox.set_filter_func(Some(Box::new(move |child| {
            let text = search_text.borrow().to_lowercase();
            if text.is_empty() {
                return true;
            }
            match app_name_for_child(child) {
                Some(name) => name.to_lowercase().contains(&text),
                None => true,
            }
        })));
    }

    for info in gui.app_list.borrow().iter() {
        if !info.should_show() {
            continue;
        }

        let mode = &gui.shared.config.launcher.grid_filter_mode;
        let filter = &gui.shared.config.launcher.grid_filter;

        if !filter.is_empty() && !mode.is_empty() {
            let Some(id) = info.id() else { continue };
            let mut matches = false;
            for tok in filter.split(',') {
                let tok = tok.trim_start_matches(' ');
                if !tok.is_empty() && id.contains(tok) {
                    matches = true;
                    break;
                }
            }
            if mode == "only" && !matches {
                continue;
            }
            if mode == "except" && matches {
                continue;
            }
        }

        let item = create_app_item(info, &gui.shared.config);
        flowbox.add(&item);
    }

    LAUNCHER_OPENED.with(|t| t.set(get_time_ms()));
    win.show_all();
    search.grab_focus();
    win
}

pub fn toggle_chromeos_launcher(bw: &Rc<RefCell<BarWindow>>, gui: &Rc<Gui>) {
    let now = get_time_ms();

    if bw.borrow().launcher_window.is_some() {
        LAUNCHER_DESTROYED.with(|t| t.set(now));
        if let Some(win) = bw.borrow_mut().launcher_window.take() {
            win.close();
        }
        return;
    }

    if now - LAUNCHER_DESTROYED.with(|t| t.get()) < 500 {
        return;
    }

    close_all_chromeos_menus(gui);
    crate::chromeos_calendar::close_all_chromeos_calendars(gui);

    if let Some(btn) = bw.borrow().cb_launcher_btn.clone() {
        btn.style_context().add_class("active");
        chromeos_launcher_set_circle_color(bw, 0x20 as f64 / 255.0, 0x21 as f64 / 255.0, 0x24 as f64 / 255.0);
    }

    let win = create_launcher_window(bw, gui);
    bw.borrow_mut().launcher_window = Some(win);
}

pub fn close_all_chromeos_launchers(gui: &Rc<Gui>) {
    let now = get_time_ms();
    for bw in gui.windows_snapshot() {
        let win = bw.borrow_mut().launcher_window.take();
        if let Some(win) = win {
            LAUNCHER_DESTROYED.with(|t| t.set(now));
            win.close();
        }
    }
}
