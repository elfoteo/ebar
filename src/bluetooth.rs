//! BlueZ access over GDBus. Port of `src/bluetooth.c` (which already used
//! GDBus directly rather than libbluetooth).

use crate::model::{AsyncOutcome, UpdateMsg, BT_DBUS_LONG_TIMEOUT_MS, BT_DBUS_SHORT_TIMEOUT_MS};
use crate::state::Shared;
use crate::{config::truncate_bytes, icons};
use gtk::glib;
use std::collections::HashMap;
use std::process::Command;
use std::sync::Arc;
use std::thread;

pub type ObjectMap = HashMap<String, HashMap<String, HashMap<String, glib::Variant>>>;
pub type Props = HashMap<String, glib::Variant>;

#[derive(Debug, Clone)]
pub struct BluetoothDevice {
    pub path: String,
    pub name: String,
    pub icon: String,
    pub paired: bool,
    pub connected: bool,
}

fn bluetooth_bus() -> Option<gio::DBusConnection> {
    match gio::bus_get_sync(gio::BusType::System, None::<&gio::Cancellable>) {
        Ok(bus) => Some(bus),
        Err(e) => {
            eprintln!("Bluetooth: failed to get system bus: {e}");
            None
        }
    }
}

fn bluez_managed_objects(bus: &gio::DBusConnection) -> Option<ObjectMap> {
    let reply_type = glib::VariantTy::new("(a{oa{sa{sv}}})").ok()?;
    let reply = bus
        .call_sync(
            Some("org.bluez"),
            "/",
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
            None,
            Some(reply_type),
            gio::DBusCallFlags::NONE,
            BT_DBUS_SHORT_TIMEOUT_MS,
            None::<&gio::Cancellable>,
        )
        .map_err(|e| eprintln!("Bluetooth: GetManagedObjects failed: {e}"))
        .ok()?;
    let (objects,): (ObjectMap,) = reply.get().or_else(|| {
        eprintln!("Bluetooth: unexpected GetManagedObjects reply");
        None
    })?;
    Some(objects)
}

fn prop_bool(props: &Props, name: &str) -> bool {
    props.get(name).and_then(|v| v.get::<bool>()).unwrap_or(false)
}

fn prop_string(props: &Props, name: &str) -> Option<String> {
    props.get(name).and_then(|v| v.get::<String>())
}

fn prop_u16(props: &Props, name: &str) -> u16 {
    props.get(name).and_then(|v| v.get::<u16>()).unwrap_or(0)
}

fn prop_u32(props: &Props, name: &str) -> u32 {
    props.get(name).and_then(|v| v.get::<u32>()).unwrap_or(0)
}

fn find_adapter_path(bus: &gio::DBusConnection) -> Option<String> {
    let objects = bluez_managed_objects(bus)?;
    objects
        .iter()
        .find(|(_, ifaces)| ifaces.contains_key("org.bluez.Adapter1"))
        .map(|(path, _)| path.clone())
}

pub struct BluetoothStatus {
    pub adapter_exists: bool,
    pub powered: bool,
    pub connected: bool,
    pub device_name: String,
}

pub fn bluetooth_get_status() -> BluetoothStatus {
    let mut status = BluetoothStatus {
        adapter_exists: false,
        powered: false,
        connected: false,
        device_name: String::new(),
    };
    let Some(bus) = bluetooth_bus() else {
        return status;
    };
    let Some(objects) = bluez_managed_objects(&bus) else {
        return status;
    };

    for ifaces in objects.values() {
        if let Some(props) = ifaces.get("org.bluez.Adapter1") {
            status.adapter_exists = true;
            status.powered = prop_bool(props, "Powered");
        }
        if let Some(props) = ifaces.get("org.bluez.Device1") {
            if prop_bool(props, "Connected") {
                status.connected = true;
                if status.device_name.is_empty() {
                    status.device_name = prop_string(props, "Alias")
                        .or_else(|| prop_string(props, "Name"))
                        .unwrap_or_default();
                }
            }
        }
    }
    status
}

pub fn bluetooth_set_powered(powered: bool) -> Result<(), String> {
    if powered {
        // BlueZ refuses Powered=true while the radio is rfkill soft-blocked.
        // The toggle should also clear that block, just like a hardware switch.
        match Command::new("rfkill").args(["unblock", "bluetooth"]).status() {
            Ok(status) if status.success() => {}
            Ok(status) => eprintln!("Bluetooth: rfkill unblock exited with {status}"),
            Err(e) => eprintln!("Bluetooth: could not run rfkill: {e}"),
        }
    }

    let bus = bluetooth_bus().ok_or_else(|| "no system bus".to_string())?;
    let adapter = find_adapter_path(&bus).ok_or_else(|| "no Bluetooth adapter".to_string())?;
    let value = glib::Variant::from(powered);
    let params = crate::util::property_set_params("org.bluez.Adapter1", "Powered", &value);
    bus.call_sync(
        Some("org.bluez"),
        &adapter,
        "org.freedesktop.DBus.Properties",
        "Set",
        Some(&params),
        None,
        gio::DBusCallFlags::NONE,
        BT_DBUS_SHORT_TIMEOUT_MS,
        None::<&gio::Cancellable>,
    )
    .map(|_| ())
    .map_err(|e| {
        eprintln!("Bluetooth: failed to set Powered={powered}: {e}");
        e.to_string()
    })
}

fn set_device_icon(device: &mut BluetoothDevice, props: &Props) {
    if let Some(freedesktop_icon) = prop_string(props, "Icon") {
        if !freedesktop_icon.is_empty() {
            device.icon = match freedesktop_icon.as_str() {
                "phone" => icons::ICON_BT_PHONE,
                "computer" | "video-display" => icons::ICON_BT_COMPUTER,
                "audio-headset" => icons::ICON_BT_HEADSET,
                "audio-headphones" | "audio-card" => icons::ICON_BT_HEADPHONES,
                "input-keyboard" => icons::ICON_KEYBOARD,
                "input-mouse" => icons::ICON_BT_MOUSE,
                "input-gaming" => icons::ICON_BT_GAMEPAD,
                "printer" => icons::ICON_BT_PRINTER,
                "camera-photo" | "camera-video" => icons::ICON_CAMERA,
                "multimedia-player" => icons::ICON_BT_MEDIA_PLAYER,
                "modem" | "network-wireless" => icons::ICON_BT_NETWORK,
                _ => icons::ICON_BLUETOOTH,
            }
            .to_string();
            return;
        }
    }

    let appearance = prop_u16(props, "Appearance");
    if appearance != 0 {
        device.icon = if (0x0040..=0x007f).contains(&appearance) {
            icons::ICON_BT_PHONE
        } else if (0x0080..=0x00bf).contains(&appearance) {
            icons::ICON_BT_COMPUTER
        } else if (0x00c0..=0x00ff).contains(&appearance) {
            icons::ICON_BT_WATCH
        } else if (0x0280..=0x02bf).contains(&appearance) {
            icons::ICON_BT_MEDIA_PLAYER
        } else if (0x0900..=0x093f).contains(&appearance) {
            icons::ICON_BT_HEADPHONES
        } else if (0x0940..=0x097f).contains(&appearance) {
            if appearance == 0x0942 {
                icons::ICON_BT_HEADSET
            } else {
                icons::ICON_BT_HEADPHONES
            }
        } else if (0x0300..=0x053f).contains(&appearance) {
            icons::ICON_BT_DEVICE
        } else if (0x03c0..=0x03ff).contains(&appearance) {
            match appearance {
                0x03c1 => icons::ICON_KEYBOARD,
                0x03c2 => icons::ICON_BT_MOUSE,
                0x03c3 | 0x03c4 => icons::ICON_BT_GAMEPAD,
                _ => icons::ICON_BLUETOOTH,
            }
        } else {
            icons::ICON_BLUETOOTH
        }
        .to_string();
        return;
    }

    let cod = prop_u32(props, "Class");
    if cod != 0 {
        let major = (cod >> 8) & 0x1f;
        let minor = cod & 0xff;
        device.icon = match major {
            0x01 => icons::ICON_BT_COMPUTER,
            0x02 => icons::ICON_BT_PHONE,
            0x04 => {
                if minor == 0x01 || minor == 0x02 {
                    icons::ICON_BT_HEADSET
                } else if minor == 0x04 {
                    icons::ICON_BT_MEDIA_PLAYER
                } else {
                    icons::ICON_BT_HEADPHONES
                }
            }
            0x05 => {
                if minor == 0x01 {
                    icons::ICON_KEYBOARD
                } else if minor == 0x02 {
                    icons::ICON_BT_MOUSE
                } else if minor == 0x04 || minor == 0x05 {
                    icons::ICON_BT_GAMEPAD
                } else {
                    icons::ICON_BLUETOOTH
                }
            }
            0x06 => icons::ICON_CAMERA,
            0x07 => {
                if minor == 0x01 {
                    icons::ICON_BT_WATCH
                } else {
                    icons::ICON_BLUETOOTH
                }
            }
            0x09 => icons::ICON_BT_DEVICE,
            _ => icons::ICON_BLUETOOTH,
        }
        .to_string();
        return;
    }

    device.icon = icons::ICON_BLUETOOTH.to_string();
}

pub fn bluetooth_list_devices() -> Vec<BluetoothDevice> {
    let mut devices = Vec::new();
    let Some(bus) = bluetooth_bus() else {
        return devices;
    };
    let Some(objects) = bluez_managed_objects(&bus) else {
        return devices;
    };

    for (path, ifaces) in objects {
        let Some(props) = ifaces.get("org.bluez.Device1") else {
            continue;
        };
        let mut device = BluetoothDevice {
            path,
            name: String::new(),
            icon: String::new(),
            paired: prop_bool(props, "Paired"),
            connected: prop_bool(props, "Connected"),
        };
        device.name = prop_string(props, "Alias")
            .or_else(|| prop_string(props, "Name"))
            .unwrap_or_else(|| "Bluetooth device".to_string());
        set_device_icon(&mut device, props);
        devices.push(device);
    }
    devices
}

fn bluetooth_device_call(path: &str, method: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("empty device path".to_string());
    }
    let bus = bluetooth_bus().ok_or_else(|| "no system bus".to_string())?;
    bus.call_sync(
        Some("org.bluez"),
        path,
        "org.bluez.Device1",
        method,
        None,
        None,
        gio::DBusCallFlags::NONE,
        BT_DBUS_LONG_TIMEOUT_MS,
        None::<&gio::Cancellable>,
    )
    .map(|_| ())
    .map_err(|e| {
        eprintln!("Bluetooth: {method} on {path} failed: {e}");
        e.to_string()
    })
}

#[allow(dead_code)]
pub fn bluetooth_connect_device(path: &str) -> Result<(), String> {
    bluetooth_device_call(path, "Connect")
}

#[allow(dead_code)]
pub fn bluetooth_disconnect_device(path: &str) -> Result<(), String> {
    bluetooth_device_call(path, "Disconnect")
}

fn bluetooth_device_call_async(shared: Arc<Shared>, path: String, method: &'static str, token: u64) {
    thread::spawn(move || {
        let success = bluetooth_device_call(&path, method).is_ok();
        shared.request(UpdateMsg::AsyncDone {
            token,
            outcome: AsyncOutcome::BluetoothDone { path, success },
        });
    });
}

pub fn bluetooth_connect_device_async(shared: Arc<Shared>, path: String, token: u64) {
    bluetooth_device_call_async(shared, path, "Connect", token);
}

pub fn bluetooth_disconnect_device_async(shared: Arc<Shared>, path: String, token: u64) {
    bluetooth_device_call_async(shared, path, "Disconnect", token);
}

pub fn fetch_bluetooth(shared: &Arc<Shared>) {
    let status = bluetooth_get_status();
    let mut sys = shared.sys();
    sys.bluetooth_adapter_exists = status.adapter_exists;
    sys.bluetooth_powered = status.powered;
    sys.bluetooth_connected = status.connected;
    sys.bluetooth_device = truncate_bytes(&status.device_name, 63);
}
