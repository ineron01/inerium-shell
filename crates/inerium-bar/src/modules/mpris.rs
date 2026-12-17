use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use futures_lite::StreamExt;
use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, EventControllerScroll, EventControllerScrollFlags, GestureClick, Label,
    Orientation,
};
use inerium_i18n::Lang;
use inerium_tools::bar::{BuiltinModuleConfig, FormatIcons, render_module_template};
use tokio::sync::mpsc as tokio_mpsc;
use zbus::names::{BusName, InterfaceName};
use zbus::zvariant::{OwnedValue, Value};

use crate::ipc;
use crate::monitors::BarWindowContext;

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const MPRIS_PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
const DBUS_PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
const PROPERTIES_CHANGED_RULE: &str = "type='signal',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',path='/org/mpris/MediaPlayer2',arg0='org.mpris.MediaPlayer2.Player'";
const DBUS_CALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

const DEFAULT_TITLE_MAX_LEN: usize = 32;
const MIN_TITLE_MAX_LEN: usize = 8;
const MAX_TITLE_MAX_LEN: usize = 120;

const ICON_DEFAULT: &str = "󰎆";
const ICON_SPOTIFY: &str = "󰓇";
const ICON_FIREFOX: &str = "󰈹";
const ICON_CHROMIUM: &str = "󰊯";
const ICON_MPV: &str = "󰐹";
const ICON_PAUSED: &str = "󰏤";

/// Playback state reported by an MPRIS2 player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    Stopped,
}

impl PlaybackStatus {
    fn from_dbus_str(raw: &str) -> Self {
        match raw.trim() {
            "Playing" => Self::Playing,
            "Paused" => Self::Paused,
            _ => Self::Stopped,
        }
    }

    fn priority_rank(self) -> u8 {
        match self {
            Self::Playing => 0,
            Self::Paused => 1,
            Self::Stopped => 2,
        }
    }
}

/// Snapshot of a single MPRIS2 media player on the session bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MprisPlayer {
    pub bus_name: String,
    pub short_name: String,
    pub status: PlaybackStatus,
    pub title: String,
    pub artist: String,
    pub album: String,
}

/// Extracts the short player name from an MPRIS2 bus name.
pub fn parse_player_short_name(bus_name: &str) -> String {
    let stripped = bus_name.strip_prefix(MPRIS_PREFIX).unwrap_or(bus_name);
    stripped.split('.').next().unwrap_or("").to_string()
}

/// Returns `true` if `player` should be hidden (always ignores `playerctld`).
pub fn is_player_ignored(player: &MprisPlayer, ignored: &[String]) -> bool {
    if player.short_name.eq_ignore_ascii_case("playerctld")
        || player.bus_name.to_ascii_lowercase().contains("playerctld")
    {
        return true;
    }

    let suffix_lower = player
        .bus_name
        .strip_prefix(MPRIS_PREFIX)
        .unwrap_or(&player.bus_name)
        .to_ascii_lowercase();
    ignored.iter().any(|entry| {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            return false;
        }
        player.short_name.eq_ignore_ascii_case(trimmed)
            || player.bus_name.eq_ignore_ascii_case(trimmed)
            || suffix_lower.contains(&trimmed.to_ascii_lowercase())
    })
}

/// Selects the highest-priority non-ignored active player (`Playing` > `Paused`),
/// breaking ties deterministically by `bus_name`.
pub fn select_active_player<'a>(
    players: &'a [MprisPlayer],
    ignored: &[String],
) -> Option<&'a MprisPlayer> {
    players
        .iter()
        .filter(|p| p.status != PlaybackStatus::Stopped && !is_player_ignored(p, ignored))
        .min_by(|a, b| {
            a.status
                .priority_rank()
                .cmp(&b.status.priority_rank())
                .then_with(|| a.bus_name.cmp(&b.bus_name))
        })
}

/// Maps a short MPRIS player name to its Nerd Font glyph.
pub fn player_icon(short_name: &str) -> &'static str {
    match short_name.to_ascii_lowercase().as_str() {
        "spotify" => ICON_SPOTIFY,
        "firefox" => ICON_FIREFOX,
        "chromium" | "chrome" => ICON_CHROMIUM,
        "mpv" => ICON_MPV,
        _ => ICON_DEFAULT,
    }
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => {
            let mut out = String::new();
            for ch in first.to_uppercase() {
                out.push(ch);
            }
            out.push_str(chars.as_str());
            out
        }
    }
}

fn normalize_text(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ").trim().to_string()
}

fn effective_title(player: &MprisPlayer) -> String {
    let normalized = normalize_text(&player.title);
    if normalized.is_empty() {
        capitalize_first(&player.short_name)
    } else {
        normalized
    }
}

/// Truncates `title` to at most `max_len` Unicode scalar values (clamped >= 4),
/// collapsing CR/LF to spaces and appending `"…"` when truncated.
pub fn truncate_title(title: &str, max_len: usize) -> String {
    let cleaned = normalize_text(title);
    let limit = max_len.max(4);
    if cleaned.chars().count() <= limit {
        return cleaned;
    }

    let mut out: String = cleaned.chars().take(limit - 1).collect();
    out.push('…');
    out
}

/// Formats the localized tooltip for an active MPRIS player.
pub fn format_mpris_tooltip(player: &MprisPlayer, lang: Lang) -> String {
    let title = effective_title(player);
    let artist = normalize_text(&player.artist);
    let hint = match lang {
        Lang::En => "LMB: Track Info · RMB: Play/Pause\nScroll: Next/Prev track",
        Lang::Ru => "ЛКМ: О треке · ПКМ: Пауза/Пуск\nКолесо: След./пред. трек",
    };

    if artist.is_empty() {
        format!("{title}\n\n{hint}")
    } else {
        format!("{title}\n{artist}\n\n{hint}")
    }
}

#[derive(Debug)]
enum MprisCommand {
    PlayPause(String),
    Next(String),
    Previous(String),
    Refresh,
    Shutdown,
}

fn unwrap_variant<'a>(mut val: &'a Value<'a>) -> &'a Value<'a> {
    while let Value::Value(inner) = val {
        val = inner.as_ref();
    }
    val
}

fn value_to_string(val: &Value<'_>) -> Option<String> {
    match unwrap_variant(val) {
        Value::Str(s) => Some(s.as_str().to_string()),
        _ => None,
    }
}

fn value_to_artist(val: &Value<'_>) -> Option<String> {
    match unwrap_variant(val) {
        Value::Str(s) => {
            let trimmed = s.as_str().trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Array(arr) => {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|item| match unwrap_variant(item) {
                    Value::Str(s) => {
                        let trimmed = s.as_str().trim();
                        if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed.to_string())
                        }
                    }
                    _ => None,
                })
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(", "))
            }
        }
        _ => None,
    }
}

fn apply_properties_map(player: &mut MprisPlayer, props: &HashMap<String, OwnedValue>) {
    if let Some(status_val) = props.get("PlaybackStatus")
        && let Some(status_str) = value_to_string(status_val)
    {
        player.status = PlaybackStatus::from_dbus_str(&status_str);
    }

    if let Some(meta_val) = props.get("Metadata")
        && let Value::Dict(dict) = unwrap_variant(meta_val)
    {
        let mut title = String::new();
        let mut artist = String::new();
        let mut album = String::new();

        for (k, v) in dict.iter() {
            if let Value::Str(key_str) = k {
                match key_str.as_str() {
                    "xesam:title" => {
                        if let Some(t) = value_to_string(v) {
                            title = t;
                        }
                    }
                    "xesam:artist" => {
                        if let Some(a) = value_to_artist(v) {
                            artist = a;
                        }
                    }
                    "xesam:album" => {
                        if let Some(al) = value_to_string(v) {
                            album = al;
                        }
                    }
                    _ => {}
                }
            }
        }

        player.title = title;
        player.artist = artist;
        player.album = album;
    }
}

async fn query_player_properties(
    conn: &zbus::Connection,
    bus_name: &str,
) -> Option<MprisPlayer> {
    let dest = BusName::try_from(bus_name).ok()?;
    let iface = InterfaceName::try_from(MPRIS_PLAYER_IFACE).ok()?;
    let proxy = zbus::fdo::PropertiesProxy::builder(conn)
        .destination(dest)
        .ok()?
        .path(MPRIS_PATH)
        .ok()?
        .build()
        .await
        .ok()?;

    let props = tokio::time::timeout(DBUS_CALL_TIMEOUT, proxy.get_all(iface))
        .await
        .ok()?
        .ok()?;
    let mut player = MprisPlayer {
        bus_name: bus_name.to_string(),
        short_name: parse_player_short_name(bus_name),
        status: PlaybackStatus::Stopped,
        title: String::new(),
        artist: String::new(),
        album: String::new(),
    };
    apply_properties_map(&mut player, &props);
    Some(player)
}

fn add_owner_mapping(
    owner_map: &mut HashMap<String, Vec<String>>,
    owner: &str,
    bus_name: &str,
) {
    let entry = owner_map.entry(owner.to_string()).or_default();
    if !entry.iter().any(|b| b == bus_name) {
        entry.push(bus_name.to_string());
    }
}

fn remove_bus_from_owner_map(owner_map: &mut HashMap<String, Vec<String>>, bus_name: &str) {
    owner_map.retain(|_, list| {
        list.retain(|b| b != bus_name);
        !list.is_empty()
    });
}

async fn refresh_all_players(
    conn: &zbus::Connection,
    dbus_proxy: &zbus::fdo::DBusProxy<'_>,
    owner_map: &mut HashMap<String, Vec<String>>,
    players: &mut BTreeMap<String, MprisPlayer>,
) {
    owner_map.clear();
    players.clear();

    let Ok(Ok(names)) = tokio::time::timeout(DBUS_CALL_TIMEOUT, dbus_proxy.list_names()).await
    else {
        return;
    };

    for owned_name in names {
        let name_str = owned_name.as_str();
        if !name_str.starts_with(MPRIS_PREFIX) {
            continue;
        }
        if let Ok(bus_name) = BusName::try_from(name_str)
            && let Ok(Ok(owner)) =
                tokio::time::timeout(DBUS_CALL_TIMEOUT, dbus_proxy.get_name_owner(bus_name)).await
        {
            add_owner_mapping(owner_map, owner.as_str(), name_str);
        }
        if let Some(player) = query_player_properties(conn, name_str).await {
            players.insert(name_str.to_string(), player);
        }
    }
}

async fn call_player_method(conn: &zbus::Connection, bus_name: &str, method: &str) {
    if let Ok(proxy) =
        zbus::Proxy::new(conn, bus_name, MPRIS_PATH, MPRIS_PLAYER_IFACE).await
    {
        match tokio::time::timeout(DBUS_CALL_TIMEOUT, proxy.call_method(method, &())).await {
            Ok(Err(err)) => {
                eprintln!("inerium-bar: mpris {method} on {bus_name} failed: {err}");
            }
            Err(_) => {
                eprintln!("inerium-bar: mpris {method} on {bus_name} timed out");
            }
            Ok(Ok(_)) => {}
        }
    }
}

async fn run_mpris_async(
    ui_tx: async_channel::Sender<Vec<MprisPlayer>>,
    mut cmd_rx: tokio_mpsc::UnboundedReceiver<MprisCommand>,
) {
    let Ok(conn) = zbus::Connection::session().await else {
        return;
    };
    let Ok(dbus_proxy) = zbus::fdo::DBusProxy::new(&conn).await else {
        return;
    };

    if let Ok(rule) = zbus::MatchRule::try_from(PROPERTIES_CHANGED_RULE) {
        let _ = dbus_proxy.add_match_rule(rule).await;
    }

    let Ok(mut owner_stream) = dbus_proxy.receive_name_owner_changed().await else {
        return;
    };
    let mut msg_stream = zbus::MessageStream::from(&conn);

    let mut owner_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut players: BTreeMap<String, MprisPlayer> = BTreeMap::new();

    refresh_all_players(&conn, &dbus_proxy, &mut owner_map, &mut players).await;
    let mut last_sent: Vec<MprisPlayer> = players.values().cloned().collect();
    if ui_tx.send(last_sent.clone()).await.is_err() {
        return;
    }

    loop {
        tokio::select! {
            maybe_cmd = cmd_rx.recv() => {
                match maybe_cmd {
                    Some(MprisCommand::PlayPause(bus)) => {
                        call_player_method(&conn, &bus, "PlayPause").await;
                    }
                    Some(MprisCommand::Next(bus)) => {
                        call_player_method(&conn, &bus, "Next").await;
                    }
                    Some(MprisCommand::Previous(bus)) => {
                        call_player_method(&conn, &bus, "Previous").await;
                    }
                    Some(MprisCommand::Refresh) => {
                        refresh_all_players(&conn, &dbus_proxy, &mut owner_map, &mut players).await;
                    }
                    Some(MprisCommand::Shutdown) | None => break,
                }
            }
            maybe_owner = owner_stream.next() => {
                let Some(sig) = maybe_owner else {
                    break;
                };
                if let Ok(args) = sig.args() {
                    let name_str = args.name().as_str();
                    if name_str.starts_with(MPRIS_PREFIX) {
                        remove_bus_from_owner_map(&mut owner_map, name_str);
                        if let Some(new_owner) = args.new_owner().as_ref() {
                            add_owner_mapping(&mut owner_map, new_owner.as_str(), name_str);
                            if let Some(player) = query_player_properties(&conn, name_str).await {
                                players.insert(name_str.to_string(), player);
                            } else {
                                players.remove(name_str);
                            }
                        } else {
                            players.remove(name_str);
                        }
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
                let is_props_changed = header
                    .interface()
                    .is_some_and(|i| i.as_str() == DBUS_PROPS_IFACE)
                    && header
                        .member()
                        .is_some_and(|m| m.as_str() == "PropertiesChanged")
                    && header.path().is_some_and(|p| p.as_str() == MPRIS_PATH);
                if !is_props_changed {
                    continue;
                }
                let Some(sender) = header.sender() else {
                    continue;
                };
                let Some(bus_names) = owner_map.get(sender.as_str()).cloned() else {
                    continue;
                };
                let Ok((iface_name, changed, invalidated)) =
                    msg.body().deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                else {
                    continue;
                };
                if iface_name != MPRIS_PLAYER_IFACE {
                    continue;
                }

                let needs_requery = invalidated
                    .iter()
                    .any(|k| k == "PlaybackStatus" || k == "Metadata");

                for bus_name in bus_names {
                    if needs_requery {
                        if let Some(updated) = query_player_properties(&conn, &bus_name).await {
                            players.insert(bus_name, updated);
                        }
                    } else if let Some(player) = players.get_mut(&bus_name) {
                        apply_properties_map(player, &changed);
                    } else if let Some(updated) = query_player_properties(&conn, &bus_name).await {
                        players.insert(bus_name, updated);
                    }
                }
            }
        }

        let snapshot: Vec<MprisPlayer> = players.values().cloned().collect();
        if snapshot != last_sent {
            last_sent = snapshot.clone();
            if ui_tx.send(snapshot).await.is_err() {
                break;
            }
        }
    }
}

#[derive(Clone)]
struct MprisSlot {
    button: glib::WeakRef<Button>,
    icon_lbl: glib::WeakRef<Label>,
    title_lbl: glib::WeakRef<Label>,
    title_max_len: usize,
    ignored_players: Vec<String>,
    format: Option<String>,
    format_icons: Option<FormatIcons>,
    active_bus_name: Rc<RefCell<Option<String>>>,
    vertical: bool,
}

struct MprisInner {
    players: Vec<MprisPlayer>,
    slots: Vec<MprisSlot>,
    cmd_tx: Option<tokio_mpsc::UnboundedSender<MprisCommand>>,
    _worker_handle: Option<std::thread::JoinHandle<()>>,
}

/// Event-driven MPRIS2 media controller shared across all bar monitor windows.
pub struct MprisController {
    inner: Rc<RefCell<MprisInner>>,
}

impl Drop for MprisController {
    fn drop(&mut self) {
        let mut st = self.inner.borrow_mut();
        if let Some(tx) = st.cmd_tx.take() {
            let _ = tx.send(MprisCommand::Shutdown);
        }
        st.slots.clear();
        st._worker_handle.take();
    }
}

impl MprisController {
    /// Creates the shared MPRIS controller and starts its background `zbus` session listener.
    pub fn new() -> Rc<Self> {
        let (ui_tx, ui_rx) = async_channel::unbounded::<Vec<MprisPlayer>>();
        let (cmd_tx, cmd_rx) = tokio_mpsc::unbounded_channel::<MprisCommand>();

        let worker_handle = std::thread::Builder::new()
            .name("inerium-bar-mpris".to_string())
            .spawn(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    rt.block_on(run_mpris_async(ui_tx, cmd_rx));
                }
            })
            .ok();

        let inner = Rc::new(RefCell::new(MprisInner {
            players: Vec::new(),
            slots: Vec::new(),
            cmd_tx: Some(cmd_tx),
            _worker_handle: worker_handle,
        }));

        let weak_inner = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(players) = ui_rx.recv().await {
                if let Some(strong) = weak_inner.upgrade() {
                    apply_mpris_state(&strong, players);
                } else {
                    break;
                }
            }
        });

        Rc::new(Self { inner })
    }

    /// Updates `[modules.mpris]` configuration across live widgets.
    pub fn sync_config(&self, cfg: Option<BuiltinModuleConfig>) {
        let (players, slots) = {
            let mut st = self.inner.borrow_mut();
            st.slots.retain(|s| s.button.upgrade().is_some());
            for slot in &mut st.slots {
                slot.title_max_len = cfg
                    .as_ref()
                    .and_then(|c| c.title_max_len)
                    .unwrap_or(DEFAULT_TITLE_MAX_LEN)
                    .clamp(MIN_TITLE_MAX_LEN, MAX_TITLE_MAX_LEN);
                slot.ignored_players = cfg
                    .as_ref()
                    .map(|c| c.ignored_players.clone())
                    .unwrap_or_default();
                slot.format = cfg.as_ref().and_then(|c| c.format.clone());
                slot.format_icons = cfg.as_ref().and_then(|c| c.format_icons.clone());
            }
            (st.players.clone(), st.slots.clone())
        };
        let lang = Lang::get();
        for slot in slots {
            update_slot(&slot, &players, lang);
        }
    }

    /// Creates and attaches an MPRIS widget to `container` for a monitor bar window.
    pub fn attach(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let mod_cfg = ctx.config.modules.get("mpris").cloned();
        let title_max_len = mod_cfg
            .as_ref()
            .and_then(|c| c.title_max_len)
            .unwrap_or(DEFAULT_TITLE_MAX_LEN)
            .clamp(MIN_TITLE_MAX_LEN, MAX_TITLE_MAX_LEN);
        let ignored_players = mod_cfg
            .as_ref()
            .map(|c| c.ignored_players.clone())
            .unwrap_or_default();

        let btn = Button::builder()
            .focusable(false)
            .visible(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "mpris-btn",
            ])
            .build();

        let vertical = ctx.resolved.position.is_vertical();
        let icon_lbl = Label::builder().css_classes(["mpris-icon"]).build();
        let title_lbl = Label::builder().css_classes(["mpris-title"]).build();
        title_lbl.set_visible(!vertical);

        let content_orientation = if vertical {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        };
        let content = GtkBox::new(content_orientation, 6);
        if vertical {
            content.set_halign(gtk4::Align::Center);
            icon_lbl.set_halign(gtk4::Align::Center);
            icon_lbl.set_xalign(0.5);
        }
        content.append(&icon_lbl);
        content.append(&title_lbl);
        btn.set_child(Some(&content));

        let active_bus_name: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let slot = MprisSlot {
            button: btn.downgrade(),
            icon_lbl: icon_lbl.downgrade(),
            title_lbl: title_lbl.downgrade(),
            title_max_len,
            ignored_players,
            format: mod_cfg.as_ref().and_then(|c| c.format.clone()),
            format_icons: mod_cfg.as_ref().and_then(|c| c.format_icons.clone()),
            active_bus_name: Rc::clone(&active_bus_name),
            vertical,
        };

        let players_snapshot = {
            let mut st = self.inner.borrow_mut();
            st.slots.retain(|s| s.button.upgrade().is_some());
            st.slots.push(slot.clone());
            st.players.clone()
        };
        update_slot(&slot, &players_snapshot, Lang::get());

        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        let win_lmb = ctx.window.downgrade();
        let btn_lmb = btn.downgrade();
        let conn_lmb = ctx.connector.clone();
        let resolved_lmb = ctx.resolved.clone();
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
                return;
            }
            let anchor = win_lmb
                .upgrade()
                .zip(btn_lmb.upgrade())
                .and_then(|(w, b)| super::widget_popup_anchor(&w, &b, &resolved_lmb));
            ipc::send_popup_command_anchored_async(
                "media",
                anchor,
                Some(&conn_lmb),
                resolved_lmb.position,
            );
        });

        let rmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click_right.clone());
        let rmb_bus = Rc::clone(&active_bus_name);
        let rmb_inner = Rc::downgrade(&self.inner);
        let rmb = GestureClick::builder().button(3).build();
        rmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            if let Some(ref cmd) = rmb_cmd {
                ipc::spawn_shell_action(cmd);
                return;
            }
            if let Some(bus) = rmb_bus.borrow().clone()
                && let Some(strong) = rmb_inner.upgrade()
                && let Some(tx) = strong.borrow().cmd_tx.clone()
            {
                let _ = tx.send(MprisCommand::PlayPause(bus));
            }
        });
        btn.add_controller(rmb);

        if let Some(mmb_cmd) = mod_cfg.as_ref().and_then(|c| c.on_click_middle.clone()) {
            let mmb = GestureClick::builder().button(2).build();
            mmb.connect_released(move |gesture, _, _, _| {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                ipc::spawn_shell_action(&mmb_cmd);
            });
            btn.add_controller(mmb);
        }

        let scroll_up_cmd = mod_cfg.as_ref().and_then(|c| c.on_scroll_up.clone());
        let scroll_down_cmd = mod_cfg.and_then(|c| c.on_scroll_down);
        let scroll_bus = Rc::clone(&active_bus_name);
        let scroll_inner = Rc::downgrade(&self.inner);
        let scroll = EventControllerScroll::new(
            EventControllerScrollFlags::VERTICAL | EventControllerScrollFlags::DISCRETE,
        );
        scroll.connect_scroll(move |_, _dx, dy| {
            if dy < 0.0 {
                if let Some(ref cmd) = scroll_up_cmd {
                    ipc::spawn_shell_action(cmd);
                } else if let Some(bus) = scroll_bus.borrow().clone()
                    && let Some(strong) = scroll_inner.upgrade()
                    && let Some(tx) = strong.borrow().cmd_tx.clone()
                {
                    let _ = tx.send(MprisCommand::Next(bus));
                }
                glib::Propagation::Stop
            } else if dy > 0.0 {
                if let Some(ref cmd) = scroll_down_cmd {
                    ipc::spawn_shell_action(cmd);
                } else if let Some(bus) = scroll_bus.borrow().clone()
                    && let Some(strong) = scroll_inner.upgrade()
                    && let Some(tx) = strong.borrow().cmd_tx.clone()
                {
                    let _ = tx.send(MprisCommand::Previous(bus));
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        btn.add_controller(scroll);

        container.append(&btn);
    }

    /// Triggers an asynchronous re-query of all MPRIS2 players.
    pub fn trigger_refresh(&self) {
        let tx = self.inner.borrow().cmd_tx.clone();
        if let Some(tx) = tx {
            let _ = tx.send(MprisCommand::Refresh);
        }
    }

    /// Updates localized tooltips on all live MPRIS buttons.
    pub fn refresh_locale(&self) {
        let (players, slots) = {
            let mut st = self.inner.borrow_mut();
            st.slots.retain(|s| s.button.upgrade().is_some());
            (st.players.clone(), st.slots.clone())
        };
        let lang = Lang::get();
        for slot in slots {
            update_slot(&slot, &players, lang);
        }
    }
}

fn apply_mpris_state(inner: &Rc<RefCell<MprisInner>>, players: Vec<MprisPlayer>) {
    let slots = {
        let mut st = inner.borrow_mut();
        st.players = players.clone();
        st.slots.retain(|s| s.button.upgrade().is_some());
        st.slots.clone()
    };
    let lang = Lang::get();
    for slot in slots {
        update_slot(&slot, &players, lang);
    }
}

fn update_slot(slot: &MprisSlot, players: &[MprisPlayer], lang: Lang) {
    let (Some(btn), Some(icon_lbl), Some(title_lbl)) = (
        slot.button.upgrade(),
        slot.icon_lbl.upgrade(),
        slot.title_lbl.upgrade(),
    ) else {
        return;
    };

    if let Some(player) = select_active_player(players, &slot.ignored_players) {
        btn.set_visible(true);
        let default_icon = match player.status {
            PlaybackStatus::Playing => {
                btn.add_css_class("playing");
                btn.remove_css_class("paused");
                player_icon(&player.short_name)
            }
            PlaybackStatus::Paused => {
                btn.add_css_class("paused");
                btn.remove_css_class("playing");
                ICON_PAUSED
            }
            PlaybackStatus::Stopped => ICON_DEFAULT,
        };
        let icon = slot
            .format_icons
            .as_ref()
            .and_then(|fi| match player.status {
                PlaybackStatus::Paused => fi.pick_by_key("paused"),
                PlaybackStatus::Playing => fi
                    .pick_by_key(&player.short_name.to_ascii_lowercase())
                    .or_else(|| fi.pick_by_key("playing")),
                PlaybackStatus::Stopped => fi.pick_by_key("default"),
            })
            .unwrap_or(default_icon);

        let title = effective_title(player);
        let short_title = truncate_title(&title, slot.title_max_len);
        let artist = normalize_text(&player.artist);

        if slot.vertical {
            icon_lbl.set_visible(true);
            icon_lbl.set_text(icon);
            title_lbl.set_visible(false);
        } else if let Some(tpl) = slot
            .format
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let rendered = render_module_template(
                tpl,
                &[
                    ("icon", icon),
                    ("title", &short_title),
                    ("artist", &artist),
                    ("text", &short_title),
                ],
            );
            icon_lbl.set_visible(false);
            title_lbl.set_visible(true);
            title_lbl.set_text(&rendered);
        } else {
            icon_lbl.set_visible(true);
            icon_lbl.set_text(icon);
            title_lbl.set_visible(true);
            title_lbl.set_text(&short_title);
        }
        btn.set_tooltip_text(Some(&format_mpris_tooltip(player, lang)));
        *slot.active_bus_name.borrow_mut() = Some(player.bus_name.clone());
    } else {
        btn.set_visible(false);
        btn.remove_css_class("playing");
        btn.remove_css_class("paused");
        btn.set_tooltip_text(None);
        *slot.active_bus_name.borrow_mut() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_player(bus_name: &str, status: PlaybackStatus, title: &str, artist: &str) -> MprisPlayer {
        MprisPlayer {
            bus_name: bus_name.to_string(),
            short_name: parse_player_short_name(bus_name),
            status,
            title: title.to_string(),
            artist: artist.to_string(),
            album: String::new(),
        }
    }

    #[test]
    fn parse_player_short_name_handles_instances_and_plain_names() {
        assert_eq!(
            parse_player_short_name("org.mpris.MediaPlayer2.firefox.instance_1_2"),
            "firefox"
        );
        assert_eq!(
            parse_player_short_name("org.mpris.MediaPlayer2.spotify"),
            "spotify"
        );
        assert_eq!(
            parse_player_short_name("org.mpris.MediaPlayer2.playerctld"),
            "playerctld"
        );
    }

    #[test]
    fn is_player_ignored_always_ignores_playerctld_and_case_insensitive_filters() {
        let playerctld = mk_player(
            "org.mpris.MediaPlayer2.playerctld",
            PlaybackStatus::Playing,
            "Track",
            "Artist",
        );
        assert!(is_player_ignored(&playerctld, &[]));

        let spotify = mk_player(
            "org.mpris.MediaPlayer2.spotify",
            PlaybackStatus::Playing,
            "Track",
            "Artist",
        );
        assert!(!is_player_ignored(&spotify, &[]));
        assert!(!is_player_ignored(&spotify, &["media".to_string()]));
        assert!(!is_player_ignored(&spotify, &["player".to_string()]));
        assert!(is_player_ignored(
            &spotify,
            &["  ".to_string(), "SPOTIFY".to_string()]
        ));

        let firefox = mk_player(
            "org.mpris.MediaPlayer2.firefox.instance_1_42",
            PlaybackStatus::Playing,
            "Video",
            "",
        );
        assert!(is_player_ignored(&firefox, &["INSTANCE_1_42".to_string()]));
    }

    #[test]
    fn select_active_player_prefers_playing_ignores_stopped_and_filtered() {
        assert!(select_active_player(&[], &[]).is_none());

        let players = vec![
            mk_player(
                "org.mpris.MediaPlayer2.playerctld",
                PlaybackStatus::Playing,
                "Proxy",
                "",
            ),
            mk_player(
                "org.mpris.MediaPlayer2.mpv",
                PlaybackStatus::Stopped,
                "Stopped Movie",
                "",
            ),
            mk_player(
                "org.mpris.MediaPlayer2.firefox.instance_1_2",
                PlaybackStatus::Paused,
                "Paused Video",
                "",
            ),
            mk_player(
                "org.mpris.MediaPlayer2.spotify",
                PlaybackStatus::Playing,
                "Playing Song",
                "Artist",
            ),
        ];

        let selected = select_active_player(&players, &[]);
        assert_eq!(
            selected.map(|p| p.bus_name.as_str()),
            Some("org.mpris.MediaPlayer2.spotify")
        );

        let selected_filtered = select_active_player(&players, &["spotify".to_string()]);
        assert_eq!(
            selected_filtered.map(|p| p.bus_name.as_str()),
            Some("org.mpris.MediaPlayer2.firefox.instance_1_2")
        );
    }

    #[test]
    fn player_icon_maps_known_players_and_fallback() {
        assert_eq!(player_icon("spotify"), ICON_SPOTIFY);
        assert_eq!(player_icon("Firefox"), ICON_FIREFOX);
        assert_eq!(player_icon("chromium"), ICON_CHROMIUM);
        assert_eq!(player_icon("chrome"), ICON_CHROMIUM);
        assert_eq!(player_icon("mpv"), ICON_MPV);
        assert_eq!(player_icon("vlc"), ICON_DEFAULT);
    }

    #[test]
    fn truncate_title_handles_ascii_cyrillic_boundaries_and_newlines() {
        assert_eq!(truncate_title("  Hello\r\nWorld  ", 20), "Hello  World");
        assert_eq!(truncate_title("Exact", 5), "Exact");
        assert_eq!(truncate_title("TooLongTitle", 6), "TooLo…");
        assert_eq!(truncate_title("Привет мир!", 7), "Привет…");
        assert_eq!(truncate_title("ABCDEF", 2), "ABC…");
    }

    #[test]
    fn format_mpris_tooltip_formats_en_and_ru_with_and_without_artist() {
        let with_artist = mk_player(
            "org.mpris.MediaPlayer2.spotify",
            PlaybackStatus::Playing,
            "Track Name",
            "Artist Name",
        );
        assert_eq!(
            format_mpris_tooltip(&with_artist, Lang::En),
            "Track Name\nArtist Name\n\nLMB: Track Info · RMB: Play/Pause\nScroll: Next/Prev track"
        );
        assert_eq!(
            format_mpris_tooltip(&with_artist, Lang::Ru),
            "Track Name\nArtist Name\n\nЛКМ: О треке · ПКМ: Пауза/Пуск\nКолесо: След./пред. трек"
        );

        let without_artist = mk_player(
            "org.mpris.MediaPlayer2.mpv",
            PlaybackStatus::Paused,
            "",
            "  ",
        );
        assert_eq!(
            format_mpris_tooltip(&without_artist, Lang::En),
            "Mpv\n\nLMB: Track Info · RMB: Play/Pause\nScroll: Next/Prev track"
        );
    }

    #[test]
    fn apply_properties_map_unwraps_variant_metadata_dict() {
        use zbus::zvariant::{Array, Dict, Signature};

        let mut dict = Dict::new(&Signature::Str, &Signature::Variant);
        dict.append(
            Value::from("xesam:title"),
            Value::Value(Box::new(Value::from("Variant Title"))),
        )
        .unwrap();

        let mut arr = Array::new(&Signature::Str);
        arr.append(Value::from("Artist One")).unwrap();
        arr.append(Value::from("Artist Two")).unwrap();
        dict.append(
            Value::from("xesam:artist"),
            Value::Value(Box::new(Value::Array(arr))),
        )
        .unwrap();

        dict.append(
            Value::from("xesam:album"),
            Value::Value(Box::new(Value::from("Variant Album"))),
        )
        .unwrap();

        let mut props: HashMap<String, OwnedValue> = HashMap::new();
        props.insert(
            "PlaybackStatus".to_string(),
            OwnedValue::try_from(Value::from("Playing")).unwrap(),
        );
        props.insert(
            "Metadata".to_string(),
            OwnedValue::try_from(Value::Dict(dict)).unwrap(),
        );

        let mut player = mk_player(
            "org.mpris.MediaPlayer2.spotify",
            PlaybackStatus::Stopped,
            "",
            "",
        );
        apply_properties_map(&mut player, &props);

        assert_eq!(player.status, PlaybackStatus::Playing);
        assert_eq!(player.title, "Variant Title");
        assert_eq!(player.artist, "Artist One, Artist Two");
        assert_eq!(player.album, "Variant Album");
    }
}
