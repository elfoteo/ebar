//! NetworkManager access over D-Bus. Port of `src/wifi.c`, replacing libnm with
//! the equivalent NetworkManager D-Bus API.

use crate::model::{AsyncOutcome, UpdateMsg};
use crate::state::Shared;
use gtk::glib;
use std::collections::HashMap;
use std::sync::Arc;
use std::thread;

const NM_DEST: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const PROPS: &str = "org.freedesktop.DBus.Properties";

pub const NM_DEVICE_TYPE_WIFI: u32 = 2;
pub const NM_DEVICE_STATE_UNMANAGED: u32 = 10;
pub const NM_DEVICE_STATE_ACTIVATED: u32 = 100;
const NM_802_11_AP_FLAGS_PRIVACY: u32 = 0x1;
const NM_802_11_AP_SEC_KEY_MGMT_SAE: u32 = 0x400;

type Settings = HashMap<String, HashMap<String, glib::Variant>>;

#[derive(Debug, Clone)]
pub struct WifiNetwork {
    pub ssid: String,
    pub security: String,
    pub strength: i32,
    pub active: bool,
    pub secured: bool,
    pub hidden: bool,
}

fn nm_connection(shared: &Shared) -> Option<gio::DBusConnection> {
    if let Some(conn) = shared.nm.lock().unwrap().as_ref() {
        return Some(conn.clone());
    }
    match gio::bus_get_sync(gio::BusType::System, None::<&gio::Cancellable>) {
        Ok(conn) => {
            *shared.nm.lock().unwrap() = Some(conn.clone());
            Some(conn)
        }
        Err(e) => {
            eprintln!("NetworkManager: cannot get system bus: {e}");
            None
        }
    }
}

fn call(
    conn: &gio::DBusConnection,
    path: &str,
    iface: &str,
    method: &str,
    params: Option<&glib::Variant>,
    reply_type: Option<&glib::VariantTy>,
    timeout: i32,
) -> Option<glib::Variant> {
    conn.call_sync(
        Some(NM_DEST),
        path,
        iface,
        method,
        params,
        reply_type,
        gio::DBusCallFlags::NONE,
        timeout,
        None::<&gio::Cancellable>,
    )
    .ok()
}

fn call_nm(
    conn: &gio::DBusConnection,
    method: &str,
    params: Option<&glib::Variant>,
    reply_type: Option<&glib::VariantTy>,
) -> Option<glib::Variant> {
    call(conn, NM_PATH, NM_DEST, method, params, reply_type, 2_000)
}

fn get_property(
    conn: &gio::DBusConnection,
    path: &str,
    iface: &str,
    name: &str,
) -> Option<glib::Variant> {
    let reply_type = glib::VariantTy::new("(v)").ok()?;
    let params = glib::Variant::from((iface, name));
    let reply = call(conn, path, PROPS, "Get", Some(&params), Some(reply_type), 2_000)?;
    let (value,): (glib::Variant,) = reply.get()?;
    Some(value)
}

fn get_bool(conn: &gio::DBusConnection, path: &str, iface: &str, name: &str) -> Option<bool> {
    get_property(conn, path, iface, name).and_then(|v| v.get::<bool>())
}

fn get_u32(conn: &gio::DBusConnection, path: &str, iface: &str, name: &str) -> Option<u32> {
    get_property(conn, path, iface, name).and_then(|v| v.get::<u32>())
}

fn get_string(conn: &gio::DBusConnection, path: &str, iface: &str, name: &str) -> Option<String> {
    get_property(conn, path, iface, name).and_then(|v| v.get::<String>())
}

fn get_paths(conn: &gio::DBusConnection, path: &str, iface: &str, name: &str) -> Vec<String> {
    get_property(conn, path, iface, name)
        .and_then(|v| v.get::<Vec<String>>())
        .unwrap_or_default()
}

fn ssid_to_utf8(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.iter().all(|&b| b == 0) {
        return None;
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Some(s.to_string());
    }
    // libnm escapes invalid UTF-8 as \xNN sequences.
    let mut out = String::new();
    for &b in bytes {
        if b.is_ascii_graphic() || b == b' ' {
            out.push(b as char);
        } else {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    Some(out)
}

fn ap_ssid(conn: &gio::DBusConnection, ap: &str) -> Option<String> {
    let value = get_property(conn, ap, "org.freedesktop.NetworkManager.AccessPoint", "Ssid")?;
    let bytes = value.get::<Vec<u8>>()?;
    ssid_to_utf8(&bytes)
}

fn ap_strength(conn: &gio::DBusConnection, ap: &str) -> i32 {
    get_property(conn, ap, "org.freedesktop.NetworkManager.AccessPoint", "Strength")
        .and_then(|v| v.get::<u8>())
        .map(|v| v as i32)
        .unwrap_or(0)
}

fn ap_flags(conn: &gio::DBusConnection, ap: &str) -> (u32, u32, u32) {
    let iface = "org.freedesktop.NetworkManager.AccessPoint";
    (
        get_u32(conn, ap, iface, "Flags").unwrap_or(0),
        get_u32(conn, ap, iface, "WpaFlags").unwrap_or(0),
        get_u32(conn, ap, iface, "RsnFlags").unwrap_or(0),
    )
}

fn ap_is_secured(conn: &gio::DBusConnection, ap: &str) -> bool {
    let (flags, wpa, rsn) = ap_flags(conn, ap);
    (flags & NM_802_11_AP_FLAGS_PRIVACY) != 0 || wpa != 0 || rsn != 0
}

fn ap_security_label(conn: &gio::DBusConnection, ap: &str) -> String {
    let (flags, wpa, rsn) = ap_flags(conn, ap);
    if (rsn | wpa) & NM_802_11_AP_SEC_KEY_MGMT_SAE != 0 {
        "WPA3".to_string()
    } else if rsn != 0 {
        "WPA2".to_string()
    } else if wpa != 0 {
        "WPA".to_string()
    } else if flags & NM_802_11_AP_FLAGS_PRIVACY != 0 {
        "WEP".to_string()
    } else {
        "--".to_string()
    }
}

fn find_wifi_device(conn: &gio::DBusConnection) -> Option<String> {
    let reply_type = glib::VariantTy::new("(ao)").ok()?;
    let reply = call_nm(conn, "GetDevices", None, Some(reply_type))?;
    let (devices,): (Vec<String>,) = reply.get()?;

    let mut best: Option<(String, u32)> = None;
    for device in devices {
        let dev_type = get_u32(conn, &device, "org.freedesktop.NetworkManager.Device", "DeviceType").unwrap_or(0);
        if dev_type != NM_DEVICE_TYPE_WIFI {
            continue;
        }
        let state = get_u32(conn, &device, "org.freedesktop.NetworkManager.Device", "State").unwrap_or(0);
        if state != NM_DEVICE_STATE_UNMANAGED {
            match &best {
                Some((_, best_state)) if state <= *best_state => {}
                _ => best = Some((device, state)),
            }
        } else if best.is_none() {
            best = Some((device, state));
        }
    }
    best.map(|(path, _)| path)
}

fn network_ssid_from_connection(conn: &gio::DBusConnection, connection: &str) -> Option<(String, bool)> {
    let reply_type = glib::VariantTy::new("(a{sa{sv}})").ok()?;
    let reply = call(
        conn,
        connection,
        "org.freedesktop.NetworkManager.Settings.Connection",
        "GetSettings",
        None,
        Some(reply_type),
        2_000,
    )?;
    let (settings,): (Settings,) = reply.get()?;
    let wireless = settings.get("802-11-wireless")?;
    let ssid = wireless.get("ssid")?.get::<Vec<u8>>()?;
    let hidden = wireless.get("hidden").and_then(|v| v.get::<bool>()).unwrap_or(false);
    Some((ssid_to_utf8(&ssid)?, hidden))
}

fn list_connections(conn: &gio::DBusConnection) -> Vec<String> {
    let Some(reply_type) = glib::VariantTy::new("(ao)").ok() else {
        return Vec::new();
    };
    let Some(reply) = call(
        conn,
        "/org/freedesktop/NetworkManager/Settings",
        "org.freedesktop.NetworkManager.Settings",
        "ListConnections",
        None,
        Some(reply_type),
        2_000,
    ) else {
        return Vec::new();
    };
    reply.get::<(Vec<String>,)>().map(|(v,)| v).unwrap_or_default()
}

/// Refresh the state stored in `SystemData`, returning whether the
/// connection/enabled/SSID tuple changed (used to refresh the menu).
pub fn update_wifi_data(shared: &Shared) -> bool {
    let Some(conn) = nm_connection(shared) else {
        return false;
    };

    let enabled = get_bool(&conn, NM_PATH, NM_DEST, "WirelessEnabled").unwrap_or(false)
        && get_bool(&conn, NM_PATH, NM_DEST, "WirelessHardwareEnabled").unwrap_or(false);

    let wifi = find_wifi_device(&conn);
    let exists = wifi.is_some();
    let mut connected = false;
    let mut strength = -1;
    let mut ssid = String::new();

    if let Some(ref wifi) = wifi {
        let active_ap = get_string(&conn, wifi, "org.freedesktop.NetworkManager.Device.Wireless", "ActiveAccessPoint")
            .unwrap_or_default();
        if !active_ap.is_empty() && active_ap != "/" {
            connected = true;
            strength = ap_strength(&conn, &active_ap);
            if let Some(active_ssid) = ap_ssid(&conn, &active_ap) {
                ssid = active_ssid;
            }
        } else if get_u32(&conn, wifi, "org.freedesktop.NetworkManager.Device", "State")
            == Some(NM_DEVICE_STATE_ACTIVATED)
        {
            connected = true;
            if let Some(active) = get_string(&conn, wifi, "org.freedesktop.NetworkManager.Device", "ActiveConnection") {
                if !active.is_empty() && active != "/" {
                    if let Some(id) = get_string(
                        &conn,
                        &active,
                        "org.freedesktop.NetworkManager.Connection.Active",
                        "Id",
                    ) {
                        ssid = id;
                    }
                }
            }
        }
    }

    let mut sys = shared.sys();
    let prev_connected = sys.wifi_connected;
    let prev_enabled = sys.wifi_enabled;
    let prev_ssid = sys.wifi_ssid.clone();
    sys.wifi_adapter_exists = exists;
    sys.wifi_enabled = enabled;
    sys.wifi_connected = connected;
    sys.wifi_strength = strength;
    sys.wifi_ssid = ssid.clone();
    drop(sys);

    prev_connected != connected || prev_enabled != enabled || prev_ssid != ssid
}

pub fn wifi_init(shared: &Arc<Shared>) {
    if nm_connection(shared).is_none() {
        eprintln!("NetworkManager: failed to initialize client");
        return;
    }
    if update_wifi_data(shared) {
        shared.request(UpdateMsg::Widgets);
    }
}

pub fn wifi_cleanup(shared: &Shared) {
    *shared.nm.lock().unwrap() = None;
}

pub fn wifi_set_enabled(enabled: bool) {
    // This mirrors the async libnm call; a failure is only warned about.
    let Ok(conn) = gio::bus_get_sync(gio::BusType::System, None::<&gio::Cancellable>) else {
        eprintln!("NetworkManager: cannot get system bus");
        return;
    };
    let value = glib::Variant::from(enabled);
    let params = crate::util::property_set_params(NM_DEST, "WirelessEnabled", &value);
    if let Err(e) = conn.call_sync(
        Some(NM_DEST),
        NM_PATH,
        PROPS,
        "Set",
        Some(&params),
        None,
        gio::DBusCallFlags::NONE,
        2_000,
        None::<&gio::Cancellable>,
    ) {
        eprintln!("NetworkManager: failed to set WirelessEnabled={enabled}: {e}");
    }
}

fn compare_networks(a: &WifiNetwork, b: &WifiNetwork) -> std::cmp::Ordering {
    b.active
        .cmp(&a.active)
        .then_with(|| b.strength.cmp(&a.strength))
        .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
}

pub fn wifi_list_networks(shared: &Shared) -> Vec<WifiNetwork> {
    let mut networks: Vec<WifiNetwork> = Vec::new();
    let Some(conn) = nm_connection(shared) else {
        return networks;
    };
    let Some(wifi) = find_wifi_device(&conn) else {
        return networks;
    };

    let active_ap = get_string(
        &conn,
        &wifi,
        "org.freedesktop.NetworkManager.Device.Wireless",
        "ActiveAccessPoint",
    )
    .unwrap_or_default();
    let aps = get_paths(
        &conn,
        &wifi,
        "org.freedesktop.NetworkManager.Device.Wireless",
        "AccessPoints",
    );
    let mut by_ssid: HashMap<String, usize> = HashMap::new();

    for ap in &aps {
        let Some(ssid) = ap_ssid(&conn, ap) else { continue };
        if ssid.is_empty() {
            continue;
        }
        let active = *ap == active_ap;
        let strength = ap_strength(&conn, ap);

        let index = match by_ssid.get(&ssid) {
            Some(&i) => i,
            None => {
                networks.push(WifiNetwork {
                    ssid: ssid.clone(),
                    security: String::new(),
                    strength: 0,
                    active: false,
                    secured: false,
                    hidden: false,
                });
                let i = networks.len() - 1;
                by_ssid.insert(ssid, i);
                i
            }
        };

        let network = &mut networks[index];
        if active || strength >= network.strength {
            network.security = ap_security_label(&conn, ap);
            network.strength = strength;
            network.secured = ap_is_secured(&conn, ap);
        }
        network.active = network.active || active;
    }

    let connections = list_connections(&conn);
    let mut nm_hidden: HashMap<String, ()> = HashMap::new();
    let mut hidden_connections: Vec<(String, bool)> = Vec::new();
    for connection in &connections {
        let Some((ssid, hidden)) = network_ssid_from_connection(&conn, connection) else {
            continue;
        };
        if hidden {
            nm_hidden.insert(ssid.clone(), ());
        }
        hidden_connections.push((ssid, hidden));
    }

    for network in &mut networks {
        if nm_hidden.contains_key(&network.ssid) {
            network.hidden = true;
            network.security = "Hidden".to_string();
        }
    }

    for (ssid, hidden) in hidden_connections {
        if by_ssid.contains_key(&ssid) {
            continue;
        }
        if !hidden {
            continue;
        }
        networks.push(WifiNetwork {
            ssid: ssid.clone(),
            security: "Hidden".to_string(),
            strength: 0,
            active: false,
            secured: true,
            hidden: true,
        });
        by_ssid.insert(ssid, networks.len() - 1);
    }

    networks.sort_by(compare_networks);
    networks
}

pub fn wifi_has_saved_connection(shared: &Shared, ssid: &str) -> bool {
    if ssid.is_empty() {
        return false;
    }
    let Some(conn) = nm_connection(shared) else {
        return false;
    };
    for connection in list_connections(&conn) {
        if let Some((conn_ssid, _)) = network_ssid_from_connection(&conn, &connection) {
            if conn_ssid == ssid {
                return true;
            }
        }
    }
    false
}

fn setting_dict(pairs: Vec<(&str, glib::Variant)>) -> HashMap<String, glib::Variant> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn find_access_point_by_ssid(conn: &gio::DBusConnection, wifi: &str, ssid: &str) -> Option<String> {
    get_paths(
        conn,
        wifi,
        "org.freedesktop.NetworkManager.Device.Wireless",
        "AccessPoints",
    )
    .into_iter()
    .find(|ap| ap_ssid(conn, ap).as_deref() == Some(ssid))
}

fn activate_connection(
    conn: &gio::DBusConnection,
    connection: &str,
    device: &str,
    specific: &str,
) -> Result<(), String> {
    let connection = glib::variant::ObjectPath::try_from(connection).map_err(|e| e.to_string())?;
    let device = glib::variant::ObjectPath::try_from(device).map_err(|e| e.to_string())?;
    let specific = glib::variant::ObjectPath::try_from(specific).map_err(|e| e.to_string())?;
    let params = glib::Variant::from((connection, device, specific));
    call(
        conn,
        NM_PATH,
        NM_DEST,
        "ActivateConnection",
        Some(&params),
        None,
        10_000,
    )
    .map(|_| ())
    .ok_or_else(|| "ActivateConnection failed".to_string())
}

fn add_and_activate(
    conn: &gio::DBusConnection,
    settings: &Settings,
    device: &str,
    specific: &str,
) -> Result<(), String> {
    let device = glib::variant::ObjectPath::try_from(device).map_err(|e| e.to_string())?;
    let specific = glib::variant::ObjectPath::try_from(specific).map_err(|e| e.to_string())?;
    let params = glib::Variant::from((settings.clone(), device, specific));
    call(
        conn,
        NM_PATH,
        NM_DEST,
        "AddAndActivateConnection",
        Some(&params),
        None,
        10_000,
    )
    .map(|_| ())
    .ok_or_else(|| "AddAndActivateConnection failed".to_string())
}

/// Connect to `ssid`. Runs the (potentially slow) D-Bus call on a worker thread
/// and reports back with `AsyncDone`.
pub fn wifi_connect_async(shared: Arc<Shared>, ssid: String, password: Option<String>, token: u64) {
    thread::spawn(move || {
        let result = wifi_connect_blocking(&shared, &ssid, password.as_deref());
        shared.request(UpdateMsg::AsyncDone {
            token,
            outcome: AsyncOutcome::WifiDone {
                success: result.is_ok(),
                error: result.err(),
            },
        });
    });
}

fn wifi_connect_blocking(shared: &Shared, ssid: &str, password: Option<&str>) -> Result<(), String> {
    if ssid.is_empty() {
        return Err("empty SSID".to_string());
    }
    let conn = nm_connection(shared).ok_or_else(|| "NetworkManager unavailable".to_string())?;
    let wifi = find_wifi_device(&conn).ok_or_else(|| "no WiFi device".to_string())?;
    let ap = find_access_point_by_ssid(&conn, &wifi, ssid);

    // Prefer an existing saved connection for this SSID.
    for connection in list_connections(&conn) {
        if let Some((conn_ssid, _)) = network_ssid_from_connection(&conn, &connection) {
            if conn_ssid == ssid {
                return activate_connection(&conn, &connection, &wifi, ap.as_deref().unwrap_or("/"));
            }
        }
    }

    let mut settings: Settings = HashMap::new();
    settings.insert(
        "connection".to_string(),
        setting_dict(vec![
            ("id", glib::Variant::from(ssid)),
            ("type", glib::Variant::from("802-11-wireless")),
            ("autoconnect", glib::Variant::from(true)),
        ]),
    );
    settings.insert(
        "802-11-wireless".to_string(),
        setting_dict(vec![
            ("ssid", glib::Variant::from(ssid.as_bytes().to_vec())),
            ("mode", glib::Variant::from("infrastructure")),
            ("hidden", glib::Variant::from(ap.is_none())),
        ]),
    );
    if let Some(password) = password {
        if !password.is_empty() {
            settings.insert(
                "802-11-wireless-security".to_string(),
                setting_dict(vec![
                    ("key-mgmt", glib::Variant::from("wpa-psk")),
                    ("psk", glib::Variant::from(password)),
                ]),
            );
        }
    }

    let specific = ap.as_deref().unwrap_or(&wifi);
    add_and_activate(&conn, &settings, &wifi, specific)
}

pub fn wifi_connect(shared: &Arc<Shared>, ssid: &str, password: Option<&str>) {
    if ssid.is_empty() {
        return;
    }
    let token = shared.next_token();
    wifi_connect_async(Arc::clone(shared), ssid.to_string(), password.map(str::to_string), token);
}

pub fn wifi_disconnect(shared: &Shared) {
    let Some(conn) = nm_connection(shared) else {
        return;
    };
    let Some(wifi) = find_wifi_device(&conn) else {
        return;
    };
    let Some(active) = get_string(
        &conn,
        &wifi,
        "org.freedesktop.NetworkManager.Device",
        "ActiveConnection",
    ) else {
        return;
    };
    if active.is_empty() || active == "/" {
        return;
    }
    let active = match glib::variant::ObjectPath::try_from(active) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("NetworkManager: invalid active connection path: {e}");
            return;
        }
    };
    let params = glib::Variant::from((active,));
    if call(
        &conn,
        NM_PATH,
        NM_DEST,
        "DeactivateConnection",
        Some(&params),
        None,
        2_000,
    )
    .is_none()
    {
        eprintln!("NetworkManager: failed to disconnect WiFi");
    }
}

/// Polling entry point used by the metrics thread.
pub fn fetch_wifi(shared: &Arc<Shared>) -> bool {
    let changed = update_wifi_data(shared);
    if changed {
        shared.request(UpdateMsg::Widgets);
        shared.request(UpdateMsg::WifiMenuRefresh);
    }
    changed
}
