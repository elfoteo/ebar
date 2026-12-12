//! Hyprland IPC + custom extra-event socket. Port of `src/ipc.c`.

use crate::config::c_atoi;
use crate::model::{UpdateMsg, MAX_WORKSPACES};
use crate::state::Shared;
use crate::util::{get_current_brightness, json_str};
use std::env;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// Send a request to Hyprland's socket1 and return the response, if any.
pub fn hyprctl_request(cmd: &str) -> Option<String> {
    let runtime = env::var("XDG_RUNTIME_DIR").ok()?;
    let his = env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let path = format!("{runtime}/hypr/{his}/.socket.sock");

    let mut stream = match UnixStream::connect(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("hyprctl: cannot connect to socket1: {e}");
            return None;
        }
    };
    if let Err(e) = stream.write_all(cmd.as_bytes()) {
        eprintln!("hyprctl: write failed: {e}");
        return None;
    }
    let mut buf = Vec::new();
    if let Err(e) = stream.read_to_end(&mut buf) {
        eprintln!("hyprctl: read failed: {e}");
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Send a message to the extra-events socket (used by CLI commands).
pub fn send_to_ebar(msg: &str) {
    match UnixStream::connect(crate::model::EXTRA_EVENTS_SOCK_PATH) {
        Ok(mut stream) => {
            if let Err(e) = stream.write_all(msg.as_bytes()) {
                eprintln!("extra-events: write failed: {e}");
            }
        }
        Err(e) => eprintln!("extra-events: cannot connect to {}: {e}", crate::model::EXTRA_EVENTS_SOCK_PATH),
    }
}

fn json_find(obj: &str, key: &str, end: Option<usize>) -> Option<usize> {
    let limit = end.unwrap_or(obj.len());
    obj.get(..limit)?.find(key)
}

fn get_json_int_from(obj: &str, key: &str, end: Option<usize>) -> i32 {
    let Some(p) = json_find(obj, key, end) else {
        return -1;
    };
    let rest = &obj[p + key.len()..];
    let rest = rest.trim_start_matches([' ', ':', '\t', '{', '"']);
    c_atoi(rest)
}

fn get_json_bool_from(obj: &str, key: &str, end: Option<usize>) -> i32 {
    let Some(p) = json_find(obj, key, end) else {
        return -1;
    };
    let rest = obj[p + key.len()..].trim_start_matches([' ', ':', '\t', '{', '"']);
    if rest.starts_with("true") {
        1
    } else if rest.starts_with("false") {
        0
    } else {
        -1
    }
}

fn json_next_object(s: &str) -> Option<(usize, usize)> {
    let obj = s.find('{')?;
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape = false;
    for (i, &c) in bytes.iter().enumerate().skip(obj) {
        if in_string {
            if escape {
                escape = false;
            } else if c == b'\\' {
                escape = true;
            } else if c == b'"' {
                in_string = false;
            }
            continue;
        }
        match c {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((obj, i + 1));
                }
            }
            _ => {}
        }
    }
    None
}

pub fn check_fullscreen_on_monitor_with_data(x: i32, y: i32, monitors: Option<&str>, clients: Option<&str>) -> bool {
    let (Some(monitors), Some(clients)) = (monitors, clients) else {
        return false;
    };

    let mut active_ws = -1;
    let mut search = 0usize;
    while let Some(rel) = monitors[search..].find("\"name\":") {
        let p = search + rel;
        let next = monitors[p + 7..].find("\"name\":").map(|n| p + 7 + n);
        let mx = get_json_int_from(&monitors[p..], "\"x\"", next);
        let my = get_json_int_from(&monitors[p..], "\"y\"", next);
        if mx == x && my == y {
            if let Some(aw_rel) = monitors[p..].find("\"activeWorkspace\"") {
                let aw = p + aw_rel;
                if next.is_none() || aw < next.unwrap() {
                    active_ws = get_json_int_from(&monitors[aw..], "\"id\"", next);
                }
            }
            break;
        }
        search = p + 7;
    }
    if active_ws == -1 {
        return false;
    }

    let mut has_fs = false;
    let mut tiled_count = 0;
    let mut pos = 0usize;
    while let Some((start, end)) = json_next_object(&clients[pos..]) {
        let (start, end) = (pos + start, pos + end);
        let obj = &clients[start..end];
        if let Some(ws_pos) = obj.find("\"workspace\"") {
            let ws_id = get_json_int_from(&obj[ws_pos..], "\"id\"", None);
            if ws_id == active_ws {
                let fs = get_json_int_from(obj, "\"fullscreen\"", None);
                let fl = get_json_bool_from(obj, "\"floating\"", None);
                if fs > 0 {
                    has_fs = true;
                }
                if fl != 1 {
                    tiled_count += 1;
                }
            }
        }
        pos = end;
    }

    has_fs || tiled_count == 1
}

pub fn check_fullscreen_on_monitor(x: i32, y: i32) -> bool {
    let monitors = hyprctl_request("j/monitors");
    let clients = hyprctl_request("j/clients");
    check_fullscreen_on_monitor_with_data(x, y, monitors.as_deref(), clients.as_deref())
}

pub fn fetch_layout_into(shared: &Shared) {
    let Some(opt) = hyprctl_request("j/getoption input:kb_layout") else {
        return;
    };
    let Some(layouts_str) = json_str(&opt, "\"str\":", 256) else {
        return;
    };
    if layouts_str.is_empty() {
        return;
    }

    let Some(devs) = hyprctl_request("j/devices") else {
        return;
    };

    let mut active_keymap = String::new();
    let mut search = 0usize;
    while let Some(rel) = devs[search..].find("\"main\":") {
        let p = search + rel;
        let value = devs[p + 7..].trim_start_matches(' ');
        if value.starts_with("true") {
            // Scan backwards to the enclosing object.
            let obj_start = devs[..p].rfind('{').unwrap_or(0);
            if let Some(k) = json_str(&devs[obj_start..], "\"active_keymap\":", 128) {
                active_keymap = k;
            }
            break;
        }
        search = p + 1;
    }
    if active_keymap.is_empty() {
        active_keymap = "English (US)".to_string();
    }

    let idx = if active_keymap.contains("Spanish") {
        1
    } else if active_keymap.contains("French") {
        2
    } else if active_keymap.contains("German") {
        3
    } else if active_keymap.contains("Italian") {
        4
    } else if active_keymap.contains("Portuguese") {
        5
    } else {
        0
    };

    let parts: Vec<&str> = layouts_str.split(',').collect();
    let token = parts.get(idx).copied().or_else(|| parts.first().copied()).unwrap_or("");
    let out = token.trim_start_matches(' ').to_uppercase();
    shared.sys().kb_layout = out;
}

pub fn sync_initial_state(shared: &Arc<Shared>) {
    if let Some(monitors_json) = hyprctl_request("j/monitors") {
        if let Some(active) = monitors_json.find("\"activeWorkspace\":") {
            if let Some(id_rel) = monitors_json[active..].find("\"id\":") {
                let id_pos = active + id_rel + 5;
                shared.set_active_workspace(c_atoi(&monitors_json[id_pos..]));
            }
        }
    }

    if let Some(clients_json) = hyprctl_request("j/clients") {
        let mut p = 0usize;
        while let Some(brace) = clients_json[p..].find('{') {
            let obj_start = p + brace;
            let next = clients_json[obj_start + 1..].find('{').map(|n| obj_start + 1 + n);
            let addr_p = clients_json[obj_start..].find("\"address\":").map(|n| obj_start + n);
            let ws_p = clients_json[obj_start..].find("\"workspace\":").map(|n| obj_start + n);
            if let (Some(addr_p), Some(ws_p)) = (addr_p, ws_p) {
                let in_range = next.is_none() || (addr_p < next.unwrap() && ws_p < next.unwrap());
                if in_range {
                    // Extract the quoted address.
                    let after_addr = &clients_json[addr_p + 10..];
                    if let Some(q1) = after_addr.find('"') {
                        let rest = &after_addr[q1 + 1..];
                        if let Some(q2) = rest.find('"') {
                            let raw = &rest[..q2];
                            let addr = raw.strip_prefix("0x").unwrap_or(raw).to_string();
                            if let Some(id_rel) = clients_json[ws_p..].find("\"id\":") {
                                if next.map(|n| ws_p + id_rel < n).unwrap_or(true) {
                                    let id = c_atoi(&clients_json[ws_p + id_rel + 5..]);
                                    if (1..=MAX_WORKSPACES as i32).contains(&id) {
                                        shared.ws_win_count.lock().unwrap()[id as usize] += 1;
                                        shared.window_map.lock().unwrap().insert(addr, id);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            match next {
                Some(n) => p = n,
                None => break,
            }
        }
    }

    fetch_layout_into(shared);

    // The app list is fetched by main immediately after GTK initialization,
    // matching where the C code calls g_app_info_get_all().

    let b = get_current_brightness();
    shared.sys().brightness = b;
    shared.sys().brightness_initialized = true;
}

fn close_menus(shared: &Shared) {
    shared.request(UpdateMsg::CloseMenus);
}

pub fn handle_ipc_line(shared: &Arc<Shared>, line: &str) {
    if line.contains("togglefloating") {
        shared.request(UpdateMsg::Widgets);
        shared.request(UpdateMsg::Fullscreen);
        return;
    }
    if let Some(rest) = line.strip_prefix("workspace>>") {
        shared.set_active_workspace(c_atoi(rest));
        shared.request(UpdateMsg::Workspace);
        close_menus(shared);
    } else if let Some(rest) = line.strip_prefix("activewindowv2>>") {
        let addr = rest.split(',').next().unwrap_or(rest);
        let ws = shared.window_map.lock().unwrap().get(addr).copied();
        if let Some(ws) = ws {
            shared.set_active_workspace(ws);
        }
        shared.request(UpdateMsg::Workspace);
        close_menus(shared);
    } else if let Some(rest) = line.strip_prefix("openwindow>>") {
        let Some(comma) = rest.find(',') else { return };
        let addr = rest[..comma].to_string();
        let ws_id = c_atoi(&rest[comma + 1..]);
        {
            let mut map = shared.window_map.lock().unwrap();
            map.insert(addr, ws_id);
        }
        if (1..=MAX_WORKSPACES as i32).contains(&ws_id) {
            shared.ws_win_count.lock().unwrap()[ws_id as usize] += 1;
        }
        shared.request(UpdateMsg::Workspace);
        close_menus(shared);
    } else if let Some(rest) = line.strip_prefix("closewindow>>") {
        let addr = rest;
        let removed = shared.window_map.lock().unwrap().remove(addr);
        if let Some(ws_id) = removed {
            if (1..=MAX_WORKSPACES as i32).contains(&ws_id) {
                shared.ws_win_count.lock().unwrap()[ws_id as usize] -= 1;
            }
        }
        shared.request(UpdateMsg::Workspace);
        close_menus(shared);
    } else if let Some(rest) = line.strip_prefix("movewindow>>") {
        let Some(comma) = rest.find(',') else { return };
        let addr = rest[..comma].to_string();
        let new_ws = c_atoi(&rest[comma + 1..]);
        {
            let mut map = shared.window_map.lock().unwrap();
            if let Some(&old_ws) = map.get(&addr) {
                if (1..=MAX_WORKSPACES as i32).contains(&old_ws) {
                    shared.ws_win_count.lock().unwrap()[old_ws as usize] -= 1;
                }
            }
            map.insert(addr, new_ws);
        }
        if (1..=MAX_WORKSPACES as i32).contains(&new_ws) {
            shared.ws_win_count.lock().unwrap()[new_ws as usize] += 1;
        }
        shared.request(UpdateMsg::Workspace);
        close_menus(shared);
    } else if line.starts_with("activelayout>>") {
        shared.request(UpdateMsg::Layout);
    } else if let Some(rest) = line.strip_prefix("fullscreen>>") {
        let fs = c_atoi(rest) != 0;
        shared.set_has_fullscreen(fs);
        shared.request(UpdateMsg::Fullscreen);
        close_menus(shared);
    } else if let Some(rest) = line.strip_prefix("brightness>>") {
        let val = crate::config::c_atof(rest) as f32;
        let mut sys = shared.sys();
        let changed = !sys.brightness_initialized || sys.brightness != val;
        let old_initialized = sys.brightness_initialized;
        sys.brightness = val;
        sys.brightness_initialized = true;
        drop(sys);
        if changed && old_initialized {
            shared.request(UpdateMsg::BrightnessPopup);
        }
        shared.request(UpdateMsg::Widgets);
    }
}

pub fn ipc_thread_func(shared: Arc<Shared>) {
    let (Ok(runtime), Ok(his)) = (env::var("XDG_RUNTIME_DIR"), env::var("HYPRLAND_INSTANCE_SIGNATURE")) else {
        eprintln!("ipc: XDG_RUNTIME_DIR or HYPRLAND_INSTANCE_SIGNATURE is not set; Hyprland events disabled");
        return;
    };
    let sock_path = format!("{runtime}/hypr/{his}/.socket2.sock");

    while !shared.shutdown.load(std::sync::atomic::Ordering::SeqCst) {
        let mut stream = match UnixStream::connect(&sock_path) {
            Ok(s) => s,
            Err(_) => {
                thread::sleep(Duration::from_micros(crate::model::IPC_RECONNECT_DELAY_US));
                continue;
            }
        };

        let mut buffer = [0u8; 8192];
        loop {
            match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = String::from_utf8_lossy(&buffer[..n]);
                    for line in chunk.split('\n') {
                        if !line.is_empty() {
                            handle_ipc_line(&shared, line);
                        }
                    }
                }
                Err(_) => break,
            }
        }
        thread::sleep(Duration::from_micros(crate::model::IPC_RECONNECT_DELAY_US));
    }
}
