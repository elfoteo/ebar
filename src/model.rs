//! Shared data model. Mirrors `src/types.h` from the C original while using
//! owned Rust types instead of fixed-size C buffers.

pub const MAX_WORKSPACES: usize = 10;
pub const MAX_LAUNCHER_APPS: usize = 15;
pub const MAX_LAUNCHER_GRID_APPS: usize = 30;
pub const POPUP_TYPE_BRIGHTNESS: usize = 0;
pub const POPUP_TYPE_VOLUME: usize = 1;
pub const POPUP_COUNT: usize = 2;

// ── constants.h ─────────────────────────────────────────────────────────────
pub const EXTRA_EVENTS_SOCK_PATH: &str = "/tmp/hypr-events-extras.sock";
pub const NIGHTLIGHT_STATE_FILE_PATH: &str = "/tmp/ebar_nightlight";
pub const NIGHTLIGHT_DEFAULT_LEVEL: i32 = 15;
pub const BRIGHTNESSCTL_SET_FMT: &str = "brightnessctl set {:.0}%";
pub const COORD_FILE_PATH: &str = "/tmp/ebar-brightness.coord";
pub const BRIGHTNESS_LAST_FILE_PATH: &str = "/tmp/ebar-brightness.last";

pub const ANIM_BRIGHTNESS_LERP: f32 = 0.25;
pub const ANIM_VOLUME_LERP: f32 = 0.15;
pub const ANIM_DEADZONE: f32 = 0.05;
pub const ANIM_TIMER_INTERVAL_MS: u32 = 16;

pub const BRIGHTNESS_TRANSITION_STEP_NS: u64 = 8_000_000;

pub const IPC_RECONNECT_DELAY_US: u64 = 100_000;
pub const BT_DBUS_SHORT_TIMEOUT_MS: i32 = 2_000;
pub const BT_DBUS_LONG_TIMEOUT_MS: i32 = 100_000;

pub const MEDIA_RESTART_DELAY_S: u64 = 5;
pub const MEDIA_IDLE_DELAY_S: u64 = 2;

pub const POPUP_AUTO_HIDE_TIMEOUT_MS: u32 = 3_000;
pub const POPUP_FADE_STEP: f64 = 0.12;

pub const DEFAULT_TEMP_PATH: &str = "/sys/class/thermal/thermal_zone1/temp";

pub const VOLUME_SCROLL_STEP: f64 = 2.0;
pub const BRIGHTNESS_SCROLL_STEP: f64 = 5.0;
pub const RING_SIZE: i32 = 48;
pub const RING_THICKNESS: f64 = 3.0;
pub const RING_PADDING: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricType {
    Ram = 0,
    Cpu,
    Gpu,
    Disk,
    Temp,
    GpuTemp,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarMode {
    Normal,
    Floating,
    Island,
    ChromeOs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarPosition {
    Top,
    Bottom,
}

#[derive(Debug, Clone, Default)]
pub struct LauncherApp {
    pub action: String,
    pub icon_path: String,
}

#[derive(Debug, Clone, Default)]
pub struct LauncherGridApp {
    pub desktop_id: String,
    pub name: String,
    pub icon_path: String,
}

#[derive(Debug, Clone)]
pub struct SystemData {
    pub ram_val: f64,
    pub cpu_val: f64,
    pub disk_val: f64,
    pub temp_val: f64,
    pub gpu_val: f64,
    pub gpu_temp_val: f64,
    pub ram_total: f32,
    pub ram_avail: f32,
    pub vol: f32,
    pub visual_volume: f32,
    pub vol_muted: bool,
    pub vol_initialized: bool,
    pub brightness: f32,
    pub visual_brightness: f32,
    pub brightness_initialized: bool,
    pub is_playing: bool,
    pub media_title: String,
    pub media_artist: String,
    pub nightlight_on: bool,
    pub nightlight_level: i32,
    pub nightlight_last_level: i32,
    pub nightlight_error: bool,
    pub nightlight_retrying: bool,
    pub kb_layout: String,
    pub bat_percent: i32,
    pub bat_charging: bool,
    pub bat_time_remaining: String,
    pub wifi_enabled: bool,
    pub wifi_connected: bool,
    pub wifi_ssid: String,
    pub wifi_adapter_exists: bool,
    pub wifi_strength: i32,
    pub bluetooth_adapter_exists: bool,
    pub bluetooth_powered: bool,
    pub bluetooth_connected: bool,
    pub bluetooth_device: String,
    pub bluetooth_connecting: String,
}

impl Default for SystemData {
    fn default() -> Self {
        Self {
            ram_val: 0.0,
            cpu_val: 0.0,
            disk_val: 0.0,
            temp_val: 0.0,
            gpu_val: 0.0,
            gpu_temp_val: 0.0,
            ram_total: 0.0,
            ram_avail: 0.0,
            vol: 0.0,
            visual_volume: 0.0,
            vol_muted: false,
            vol_initialized: false,
            brightness: 0.0,
            visual_brightness: 0.0,
            brightness_initialized: false,
            is_playing: false,
            media_title: String::new(),
            media_artist: String::new(),
            nightlight_on: false,
            nightlight_level: 0,
            nightlight_last_level: 0,
            nightlight_error: false,
            nightlight_retrying: false,
            kb_layout: String::new(),
            bat_percent: -1,
            bat_charging: false,
            bat_time_remaining: String::new(),
            wifi_enabled: false,
            wifi_connected: false,
            wifi_ssid: String::new(),
            wifi_adapter_exists: false,
            wifi_strength: -1,
            bluetooth_adapter_exists: false,
            bluetooth_powered: false,
            bluetooth_connected: false,
            bluetooth_device: String::new(),
            bluetooth_connecting: String::new(),
        }
    }
}

/// Result payloads produced by background operations. Kept `Send` so worker
/// threads can hand them back to the GTK thread through `UpdateMsg`.
#[derive(Debug, Clone)]
pub enum AsyncOutcome {
    BluetoothDone { path: String, success: bool },
    WifiDone { success: bool, error: Option<String> },
}

/// Messages posted from worker threads / async callbacks to the GTK thread.
#[derive(Debug, Clone)]
pub enum UpdateMsg {
    /// Recompute and refresh every widget.
    Widgets,
    /// Refresh workspace labels, then fullscreen state/menu visibility.
    Workspace,
    /// Refresh fullscreen state and CSS.
    Fullscreen,
    /// Re-read the keyboard layout from Hyprland.
    Layout,
    /// Show the passive volume popup on every bar.
    VolumePopup,
    /// Show the passive brightness popup on every bar.
    BrightnessPopup,
    /// Refresh the WiFi list sub-page if it is open.
    WifiMenuRefresh,
    /// Close every ChromeOS menu/launcher.
    CloseMenus,
    /// A background connection attempt finished.
    AsyncDone { token: u64, outcome: AsyncOutcome },
}
