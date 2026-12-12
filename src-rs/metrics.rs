//! System metrics and UPower battery polling. Port of `src/metrics.c`.

use crate::bluetooth::fetch_bluetooth;
use crate::config::c_atoi;
use crate::model::{UpdateMsg, DEFAULT_TEMP_PATH};
use crate::state::Shared;
use gtk::glib;
use std::fs;
use std::io::Read;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

fn layout_has_gpu(shared: &Shared) -> bool {
    shared
        .config
        .metrics
        .layout
        .iter()
        .flatten()
        .any(|t| matches!(t, crate::model::MetricType::Gpu | crate::model::MetricType::GpuTemp))
}

fn read_int_file(path: &str) -> Option<i32> {
    fs::read_to_string(path).ok()?.trim().parse::<i32>().ok()
}

fn read_meminfo() -> (i64, i64) {
    let mut total = 0i64;
    let mut avail = 0i64;
    if let Ok(data) = fs::read_to_string("/proc/meminfo") {
        for line in data.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                total = c_atoi(rest) as i64;
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                avail = c_atoi(rest) as i64;
            }
        }
    }
    (total, avail)
}

fn read_cpu(prev_total: &mut i64, prev_idle: &mut i64) -> f64 {
    let Ok(data) = fs::read_to_string("/proc/stat") else {
        return 0.0;
    };
    let Some(line) = data.lines().next() else {
        return 0.0;
    };
    let mut it = line.split_whitespace();
    if it.next() != Some("cpu") {
        return 0.0;
    }
    let nums: Vec<i64> = it.take(10).filter_map(|s| s.parse::<i64>().ok()).collect();
    if nums.len() < 8 {
        return 0.0;
    }
    let idle = nums[3];
    let iowait = nums.get(4).copied().unwrap_or(0);
    let irq = nums.get(5).copied().unwrap_or(0);
    let softirq = nums.get(6).copied().unwrap_or(0);
    let steal = nums.get(7).copied().unwrap_or(0);
    let user = nums[0];
    let nice = nums[1];
    let system = nums[2];

    let current_idle = idle + iowait;
    let current_total = user + nice + system + idle + iowait + irq + softirq + steal;

    let mut val = 0.0;
    if *prev_total > 0 {
        let total_diff = current_total - *prev_total;
        let idle_diff = current_idle - *prev_idle;
        if total_diff > 0 {
            val = 100.0 * (total_diff - idle_diff) as f64 / total_diff as f64;
        }
    }
    *prev_total = current_total;
    *prev_idle = current_idle;
    val
}

fn read_disk() -> f64 {
    match nix::sys::statvfs::statvfs("/") {
        Ok(st) => 100.0 * (1.0 - st.blocks_available() as f64 / st.blocks() as f64),
        Err(_) => 0.0,
    }
}

fn read_temp(temp_path: &str) -> f64 {
    if temp_path != "auto" {
        return read_int_file(temp_path).map(|t| t as f64 / 1000.0).unwrap_or(0.0);
    }

    let mut temp_val = read_int_file(DEFAULT_TEMP_PATH)
        .map(|t| t as f64 / 1000.0)
        .unwrap_or(0.0);
    if temp_val != 0.0 {
        return temp_val;
    }

    let mut sum = 0.0;
    let mut count = 0;
    if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
        for entry in entries.flatten() {
            let dir = entry.path();
            let Ok(files) = fs::read_dir(&dir) else { continue };
            for file in files.flatten() {
                let name = file.file_name();
                let name = name.to_string_lossy();
                if !(name.starts_with("temp") && name.ends_with("_label")) {
                    continue;
                }
                let Ok(label) = fs::read_to_string(file.path()) else { continue };
                if !(label.contains("Core") || label.contains("Package")) {
                    continue;
                }
                let mut input = file.path().into_os_string().to_string_lossy().into_owned();
                if let Some(pos) = input.find("_label") {
                    input.replace_range(pos..pos + 6, "_input");
                }
                if let Some(v) = read_int_file(&input) {
                    sum += v as f64;
                    count += 1;
                }
            }
        }
    }
    if count > 0 {
        temp_val = sum / (count as f64 * 1000.0);
    }
    if temp_val != 0.0 {
        return temp_val;
    }

    read_int_file("/sys/class/thermal/thermal_zone0/temp")
        .map(|t| t as f64 / 1000.0)
        .unwrap_or(0.0)
}

fn read_gpu(shared: &Shared) -> (f64, f64) {
    if !layout_has_gpu(shared) {
        return (0.0, 0.0);
    }
    let output = std::process::Command::new("sh")
        .arg("-c")
        .arg("nvidia-smi --query-gpu=utilization.gpu,temperature.gpu --format=csv,noheader,nounits 2>/dev/null")
        .output();
    let Ok(output) = output else {
        return (0.0, 0.0);
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let parts: Vec<&str> = text.trim().split(',').map(str::trim).collect();
    if parts.len() >= 2 {
        if let (Ok(u), Ok(t)) = (parts[0].parse::<f64>(), parts[1].parse::<f64>()) {
            return (u, t);
        }
    }
    (0.0, 0.0)
}

fn fetch_system_metrics(shared: &Shared, prev_total: &mut i64, prev_idle: &mut i64) -> bool {
    let (total, avail) = read_meminfo();
    let ram_val = if total > 0 {
        100.0 * (total - avail) as f64 / total as f64
    } else {
        0.0
    };
    let ram_total = total as f32 / 1000.0 / 1000.0;
    let ram_avail = avail as f32 / 1000.0 / 1000.0;
    let cpu_val = read_cpu(prev_total, prev_idle);
    let disk_val = read_disk();
    let temp_val = read_temp(&shared.config.metrics.temp_path);
    let (gpu_val, gpu_temp_val) = read_gpu(shared);

    let mut sys = shared.sys();
    let changed = sys.ram_val != ram_val
        || sys.cpu_val != cpu_val
        || sys.disk_val != disk_val
        || sys.temp_val != temp_val
        || sys.gpu_val != gpu_val
        || sys.gpu_temp_val != gpu_temp_val;
    sys.ram_val = ram_val;
    sys.cpu_val = cpu_val;
    sys.disk_val = disk_val;
    sys.temp_val = temp_val;
    sys.gpu_val = gpu_val;
    sys.gpu_temp_val = gpu_temp_val;
    sys.ram_total = ram_total;
    sys.ram_avail = ram_avail;
    changed
}

fn system_bus() -> Option<gio::DBusConnection> {
    match gio::bus_get_sync(gio::BusType::System, None::<&gio::Cancellable>) {
        Ok(c) => Some(c),
        Err(e) => {
            eprintln!("upower: cannot connect to system bus: {e}");
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn call_variant(
    conn: &gio::DBusConnection,
    dest: &str,
    path: &str,
    iface: &str,
    method: &str,
    params: Option<&glib::Variant>,
    reply_type: Option<&glib::VariantTy>,
    timeout_ms: i32,
) -> Option<glib::Variant> {
    conn.call_sync(
        Some(dest),
        path,
        iface,
        method,
        params,
        reply_type,
        gio::DBusCallFlags::NONE,
        timeout_ms,
        None::<&gio::Cancellable>,
    )
    .ok()
}

fn get_all_properties(
    conn: &gio::DBusConnection,
    path: &str,
    iface: &str,
) -> Option<std::collections::HashMap<String, glib::Variant>> {
    let reply_type = glib::VariantTy::new("(a{sv})").ok()?;
    let params = glib::Variant::from((iface,));
    let reply = call_variant(
        conn,
        "org.freedesktop.UPower",
        path,
        "org.freedesktop.DBus.Properties",
        "GetAll",
        Some(&params),
        Some(reply_type),
        2_000,
    )?;
    let (props,): (std::collections::HashMap<String, glib::Variant>,) = reply.get()?;
    Some(props)
}

fn fetch_battery(shared: &Shared) {
    let mut percent = -1i32;
    let mut charging = false;
    let mut time_rem = String::new();

    if let Some(conn) = system_bus() {
        let reply_type = glib::VariantTy::new("(ao)").ok();
        if let Some(reply) = call_variant(
            &conn,
            "org.freedesktop.UPower",
            "/org/freedesktop/UPower",
            "org.freedesktop.UPower",
            "EnumerateDevices",
            None,
            reply_type,
            2_000,
        ) {
            if let Some((devices,)) = reply.get::<(Vec<String>,)>() {
                for path in devices {
                    let Some(props) = get_all_properties(&conn, &path, "org.freedesktop.UPower.Device") else {
                        continue;
                    };
                    let kind = props.get("Kind").and_then(|v| v.get::<u32>()).unwrap_or(0);
                    if kind != 2 {
                        continue;
                    }
                    let percentage = props.get("Percentage").and_then(|v| v.get::<f64>()).unwrap_or(0.0);
                    let state = props.get("State").and_then(|v| v.get::<u32>()).unwrap_or(0);
                    let t_empty = props.get("TimeToEmpty").and_then(|v| v.get::<i64>()).unwrap_or(0);
                    let t_full = props.get("TimeToFull").and_then(|v| v.get::<i64>()).unwrap_or(0);

                    percent = percentage as i32;
                    match state {
                        1 => {
                            charging = true;
                            let h = t_full / 3600;
                            let m = (t_full % 3600) / 60;
                            if h > 0 || m > 0 {
                                time_rem = format!("Time to full: {h}:{m:02}");
                            } else {
                                time_rem = "Charging".to_string();
                            }
                        }
                        2 => {
                            let h = t_empty / 3600;
                            let m = (t_empty % 3600) / 60;
                            if h > 0 || m > 0 {
                                time_rem = format!("Remaining: {h}:{m:02}");
                            }
                        }
                        4 => {
                            charging = true;
                            time_rem = "Charged".to_string();
                        }
                        _ => {}
                    }
                    break;
                }
            }
        }
    }

    let mut sys = shared.sys();
    sys.bat_percent = percent;
    sys.bat_charging = charging;
    sys.bat_time_remaining = time_rem;
}

pub fn metrics_thread_func(shared: Arc<Shared>) {
    let mut count = 0i32;
    let mut prev_total = 0i64;
    let mut prev_idle = 0i64;
    while !shared.shutdown.load(Ordering::SeqCst) {
        let mut changed = fetch_system_metrics(&shared, &mut prev_total, &mut prev_idle);
        let _ = crate::wifi::fetch_wifi(&shared);
        if count % 5 == 0 {
            fetch_battery(&shared);
            fetch_bluetooth(&shared);
            changed = true;
        }
        if changed {
            shared.request(UpdateMsg::Widgets);
        }
        thread::sleep(Duration::from_secs(1));
        count += 1;
    }
}

// Silence unused-import warnings for APIs kept for parity.
#[allow(dead_code)]
fn _unused(_: &mut dyn Read) {}
