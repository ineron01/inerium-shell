#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gtk4::prelude::*;
use gtk4::{Align, Button, GestureClick, Label, Orientation};
use inerium_i18n::{Lang, tr};
use inerium_tools::notifications::{
    NotificationAction, NotificationUrgency, NotifyStatus, StoredNotification,
};

type NotifSig = Vec<(u32, String, String, Option<u8>, Vec<NotificationAction>)>;

enum NotifWorkerCmd {
    InitialLoad,
    Poll,
    SetDnd(bool),
    Dismiss(u32),
    ClearAll,
    InvokeAction { id: u32, key: String },
}

#[derive(Debug)]
enum NotifMsg {
    Back,
    ToggleDnd,
    ClearAll,
    Dismiss(u32),
    InvokeAction {
        id: u32,
        key: String,
        resident: bool,
    },
    Poll,
    Loaded {
        is_initial: bool,
        result: Result<(NotifyStatus, Vec<StoredNotification>), String>,
    },
    DndUpdated(Result<bool, String>),
}

struct NotifState {
    dnd: bool,
    dnd_busy: bool,
    daemon_ok: bool,
    history_enabled: bool,
    loaded_once: bool,
    items: Vec<StoredNotification>,
    last_sig: NotifSig,
    poll_in_flight: Arc<AtomicBool>,
    worker_tx: Sender<NotifWorkerCmd>,
    nav_cb: Box<dyn Fn(&str) + 'static>,
}

struct ViewWidgets {
    dnd_btn: Button,
    clear_btn: Button,
    scroll: gtk4::ScrolledWindow,
    list_box: gtk4::Box,
}

pub fn format_relative_time(timestamp: u64, now_secs: u64, lang: Lang) -> String {
    if timestamp == 0 {
        return String::new();
    }
    let diff = now_secs.saturating_sub(timestamp);
    if diff < 60 {
        match lang {
            Lang::En => "just now".to_string(),
            Lang::Ru => "только что".to_string(),
        }
    } else if diff < 3600 {
        let m = diff / 60;
        match lang {
            Lang::En => format!("{m}m ago"),
            Lang::Ru => format!("{m} мин"),
        }
    } else if diff < 86400 {
        let h = diff / 3600;
        match lang {
            Lang::En => format!("{h}h ago"),
            Lang::Ru => format!("{h} ч"),
        }
    } else {
        let d = diff / 86400;
        match lang {
            Lang::En => format!("{d}d ago"),
            Lang::Ru => format!("{d} д"),
        }
    }
}

fn is_known_markup_tag(tag_inner: &str) -> (bool, bool) {
    let trimmed = tag_inner.trim();
    let without_slash = trimmed.strip_prefix('/').unwrap_or(trimmed).trim_start();
    let name_end = without_slash
        .find(|c: char| c.is_whitespace() || c == '/')
        .unwrap_or(without_slash.len());
    let name = without_slash
        .get(..name_end)
        .unwrap_or("")
        .to_ascii_lowercase();
    if name == "br" {
        (true, true)
    } else {
        let known = matches!(name.as_str(), "b" | "i" | "u" | "a" | "span" | "img");
        (known, false)
    }
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        if let Some(amp_idx) = rest.find('&') {
            if let Some(prefix) = rest.get(..amp_idx) {
                out.push_str(prefix);
            }
            let after_amp = rest.get(amp_idx..).unwrap_or("");
            if let Some(tail) = after_amp.strip_prefix("&amp;") {
                out.push('&');
                rest = tail;
            } else if let Some(tail) = after_amp.strip_prefix("&lt;") {
                out.push('<');
                rest = tail;
            } else if let Some(tail) = after_amp.strip_prefix("&gt;") {
                out.push('>');
                rest = tail;
            } else if let Some(tail) = after_amp.strip_prefix("&quot;") {
                out.push('"');
                rest = tail;
            } else if let Some(tail) = after_amp.strip_prefix("&apos;") {
                out.push('\'');
                rest = tail;
            } else {
                out.push('&');
                rest = after_amp.get(1..).unwrap_or("");
            }
        } else {
            out.push_str(rest);
            break;
        }
    }
    out
}

pub fn strip_notification_markup(input: &str) -> String {
    let mut stripped = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        if let Some(lt_idx) = rest.find('<') {
            if let Some(prefix) = rest.get(..lt_idx) {
                stripped.push_str(prefix);
            }
            let after_lt = rest.get(lt_idx..).unwrap_or("");
            if let Some(gt_rel) = after_lt.find('>') {
                let inner = after_lt.get(1..gt_rel).unwrap_or("");
                let (known, is_br) = is_known_markup_tag(inner);
                if known {
                    if is_br {
                        stripped.push('\n');
                    }
                    rest = after_lt.get(gt_rel + 1..).unwrap_or("");
                } else {
                    stripped.push('<');
                    rest = after_lt.get(1..).unwrap_or("");
                }
            } else {
                stripped.push_str(after_lt);
                break;
            }
        } else {
            stripped.push_str(rest);
            break;
        }
    }
    decode_html_entities(&stripped)
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn compute_sig(items: &[StoredNotification]) -> NotifSig {
    items
        .iter()
        .map(|item| {
            (
                item.id,
                item.summary.clone(),
                item.body.clone(),
                item.progress,
                item.actions.clone(),
            )
        })
        .collect()
}

fn decode_notification_icon(path: &Path) -> Option<(i32, i32, Vec<u8>)> {
    let img = image::open(path).ok()?;
    let resized = img.resize_to_fill(64, 64, image::imageops::FilterType::Triangle);
    let rgba = resized.to_rgba8();
    let w = i32::try_from(rgba.width()).ok()?;
    let h = i32::try_from(rgba.height()).ok()?;
    Some((w, h, rgba.into_raw()))
}

fn build_icon_widget(item: &StoredNotification) -> Option<gtk4::Image> {
    let raw_src = item
        .image_path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let trimmed = item.app_icon.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        })?;

    let trimmed = raw_src.trim();
    let abs_path = trimmed
        .strip_prefix("file://")
        .unwrap_or(trimmed);

    if Path::new(abs_path).is_absolute() {
        let img = gtk4::Image::new();
        img.add_css_class("notif-icon");
        img.set_pixel_size(32);
        img.set_valign(Align::Start);
        img.set_visible(false);

        let path_buf = PathBuf::from(abs_path);
        let img_weak = img.downgrade();
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(move || decode_notification_icon(&path_buf)).await;
            if let Ok(Some((w, h, bytes))) = res
                && let Some(img) = img_weak.upgrade()
            {
                let stride = (w as usize).saturating_mul(4);
                let tex = gdk4::MemoryTexture::new(
                    w,
                    h,
                    gdk4::MemoryFormat::R8g8b8a8,
                    &glib::Bytes::from_owned(bytes),
                    stride,
                );
                img.set_paintable(Some(&tex));
                img.set_visible(true);
            }
        });

        return Some(img);
    }

    let has_icon = gtk4::gdk::Display::default()
        .map(|d| gtk4::IconTheme::for_display(&d).has_icon(trimmed))
        .unwrap_or(false);
    if !has_icon {
        return None;
    }

    let img = gtk4::Image::from_icon_name(trimmed);
    img.add_css_class("notif-icon");
    img.set_pixel_size(32);
    img.set_valign(Align::Start);
    Some(img)
}

fn build_empty_state(icon: &str, text: &str) -> gtk4::Box {
    let box_ = gtk4::Box::new(Orientation::Vertical, 6);
    box_.set_halign(Align::Center);
    box_.set_valign(Align::Center);
    box_.set_vexpand(true);
    box_.set_margin_top(48);
    box_.set_margin_bottom(48);

    let ico = Label::new(Some(icon));
    ico.add_css_class("notif-empty-ico");
    box_.append(&ico);

    let lbl = Label::new(Some(text));
    lbl.add_css_class("notif-empty");
    lbl.set_wrap(true);
    lbl.set_justify(gtk4::Justification::Center);
    box_.append(&lbl);

    box_
}

fn build_notification_card(
    item: &StoredNotification,
    now_secs: u64,
    lang: Lang,
    tx: &async_channel::Sender<NotifMsg>,
) -> gtk4::Box {
    let card = gtk4::Box::new(Orientation::Vertical, 6);
    card.add_css_class("notif-card");
    if !item.read {
        card.add_css_class("unread");
    }
    match item.urgency {
        NotificationUrgency::Critical => card.add_css_class("critical"),
        NotificationUrgency::Low => card.add_css_class("low"),
        NotificationUrgency::Normal => {}
    }

    let top_row = gtk4::Box::new(Orientation::Horizontal, 8);

    if let Some(icon_img) = build_icon_widget(item) {
        top_row.append(&icon_img);
    }

    let content = gtk4::Box::new(Orientation::Vertical, 3);
    content.set_hexpand(true);

    // Meta row: app_name + relative time + close button
    let meta_row = gtk4::Box::new(Orientation::Horizontal, 6);
    meta_row.set_valign(Align::Center);

    let app_name = if item.app_name.trim().is_empty() {
        tr("Notification", "Уведомление")
    } else {
        item.app_name.as_str()
    };
    let app_lbl = Label::new(Some(app_name));
    app_lbl.add_css_class("notif-app");
    app_lbl.set_hexpand(true);
    app_lbl.set_xalign(0.0);
    app_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    meta_row.append(&app_lbl);

    let rel = format_relative_time(item.timestamp, now_secs, lang);
    if !rel.is_empty() {
        let time_lbl = Label::new(Some(&rel));
        time_lbl.add_css_class("notif-time");
        time_lbl.set_valign(Align::Center);
        meta_row.append(&time_lbl);
    }

    let close_btn = Button::with_label("✕");
    close_btn.add_css_class("notif-close-btn");
    close_btn.set_valign(Align::Center);
    {
        let tx = tx.clone();
        let id = item.id;
        close_btn.connect_clicked(move |_| {
            let _ = tx.try_send(NotifMsg::Dismiss(id));
        });
    }
    meta_row.append(&close_btn);
    content.append(&meta_row);

    // Clickable text area (summary + body)
    let text_box = gtk4::Box::new(Orientation::Vertical, 2);
    let summary_lbl = Label::new(Some(&item.summary));
    summary_lbl.add_css_class("notif-summary");
    summary_lbl.set_xalign(0.0);
    summary_lbl.set_wrap(true);
    summary_lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    summary_lbl.set_lines(2);
    summary_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    text_box.append(&summary_lbl);

    let clean_body = strip_notification_markup(&item.body);
    let trimmed_body = clean_body.trim();
    if !trimmed_body.is_empty() {
        let body_lbl = Label::new(Some(trimmed_body));
        body_lbl.add_css_class("notif-body");
        body_lbl.set_xalign(0.0);
        body_lbl.set_wrap(true);
        body_lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        body_lbl.set_lines(4);
        body_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        text_box.append(&body_lbl);
    }

    if item.actions.iter().any(|a| a.key == "default") {
        let gesture = GestureClick::new();
        gesture.set_button(1);
        let tx = tx.clone();
        let id = item.id;
        let resident = item.resident;
        gesture.connect_released(move |_, _, _, _| {
            let _ = tx.try_send(NotifMsg::InvokeAction {
                id,
                key: "default".to_string(),
                resident,
            });
        });
        text_box.add_controller(gesture);
    }

    content.append(&text_box);

    if let Some(pct) = item.progress {
        let pbar = gtk4::ProgressBar::new();
        pbar.add_css_class("notif-progress");
        pbar.set_fraction(f64::from(pct.min(100)) / 100.0);
        content.append(&pbar);
    }

    let extra_actions: Vec<&NotificationAction> = item
        .actions
        .iter()
        .filter(|a| a.key != "default" && !a.label.trim().is_empty())
        .collect();
    if !extra_actions.is_empty() {
        let actions_row = gtk4::Box::new(Orientation::Horizontal, 6);
        actions_row.set_margin_top(2);
        for action in extra_actions {
            let btn = Button::with_label(&action.label);
            btn.add_css_class("notif-action-btn");
            let tx = tx.clone();
            let id = item.id;
            let key = action.key.clone();
            let resident = item.resident;
            btn.connect_clicked(move |_| {
                let _ = tx.try_send(NotifMsg::InvokeAction {
                    id,
                    key: key.clone(),
                    resident,
                });
            });
            actions_row.append(&btn);
        }
        content.append(&actions_row);
    }

    top_row.append(&content);
    card.append(&top_row);
    card
}

fn sync_header_ui(widgets: &ViewWidgets, state: &NotifState) {
    if state.dnd {
        widgets.dnd_btn.set_label("󰂛  DND");
        widgets
            .dnd_btn
            .set_css_classes(&["cc-chip", "amber", "on"]);
    } else {
        widgets.dnd_btn.set_label("󰂚  DND");
        widgets.dnd_btn.set_css_classes(&["cc-chip"]);
    }
    widgets.dnd_btn.set_sensitive(!state.dnd_busy);
    let show_clear = !state.daemon_ok || state.history_enabled;
    widgets.clear_btn.set_visible(show_clear);
    widgets
        .clear_btn
        .set_sensitive(state.daemon_ok && state.history_enabled && !state.items.is_empty());
}

fn rebuild_list(widgets: &ViewWidgets, state: &NotifState, tx: &async_channel::Sender<NotifMsg>) {
    let vadj = widgets.scroll.vadjustment();
    let prev_val = vadj.value();

    while let Some(child) = widgets.list_box.first_child() {
        widgets.list_box.remove(&child);
    }

    if !state.daemon_ok {
        widgets.list_box.append(&build_empty_state(
            "󰂛",
            tr(
                "Notification daemon is not running",
                "Демон уведомлений не запущен",
            ),
        ));
        return;
    }

    if !state.history_enabled {
        widgets.list_box.append(&build_empty_state(
            "󰂛",
            tr(
                "Notification history is disabled in Settings (Panel → Notifications)",
                "История уведомлений отключена в настройках (Панель → Уведомления)",
            ),
        ));
        return;
    }

    if state.items.is_empty() {
        widgets.list_box.append(&build_empty_state(
            "󰂚",
            tr("No notifications", "Нет уведомлений"),
        ));
        return;
    }

    let now_secs = current_unix_secs();
    let lang = Lang::get();
    for item in &state.items {
        widgets
            .list_box
            .append(&build_notification_card(item, now_secs, lang, tx));
    }

    let vadj_weak = vadj.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(vadj) = vadj_weak.upgrade() {
            let max_val = (vadj.upper() - vadj.page_size()).max(0.0);
            vadj.set_value(prev_val.min(max_val));
        }
    });
}

fn build_widgets(tx: &async_channel::Sender<NotifMsg>) -> (gtk4::Box, ViewWidgets) {
    let root = gtk4::Box::new(Orientation::Vertical, 10);
    root.add_css_class("popup-container");
    root.set_size_request(390, -1);

    // Header
    let header = gtk4::Box::new(Orientation::Horizontal, 8);
    header.set_valign(Align::Center);

    let back_btn = Button::with_label(tr("‹ Back", "‹ Назад"));
    back_btn.add_css_class("back-btn");
    back_btn.set_valign(Align::Center);
    {
        let tx = tx.clone();
        back_btn.connect_clicked(move |_| {
            let _ = tx.try_send(NotifMsg::Back);
        });
    }

    let title_lbl = Label::new(Some(tr("Notifications", "Уведомления")));
    title_lbl.add_css_class("cc-host");
    title_lbl.set_hexpand(true);
    title_lbl.set_xalign(0.0);
    title_lbl.set_valign(Align::Center);

    let dnd_btn = Button::with_label("󰂚  DND");
    dnd_btn.add_css_class("cc-chip");
    dnd_btn.set_valign(Align::Center);
    {
        let tx = tx.clone();
        dnd_btn.connect_clicked(move |_| {
            let _ = tx.try_send(NotifMsg::ToggleDnd);
        });
    }

    let clear_btn = Button::with_label(tr("Clear", "Очистить"));
    clear_btn.add_css_class("cc-chip");
    clear_btn.set_valign(Align::Center);
    clear_btn.set_sensitive(false);
    {
        let tx = tx.clone();
        clear_btn.connect_clicked(move |_| {
            let _ = tx.try_send(NotifMsg::ClearAll);
        });
    }

    header.append(&back_btn);
    header.append(&title_lbl);
    header.append(&dnd_btn);
    header.append(&clear_btn);
    root.append(&header);

    // Notifications list
    let scroll = gtk4::ScrolledWindow::new();
    scroll.add_css_class("list-scroll");
    scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::External);
    scroll.set_overlay_scrolling(false);
    scroll.set_propagate_natural_height(true);
    scroll.set_min_content_height(300);
    scroll.set_max_content_height(360);
    scroll.set_vexpand(true);

    let list_box = gtk4::Box::new(Orientation::Vertical, 6);
    let loading = Label::new(Some(tr("Loading…", "Загрузка…")));
    loading.add_css_class("notif-empty");
    loading.set_halign(Align::Center);
    loading.set_valign(Align::Center);
    loading.set_vexpand(true);
    loading.set_margin_top(48);
    list_box.append(&loading);

    scroll.set_child(Some(&list_box));
    root.append(&scroll);

    let widgets = ViewWidgets {
        dnd_btn,
        clear_btn,
        scroll,
        list_box,
    };

    (root, widgets)
}

pub fn build_notifications_view<FNav, FClose>(
    nav_cb: FNav,
    _close_cb: FClose,
) -> (gtk4::Box, i32, i32)
where
    FNav: Fn(&str) + 'static + Clone,
    FClose: Fn() + 'static + Clone,
{
    let (tx, rx) = async_channel::unbounded::<NotifMsg>();
    let (root, widgets) = build_widgets(&tx);

    let (worker_tx, worker_rx) = channel::<NotifWorkerCmd>();
    let poll_in_flight = Arc::new(AtomicBool::new(false));
    let poll_guard = Arc::clone(&poll_in_flight);
    let worker_out_tx = tx.clone();

    std::thread::spawn(move || {
        while let Ok(cmd) = worker_rx.recv() {
            match cmd {
                NotifWorkerCmd::InitialLoad => {
                    let result = inerium_tools::notifications::list_notifications();
                    if let Ok((ref status, _)) = result
                        && status.unread > 0
                    {
                        let _ = inerium_tools::notifications::mark_all_read();
                    }
                    if worker_out_tx
                        .send_blocking(NotifMsg::Loaded {
                            is_initial: true,
                            result,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                NotifWorkerCmd::Poll => {
                    let result = inerium_tools::notifications::list_notifications();
                    poll_guard.store(false, Ordering::Release);
                    if worker_out_tx
                        .send_blocking(NotifMsg::Loaded {
                            is_initial: false,
                            result,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                NotifWorkerCmd::SetDnd(enabled) => {
                    let res = inerium_tools::tools::dnd::set_dnd(enabled);
                    if worker_out_tx
                        .send_blocking(NotifMsg::DndUpdated(res))
                        .is_err()
                    {
                        break;
                    }
                }
                NotifWorkerCmd::Dismiss(id) => {
                    let _ = inerium_tools::notifications::dismiss_notification(id);
                }
                NotifWorkerCmd::ClearAll => {
                    let _ = inerium_tools::notifications::clear_all();
                }
                NotifWorkerCmd::InvokeAction { id, key } => {
                    let _ = inerium_tools::notifications::invoke_action(id, &key);
                }
            }
        }
    });

    let mut state = NotifState {
        dnd: false,
        dnd_busy: false,
        daemon_ok: true,
        history_enabled: true,
        loaded_once: false,
        items: Vec::new(),
        last_sig: Vec::new(),
        poll_in_flight,
        worker_tx,
        nav_cb: Box::new(nav_cb),
    };

    let _ = state.worker_tx.send(NotifWorkerCmd::InitialLoad);

    {
        let tx = tx.clone();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                match msg {
                    NotifMsg::Back => {
                        (state.nav_cb)("control");
                    }
                    NotifMsg::ToggleDnd => {
                        if state.dnd_busy {
                            continue;
                        }
                        state.dnd_busy = true;
                        sync_header_ui(&widgets, &state);
                        let _ = state.worker_tx.send(NotifWorkerCmd::SetDnd(!state.dnd));
                    }
                    NotifMsg::DndUpdated(res) => {
                        state.dnd_busy = false;
                        if let Ok(enabled) = res {
                            state.dnd = enabled;
                        }
                        sync_header_ui(&widgets, &state);
                    }
                    NotifMsg::ClearAll => {
                        if state.items.is_empty() {
                            continue;
                        }
                        state.items.clear();
                        state.last_sig.clear();
                        sync_header_ui(&widgets, &state);
                        rebuild_list(&widgets, &state, &tx);
                        let _ = state.worker_tx.send(NotifWorkerCmd::ClearAll);
                    }
                    NotifMsg::Dismiss(id) => {
                        state.items.retain(|item| item.id != id);
                        state.last_sig = compute_sig(&state.items);
                        sync_header_ui(&widgets, &state);
                        rebuild_list(&widgets, &state, &tx);
                        let _ = state.worker_tx.send(NotifWorkerCmd::Dismiss(id));
                    }
                    NotifMsg::InvokeAction { id, key, resident } => {
                        let _ = state
                            .worker_tx
                            .send(NotifWorkerCmd::InvokeAction { id, key });
                        if !resident {
                            state.items.retain(|item| item.id != id);
                            state.last_sig = compute_sig(&state.items);
                            sync_header_ui(&widgets, &state);
                            rebuild_list(&widgets, &state, &tx);
                        }
                    }
                    NotifMsg::Poll => {
                        if state
                            .poll_in_flight
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                            && state.worker_tx.send(NotifWorkerCmd::Poll).is_err()
                        {
                            state.poll_in_flight.store(false, Ordering::Release);
                        }
                    }
                    NotifMsg::Loaded { is_initial, result } => {
                        let first_load = !state.loaded_once || is_initial;
                        state.loaded_once = true;
                        match result {
                            Ok((status, items)) => {
                                let new_sig = compute_sig(&items);
                                let list_changed = first_load
                                    || !state.daemon_ok
                                    || state.history_enabled != status.history_enabled
                                    || state.last_sig != new_sig;
                                let header_changed = list_changed || state.dnd != status.dnd;
                                state.daemon_ok = true;
                                state.dnd = status.dnd;
                                state.history_enabled = status.history_enabled;
                                state.items = items;
                                state.last_sig = new_sig;
                                if header_changed {
                                    sync_header_ui(&widgets, &state);
                                }
                                if list_changed {
                                    rebuild_list(&widgets, &state, &tx);
                                }
                            }
                            Err(_) => {
                                let changed = first_load || state.daemon_ok;
                                state.daemon_ok = false;
                                state.items.clear();
                                state.last_sig.clear();
                                if changed {
                                    sync_header_ui(&widgets, &state);
                                    rebuild_list(&widgets, &state, &tx);
                                }
                            }
                        }
                    }
                }
            }
        });
    }

    // Periodic polling while popup is mapped
    let root_weak = root.downgrade();
    let tx_timer = tx.clone();
    let timer_id: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let timer_id_cb = Rc::clone(&timer_id);
    let source_id = glib::timeout_add_local(Duration::from_secs(2), move || {
        let Some(r) = root_weak.upgrade() else {
            timer_id_cb.borrow_mut().take();
            return glib::ControlFlow::Break;
        };
        if r.is_mapped()
            && let Err(async_channel::TrySendError::Closed(_)) = tx_timer.try_send(NotifMsg::Poll)
        {
            timer_id_cb.borrow_mut().take();
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
    *timer_id.borrow_mut() = Some(source_id);

    root.connect_destroy(move |_| {
        if let Some(id) = timer_id.borrow_mut().take() {
            id.remove();
        }
        tx.close();
    });

    (root, 390, 440)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_relative_time_handles_all_buckets() {
        assert_eq!(format_relative_time(0, 1000, Lang::En), "");
        assert_eq!(format_relative_time(0, 1000, Lang::Ru), "");
        assert_eq!(format_relative_time(1200, 1000, Lang::En), "just now");
        assert_eq!(format_relative_time(1200, 1000, Lang::Ru), "только что");
        assert_eq!(format_relative_time(970, 1000, Lang::En), "just now");
        assert_eq!(format_relative_time(970, 1000, Lang::Ru), "только что");
        assert_eq!(format_relative_time(700, 1000, Lang::En), "5m ago");
        assert_eq!(format_relative_time(700, 1000, Lang::Ru), "5 мин");
        assert_eq!(format_relative_time(1000, 1000 + 7200, Lang::En), "2h ago");
        assert_eq!(format_relative_time(1000, 1000 + 7200, Lang::Ru), "2 ч");
        assert_eq!(format_relative_time(1000, 1000 + 172800, Lang::En), "2d ago");
        assert_eq!(format_relative_time(1000, 1000 + 172800, Lang::Ru), "2 д");
    }

    #[test]
    fn strip_notification_markup_cleans_tags_and_entities() {
        assert_eq!(
            strip_notification_markup("<b>Hello</b> <i>world</i> <u>!</u>"),
            "Hello world !"
        );
        assert_eq!(
            strip_notification_markup(
                "<a href=\"https://example.com\">link</a> <span color=\"#fff\">text</span>"
            ),
            "link text"
        );
        assert_eq!(
            strip_notification_markup("line1<br>line2<br/>line3<BR />line4"),
            "line1\nline2\nline3\nline4"
        );
        assert_eq!(
            strip_notification_markup("&amp; &lt; &gt; &quot; &apos; &amp;lt;"),
            "& < > \" ' &lt;"
        );
        assert_eq!(
            strip_notification_markup("unclosed <b tag"),
            "unclosed <b tag"
        );
        assert_eq!(
            strip_notification_markup("a < 3 and b > 1"),
            "a < 3 and b > 1"
        );
    }
}
