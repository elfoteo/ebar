//! INI configuration loader, a 1:1 port of `src/config.c`.

use crate::icons::{ICON_WS_EMPTY, ICON_WS_OCCUPIED};
use crate::model::{BarMode, BarPosition, LauncherApp, LauncherGridApp, MetricType, DEFAULT_TEMP_PATH};
use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Colors {
    pub background: String,
    pub accent: String,
    pub foreground: String,
    pub dim_foreground: String,
    pub border: String,
    pub ring_color: String,
}

#[derive(Debug, Clone)]
pub struct Font {
    pub family: String,
    pub size: i32,
}

#[derive(Debug, Clone)]
pub struct Workspaces {
    pub count: i32,
    pub icon_empty: String,
    pub icon_occupied: String,
    pub show_empty: bool,
}

#[derive(Debug, Clone)]
pub struct Section {
    pub widgets: String,
}

#[derive(Debug, Clone)]
pub struct Clock {
    pub time_format: String,
    pub date_format: String,
}

#[derive(Debug, Clone)]
pub struct Media {
    pub show_title: bool,
    pub show_artist: bool,
    pub max_title_width: i32,
    pub background: bool,
}

#[derive(Debug, Clone)]
pub struct Volume {
    pub app: String,
    pub show_percent: bool,
}

#[derive(Debug, Clone)]
pub struct Metrics {
    pub layout: [[MetricType; 3]; 2],
    pub use_bars: bool,
    pub temp_path: String,
}

#[derive(Debug, Clone)]
pub struct Nightlight {
    pub temp_max: i32,
    pub temp_min: i32,
    pub gamma_max: f64,
    pub gamma_min: f64,
    pub step: i32,
    pub curve: String,
}

#[derive(Debug, Clone)]
pub struct Brightness {
    pub levels: Vec<f32>,
    pub transition_ms: i32,
}

#[derive(Debug, Clone)]
pub struct Launcher {
    pub apps: Vec<LauncherApp>,
    pub grid_apps: Vec<LauncherGridApp>,
    pub grid_filter_mode: String,
    pub grid_filter: String,
}

#[derive(Debug, Clone)]
pub struct ChromeOs {
    pub accent_color: String,
    pub screenshot_app: String,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub position: BarPosition,
    pub mode: BarMode,
    pub margin: i32,
    pub height: i32,
    pub border_radius: i32,
    pub padding_h: i32,
    pub padding_v: i32,
    pub spacing: i32,
    pub colors: Colors,
    pub font: Font,
    pub workspaces: Workspaces,
    pub left: Section,
    pub center: Section,
    pub right: Section,
    pub clock: Clock,
    pub media: Media,
    pub volume: Volume,
    pub metrics: Metrics,
    pub nightlight: Nightlight,
    pub brightness: Brightness,
    pub launcher: Launcher,
    pub chromeos: ChromeOs,
}

/// Mimic C's `atoi`: leading whitespace, optional sign, then digits.
pub fn c_atoi(s: &str) -> i32 {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t' || b[i] == b'\n' || b[i] == b'\r' || b[i] == 0x0b || b[i] == 0x0c) {
        i += 1;
    }
    let mut sign = 1i64;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        if b[i] == b'-' {
            sign = -1;
        }
        i += 1;
    }
    let mut val = 0i64;
    while i < b.len() && b[i].is_ascii_digit() {
        val = val.saturating_mul(10).saturating_add((b[i] - b'0') as i64);
        i += 1;
    }
    (sign * val) as i32
}

/// Mimic C's `atof` for the simple decimal values used in the config.
pub fn c_atof(s: &str) -> f64 {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t' || b[i] == b'\n' || b[i] == b'\r') {
        i += 1;
    }
    let start = i;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let e = i;
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let digits = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if digits == i {
            i = e;
        }
    }
    s[start..i].parse::<f64>().unwrap_or(0.0)
}

/// Mimic C `strlcpy` truncation to a byte length.
pub fn truncate_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn trim(s: &str) -> &str {
    s.trim_end_matches([' ', '\t', '\n', '\r'])
        .trim_start_matches([' ', '\t'])
}

fn parse_metric_type(s: &str) -> MetricType {
    match s {
        "ram" => MetricType::Ram,
        "cpu" => MetricType::Cpu,
        "gpu" => MetricType::Gpu,
        "disk" => MetricType::Disk,
        "temp" => MetricType::Temp,
        "gputemp" => MetricType::GpuTemp,
        _ => MetricType::None,
    }
}

pub fn config_path() -> PathBuf {
    let home = env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".config").join("ebar").join("ebar.conf")
}

pub fn config_save_default(path: &PathBuf) {
    let mut out = String::new();
    out.push_str("[bar]\n");
    out.push_str("position        = bottom          # top | bottom\n");
    out.push_str("mode            = normal          # normal | floating | island | chromeos\n");
    out.push_str("margin          = 8               # outer gap in px (used when floating)\n");
    out.push_str("height          = 36              # bar height in px\n");
    out.push_str("border_radius   = 12              # corner radius px (floating / island)\n");
    out.push_str("padding_h       = 12              # horizontal inner padding px\n");
    out.push_str("padding_v       = 5               # vertical inner padding px\n");
    out.push_str("spacing         = 12              # spacing between widgets px\n\n");
    out.push_str("[colors]\n");
    out.push_str("# Use any valid CSS colour: #RRGGBB, rgba(r,g,b,a), etc.\n");
    out.push_str("background      = rgba(0,0,0,0.2)\n");
    out.push_str("accent          = #D35D6E\n");
    out.push_str("foreground      = #ffffff\n");
    out.push_str("dim_foreground  = rgba(255,255,255,0.6)\n");
    out.push_str("border          = rgba(255,255,255,0.2) # pill / container border colour\n");
    out.push_str("ring_color      = rgba(255,255,255,0.9) # colour of circular progress rings\n\n");
    out.push_str("[font]\n");
    out.push_str("family          = JetBrainsMonoNerdFont\n");
    out.push_str("size            = 13\n\n");
    out.push_str("[workspaces]\n");
    out.push_str("count           = 10\n");
    out.push_str(&format!("icon_empty      = {ICON_WS_EMPTY}\n"));
    out.push_str(&format!("icon_occupied   = {ICON_WS_OCCUPIED}\n"));
    out.push_str("show_empty      = true\n\n");
    out.push_str("[left]\n");
    out.push_str("# Options: workspaces, clock, media, volume, metrics, nightlight\n");
    out.push_str("widgets         = workspaces\n\n");
    out.push_str("[center]\n");
    out.push_str("widgets         =\n\n");
    out.push_str("[right]\n");
    out.push_str("widgets         = metrics, volume, clock\n\n");
    out.push_str("[clock]\n");
    out.push_str("time_format     = %H:%M\n");
    out.push_str("date_format     = %d/%m/%Y\n\n");
    out.push_str("[media]\n");
    out.push_str("show_title      = true\n");
    out.push_str("show_artist     = true\n");
    out.push_str("background      = true\n");
    out.push_str("max_title_width = 400\n\n");
    out.push_str("[volume]\n");
    out.push_str("app             = pavucontrol\n");
    out.push_str("show_percent    = false\n\n");
    out.push_str("[metrics]\n");
    out.push_str("# Rows separated by ; columns by spaces. Options: ram cpu gpu disk temp gputemp\n");
    out.push_str("layout          = ram cpu ; disk temp\n");
    out.push_str("use_bars        = true\n");
    out.push_str(&format!("temp_path       = {DEFAULT_TEMP_PATH}\n\n"));
    out.push_str("[nightlight]\n");
    out.push_str("# Requires hyprsunset running (exec-once = hyprsunset in hyprland.conf)\n");
    out.push_str("temp_max        = 6500   # white-point temperature (K)\n");
    out.push_str("temp_min        = 5400   # warm night temperature (K)\n");
    out.push_str("gamma_max       = 100    # full brightness gamma\n");
    out.push_str("gamma_min       = 75     # reduced gamma at max level\n");
    out.push_str("step            = 5      # level change per scroll tick (0-100 range)\n");
    out.push_str("curve           = ease   # ease | linear\n\n");
    out.push_str("[launcher]\n");
    out.push_str("# Format for pinned apps: app = action:icon_path\n");
    out.push_str("# Icon path can be absolute or relative to ~/.config/ebar/\n");
    out.push_str("app             = firefox:firefox.svg\n");
    out.push_str("#\n");
    out.push_str("# Grid filter: controls which apps appear in the launcher popup\n");
    out.push_str("# Mode: only = whitelist, except = blacklist, (empty) = show all\n");
    out.push_str("grid_filter_mode = only\n");
    out.push_str("grid_filter     = chromium, nemo, kitty\n");
    out.push_str("#\n");
    out.push_str("# Custom icons for launcher grid apps: grid_app = desktop_id:name:icon_path\n");
    out.push_str("# desktop_id is the .desktop file ID (e.g. org.chromium.Chromium.desktop)\n");
    out.push_str("# name overrides the displayed app name (optional, can be just desktop_id:icon_path)\n");
    out.push_str("grid_app        = chromium:chrome:chrome.svg\n");
    out.push_str("grid_app        = nemo:files:files.svg\n");
    out.push_str("grid_app        = kitty:terminal:terminal.svg\n\n");
    out.push_str("[chromeos]\n");
    out.push_str("accent_color    = #0179d4\n");
    out.push_str("screenshot_app  = ~/coding/c/escreen/launch.sh\n\n");

    if let Some(parent) = path.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            eprintln!("config: cannot create directory {}: {e}", parent.display());
            return;
        }
    }
    match fs::File::create(path) {
        Ok(mut f) => {
            if let Err(e) = f.write_all(out.as_bytes()) {
                eprintln!("config: cannot write {}: {e}", path.display());
            }
        }
        Err(e) => eprintln!("config: cannot create {}: {e}", path.display()),
    }
}

fn default_config() -> Config {
    let mut cfg = Config {
        position: BarPosition::Bottom,
        mode: BarMode::Normal,
        margin: 8,
        height: 36,
        border_radius: 12,
        padding_h: 12,
        padding_v: 5,
        spacing: 12,
        colors: Colors {
            background: "rgba(0,0,0,0.2)".into(),
            accent: "#0179d4".into(),
            foreground: "#ffffff".into(),
            dim_foreground: "rgba(255,255,255,0.6)".into(),
            border: "rgba(255,255,255,0.2)".into(),
            ring_color: "rgba(255,255,255,0.9)".into(),
        },
        font: Font {
            family: "JetBrainsMonoNerdFont".into(),
            size: 13,
        },
        workspaces: Workspaces {
            count: 10,
            icon_empty: String::new(),
            icon_occupied: String::new(),
            show_empty: true,
        },
        left: Section {
            widgets: "workspaces".into(),
        },
        center: Section {
            widgets: "media".into(),
        },
        right: Section {
            widgets: "metrics, volume, clock".into(),
        },
        clock: Clock {
            time_format: "%H:%M".into(),
            date_format: "%d/%m/%Y".into(),
        },
        media: Media {
            show_title: true,
            show_artist: true,
            max_title_width: 400,
            background: true,
        },
        volume: Volume {
            app: "pavucontrol".into(),
            show_percent: false,
        },
        metrics: Metrics {
            layout: [
                [MetricType::Ram, MetricType::Cpu, MetricType::None],
                [MetricType::Disk, MetricType::Temp, MetricType::None],
            ],
            use_bars: true,
            temp_path: DEFAULT_TEMP_PATH.into(),
        },
        nightlight: Nightlight {
            temp_max: 6500,
            temp_min: 5400,
            gamma_max: 100.0,
            gamma_min: 75.0,
            step: 5,
            curve: "ease".into(),
        },
        brightness: Brightness {
            levels: vec![100.0, 82.0, 68.0, 54.0, 42.0, 31.0, 21.0, 12.0, 4.0, 1.0, 0.0],
            transition_ms: 200,
        },
        launcher: Launcher {
            apps: Vec::new(),
            grid_apps: Vec::new(),
            grid_filter_mode: "only".into(),
            grid_filter: "chromium, nemo, kitty".into(),
        },
        chromeos: ChromeOs {
            accent_color: "#0179d4".into(),
            screenshot_app: "~/coding/c/escreen/launch.sh".into(),
        },
    };
    // Keep the compiler honest if new fields are added.
    cfg.launcher.apps.clear();
    cfg
}

pub fn config_load() -> Config {
    let mut cfg = default_config();

    let path = config_path();
    if !path.exists() {
        config_save_default(&path);
    }

    let data = match fs::read_to_string(&path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("config: cannot read {}: {e}", path.display());
            return cfg;
        }
    };

    let mut section = String::new();
    let home = env::var("HOME").unwrap_or_default();

    for raw_line in data.lines() {
        let line = trim(raw_line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            if let Some(end) = line.find(']') {
                section = line[1..end].to_string();
                continue;
            }
        }

        let Some(eq) = line.find('=') else {
            continue;
        };
        let key = trim(&line[..eq]);
        let mut val = trim(&line[eq + 1..]);

        // Strip inline comments only when preceded by whitespace, preserving
        // bare colour values such as #D35D6E.
        if let Some(pos) = val.find(" #") {
            val = &val[..pos];
        } else if let Some(pos) = val.find("\t#") {
            val = &val[..pos];
        }
        let val = trim(val);

        match section.as_str() {
            "bar" => match key {
                "position" => cfg.position = if val == "top" { BarPosition::Top } else { BarPosition::Bottom },
                "mode" => {
                    cfg.mode = match val {
                        "floating" => BarMode::Floating,
                        "island" => BarMode::Island,
                        "chromeos" => BarMode::ChromeOs,
                        _ => BarMode::Normal,
                    }
                }
                "margin" => cfg.margin = c_atoi(val),
                "height" => cfg.height = c_atoi(val),
                "border_radius" => cfg.border_radius = c_atoi(val),
                "padding_h" => cfg.padding_h = c_atoi(val),
                "padding_v" => cfg.padding_v = c_atoi(val),
                "spacing" => cfg.spacing = c_atoi(val),
                _ => {}
            },
            "colors" => match key {
                "background" => cfg.colors.background = truncate_bytes(val, 31),
                "accent" => cfg.colors.accent = truncate_bytes(val, 31),
                "foreground" => cfg.colors.foreground = truncate_bytes(val, 31),
                "dim_foreground" => cfg.colors.dim_foreground = truncate_bytes(val, 31),
                "border" => cfg.colors.border = truncate_bytes(val, 31),
                "ring_color" => cfg.colors.ring_color = truncate_bytes(val, 31),
                _ => {}
            },
            "font" => match key {
                "family" => cfg.font.family = truncate_bytes(val, 63),
                "size" => cfg.font.size = c_atoi(val),
                _ => {}
            },
            "workspaces" => match key {
                "count" => {
                    cfg.workspaces.count = c_atoi(val);
                    if cfg.workspaces.count > 10 {
                        cfg.workspaces.count = 10;
                    }
                }
                "icon_empty" => cfg.workspaces.icon_empty = truncate_bytes(val, 15),
                "icon_occupied" => cfg.workspaces.icon_occupied = truncate_bytes(val, 15),
                "show_empty" => cfg.workspaces.show_empty = val == "true",
                _ => {}
            },
            "left" => {
                if key == "widgets" {
                    cfg.left.widgets = truncate_bytes(val, 127);
                }
            }
            "center" => {
                if key == "widgets" {
                    cfg.center.widgets = truncate_bytes(val, 127);
                }
            }
            "right" => {
                if key == "widgets" {
                    cfg.right.widgets = truncate_bytes(val, 127);
                }
            }
            "clock" => match key {
                "time_format" => cfg.clock.time_format = truncate_bytes(val, 31),
                "date_format" => cfg.clock.date_format = truncate_bytes(val, 31),
                _ => {}
            },
            "media" => match key {
                "show_title" => cfg.media.show_title = val == "true",
                "show_artist" => cfg.media.show_artist = val == "true",
                "background" => cfg.media.background = val == "true",
                "max_title_width" => cfg.media.max_title_width = c_atoi(val),
                _ => {}
            },
            "volume" => match key {
                "app" => cfg.volume.app = truncate_bytes(val, 63),
                "show_percent" => cfg.volume.show_percent = val == "true",
                _ => {}
            },
            "metrics" => match key {
                "layout" => {
                    let mut rows = val.split(';').filter(|r| !r.trim().is_empty());
                    if let Some(row1) = rows.next() {
                        for (i, m) in row1.split_whitespace().take(3).enumerate() {
                            cfg.metrics.layout[0][i] = parse_metric_type(m);
                        }
                        for slot in cfg.metrics.layout[0].iter_mut().skip(row1.split_whitespace().count().min(3)) {
                            *slot = MetricType::None;
                        }
                    }
                    if let Some(row2) = rows.next() {
                        for (i, m) in row2.split_whitespace().take(3).enumerate() {
                            cfg.metrics.layout[1][i] = parse_metric_type(m);
                        }
                        for slot in cfg.metrics.layout[1].iter_mut().skip(row2.split_whitespace().count().min(3)) {
                            *slot = MetricType::None;
                        }
                    }
                }
                "use_bars" => cfg.metrics.use_bars = val == "true",
                "temp_path" => cfg.metrics.temp_path = truncate_bytes(val, 255),
                _ => {}
            },
            "nightlight" => match key {
                "temp_max" => cfg.nightlight.temp_max = c_atoi(val),
                "temp_min" => cfg.nightlight.temp_min = c_atoi(val),
                "gamma_max" => cfg.nightlight.gamma_max = c_atof(val),
                "gamma_min" => cfg.nightlight.gamma_min = c_atof(val),
                "step" => cfg.nightlight.step = c_atoi(val),
                "curve" => cfg.nightlight.curve = truncate_bytes(val, 15),
                _ => {}
            },
            "brightness" => match key {
                "levels" => {
                    cfg.brightness.levels.clear();
                    for tok in val.split_whitespace() {
                        if cfg.brightness.levels.len() >= 16 {
                            break;
                        }
                        cfg.brightness.levels.push(c_atof(tok) as f32);
                    }
                }
                "transition_ms" => cfg.brightness.transition_ms = c_atoi(val),
                _ => {}
            },
            "launcher" => match key {
                "grid_filter_mode" => cfg.launcher.grid_filter_mode = truncate_bytes(val, 7),
                "grid_filter" => cfg.launcher.grid_filter = truncate_bytes(val, 1023),
                "grid_app" if cfg.launcher.grid_apps.len() < crate::model::MAX_LAUNCHER_GRID_APPS => {
                    let first = val.find(':');
                    let second = first.and_then(|i| val[i + 1..].find(':').map(|j| i + 1 + j));
                    if let (Some(first), Some(second)) = (first, second) {
                        let desktop_id = &val[..first];
                        let name = &val[first + 1..second];
                        let icon = &val[second + 1..];
                        let icon_path = if icon.starts_with('/') {
                            icon.to_string()
                        } else {
                            format!("{home}/.config/ebar/{icon}")
                        };
                        cfg.launcher.grid_apps.push(LauncherGridApp {
                            desktop_id: truncate_bytes(desktop_id, 127),
                            name: truncate_bytes(name, 63),
                            icon_path: truncate_bytes(&icon_path, 255),
                        });
                    } else if let Some(first) = first {
                        let desktop_id = &val[..first];
                        let icon = &val[first + 1..];
                        let icon_path = if icon.starts_with('/') {
                            icon.to_string()
                        } else {
                            format!("{home}/.config/ebar/{icon}")
                        };
                        cfg.launcher.grid_apps.push(LauncherGridApp {
                            desktop_id: truncate_bytes(desktop_id, 127),
                            name: String::new(),
                            icon_path: truncate_bytes(&icon_path, 255),
                        });
                    }
                }
                "app" if cfg.launcher.apps.len() < crate::model::MAX_LAUNCHER_APPS => {
                    if let Some(first) = val.find(':') {
                        let action = &val[..first];
                        let icon = &val[first + 1..];
                        let icon_path = if icon.starts_with('/') {
                            icon.to_string()
                        } else {
                            format!("{home}/.config/ebar/{icon}")
                        };
                        cfg.launcher.apps.push(LauncherApp {
                            action: truncate_bytes(action, 127),
                            icon_path: truncate_bytes(&icon_path, 255),
                        });
                    }
                }
                _ => {}
            },
            "chromeos" => match key {
                "accent_color" => cfg.chromeos.accent_color = truncate_bytes(val, 31),
                "screenshot_app" => cfg.chromeos.screenshot_app = truncate_bytes(val, 255),
                _ => {}
            },
            _ => {}
        }
    }

    cfg
}
