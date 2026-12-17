use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use futures_lite::StreamExt;
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, GestureClick, Label};
use inerium_i18n::Lang;
use inerium_tools::bar::{BuiltinModuleConfig, render_module_template};
use tokio::sync::mpsc as tokio_mpsc;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::ipc;
use crate::modules::widget_popup_anchor;
use crate::monitors::BarWindowContext;

const BLUEZ_SERVICE: &str = "org.bluez";
const BLUEZ_ROOT_PATH: &str = "/";
const OBJECT_MANAGER_IFACE: &str = "org.freedesktop.DBus.ObjectManager";
const DBUS_PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
const ADAPTER_IFACE: &str = "org.bluez.Adapter1";
const DEVICE_IFACE: &str = "org.bluez.Device1";

const RULE_ADAPTER_PROPS: &str = "type='signal',sender='org.bluez',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',arg0='org.bluez.Adapter1'";
const RULE_DEVICE_PROPS: &str = "type='signal',sender='org.bluez',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',arg0='org.bluez.Device1'";
const RULE_IFACES_ADDED: &str = "type='signal',sender='org.bluez',interface='org.freedesktop.DBus.ObjectManager',member='InterfacesAdded'";
const RULE_IFACES_REMOVED: &str = "type='signal',sender='org.bluez',interface='org.freedesktop.DBus.ObjectManager',member='InterfacesRemoved'";

const DBUS_CALL_TIMEOUT: Duration = Duration::from_secs(2);
const DYNAMIC_CLASSES: [&str; 4] = ["none", "off", "on", "connected"];

/// BlueZ managed objects map (`a{oa{sa{sv}}}`).
pub type ManagedObjects =
    HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

/// Current Bluetooth adapter and connection state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BtState {
    #[default]
    NoAdapter,
    PoweredOff,
    PoweredOnNoDev,
    Connected(Vec<String>),
}

/// Cached metadata for a single BlueZ device object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtDeviceEntry {
    pub name: String,
    pub connected: bool,
    pub adapter_path: Option<String>,
}

/// In-memory cache of BlueZ adapters and devices populated via ObjectManager and signals.
#[derive(Debug, Clone, Default)]
pub struct BluezCache {
    pub adapters: BTreeMap<String, bool>,
    pub devices: BTreeMap<String, BtDeviceEntry>,
}

/// Recursively unwraps `Value::Value` variant wrappers.
pub fn unwrap_variant<'a>(mut val: &'a Value<'a>) -> &'a Value<'a> {
    while let Value::Value(inner) = val {
        val = inner.as_ref();
    }
    val
}

/// Extracts a `bool` from a D-Bus `Value`, unwrapping nested variants.
pub fn value_to_bool(val: &Value<'_>) -> Option<bool> {
    match unwrap_variant(val) {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

/// Extracts a `String` from a D-Bus `Value`, unwrapping nested variants.
pub fn value_to_string(val: &Value<'_>) -> Option<String> {
    match unwrap_variant(val) {
        Value::Str(s) => Some(s.as_str().to_string()),
        _ => None,
    }
}

/// Extracts an object path string from a D-Bus `Value`, unwrapping nested variants.
pub fn value_to_object_path(val: &Value<'_>) -> Option<String> {
    match unwrap_variant(val) {
        Value::ObjectPath(p) => Some(p.as_str().to_string()),
        Value::Str(s) if !s.as_str().trim().is_empty() => Some(s.as_str().to_string()),
        _ => None,
    }
}

fn non_empty_prop_string(props: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    props
        .get(key)
        .and_then(|v| value_to_string(v))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn extract_device_name(props: &HashMap<String, OwnedValue>) -> Option<String> {
    non_empty_prop_string(props, "Alias")
        .or_else(|| non_empty_prop_string(props, "Name"))
        .or_else(|| non_empty_prop_string(props, "Address"))
}

impl BluezCache {
    /// Replaces the entire cache from an `ObjectManager.GetManagedObjects` response.
    pub fn replace_from_managed_objects(&mut self, objects: ManagedObjects) {
        self.adapters.clear();
        self.devices.clear();
        for (path, ifaces) in objects {
            self.apply_interfaces_added(path.as_str(), &ifaces);
        }
    }

    /// Applies an `ObjectManager.InterfacesAdded` payload for `path`.
    pub fn apply_interfaces_added(
        &mut self,
        path: &str,
        ifaces: &HashMap<String, HashMap<String, OwnedValue>>,
    ) {
        if let Some(adapter_props) = ifaces.get(ADAPTER_IFACE) {
            let powered = adapter_props
                .get("Powered")
                .and_then(|v| value_to_bool(v))
                .unwrap_or(false);
            self.adapters.insert(path.to_string(), powered);
        }

        if let Some(device_props) = ifaces.get(DEVICE_IFACE) {
            let connected = device_props
                .get("Connected")
                .and_then(|v| value_to_bool(v))
                .unwrap_or(false);
            let name = extract_device_name(device_props).unwrap_or_default();
            let adapter_path = device_props
                .get("Adapter")
                .and_then(|v| value_to_object_path(v));
            self.devices.insert(
                path.to_string(),
                BtDeviceEntry {
                    name,
                    connected,
                    adapter_path,
                },
            );
        }
    }

    /// Applies an `ObjectManager.InterfacesRemoved` payload for `path`.
    pub fn apply_interfaces_removed(&mut self, path: &str, ifaces: &[String]) {
        if ifaces.iter().any(|i| i == ADAPTER_IFACE) {
            self.adapters.remove(path);
        }
        if ifaces.iter().any(|i| i == DEVICE_IFACE) {
            self.devices.remove(path);
        }
    }

    /// Applies a `Properties.PropertiesChanged` payload for `path` and `iface`.
    pub fn apply_properties_changed(
        &mut self,
        path: &str,
        iface: &str,
        changed: &HashMap<String, OwnedValue>,
    ) {
        if iface == ADAPTER_IFACE {
            if let Some(powered) = changed.get("Powered").and_then(|v| value_to_bool(v)) {
                self.adapters.insert(path.to_string(), powered);
            }
        } else if iface == DEVICE_IFACE
            && let Some(entry) = self.devices.get_mut(path)
        {
            if let Some(connected) = changed.get("Connected").and_then(|v| value_to_bool(v)) {
                entry.connected = connected;
            }
            if let Some(alias) = non_empty_prop_string(changed, "Alias") {
                entry.name = alias;
            } else if let Some(name) = non_empty_prop_string(changed, "Name") {
                entry.name = name;
            } else if entry.name.is_empty()
                && let Some(addr) = non_empty_prop_string(changed, "Address")
            {
                entry.name = addr;
            }
            if let Some(adapter) = changed
                .get("Adapter")
                .and_then(|v| value_to_object_path(v))
            {
                entry.adapter_path = Some(adapter);
            }
        }
    }

    /// Derives the aggregated UI `BtState` from cached adapters and devices.
    pub fn derive_state(&self) -> BtState {
        if self.adapters.is_empty() {
            return BtState::NoAdapter;
        }
        if !self.adapters.values().any(|&powered| powered) {
            return BtState::PoweredOff;
        }

        let mut names: Vec<String> = self
            .devices
            .values()
            .filter(|dev| {
                if !dev.connected {
                    return false;
                }
                match dev.adapter_path.as_deref() {
                    Some(adapter_path) => self.adapters.get(adapter_path).copied().unwrap_or(true),
                    None => true,
                }
            })
            .map(|dev| dev.name.clone())
            .collect();

        names.sort_by(|a, b| {
            a.to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b))
        });

        if names.is_empty() {
            BtState::PoweredOnNoDev
        } else {
            BtState::Connected(names)
        }
    }

    /// Returns sorted adapter object paths for `Toggle`.
    pub fn default_adapter_paths(&self) -> Vec<String> {
        self.adapters.keys().cloned().collect()
    }
}

/// Truncates `name` to at most 12 Unicode scalar values (11 + `"…"` when longer).
pub fn short_device_name(name: &str) -> String {
    if name.chars().count() > 12 {
        let mut out: String = name.chars().take(11).collect();
        out.push('…');
        out
    } else {
        name.to_string()
    }
}

/// Formats the button label for `state` in horizontal or vertical mode.
pub fn format_bluetooth_label_oriented(state: &BtState, vertical: bool) -> String {
    if vertical {
        return match state {
            BtState::NoAdapter => String::new(),
            BtState::PoweredOff => "󰂲".to_string(),
            BtState::PoweredOnNoDev => "󰂯".to_string(),
            BtState::Connected(devs) => {
                if devs.is_empty() {
                    "󰂯".to_string()
                } else if devs.len() > 1 {
                    format!("󰂱\n{}", devs.len())
                } else {
                    "󰂱".to_string()
                }
            }
        };
    }
    match state {
        BtState::NoAdapter => String::new(),
        BtState::PoweredOff => "󰂲".to_string(),
        BtState::PoweredOnNoDev => "󰂯".to_string(),
        BtState::Connected(devs) => {
            let Some(first) = devs.first() else {
                return "󰂯".to_string();
            };
            let short = short_device_name(first);
            if devs.len() > 1 {
                format!("󰂱 {short} +{}", devs.len() - 1)
            } else {
                format!("󰂱 {short}")
            }
        }
    }
}

/// Formats the button label for `state`.
#[allow(dead_code)]
pub fn format_bluetooth_label(state: &BtState) -> String {
    format_bluetooth_label_oriented(state, false)
}

/// Returns the CSS state class for `state`.
pub fn bluetooth_css_class(state: &BtState) -> &'static str {
    match state {
        BtState::NoAdapter => "none",
        BtState::PoweredOff => "off",
        BtState::PoweredOnNoDev => "on",
        BtState::Connected(_) => "connected",
    }
}

/// Formats a plain localized tooltip for `state` without Pango markup or hex colors.
pub fn format_bluetooth_tooltip(state: &BtState, lang: Lang) -> String {
    let hint = match lang {
        Lang::En => "LMB: Devices · RMB: Toggle · MMB: Bluetooth Manager",
        Lang::Ru => "ЛКМ: Устройства · ПКМ: Вкл/выкл · СКМ: Диспетчер Bluetooth",
    };

    match state {
        BtState::NoAdapter => String::new(),
        BtState::PoweredOff => match lang {
            Lang::En => format!("󰂲 Bluetooth is disabled\nAdapter is turned off\n{hint}"),
            Lang::Ru => format!("󰂲 Bluetooth выключен\nАдаптер отключен\n{hint}"),
        },
        BtState::PoweredOnNoDev => match lang {
            Lang::En => format!("󰂯 Bluetooth active\nNo connected devices\n{hint}"),
            Lang::Ru => format!("󰂯 Bluetooth активен\nНет подключенных устройств\n{hint}"),
        },
        BtState::Connected(devs) => {
            if devs.len() <= 1 {
                let name = devs.first().map(String::as_str).unwrap_or("");
                match lang {
                    Lang::En => format!("󰂱 Connected\nDevice: {name}\n{hint}"),
                    Lang::Ru => format!("󰂱 Подключено\nУстройство: {name}\n{hint}"),
                }
            } else {
                let list = devs
                    .iter()
                    .map(|d| format!("• {d}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                match lang {
                    Lang::En => format!("󰂱 Connected\nDevices:\n{list}\n{hint}"),
                    Lang::Ru => format!("󰂱 Подключено\nУстройства:\n{list}\n{hint}"),
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum BtCommand {
    Refresh,
    Toggle,
    Shutdown,
}

fn notify_desktop(icon: &str, body: &str) {
    if let Ok(mut child) = Command::new("timeout")
        .args(["2", "notify-send", "-a", "Bluetooth", "-i", icon, "Bluetooth", body])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

async fn fetch_managed_objects(conn: &zbus::Connection) -> Option<ManagedObjects> {
    let proxy = zbus::Proxy::new(conn, BLUEZ_SERVICE, BLUEZ_ROOT_PATH, OBJECT_MANAGER_IFACE)
        .await
        .ok()?;
    let reply = tokio::time::timeout(DBUS_CALL_TIMEOUT, proxy.call_method("GetManagedObjects", &()))
        .await
        .ok()?
        .ok()?;
    reply.body().deserialize::<ManagedObjects>().ok()
}

async fn resync_cache(conn: &zbus::Connection, cache: &mut BluezCache) {
    if let Some(objects) = fetch_managed_objects(conn).await {
        cache.replace_from_managed_objects(objects);
    } else {
        cache.adapters.clear();
        cache.devices.clear();
    }
}

async fn set_adapter_powered(
    conn: &zbus::Connection,
    adapter_path: &str,
    powered: bool,
) -> Result<(), String> {
    let proxy = zbus::Proxy::new(conn, BLUEZ_SERVICE, adapter_path, DBUS_PROPS_IFACE)
        .await
        .map_err(|e| e.to_string())?;
    let val = Value::Bool(powered);
    tokio::time::timeout(
        DBUS_CALL_TIMEOUT,
        proxy.call_method("Set", &(ADAPTER_IFACE, "Powered", val)),
    )
    .await
    .map_err(|_| "timeout".to_string())?
    .map_err(|e| e.to_string())?;
    Ok(())
}

async fn toggle_adapters(conn: &zbus::Connection, cache: &BluezCache) {
    let adapter_paths = cache.default_adapter_paths();
    if adapter_paths.is_empty() {
        return;
    }

    let any_powered = cache.adapters.values().any(|&p| p);
    let lang = Lang::get();

    if any_powered {
        for path in &adapter_paths {
            if let Err(err) = set_adapter_powered(conn, path, false).await {
                eprintln!("inerium-bar: bluetooth power off {path} failed: {err}");
            }
        }
        let body = match lang {
            Lang::En => "Bluetooth adapter powered off",
            Lang::Ru => "Модуль Bluetooth выключен",
        };
        notify_desktop("bluetooth-disabled", body);
    } else {
        let _ = tokio::task::spawn_blocking(|| {
            let _ = Command::new("timeout")
                .args(["2", "rfkill", "unblock", "bluetooth"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        })
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;

        for path in &adapter_paths {
            for attempt in 0..3 {
                match set_adapter_powered(conn, path, true).await {
                    Ok(()) => break,
                    Err(err) if err.to_ascii_lowercase().contains("blocked") && attempt < 2 => {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                    Err(err) => {
                        eprintln!("inerium-bar: bluetooth power on {path} failed: {err}");
                        break;
                    }
                }
            }
        }
        let body = match lang {
            Lang::En => "Bluetooth adapter powered on",
            Lang::Ru => "Модуль Bluetooth включен",
        };
        notify_desktop("bluetooth-active", body);
    }
}

async fn run_bluetooth_async(
    ui_tx: async_channel::Sender<BtState>,
    mut cmd_rx: tokio_mpsc::UnboundedReceiver<BtCommand>,
) {
    let Ok(conn) = zbus::Connection::system().await else {
        let _ = ui_tx.send(BtState::NoAdapter).await;
        return;
    };
    let Ok(dbus_proxy) = zbus::fdo::DBusProxy::new(&conn).await else {
        let _ = ui_tx.send(BtState::NoAdapter).await;
        return;
    };

    for rule_str in [
        RULE_ADAPTER_PROPS,
        RULE_DEVICE_PROPS,
        RULE_IFACES_ADDED,
        RULE_IFACES_REMOVED,
    ] {
        if let Ok(rule) = zbus::MatchRule::try_from(rule_str) {
            let _ = dbus_proxy.add_match_rule(rule).await;
        }
    }

    let Ok(mut owner_stream) = dbus_proxy.receive_name_owner_changed().await else {
        let _ = ui_tx.send(BtState::NoAdapter).await;
        return;
    };
    let mut msg_stream = zbus::MessageStream::from(&conn);

    let mut cache = BluezCache::default();
    resync_cache(&conn, &mut cache).await;

    let mut last_sent = cache.derive_state();
    if ui_tx.send(last_sent.clone()).await.is_err() {
        return;
    }

    loop {
        tokio::select! {
            maybe_cmd = cmd_rx.recv() => {
                match maybe_cmd {
                    Some(BtCommand::Refresh) => {
                        resync_cache(&conn, &mut cache).await;
                    }
                    Some(BtCommand::Toggle) => {
                        toggle_adapters(&conn, &cache).await;
                    }
                    Some(BtCommand::Shutdown) | None => break,
                }
            }
            maybe_owner = owner_stream.next() => {
                let Some(sig) = maybe_owner else {
                    break;
                };
                if let Ok(args) = sig.args()
                    && args.name().as_str() == BLUEZ_SERVICE
                {
                    if args.new_owner().as_ref().is_some() {
                        resync_cache(&conn, &mut cache).await;
                    } else {
                        cache.adapters.clear();
                        cache.devices.clear();
                    }
                }
            }
            maybe_msg = msg_stream.next() => {
                let Some(msg_res) = maybe_msg else {
                    break;
                };
                let Ok(msg) = msg_res else {
                    continue;
                };
                let header = msg.header();
                if header.message_type() != zbus::message::Type::Signal {
                    continue;
                }

                let iface = header.interface().map(|i| i.as_str()).unwrap_or("");
                let member = header.member().map(|m| m.as_str()).unwrap_or("");

                if iface == DBUS_PROPS_IFACE && member == "PropertiesChanged" {
                    let Some(path) = header.path().map(|p| p.as_str().to_string()) else {
                        continue;
                    };
                    let Ok((prop_iface, changed, invalidated)) = msg
                        .body()
                        .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                    else {
                        continue;
                    };
                    if prop_iface != ADAPTER_IFACE && prop_iface != DEVICE_IFACE {
                        continue;
                    }
                    cache.apply_properties_changed(&path, &prop_iface, &changed);
                    let needs_resync = invalidated
                        .iter()
                        .any(|k| matches!(k.as_str(), "Powered" | "Connected" | "Alias" | "Name"));
                    if needs_resync {
                        resync_cache(&conn, &mut cache).await;
                    }
                } else if iface == OBJECT_MANAGER_IFACE && member == "InterfacesAdded" {
                    if let Ok((obj_path, ifaces)) = msg.body().deserialize::<(
                        OwnedObjectPath,
                        HashMap<String, HashMap<String, OwnedValue>>,
                    )>() {
                        cache.apply_interfaces_added(obj_path.as_str(), &ifaces);
                    }
                } else if iface == OBJECT_MANAGER_IFACE
                    && member == "InterfacesRemoved"
                    && let Ok((obj_path, ifaces)) =
                        msg.body().deserialize::<(OwnedObjectPath, Vec<String>)>()
                {
                    cache.apply_interfaces_removed(obj_path.as_str(), &ifaces);
                }
            }
        }

        let state = cache.derive_state();
        if state != last_sent {
            last_sent = state.clone();
            if ui_tx.send(state).await.is_err() {
                break;
            }
        }
    }
}

/// Formats the Bluetooth bar label respecting `[modules.bluetooth]` `format` and `format_icons`.
pub fn format_bluetooth_with_config(
    state: &BtState,
    vertical: bool,
    cfg: Option<&BuiltinModuleConfig>,
) -> String {
    let default_text = format_bluetooth_label_oriented(state, vertical);
    if matches!(state, BtState::NoAdapter) {
        return String::new();
    }
    let Some(cfg) = cfg else {
        return default_text;
    };
    if cfg.format.is_none() && cfg.format_icons.is_none() {
        return default_text;
    }

    let key = bluetooth_css_class(state);
    let default_icon = match state {
        BtState::NoAdapter => "",
        BtState::PoweredOff => "󰂲",
        BtState::PoweredOnNoDev => "󰂯",
        BtState::Connected(devs) => {
            if devs.is_empty() {
                "󰂯"
            } else {
                "󰂱"
            }
        }
    };
    let icon = cfg
        .format_icons
        .as_ref()
        .and_then(|fi| fi.pick_by_key(key))
        .unwrap_or(default_icon);

    let (count_str, first_name) = match state {
        BtState::Connected(devs) => (
            devs.len().to_string(),
            devs.first().map(String::as_str).unwrap_or(""),
        ),
        _ => ("0".to_string(), ""),
    };

    if let Some(tpl) = cfg
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return render_module_template(
            tpl,
            &[
                ("icon", icon),
                ("count", &count_str),
                ("name", first_name),
                ("text", &default_text),
            ],
        );
    }

    match state {
        BtState::NoAdapter => String::new(),
        BtState::PoweredOff | BtState::PoweredOnNoDev => icon.to_string(),
        BtState::Connected(devs) => {
            if vertical {
                if devs.len() > 1 {
                    format!("{icon}\n{}", devs.len())
                } else {
                    icon.to_string()
                }
            } else if let Some(first) = devs.first() {
                let short = short_device_name(first);
                if devs.len() > 1 {
                    format!("{icon} {short} +{}", devs.len() - 1)
                } else {
                    format!("{icon} {short}")
                }
            } else {
                icon.to_string()
            }
        }
    }
}

struct BluetoothInner {
    state: BtState,
    mod_cfg: Option<BuiltinModuleConfig>,
    buttons: Vec<(glib::WeakRef<Button>, glib::WeakRef<Label>, bool)>,
    cmd_tx: Option<tokio_mpsc::UnboundedSender<BtCommand>>,
    _worker_handle: Option<std::thread::JoinHandle<()>>,
}

/// Event-driven BlueZ Bluetooth indicator controller shared across all monitor bar windows.
pub struct BluetoothController {
    inner: Rc<RefCell<BluetoothInner>>,
}

impl Drop for BluetoothController {
    fn drop(&mut self) {
        let mut st = self.inner.borrow_mut();
        if let Some(tx) = st.cmd_tx.take() {
            let _ = tx.send(BtCommand::Shutdown);
        }
        st.buttons.clear();
        st._worker_handle.take();
    }
}

impl BluetoothController {
    /// Creates the shared Bluetooth controller and starts its background `zbus` system listener.
    pub fn new() -> Rc<Self> {
        let (ui_tx, ui_rx) = async_channel::unbounded::<BtState>();
        let (cmd_tx, cmd_rx) = tokio_mpsc::unbounded_channel::<BtCommand>();

        let worker_handle = std::thread::Builder::new()
            .name("inerium-bar-bt".to_string())
            .spawn(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    rt.block_on(run_bluetooth_async(ui_tx, cmd_rx));
                }
            })
            .ok();

        let inner = Rc::new(RefCell::new(BluetoothInner {
            state: BtState::NoAdapter,
            mod_cfg: None,
            buttons: Vec::new(),
            cmd_tx: Some(cmd_tx),
            _worker_handle: worker_handle,
        }));

        let weak_inner = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(state) = ui_rx.recv().await {
                if let Some(strong) = weak_inner.upgrade() {
                    apply_bluetooth_state(&strong, state);
                } else {
                    break;
                }
            }
        });

        Rc::new(Self { inner })
    }

    /// Updates `[modules.bluetooth]` configuration across live widgets.
    pub fn sync_config(&self, cfg: Option<BuiltinModuleConfig>) {
        let (state, buttons) = {
            let mut st = self.inner.borrow_mut();
            st.mod_cfg = cfg.clone();
            st.buttons
                .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
            let buttons: Vec<(Button, Label, bool)> = st
                .buttons
                .iter()
                .filter_map(|(b, l, v)| Some((b.upgrade()?, l.upgrade()?, *v)))
                .collect();
            (st.state.clone(), buttons)
        };
        let lang = Lang::get();
        for (btn, lbl, vertical) in buttons {
            update_bluetooth_button(&btn, &lbl, &state, lang, vertical, cfg.as_ref());
        }
    }

    /// Attaches a Bluetooth indicator button to `container` for a monitor bar window.
    pub fn attach(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let mod_cfg = ctx.config.modules.get("bluetooth").cloned();
        self.inner.borrow_mut().mod_cfg = mod_cfg.clone();

        let vertical = ctx.resolved.position.is_vertical();
        let state = self.inner.borrow().state.clone();
        let lbl = Label::new(None);
        if vertical {
            lbl.set_hexpand(true);
            lbl.set_halign(gtk4::Align::Center);
            lbl.set_xalign(0.5);
            lbl.set_justify(gtk4::Justification::Center);
        }

        let btn = Button::builder()
            .focusable(false)
            .visible(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "bluetooth-btn",
            ])
            .build();
        btn.set_child(Some(&lbl));
        update_bluetooth_button(&btn, &lbl, &state, Lang::get(), vertical, mod_cfg.as_ref());

        // LMB: custom action or bluetooth popup.
        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        let win_weak = ctx.window.downgrade();
        let btn_weak = btn.downgrade();
        let connector = ctx.connector.clone();
        let resolved = ctx.resolved.clone();
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
                return;
            }
            let anchor = win_weak
                .upgrade()
                .zip(btn_weak.upgrade())
                .and_then(|(w, b)| widget_popup_anchor(&w, &b, &resolved));
            ipc::send_popup_command_anchored_async(
                "bluetooth",
                anchor,
                Some(&connector),
                resolved.position,
            );
        });

        // RMB: custom action or native BlueZ toggle.
        let rmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click_right.clone());
        let tx_for_rmb = self.inner.borrow().cmd_tx.clone();
        let rmb = GestureClick::builder().button(3).build();
        rmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            if let Some(ref cmd) = rmb_cmd {
                ipc::spawn_shell_action(cmd);
            } else if let Some(ref tx) = tx_for_rmb {
                let _ = tx.send(BtCommand::Toggle);
            }
        });
        btn.add_controller(rmb);

        // MMB: custom action or blueman-manager.
        let mmb_cmd = mod_cfg
            .and_then(|c| c.on_click_middle)
            .unwrap_or_else(|| "uwsm app -- blueman-manager".to_string());
        let mmb = GestureClick::builder().button(2).build();
        mmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            ipc::spawn_shell_action(&mmb_cmd);
        });
        btn.add_controller(mmb);

        container.append(&btn);

        let mut st = self.inner.borrow_mut();
        st.buttons
            .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
        st.buttons
            .push((btn.downgrade(), lbl.downgrade(), vertical));
    }

    /// Triggers an asynchronous re-query of BlueZ managed objects.
    pub fn trigger_refresh(&self) {
        let tx = self.inner.borrow().cmd_tx.clone();
        if let Some(tx) = tx {
            let _ = tx.send(BtCommand::Refresh);
        }
    }

    /// Triggers an asynchronous Bluetooth power toggle.
    #[allow(dead_code)]
    pub fn trigger_toggle(&self) {
        let tx = self.inner.borrow().cmd_tx.clone();
        if let Some(tx) = tx {
            let _ = tx.send(BtCommand::Toggle);
        }
    }

    /// Updates localized tooltips on all live Bluetooth buttons.
    pub fn refresh_locale(&self) {
        let (state, mod_cfg, buttons) = {
            let mut st = self.inner.borrow_mut();
            st.buttons
                .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
            let buttons: Vec<(Button, Label, bool)> = st
                .buttons
                .iter()
                .filter_map(|(b, l, v)| Some((b.upgrade()?, l.upgrade()?, *v)))
                .collect();
            (st.state.clone(), st.mod_cfg.clone(), buttons)
        };
        let lang = Lang::get();
        for (btn, lbl, vertical) in buttons {
            update_bluetooth_button(&btn, &lbl, &state, lang, vertical, mod_cfg.as_ref());
        }
    }
}

fn apply_bluetooth_state(inner: &Rc<RefCell<BluetoothInner>>, state: BtState) {
    let (mod_cfg, buttons) = {
        let mut st = inner.borrow_mut();
        st.state = state.clone();
        st.buttons
            .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
        let buttons = st
            .buttons
            .iter()
            .filter_map(|(b, l, v)| Some((b.upgrade()?, l.upgrade()?, *v)))
            .collect::<Vec<_>>();
        (st.mod_cfg.clone(), buttons)
    };
    let lang = Lang::get();
    for (btn, lbl, vertical) in buttons {
        update_bluetooth_button(&btn, &lbl, &state, lang, vertical, mod_cfg.as_ref());
    }
}

fn update_bluetooth_button(
    btn: &Button,
    lbl: &Label,
    state: &BtState,
    lang: Lang,
    vertical: bool,
    cfg: Option<&BuiltinModuleConfig>,
) {
    for cls in DYNAMIC_CLASSES {
        btn.remove_css_class(cls);
    }
    btn.add_css_class(bluetooth_css_class(state));

    if matches!(state, BtState::NoAdapter) {
        btn.set_visible(false);
        lbl.set_label("");
        btn.set_tooltip_text(None);
        return;
    }

    btn.set_visible(true);
    lbl.set_label(&format_bluetooth_with_config(state, vertical, cfg));
    btn.set_tooltip_text(Some(&format_bluetooth_tooltip(state, lang)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::ObjectPath;

    fn mk_owned_bool(val: bool) -> OwnedValue {
        Value::Bool(val).try_into().expect("owned bool")
    }

    fn mk_owned_wrapped_bool(val: bool) -> OwnedValue {
        let inner = Value::Bool(val);
        let wrapped = Value::Value(Box::new(inner));
        wrapped.try_into().expect("owned wrapped bool")
    }

    fn mk_owned_str(val: &str) -> OwnedValue {
        Value::from(val).try_into().expect("owned str")
    }

    fn mk_owned_path(val: &str) -> OwnedValue {
        let path = ObjectPath::try_from(val).expect("valid object path");
        Value::ObjectPath(path).try_into().expect("owned path")
    }

    #[test]
    fn unwrap_variant_handles_nested_values() {
        let inner = Value::Bool(true);
        let once = Value::Value(Box::new(inner));
        let twice = Value::Value(Box::new(once));
        assert_eq!(value_to_bool(&twice), Some(true));
    }

    #[test]
    fn bluez_cache_parses_managed_objects_and_signals() {
        let mut objects: ManagedObjects = HashMap::new();

        let mut adapter_props = HashMap::new();
        adapter_props.insert("Powered".to_string(), mk_owned_wrapped_bool(true));
        let mut adapter_ifaces = HashMap::new();
        adapter_ifaces.insert(ADAPTER_IFACE.to_string(), adapter_props);
        objects.insert(
            OwnedObjectPath::try_from("/org/bluez/hci0").expect("hci0"),
            adapter_ifaces,
        );

        let mut dev_b_props = HashMap::new();
        dev_b_props.insert("Connected".to_string(), mk_owned_bool(true));
        dev_b_props.insert("Alias".to_string(), mk_owned_str("sony-xm5"));
        dev_b_props.insert("Adapter".to_string(), mk_owned_path("/org/bluez/hci0"));
        let mut dev_b_ifaces = HashMap::new();
        dev_b_ifaces.insert(DEVICE_IFACE.to_string(), dev_b_props);
        objects.insert(
            OwnedObjectPath::try_from("/org/bluez/hci0/dev_BB").expect("dev_BB"),
            dev_b_ifaces,
        );

        let mut dev_a_props = HashMap::new();
        dev_a_props.insert("Connected".to_string(), mk_owned_bool(false));
        dev_a_props.insert("Name".to_string(), mk_owned_str("AirPods"));
        dev_a_props.insert("Adapter".to_string(), mk_owned_path("/org/bluez/hci0"));
        let mut dev_a_ifaces = HashMap::new();
        dev_a_ifaces.insert(DEVICE_IFACE.to_string(), dev_a_props);
        objects.insert(
            OwnedObjectPath::try_from("/org/bluez/hci0/dev_AA").expect("dev_AA"),
            dev_a_ifaces,
        );

        let mut cache = BluezCache::default();
        assert_eq!(cache.derive_state(), BtState::NoAdapter);

        cache.replace_from_managed_objects(objects);
        assert_eq!(
            cache.derive_state(),
            BtState::Connected(vec!["sony-xm5".to_string()])
        );

        // Connect AirPods via PropertiesChanged -> deterministic case-insensitive sort.
        let mut changed_dev = HashMap::new();
        changed_dev.insert("Connected".to_string(), mk_owned_bool(true));
        cache.apply_properties_changed("/org/bluez/hci0/dev_AA", DEVICE_IFACE, &changed_dev);
        assert_eq!(
            cache.derive_state(),
            BtState::Connected(vec!["AirPods".to_string(), "sony-xm5".to_string()])
        );

        // Power off adapter -> PoweredOff.
        let mut changed_adapter = HashMap::new();
        changed_adapter.insert("Powered".to_string(), mk_owned_bool(false));
        cache.apply_properties_changed("/org/bluez/hci0", ADAPTER_IFACE, &changed_adapter);
        assert_eq!(cache.derive_state(), BtState::PoweredOff);

        // Power back on and remove connected devices -> PoweredOnNoDev.
        changed_adapter.insert("Powered".to_string(), mk_owned_bool(true));
        cache.apply_properties_changed("/org/bluez/hci0", ADAPTER_IFACE, &changed_adapter);
        cache.apply_interfaces_removed("/org/bluez/hci0/dev_AA", &[DEVICE_IFACE.to_string()]);
        cache.apply_interfaces_removed("/org/bluez/hci0/dev_BB", &[DEVICE_IFACE.to_string()]);
        assert_eq!(cache.derive_state(), BtState::PoweredOnNoDev);

        // Add new connected device via InterfacesAdded.
        let mut new_dev_props = HashMap::new();
        new_dev_props.insert("Connected".to_string(), mk_owned_bool(true));
        new_dev_props.insert("Address".to_string(), mk_owned_str("11:22:33:44:55:66"));
        let mut new_dev_ifaces = HashMap::new();
        new_dev_ifaces.insert(DEVICE_IFACE.to_string(), new_dev_props);
        cache.apply_interfaces_added("/org/bluez/hci0/dev_CC", &new_dev_ifaces);
        assert_eq!(
            cache.derive_state(),
            BtState::Connected(vec!["11:22:33:44:55:66".to_string()])
        );

        // Remove adapter -> NoAdapter.
        cache.apply_interfaces_removed("/org/bluez/hci0", &[ADAPTER_IFACE.to_string()]);
        assert_eq!(cache.derive_state(), BtState::NoAdapter);
    }

    #[test]
    fn short_device_name_respects_12_char_boundary_ascii_and_cyrillic() {
        assert_eq!(short_device_name("WH-1000XM5"), "WH-1000XM5");
        assert_eq!(short_device_name("123456789012"), "123456789012");
        assert_eq!(short_device_name("1234567890123"), "12345678901…");
        assert_eq!(short_device_name("Наушники"), "Наушники");
        assert_eq!(short_device_name("НаушникиПро1"), "НаушникиПро1");
        assert_eq!(short_device_name("НаушникиПро12"), "НаушникиПро…");
    }

    #[test]
    fn label_css_and_tooltip_cover_all_states_and_locales() {
        assert_eq!(format_bluetooth_label(&BtState::NoAdapter), "");
        assert_eq!(format_bluetooth_label(&BtState::PoweredOff), "󰂲");
        assert_eq!(format_bluetooth_label(&BtState::PoweredOnNoDev), "󰂯");
        assert_eq!(
            format_bluetooth_label(&BtState::Connected(vec!["WH-1000XM5".to_string()])),
            "󰂱 WH-1000XM5"
        );
        assert_eq!(
            format_bluetooth_label(&BtState::Connected(vec![
                "VeryLongHeadphonesName".to_string(),
                "Mouse".to_string(),
            ])),
            "󰂱 VeryLongHea… +1"
        );
        assert_eq!(
            format_bluetooth_label_oriented(&BtState::Connected(vec![]), true),
            "󰂯"
        );
        assert_eq!(
            format_bluetooth_label_oriented(&BtState::Connected(vec!["WH-1000XM5".to_string()]), true),
            "󰂱"
        );
        assert_eq!(
            format_bluetooth_label_oriented(
                &BtState::Connected(vec![
                    "WH-1000XM5".to_string(),
                    "Mouse".to_string(),
                ]),
                true
            ),
            "󰂱\n2"
        );

        assert_eq!(bluetooth_css_class(&BtState::NoAdapter), "none");
        assert_eq!(bluetooth_css_class(&BtState::PoweredOff), "off");
        assert_eq!(bluetooth_css_class(&BtState::PoweredOnNoDev), "on");
        assert_eq!(
            bluetooth_css_class(&BtState::Connected(vec!["Dev".to_string()])),
            "connected"
        );

        assert_eq!(format_bluetooth_tooltip(&BtState::NoAdapter, Lang::En), "");
        assert_eq!(format_bluetooth_tooltip(&BtState::NoAdapter, Lang::Ru), "");

        let off_en = format_bluetooth_tooltip(&BtState::PoweredOff, Lang::En);
        assert!(off_en.contains("Bluetooth is disabled"));
        assert!(!off_en.contains("<span"));
        let off_ru = format_bluetooth_tooltip(&BtState::PoweredOff, Lang::Ru);
        assert!(off_ru.contains("Bluetooth выключен"));

        let on_en = format_bluetooth_tooltip(&BtState::PoweredOnNoDev, Lang::En);
        assert!(on_en.contains("No connected devices"));
        let on_ru = format_bluetooth_tooltip(&BtState::PoweredOnNoDev, Lang::Ru);
        assert!(on_ru.contains("Нет подключенных устройств"));

        let one_en =
            format_bluetooth_tooltip(&BtState::Connected(vec!["XM5".to_string()]), Lang::En);
        assert!(one_en.contains("Device: XM5"));
        let one_ru =
            format_bluetooth_tooltip(&BtState::Connected(vec!["XM5".to_string()]), Lang::Ru);
        assert!(one_ru.contains("Устройство: XM5"));

        let two_en = format_bluetooth_tooltip(
            &BtState::Connected(vec!["XM5".to_string(), "MX Master".to_string()]),
            Lang::En,
        );
        assert!(two_en.contains("Devices:\n• XM5\n• MX Master"));
        let two_ru = format_bluetooth_tooltip(
            &BtState::Connected(vec!["XM5".to_string(), "MX Master".to_string()]),
            Lang::Ru,
        );
        assert!(two_ru.contains("Устройства:\n• XM5\n• MX Master"));
    }
}
