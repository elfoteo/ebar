//! Shared state and GTK-thread state.
//!
//! Worker threads only ever touch `Shared` (which is `Send + Sync`) and post
//! `UpdateMsg`s to the GTK main thread. All `gtk::Widget` handles live in
//! `Gui`, which is an `Rc` and therefore main-thread-only.

use crate::config::Config;
use crate::model::{AsyncOutcome, SystemData, UpdateMsg, MAX_WORKSPACES};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub struct Shared {
    pub config: Config,
    pub sys: Mutex<SystemData>,
    pub active_workspace: AtomicI32,
    pub ws_win_count: Mutex<[i32; MAX_WORKSPACES + 1]>,
    pub window_map: Mutex<HashMap<String, i32>>,
    pub has_fullscreen: AtomicBool,
    pub last_manual_vol_update: AtomicI64,
    pub last_manual_bright_update: AtomicI64,
    pub tx: async_channel::Sender<UpdateMsg>,
    pub nm: Mutex<Option<gio::DBusConnection>>,
    pub shutdown: AtomicBool,
    pub next_token: AtomicU64,
}

impl Shared {
    pub fn request(&self, msg: UpdateMsg) {
        let _ = self.tx.try_send(msg);
    }

    pub fn next_token(&self) -> u64 {
        self.next_token.fetch_add(1, Ordering::SeqCst)
    }

    pub fn sys(&self) -> std::sync::MutexGuard<'_, SystemData> {
        self.sys.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_active_workspace(&self, ws: i32) {
        self.active_workspace.store(ws, Ordering::SeqCst);
    }

    pub fn active_workspace(&self) -> i32 {
        self.active_workspace.load(Ordering::SeqCst)
    }

    pub fn set_has_fullscreen(&self, value: bool) {
        self.has_fullscreen.store(value, Ordering::SeqCst);
    }
}

#[derive(Clone)]
pub enum MetricWidget {
    Scale(gtk::Scale),
    Label(gtk::Label),
}

/// Per-monitor bar state. Its widget fields are cleared on destroy so that
/// Rc cycles between widgets and their callbacks are broken.
pub struct BarWindow {
    pub window: Option<gtk::Window>,
    pub monitor: gdk::Monitor,
    pub has_fullscreen: bool,
    pub state: Arc<Shared>,

    pub ws_labels: Vec<gtk::Label>,
    pub clock_time_label: Option<gtk::Label>,
    pub clock_date_label: Option<gtk::Label>,
    pub metrics_widgets: [Option<MetricWidget>; 6],
    pub volume_btn: Option<gtk::Label>,
    pub volume_ring: Option<gtk::DrawingArea>,
    pub brightness_btn: Option<gtk::Label>,
    pub brightness_ring: Option<gtk::DrawingArea>,
    pub nightlight_btn: Option<gtk::Label>,
    pub nightlight_ring: Option<gtk::DrawingArea>,
    pub bluetooth_btn: Option<gtk::Label>,
    pub bluetooth_ring: Option<gtk::DrawingArea>,
    pub media_play_btn: Option<gtk::Button>,
    pub media_title_label: Option<gtk::Label>,
    pub media_artist_label: Option<gtk::Label>,
    pub media_sep: Option<gtk::Widget>,

    pub left_box: Option<gtk::Box>,
    pub center_box: Option<gtk::Box>,
    pub right_box: Option<gtk::Box>,

    pub cb_desk_label: Option<gtk::Label>,
    pub cb_date_label: Option<gtk::Label>,
    pub cb_sys_label: Option<gtk::Label>,
    pub cb_layout_label: Option<gtk::Label>,
    pub cb_launcher_btn: Option<gtk::Button>,
    pub cb_launcher_circle_img: Option<gtk::Image>,
    pub cb_box: Option<gtk::Box>,
    pub menu_window: Option<gtk::Window>,
    pub launcher_window: Option<gtk::Window>,
    pub calendar_window: Option<gtk::Window>,
    pub calendar_ui: Option<std::rc::Rc<RefCell<crate::chromeos_calendar::CalendarUi>>>,
    pub calendar_selected: Option<crate::chromeos_calendar::CalendarDate>,
    pub menu_view: String,
    pub cb_menu_kb_label: Option<gtk::Label>,
    pub cb_menu_bat_label: Option<gtk::Label>,
    pub cb_menu_wifi_pill: Option<gtk::Widget>,
    pub cb_menu_wifi_icon: Option<gtk::Label>,
    pub cb_menu_wifi_subtitle: Option<gtk::Label>,
    pub cb_menu_wifi_arrow: Option<gtk::Button>,
    pub cb_menu_main_box: Option<gtk::Box>,
    pub cb_menu_brightness_slider: Option<gtk::Range>,
    pub cb_menu_volume_slider: Option<gtk::Range>,

    pub popup_window: Option<gtk::Window>,
    pub popup_slider_box: [Option<gtk::Widget>; crate::model::POPUP_COUNT],
    pub popup_slider_range: [Option<gtk::Range>; crate::model::POPUP_COUNT],
    pub popup_timer: [Option<glib::SourceId>; crate::model::POPUP_COUNT],
    pub popup_opacity: f64,
    pub popup_fade_timer: Option<glib::SourceId>,
    pub popup_hovered: bool,
}

impl BarWindow {
    pub fn new(window: gtk::Window, monitor: gdk::Monitor, state: Arc<Shared>) -> Self {
        Self {
            window: Some(window),
            monitor,
            has_fullscreen: false,
            state,
            ws_labels: Vec::new(),
            clock_time_label: None,
            clock_date_label: None,
            metrics_widgets: Default::default(),
            volume_btn: None,
            volume_ring: None,
            brightness_btn: None,
            brightness_ring: None,
            nightlight_btn: None,
            nightlight_ring: None,
            bluetooth_btn: None,
            bluetooth_ring: None,
            media_play_btn: None,
            media_title_label: None,
            media_artist_label: None,
            media_sep: None,
            left_box: None,
            center_box: None,
            right_box: None,
            cb_desk_label: None,
            cb_date_label: None,
            cb_sys_label: None,
            cb_layout_label: None,
            cb_launcher_btn: None,
            cb_launcher_circle_img: None,
            cb_box: None,
            menu_window: None,
            launcher_window: None,
            calendar_window: None,
            calendar_ui: None,
            calendar_selected: None,
            menu_view: String::new(),
            cb_menu_kb_label: None,
            cb_menu_bat_label: None,
            cb_menu_wifi_pill: None,
            cb_menu_wifi_icon: None,
            cb_menu_wifi_subtitle: None,
            cb_menu_wifi_arrow: None,
            cb_menu_main_box: None,
            cb_menu_brightness_slider: None,
            cb_menu_volume_slider: None,
            popup_window: None,
            popup_slider_box: Default::default(),
            popup_slider_range: Default::default(),
            popup_timer: Default::default(),
            popup_opacity: 0.0,
            popup_fade_timer: None,
            popup_hovered: false,
        }
    }

    pub fn clear(&mut self) {
        self.window = None;
        self.clock_time_label = None;
        self.clock_date_label = None;
        self.ws_labels.clear();
        self.metrics_widgets = Default::default();
        self.volume_btn = None;
        self.volume_ring = None;
        self.brightness_btn = None;
        self.brightness_ring = None;
        self.nightlight_btn = None;
        self.nightlight_ring = None;
        self.bluetooth_btn = None;
        self.bluetooth_ring = None;
        self.media_play_btn = None;
        self.media_title_label = None;
        self.media_artist_label = None;
        self.media_sep = None;
        self.left_box = None;
        self.center_box = None;
        self.right_box = None;
        self.cb_desk_label = None;
        self.cb_date_label = None;
        self.cb_sys_label = None;
        self.cb_layout_label = None;
        self.cb_launcher_btn = None;
        self.cb_launcher_circle_img = None;
        self.cb_box = None;
        self.menu_window = None;
        self.launcher_window = None;
        self.calendar_window = None;
        self.calendar_ui = None;
        self.menu_view.clear();
        self.cb_menu_kb_label = None;
        self.cb_menu_bat_label = None;
        self.cb_menu_wifi_pill = None;
        self.cb_menu_wifi_icon = None;
        self.cb_menu_wifi_subtitle = None;
        self.cb_menu_wifi_arrow = None;
        self.cb_menu_main_box = None;
        self.cb_menu_brightness_slider = None;
        self.cb_menu_volume_slider = None;
        self.popup_window = None;
        self.popup_slider_box = Default::default();
        self.popup_slider_range = Default::default();
        self.popup_timer = Default::default();
        self.popup_fade_timer = None;
        self.popup_hovered = false;
    }
}

#[derive(Default)]
pub struct UpdateCache {
    pub last_d: SystemData,
    pub last_d_init: bool,
    pub last_time: i64,
    pub last_active_ws: i32,
    pub last_ws_count: [i32; MAX_WORKSPACES + 1],
    pub last_ws_count_init: bool,
}

#[derive(Default)]
pub struct ChromeOsCssCache {
    pub css: Option<String>,
    pub font: String,
    pub accent: String,
    pub n_bars: u32,
}

#[derive(Default)]
pub struct MenuCssCache {
    pub css: Option<String>,
    pub accent: String,
}

pub type AsyncCallback = Box<dyn FnOnce(AsyncOutcome)>;

pub struct Gui {
    pub shared: Arc<Shared>,
    pub windows: RefCell<Vec<std::rc::Rc<RefCell<BarWindow>>>>,
    pub app_list: RefCell<Vec<gio::AppInfo>>,
    pub update_cache: RefCell<UpdateCache>,
    pub chromeos_css: RefCell<ChromeOsCssCache>,
    pub menu_css: RefCell<MenuCssCache>,
    pub pulse: RefCell<Option<crate::pulse::Pulse>>,
    pub anim_timer_id: RefCell<Option<glib::SourceId>>,
    pub nightlight_retry_tag: RefCell<Option<glib::SourceId>>,
    pub nightlight_retries: Cell<i32>,
    pub wifi_refresh_pending: RefCell<Option<glib::SourceId>>,
    pub async_callbacks: RefCell<HashMap<u64, AsyncCallback>>,
}

impl Gui {
    pub fn new(shared: Arc<Shared>) -> std::rc::Rc<Self> {
        std::rc::Rc::new(Self {
            shared,
            windows: RefCell::new(Vec::new()),
            app_list: RefCell::new(Vec::new()),
            update_cache: RefCell::new(UpdateCache::default()),
            chromeos_css: RefCell::new(ChromeOsCssCache::default()),
            menu_css: RefCell::new(MenuCssCache::default()),
            pulse: RefCell::new(None),
            anim_timer_id: RefCell::new(None),
            nightlight_retry_tag: RefCell::new(None),
            nightlight_retries: Cell::new(0),
            wifi_refresh_pending: RefCell::new(None),
            async_callbacks: RefCell::new(HashMap::new()),
        })
    }

    pub fn windows_snapshot(&self) -> Vec<std::rc::Rc<RefCell<BarWindow>>> {
        self.windows.borrow().clone()
    }
}
