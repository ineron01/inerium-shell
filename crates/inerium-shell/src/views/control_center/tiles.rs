#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;
use gtk4::{Align, Button, Label, Orientation};
use inerium_i18n::{Lang, tr};
use inerium_tools::desktop::control_center::{
    ControlCenterConfig, CustomTileConfig, DEFAULT_TILES_ORDER, custom_tile_key,
    is_extra_builtin_tile, pack_tile_rows, parse_custom_tile_key,
};
use inerium_tools::notifications::NotifyStatus;

use super::{ControlCenterMsg, ControlCenterState};
use crate::hw;

static WIFI_TOGGLE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct FlagGuard(&'static AtomicBool);

impl Drop for FlagGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct TilesWidgets {
    pub root: gtk4::Box,
    pub rows_box: gtk4::Box,
    pub wifi_tile: gtk4::Box,
    pub wifi_sub_lbl: Label,
    pub bt_tile: gtk4::Box,
    pub bt_sub_lbl: Label,
    pub dnd_tile: gtk4::Box,
    pub dnd_sub_lbl: Label,
    pub mic_tile: gtk4::Box,
    pub mic_ico_lbl: Label,
    pub mic_sub_lbl: Label,
    pub notifications_tile: gtk4::Box,
    pub notifications_sub_lbl: Label,
    pub autolock_tile: gtk4::Box,
    pub autolock_ico_lbl: Label,
    pub autolock_sub_lbl: Label,
    pub night_light_tile: gtk4::Box,
    pub night_light_ico_lbl: Label,
    pub night_light_sub_lbl: Label,
    pub night_light_enabled_state: Rc<Cell<bool>>,
    pub theme_tile: gtk4::Box,
    pub theme_sub_lbl: Label,
    pub quick_share_tile: gtk4::Box,
    pub quick_share_main: Button,
    pub quick_share_sub_lbl: Label,
    pub settings_tile: gtk4::Box,
    pub lock_tile: gtk4::Box,
    pub power_tile: gtk4::Box,
    pub custom_tiles: RefCell<HashMap<String, (CustomTileConfig, gtk4::Box)>>,
    pub last_layout: RefCell<Vec<(String, u8)>>,
}

/// Returns visible quick-tile IDs in `cfg.tiles_order` (falling back to `DEFAULT_TILES_ORDER`).
pub fn ordered_visible_tiles(cfg: &ControlCenterConfig, has_bluetooth: bool) -> Vec<String> {
    let mut out = Vec::with_capacity(DEFAULT_TILES_ORDER.len() + cfg.custom_tiles.len());
    let fallback: Vec<String>;
    let source: &[String] = if cfg.tiles_order.is_empty() {
        fallback = DEFAULT_TILES_ORDER
            .iter()
            .map(|s| (*s).to_string())
            .chain(cfg.custom_tiles.keys().map(|id| custom_tile_key(id)))
            .collect();
        &fallback
    } else {
        &cfg.tiles_order
    };

    for raw in source {
        let candidate = match raw.as_str() {
            "wifi" if cfg.show_wifi => Some("wifi".to_string()),
            "bluetooth" if cfg.show_bluetooth && has_bluetooth => Some("bluetooth".to_string()),
            "dnd" if cfg.show_dnd => Some("dnd".to_string()),
            "mic" if cfg.show_mic => Some("mic".to_string()),
            other if is_extra_builtin_tile(other) => Some(other.to_string()),
            other => parse_custom_tile_key(other).and_then(|id| {
                cfg.custom_tiles
                    .get(id)
                    .filter(|tile| tile.enabled)
                    .map(|_| other.to_string())
            }),
        };
        if let Some(id) = candidate
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out
}

pub fn get_wifi_sub(wifi_on: bool) -> String {
    if wifi_on {
        if hw::is_hotspot_active() {
            tr("Hotspot", "Точка доступа").to_string()
        } else if let Some(ref ssid) = hw::get_active_wifi_ssid() {
            ssid.clone()
        } else {
            tr("Enabled", "Включен").to_string()
        }
    } else {
        tr("Disabled", "Выключен").to_string()
    }
}

fn build_tile_content(
    ico: &str,
    title: &str,
) -> (gtk4::Box, Label, Label) {
    let content = gtk4::Box::new(Orientation::Horizontal, 9);

    let ico_lbl = Label::new(Some(ico));
    ico_lbl.add_css_class("cc-tile-ico");
    ico_lbl.set_xalign(0.5);
    content.append(&ico_lbl);

    let text_box = gtk4::Box::new(Orientation::Vertical, 1);
    text_box.set_valign(Align::Center);
    text_box.set_hexpand(true);

    let title_lbl = Label::new(Some(title));
    title_lbl.add_css_class("cc-tile-title");
    title_lbl.set_xalign(0.0);
    title_lbl.set_ellipsize(EllipsizeMode::End);
    title_lbl.set_max_width_chars(14);
    text_box.append(&title_lbl);

    let sub_lbl = Label::new(None);
    sub_lbl.add_css_class("cc-tile-sub");
    sub_lbl.set_xalign(0.0);
    sub_lbl.set_ellipsize(EllipsizeMode::End);
    sub_lbl.set_max_width_chars(14);
    text_box.append(&sub_lbl);

    content.append(&text_box);
    (content, ico_lbl, sub_lbl)
}

fn spawn_custom_tile_command(command: &str) {
    let cmd = command.trim().to_string();
    if cmd.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let mut child_cmd = Command::new("sh");
        child_cmd
            .arg("-c")
            .arg(&cmd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Ok(mut child) = child_cmd.spawn() {
            let _ = child.wait();
        }
    });
}

fn build_action_tile(
    ico: &str,
    title: &str,
    css_classes: &[&str],
    on_click: impl Fn() + 'static,
) -> (gtk4::Box, Button, Label, Label) {
    let tile = gtk4::Box::new(Orientation::Horizontal, 0);
    tile.set_css_classes(css_classes);

    let main_btn = Button::new();
    main_btn.add_css_class("cc-tile-main");
    main_btn.set_hexpand(true);
    let (content, ico_lbl, sub_lbl) = build_tile_content(ico, title);
    main_btn.set_child(Some(&content));
    main_btn.connect_clicked(move |_| on_click());
    tile.append(&main_btn);

    (tile, main_btn, ico_lbl, sub_lbl)
}

fn build_custom_tile_widget(id: &str, tile: &CustomTileConfig) -> gtk4::Box {
    let tile_box = gtk4::Box::new(Orientation::Horizontal, 0);
    tile_box.add_css_class("cc-tile");

    let icon = tile.icon.trim();
    let ico = if icon.is_empty() { "󰆍" } else { icon };
    let label = tile.label.trim();
    let title = if label.is_empty() { id } else { label };

    let main_btn = Button::new();
    main_btn.add_css_class("cc-tile-main");
    main_btn.set_hexpand(true);
    let (content, _, sub_lbl) = build_tile_content(ico, title);
    sub_lbl.set_label(tr("Quick action", "Действие"));
    main_btn.set_child(Some(&content));

    let cmd = tile.command.trim().to_string();
    if !cmd.is_empty() {
        main_btn.set_tooltip_text(Some(&cmd));
    }
    main_btn.connect_clicked(move |_| {
        if cmd.is_empty() {
            return;
        }
        spawn_custom_tile_command(&cmd);
    });

    tile_box.append(&main_btn);
    tile_box
}

pub fn build_tiles(
    state: &ControlCenterState,
    tx: &async_channel::Sender<ControlCenterMsg>,
) -> TilesWidgets {
    let root = gtk4::Box::new(Orientation::Vertical, 8);
    let rows_box = gtk4::Box::new(Orientation::Vertical, 8);
    root.append(&rows_box);

    // Tile 1: Wi-Fi
    let wifi_tile = gtk4::Box::new(Orientation::Horizontal, 0);
    wifi_tile.add_css_class("cc-tile");

    let wifi_main = Button::new();
    wifi_main.add_css_class("cc-tile-main");
    wifi_main.set_hexpand(true);
    let (wifi_content, _, wifi_sub_lbl) = build_tile_content("󰤨", "Wi-Fi");
    wifi_main.set_child(Some(&wifi_content));
    {
        let tx_w = tx.clone();
        wifi_main.connect_clicked(move |_| {
            let _ = tx_w.try_send(ControlCenterMsg::ToggleWifi);
        });
    }
    wifi_tile.append(&wifi_main);

    let wifi_more = Button::with_label("›");
    wifi_more.add_css_class("cc-tile-more");
    wifi_more.set_tooltip_text(Some(tr("Details", "Подробнее")));
    {
        let tx_wn = tx.clone();
        wifi_more.connect_clicked(move |_| {
            let _ = tx_wn.try_send(ControlCenterMsg::NavNetwork);
        });
    }
    wifi_tile.append(&wifi_more);

    // Tile 2: Bluetooth
    let bt_tile = gtk4::Box::new(Orientation::Horizontal, 0);
    bt_tile.add_css_class("cc-tile");
    bt_tile.add_css_class("blue");

    let bt_main = Button::new();
    bt_main.add_css_class("cc-tile-main");
    bt_main.set_hexpand(true);
    let (bt_content, _, bt_sub_lbl) = build_tile_content("󰂯", "Bluetooth");
    bt_main.set_child(Some(&bt_content));
    {
        let tx_b = tx.clone();
        bt_main.connect_clicked(move |_| {
            let _ = tx_b.try_send(ControlCenterMsg::ToggleBt);
        });
    }
    bt_tile.append(&bt_main);

    let bt_more = Button::with_label("›");
    bt_more.add_css_class("cc-tile-more");
    bt_more.set_tooltip_text(Some(tr("Details", "Подробнее")));
    {
        let tx_bn = tx.clone();
        bt_more.connect_clicked(move |_| {
            let _ = tx_bn.try_send(ControlCenterMsg::NavBluetooth);
        });
    }
    bt_tile.append(&bt_more);

    // Tile 3: DND
    let dnd_tile = gtk4::Box::new(Orientation::Horizontal, 0);
    dnd_tile.add_css_class("cc-tile");
    dnd_tile.add_css_class("amber");

    let dnd_main = Button::new();
    dnd_main.add_css_class("cc-tile-main");
    dnd_main.set_hexpand(true);
    let (dnd_content, _, dnd_sub_lbl) =
        build_tile_content("󰂛", tr("Do Not Disturb", "Не беспокоить"));
    dnd_main.set_child(Some(&dnd_content));
    {
        let tx_d = tx.clone();
        dnd_main.connect_clicked(move |_| {
            let _ = tx_d.try_send(ControlCenterMsg::ToggleDnd);
        });
    }
    dnd_tile.append(&dnd_main);

    let dnd_more = Button::with_label("›");
    dnd_more.add_css_class("cc-tile-more");
    dnd_more.set_tooltip_text(Some(tr(
        "Open notification history",
        "Открыть историю уведомлений",
    )));
    {
        let tx_dn = tx.clone();
        dnd_more.connect_clicked(move |_| {
            let _ = tx_dn.try_send(ControlCenterMsg::NavNotifications);
        });
    }
    dnd_tile.append(&dnd_more);

    // Tile 4: Mic
    let mic_tile = gtk4::Box::new(Orientation::Horizontal, 0);
    mic_tile.add_css_class("cc-tile");
    mic_tile.add_css_class("red");

    let mic_main = Button::new();
    mic_main.add_css_class("cc-tile-main");
    mic_main.set_hexpand(true);
    let (mic_content, mic_ico_lbl, mic_sub_lbl) =
        build_tile_content("󰍬", tr("Microphone", "Микрофон"));
    mic_main.set_child(Some(&mic_content));
    {
        let tx_m = tx.clone();
        mic_main.connect_clicked(move |_| {
            let _ = tx_m.try_send(ControlCenterMsg::ToggleMic);
        });
    }
    mic_tile.append(&mic_main);

    // Extra built-in system tiles (opt-in via tiles_order)
    let (notifications_tile, _, _, notifications_sub_lbl) = {
        let tx_n = tx.clone();
        build_action_tile(
            "󰂚",
            tr("Notifications", "Уведомления"),
            &["cc-tile", "blue"],
            move || {
                let _ = tx_n.try_send(ControlCenterMsg::NavNotifications);
            },
        )
    };

    let (autolock_tile, _, autolock_ico_lbl, autolock_sub_lbl) = {
        let tx_a = tx.clone();
        build_action_tile(
            "󰒳",
            tr("Autolock", "Автоблокировка"),
            &["cc-tile"],
            move || {
                let _ = tx_a.try_send(ControlCenterMsg::ToggleHypridle);
            },
        )
    };

    let night_light_enabled_state = Rc::new(Cell::new(state.night_light_enabled));
    let (night_light_tile, _, night_light_ico_lbl, night_light_sub_lbl) = {
        let tx_nl = tx.clone();
        let enabled_c = Rc::clone(&night_light_enabled_state);
        build_action_tile(
            "󰌵",
            tr("Night Light", "Ночной свет"),
            &["cc-tile", "amber"],
            move || {
                let _ = tx_nl.try_send(ControlCenterMsg::SetNightLightEnabled(!enabled_c.get()));
            },
        )
    };
    let nl_more = Button::with_label("›");
    nl_more.add_css_class("cc-tile-more");
    nl_more.set_tooltip_text(Some(tr("Details", "Подробнее")));
    {
        let tx_nln = tx.clone();
        nl_more.connect_clicked(move |_| {
            let _ = tx_nln.try_send(ControlCenterMsg::NavNightLight);
        });
    }
    night_light_tile.append(&nl_more);

    let (theme_tile, _, _, theme_sub_lbl) = {
        let tx_t = tx.clone();
        build_action_tile("󰔎", tr("Theme", "Тема"), &["cc-tile", "purple"], move || {
            let _ = tx_t.try_send(ControlCenterMsg::ToggleTheme);
        })
    };

    let (quick_share_tile, quick_share_main, _, quick_share_sub_lbl) = {
        let tx_qs = tx.clone();
        build_action_tile("󰕓", "Quick Share", &["cc-tile"], move || {
            let _ = tx_qs.try_send(ControlCenterMsg::OpenQuickShare);
        })
    };

    let (settings_tile, _, _, settings_sub_lbl) = {
        let tx_s = tx.clone();
        build_action_tile(
            "󰒓",
            tr("Settings", "Настройки"),
            &["cc-tile"],
            move || {
                let _ = tx_s.try_send(ControlCenterMsg::OpenSettings);
            },
        )
    };
    settings_sub_lbl.set_label(tr("Inerium Settings", "Настройки системы"));

    let (lock_tile, _, _, lock_sub_lbl) = {
        let tx_l = tx.clone();
        build_action_tile("󰌾", tr("Lock", "Блокировка"), &["cc-tile"], move || {
            let _ = tx_l.try_send(ControlCenterMsg::LockScreen);
        })
    };
    lock_sub_lbl.set_label(tr("Lock screen", "Заблокировать"));

    let (power_tile, _, _, power_sub_lbl) = {
        let tx_p = tx.clone();
        build_action_tile(
            "⏻",
            tr("Power", "Питание"),
            &["cc-tile", "red"],
            move || {
                let _ = tx_p.try_send(ControlCenterMsg::PowerMenu);
            },
        )
    };
    power_sub_lbl.set_label(tr("Power menu", "Меню питания"));

    let widgets = TilesWidgets {
        root,
        rows_box,
        wifi_tile,
        wifi_sub_lbl,
        bt_tile,
        bt_sub_lbl,
        dnd_tile,
        dnd_sub_lbl,
        mic_tile,
        mic_ico_lbl,
        mic_sub_lbl,
        notifications_tile,
        notifications_sub_lbl,
        autolock_tile,
        autolock_ico_lbl,
        autolock_sub_lbl,
        night_light_tile,
        night_light_ico_lbl,
        night_light_sub_lbl,
        night_light_enabled_state,
        theme_tile,
        theme_sub_lbl,
        quick_share_tile,
        quick_share_main,
        quick_share_sub_lbl,
        settings_tile,
        lock_tile,
        power_tile,
        custom_tiles: RefCell::new(HashMap::new()),
        last_layout: RefCell::new(Vec::new()),
    };
    sync_tiles(&widgets, state);
    widgets
}

fn detach_from_parent(widget: &gtk4::Box) {
    if let Some(parent) = widget.parent().and_then(|p| p.downcast::<gtk4::Box>().ok()) {
        parent.remove(widget);
    }
}

pub fn sync_tiles(widgets: &TilesWidgets, state: &ControlCenterState) {
    let visible = ordered_visible_tiles(&state.cfg, state.has_bluetooth);
    let mut custom_changed = false;

    {
        let mut custom_map = widgets.custom_tiles.borrow_mut();
        let before_len = custom_map.len();
        custom_map.retain(|id, _| {
            state
                .cfg
                .custom_tiles
                .get(id)
                .is_some_and(|tile| tile.enabled)
        });
        if custom_map.len() != before_len {
            custom_changed = true;
        }

        for key in &visible {
            if let Some(id) = parse_custom_tile_key(key)
                && let Some(tile_cfg) = state.cfg.custom_tiles.get(id)
            {
                let needs_rebuild = custom_map
                    .get(id)
                    .is_none_or(|(prev_cfg, _)| prev_cfg != tile_cfg);
                if needs_rebuild {
                    if let Some((_, old_widget)) = custom_map.remove(id) {
                        detach_from_parent(&old_widget);
                    }
                    let widget = build_custom_tile_widget(id, tile_cfg);
                    custom_map.insert(id.to_string(), (tile_cfg.clone(), widget));
                    custom_changed = true;
                }
            }
        }
    }

    let layout_spec: Vec<(String, u8)> = visible
        .iter()
        .map(|id| (id.clone(), state.cfg.tile_span(id)))
        .collect();
    let layout_changed = custom_changed || *widgets.last_layout.borrow() != layout_spec;

    if layout_changed {
        detach_from_parent(&widgets.wifi_tile);
        detach_from_parent(&widgets.bt_tile);
        detach_from_parent(&widgets.dnd_tile);
        detach_from_parent(&widgets.mic_tile);
        detach_from_parent(&widgets.notifications_tile);
        detach_from_parent(&widgets.autolock_tile);
        detach_from_parent(&widgets.night_light_tile);
        detach_from_parent(&widgets.theme_tile);
        detach_from_parent(&widgets.quick_share_tile);
        detach_from_parent(&widgets.settings_tile);
        detach_from_parent(&widgets.lock_tile);
        detach_from_parent(&widgets.power_tile);

        {
            let custom_map = widgets.custom_tiles.borrow();
            for (_, tile_widget) in custom_map.values() {
                detach_from_parent(tile_widget);
            }

            while let Some(child) = widgets.rows_box.first_child() {
                widgets.rows_box.remove(&child);
            }

            let rows = pack_tile_rows(&visible, |id| state.cfg.tile_span(id));
            for row_keys in rows {
                let row = gtk4::Box::new(Orientation::Horizontal, 8);
                row.set_homogeneous(true);
                let is_single_1x = row_keys.len() == 1
                    && row_keys
                        .first()
                        .is_some_and(|key| state.cfg.tile_span(key) < 2);
                for key in row_keys {
                    let tile = match key.as_str() {
                        "wifi" => Some(&widgets.wifi_tile),
                        "bluetooth" => Some(&widgets.bt_tile),
                        "dnd" => Some(&widgets.dnd_tile),
                        "mic" => Some(&widgets.mic_tile),
                        "notifications" => Some(&widgets.notifications_tile),
                        "autolock" => Some(&widgets.autolock_tile),
                        "night_light" => Some(&widgets.night_light_tile),
                        "theme" => Some(&widgets.theme_tile),
                        "quick_share" => Some(&widgets.quick_share_tile),
                        "settings" => Some(&widgets.settings_tile),
                        "lock" => Some(&widgets.lock_tile),
                        "power" => Some(&widgets.power_tile),
                        other => parse_custom_tile_key(other)
                            .and_then(|id| custom_map.get(id).map(|(_, w)| w)),
                    };
                    if let Some(tile) = tile {
                        tile.set_hexpand(true);
                        row.append(tile);
                    }
                }
                if is_single_1x {
                    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
                    spacer.set_hexpand(true);
                    spacer.set_can_focus(false);
                    spacer.set_can_target(false);
                    row.append(&spacer);
                }
                widgets.rows_box.append(&row);
            }
        }
        *widgets.last_layout.borrow_mut() = layout_spec;
    }

    let visible_count = visible.len();
    let wifi_vis = state.cfg.show_wifi;
    let bt_vis = state.cfg.show_bluetooth && state.has_bluetooth;
    let dnd_vis = state.cfg.show_dnd;
    let mic_vis = state.cfg.show_mic;

    widgets.wifi_tile.set_visible(wifi_vis);
    widgets.wifi_tile.set_css_classes(if state.is_wifi {
        &["cc-tile", "on"]
    } else {
        &["cc-tile"]
    });
    widgets.wifi_sub_lbl.set_label(&state.wifi_sub);

    widgets.bt_tile.set_visible(bt_vis);
    widgets.bt_tile.set_css_classes(if state.is_bt {
        &["cc-tile", "blue", "on"]
    } else {
        &["cc-tile", "blue"]
    });
    widgets.bt_sub_lbl.set_label(if state.is_bt {
        tr("Active", "Активен")
    } else {
        tr("Disabled", "Выключен")
    });

    widgets.dnd_tile.set_visible(dnd_vis);
    widgets.dnd_tile.set_css_classes(if state.is_dnd {
        &["cc-tile", "amber", "on"]
    } else {
        &["cc-tile", "amber"]
    });
    widgets
        .dnd_sub_lbl
        .set_label(&format_dnd_tile_sub(&state.notify_status, Lang::get()));

    widgets.mic_tile.set_visible(mic_vis);
    widgets.mic_tile.set_css_classes(if state.is_mic_muted {
        &["cc-tile", "red", "on"]
    } else {
        &["cc-tile", "red"]
    });
    widgets
        .mic_ico_lbl
        .set_label(if state.is_mic_muted { "󰍭" } else { "󰍬" });
    widgets.mic_sub_lbl.set_label(if state.is_mic_muted {
        tr("Muted", "Выключен")
    } else {
        tr("Active", "Включен")
    });

    // Extra built-in tiles live sync
    let lang = Lang::get();
    widgets.notifications_tile.set_css_classes(if state.notify_status.unread > 0 {
        &["cc-tile", "blue", "on"]
    } else {
        &["cc-tile", "blue"]
    });
    widgets
        .notifications_sub_lbl
        .set_label(&format_notifications_tile_sub(&state.notify_status, lang));

    widgets.autolock_tile.set_css_classes(if state.is_idle_active {
        &["cc-tile", "on"]
    } else {
        &["cc-tile"]
    });
    widgets
        .autolock_ico_lbl
        .set_label(if state.is_idle_active { "󰒳" } else { "󰈈" });
    widgets.autolock_sub_lbl.set_label(if state.is_idle_active {
        tr("On", "Вкл")
    } else {
        tr("Off", "Выкл")
    });

    widgets
        .night_light_enabled_state
        .set(state.night_light_enabled);
    widgets.night_light_tile.set_css_classes(if state.night_light_enabled {
        &["cc-tile", "amber", "on"]
    } else {
        &["cc-tile", "amber"]
    });
    widgets
        .night_light_ico_lbl
        .set_label(if state.night_light_enabled {
            "󰖔"
        } else {
            "󰌵"
        });
    widgets.night_light_sub_lbl.set_label(&if state.night_light_enabled {
        format!("{}K", state.night_light_temp)
    } else if state.night_light_schedule {
        state.night_light_schedule_str.clone()
    } else {
        tr("Off", "Выкл").to_string()
    });

    widgets.theme_tile.set_css_classes(if state.is_dark_theme {
        &["cc-tile", "purple"]
    } else {
        &["cc-tile", "amber", "on"]
    });
    let theme_mode_lbl = if state.is_dark_theme {
        tr("Dark", "Тёмная")
    } else {
        tr("Light", "Светлая")
    };
    let theme_sub = if state.theme_name.trim().is_empty() {
        theme_mode_lbl.to_string()
    } else {
        format!("{theme_mode_lbl} · {}", state.theme_name)
    };
    widgets.theme_sub_lbl.set_label(&theme_sub);

    widgets
        .quick_share_main
        .set_sensitive(state.quick_share_available);
    widgets.quick_share_sub_lbl.set_label(if state.quick_share_available {
        tr("Send files", "Отправить файлы")
    } else {
        tr("Unavailable", "Недоступно")
    });

    widgets.rows_box.set_visible(visible_count > 0);
    widgets.root.set_visible(visible_count > 0);
}

pub fn handle_tiles_msg(
    state: &mut ControlCenterState,
    msg: &ControlCenterMsg,
    tx: &async_channel::Sender<ControlCenterMsg>,
) -> bool {
    match msg {
        ControlCenterMsg::ToggleWifi => {
            if WIFI_TOGGLE_IN_FLIGHT.swap(true, Ordering::AcqRel) {
                return true;
            }
            state.is_wifi = !state.is_wifi;
            let target_wifi = state.is_wifi;
            state.wifi_sub = if target_wifi {
                tr("Enabled", "Включен").to_string()
            } else {
                tr("Disabled", "Выключен").to_string()
            };
            let s = tx.clone();
            std::thread::spawn(move || {
                let _guard = FlagGuard(&WIFI_TOGGLE_IN_FLIGHT);
                hw::set_wifi_enabled_sync(target_wifi);
                if target_wifi {
                    let _ = hw::wait_for_wifi_ready(std::time::Duration::from_secs(2));
                }
                let actual_wifi = hw::is_wifi_enabled();
                let sub = get_wifi_sub(actual_wifi);
                super::update_cached_wifi(actual_wifi, sub.clone());
                let _ = s.send_blocking(ControlCenterMsg::WifiToggled(actual_wifi, sub));
            });
            true
        }
        ControlCenterMsg::ToggleBt => {
            state.is_bt = !state.is_bt;
            super::update_cached_bt(state.is_bt);
            hw::toggle_bluetooth(state.is_bt);
            true
        }
        ControlCenterMsg::ToggleDnd => {
            state.is_dnd = !state.is_dnd;
            state.notify_status.dnd = state.is_dnd;
            super::update_cached_dnd(state.is_dnd);
            hw::toggle_dnd();
            true
        }
        ControlCenterMsg::ToggleMic => {
            state.is_mic_muted = !state.is_mic_muted;
            super::update_cached_mic_muted(state.is_mic_muted);
            hw::toggle_mic_mute();
            true
        }
        ControlCenterMsg::NavNetwork => {
            (state.nav_cb)("network");
            true
        }
        ControlCenterMsg::NavBluetooth => {
            (state.nav_cb)("bluetooth");
            true
        }
        ControlCenterMsg::NavAudio => {
            (state.nav_cb)("audio");
            true
        }
        ControlCenterMsg::NavNotifications => {
            (state.nav_cb)("notifications");
            true
        }
        _ => false,
    }
}

pub fn format_notifications_tile_sub(status: &NotifyStatus, lang: Lang) -> String {
    match (status.history_enabled, status.unread > 0, status.total > 0, lang) {
        (false, _, _, Lang::En) => "History off".to_string(),
        (false, _, _, Lang::Ru) => "История выкл".to_string(),
        (true, true, _, Lang::En) => format!("{} new", status.unread),
        (true, true, _, Lang::Ru) => format!("{} нов.", status.unread),
        (true, false, true, Lang::En) => format!("History: {}", status.total),
        (true, false, true, Lang::Ru) => format!("История: {}", status.total),
        (true, false, false, Lang::En) => "No new".to_string(),
        (true, false, false, Lang::Ru) => "Нет новых".to_string(),
    }
}

pub fn format_dnd_tile_sub(status: &NotifyStatus, lang: Lang) -> String {
    match (status.dnd, status.unread > 0, status.total > 0, lang) {
        (true, true, _, Lang::En) => format!("On · {} new", status.unread),
        (true, true, _, Lang::Ru) => format!("Вкл · {} нов.", status.unread),
        (true, false, _, Lang::En) => "On".to_string(),
        (true, false, _, Lang::Ru) => "Вкл".to_string(),
        (false, true, _, Lang::En) => format!("{} new", status.unread),
        (false, true, _, Lang::Ru) => format!("{} нов.", status.unread),
        (false, false, true, Lang::En) => format!("History: {}", status.total),
        (false, false, true, Lang::Ru) => format!("История: {}", status.total),
        (false, false, false, Lang::En) => "Off".to_string(),
        (false, false, false, Lang::Ru) => "Выкл".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_dnd_tile_sub_covers_all_combinations() {
        let on_unread = NotifyStatus {
            dnd: true,
            unread: 3,
            total: 5,
            history_enabled: true,
        };
        assert_eq!(format_dnd_tile_sub(&on_unread, Lang::En), "On · 3 new");
        assert_eq!(format_dnd_tile_sub(&on_unread, Lang::Ru), "Вкл · 3 нов.");

        let on_clean = NotifyStatus {
            dnd: true,
            unread: 0,
            total: 4,
            history_enabled: true,
        };
        assert_eq!(format_dnd_tile_sub(&on_clean, Lang::En), "On");
        assert_eq!(format_dnd_tile_sub(&on_clean, Lang::Ru), "Вкл");

        let off_unread = NotifyStatus {
            dnd: false,
            unread: 2,
            total: 7,
            history_enabled: true,
        };
        assert_eq!(format_dnd_tile_sub(&off_unread, Lang::En), "2 new");
        assert_eq!(format_dnd_tile_sub(&off_unread, Lang::Ru), "2 нов.");

        let off_history = NotifyStatus {
            dnd: false,
            unread: 0,
            total: 12,
            history_enabled: true,
        };
        assert_eq!(format_dnd_tile_sub(&off_history, Lang::En), "History: 12");
        assert_eq!(format_dnd_tile_sub(&off_history, Lang::Ru), "История: 12");

        let off_empty = NotifyStatus {
            dnd: false,
            unread: 0,
            total: 0,
            history_enabled: true,
        };
        assert_eq!(format_dnd_tile_sub(&off_empty, Lang::En), "Off");
        assert_eq!(format_dnd_tile_sub(&off_empty, Lang::Ru), "Выкл");
    }

    #[test]
    fn ordered_visible_tiles_respects_order_hardware_and_custom_tiles() {
        let mut custom_tiles = HashMap::new();
        custom_tiles.insert(
            "term".to_string(),
            CustomTileConfig {
                label: "Terminal".to_string(),
                icon: "󰆍".to_string(),
                command: "kitty".to_string(),
                enabled: true,
            },
        );
        custom_tiles.insert(
            "disabled".to_string(),
            CustomTileConfig {
                label: "Disabled".to_string(),
                icon: "󰀻".to_string(),
                command: "true".to_string(),
                enabled: false,
            },
        );

        let cfg = ControlCenterConfig {
            tiles_order: vec![
                "mic".to_string(),
                "custom/term".to_string(),
                "bluetooth".to_string(),
                "custom/disabled".to_string(),
                "dnd".to_string(),
                "wifi".to_string(),
            ],
            show_dnd: false,
            custom_tiles: custom_tiles.into_iter().collect(),
            ..ControlCenterConfig::default()
        };

        assert_eq!(
            ordered_visible_tiles(&cfg, true),
            vec!["mic", "custom/term", "bluetooth", "wifi"]
        );
        assert_eq!(
            ordered_visible_tiles(&cfg, false),
            vec!["mic", "custom/term", "wifi"]
        );
    }

    #[test]
    fn ordered_visible_tiles_includes_opt_in_extra_builtin_tiles() {
        let cfg = ControlCenterConfig {
            tiles_order: vec![
                "notifications".to_string(),
                "wifi".to_string(),
                "night_light".to_string(),
                "theme".to_string(),
                "bluetooth".to_string(),
                "dnd".to_string(),
                "mic".to_string(),
            ],
            show_dnd: false,
            ..ControlCenterConfig::default()
        };

        assert_eq!(
            ordered_visible_tiles(&cfg, true),
            vec![
                "notifications",
                "wifi",
                "night_light",
                "theme",
                "bluetooth",
                "mic",
            ]
        );
    }

    #[test]
    fn format_notifications_tile_sub_covers_all_states() {
        let hist_off = NotifyStatus {
            dnd: false,
            unread: 2,
            total: 5,
            history_enabled: false,
        };
        assert_eq!(
            format_notifications_tile_sub(&hist_off, Lang::En),
            "History off"
        );
        assert_eq!(
            format_notifications_tile_sub(&hist_off, Lang::Ru),
            "История выкл"
        );

        let unread = NotifyStatus {
            dnd: false,
            unread: 4,
            total: 10,
            history_enabled: true,
        };
        assert_eq!(format_notifications_tile_sub(&unread, Lang::En), "4 new");
        assert_eq!(format_notifications_tile_sub(&unread, Lang::Ru), "4 нов.");

        let history = NotifyStatus {
            dnd: false,
            unread: 0,
            total: 6,
            history_enabled: true,
        };
        assert_eq!(
            format_notifications_tile_sub(&history, Lang::En),
            "History: 6"
        );
        assert_eq!(
            format_notifications_tile_sub(&history, Lang::Ru),
            "История: 6"
        );

        let empty = NotifyStatus {
            dnd: false,
            unread: 0,
            total: 0,
            history_enabled: true,
        };
        assert_eq!(format_notifications_tile_sub(&empty, Lang::En), "No new");
        assert_eq!(format_notifications_tile_sub(&empty, Lang::Ru), "Нет новых");
    }
}
