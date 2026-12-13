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
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gdk4::{Key, ModifierType};
use gtk4::prelude::*;
use gtk4::{
    Align, ContentFit, EventControllerKey, FlowBox, GestureClick, Image, Label, Orientation,
    Picture, PolicyType, ScrolledWindow, SelectionMode, Widget,
};
use inerium_i18n::tr;

use super::clipboard::{
    ClipboardEntry, copy_clipboard_entry, delete_clipboard_entry, filter_clipboard_entries,
    list_clipboard_entries, resolve_image_entry,
};
use super::desktop::{
    DesktopApp, extract_exec_bin, filter_and_sort_apps, history_file_path, launch_desktop_app,
    load_history_from, scan_desktop_apps,
};
use super::windows::{WindowEntry, filter_and_sort_windows, focus_window, list_windows};
use super::{
    LauncherMode, bump_history_in_memory, get_cached_snapshot, is_index_initialized,
    parse_launcher_query, refresh_index_async,
};

const DRUN_RENDER_LIMIT: usize = 60;
const MODAL_HEIGHT: i32 = 480;

enum LauncherMsg {
    DrunLoaded {
        apps: Vec<DesktopApp>,
        history: HashMap<String, u32>,
        has_novpn: bool,
    },
    WindowsLoaded(Vec<WindowEntry>),
    ClipboardLoaded(Vec<ClipboardEntry>),
    ThumbnailReady {
        id: String,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        label: String,
    },
}

enum ResultsContainer {
    List(gtk4::Box),
    Grid(FlowBox),
}

impl ResultsContainer {
    fn widget(&self) -> &Widget {
        match self {
            Self::List(b) => b.upcast_ref(),
            Self::Grid(g) => g.upcast_ref(),
        }
    }

    fn clear(&self) {
        match self {
            Self::List(b) => {
                while let Some(child) = b.first_child() {
                    b.remove(&child);
                }
            }
            Self::Grid(g) => {
                while let Some(child) = g.first_child() {
                    g.remove(&child);
                }
            }
        }
    }
}

struct LauncherUiState {
    mode: LauncherMode,
    apps: Vec<DesktopApp>,
    history: HashMap<String, u32>,
    has_novpn: bool,
    windows: Vec<WindowEntry>,
    clipboard: Vec<ClipboardEntry>,
    filtered_indices: Vec<usize>,
    selected_idx: usize,
    row_widgets: Vec<Widget>,
    image_targets: HashMap<String, (glib::WeakRef<Picture>, glib::WeakRef<Label>)>,
    thumbnails: HashMap<String, gdk4::MemoryTexture>,
    loading: bool,
    acted: bool,
}

fn mode_icon(mode: LauncherMode) -> &'static str {
    match mode {
        LauncherMode::Drun => "󰀻",
        LauncherMode::Window => "󱂬",
        LauncherMode::Clipboard => "󰅍",
        LauncherMode::ClipboardImages => "󰋩",
    }
}

fn mode_placeholder(mode: LauncherMode) -> &'static str {
    match mode {
        LauncherMode::Drun => tr("Search applications…", "Поиск приложений…"),
        LauncherMode::Window => tr("Search open windows…", "Поиск открытых окон…"),
        LauncherMode::Clipboard => tr("Search clipboard history…", "Поиск в истории буфера…"),
        LauncherMode::ClipboardImages => {
            tr("Search screenshot gallery…", "Поиск в галерее скриншотов…")
        }
    }
}

fn mode_footer_text(mode: LauncherMode, has_novpn: bool) -> &'static str {
    match mode {
        LauncherMode::Drun if has_novpn => tr(
            "Enter: Launch · Shift+Enter: noVPN · Esc: Close",
            "Enter: Запуск · Shift+Enter: noVPN · Esc: Закрыть",
        ),
        LauncherMode::Drun => tr("Enter: Launch · Esc: Close", "Enter: Запуск · Esc: Закрыть"),
        LauncherMode::Window => tr(
            "Enter: Focus · Tab / ↑↓: Navigate · Esc: Close",
            "Enter: Переключить · Tab / ↑↓: Навигация · Esc: Закрыть",
        ),
        LauncherMode::Clipboard | LauncherMode::ClipboardImages => tr(
            "Enter: Copy · Shift+Del: Delete · Esc: Close",
            "Enter: Копировать · Shift+Del: Удалить · Esc: Закрыть",
        ),
    }
}

fn resolve_window_icon(win: &WindowEntry, apps: &[DesktopApp]) -> String {
    let class_lower = win.class.trim().to_lowercase();
    let init_lower = win.initial_class.trim().to_lowercase();

    for app in apps {
        let id_stem = app.id.strip_suffix(".desktop").unwrap_or(&app.id).to_lowercase();
        let name_lower = app.name_en.to_lowercase();
        let bin_lower = extract_exec_bin(&app.exec).to_lowercase();
        if !app.icon.trim().is_empty()
            && ((!class_lower.is_empty()
                && (id_stem == class_lower
                    || name_lower == class_lower
                    || bin_lower == class_lower))
                || (!init_lower.is_empty()
                    && (id_stem == init_lower
                        || name_lower == init_lower
                        || bin_lower == init_lower)))
        {
            return app.icon.clone();
        }
    }

    if !class_lower.is_empty()
        && let Some(display) = gdk4::Display::default()
    {
        let theme = gtk4::IconTheme::for_display(&display);
        if theme.has_icon(&class_lower) {
            return class_lower;
        }
    }

    "window".to_string()
}

fn scroll_widget_into_view(scroll: &ScrolledWindow, container: &ResultsContainer, widget: &Widget) {
    let Some(bounds) = widget.compute_bounds(container.widget()) else {
        return;
    };
    let vadj = scroll.vadjustment();
    let page = vadj.page_size();
    let cur = vadj.value();
    let top = f64::from(bounds.y());
    let bottom = top + f64::from(bounds.height());

    if top < cur {
        vadj.set_value(top);
    } else if page > 0.0 && bottom > cur + page {
        vadj.set_value((bottom - page).max(0.0));
    }
}

fn update_selection(
    state: &Rc<RefCell<LauncherUiState>>,
    scroll: &ScrolledWindow,
    container: &ResultsContainer,
    new_idx: usize,
) {
    let (prev_widget, next_widget) = {
        let mut st = state.borrow_mut();
        let len = st.row_widgets.len();
        if len == 0 {
            st.selected_idx = 0;
            return;
        }
        let clamped = new_idx.min(len.saturating_sub(1));
        let prev = st.row_widgets.get(st.selected_idx).cloned();
        st.selected_idx = clamped;
        let next = st.row_widgets.get(clamped).cloned();
        (prev, next)
    };

    if let Some(w) = prev_widget {
        w.remove_css_class("selected");
    }
    if let Some(w) = next_widget {
        w.add_css_class("selected");
        scroll_widget_into_view(scroll, container, &w);
    }
}

fn move_selection(
    state: &Rc<RefCell<LauncherUiState>>,
    scroll: &ScrolledWindow,
    container: &ResultsContainer,
    delta: isize,
) {
    let (len, cur) = {
        let st = state.borrow();
        (st.row_widgets.len(), st.selected_idx)
    };
    if len == 0 {
        return;
    }
    let next = if delta < 0 {
        let step = delta.unsigned_abs();
        if cur >= step {
            cur - step
        } else if step > 1 && cur > 0 {
            0
        } else {
            len.saturating_sub(1)
        }
    } else {
        let step = delta as usize;
        if cur + step < len {
            cur + step
        } else if step > 1 && cur + 1 < len {
            len - 1
        } else {
            0
        }
    };
    update_selection(state, scroll, container, next);
}

fn attach_row_click<F>(widget: &Widget, idx: usize, on_activate: F)
where
    F: Fn(usize) + 'static,
{
    let gesture = GestureClick::new();
    gesture.set_button(1);
    gesture.connect_released(move |_, _, _, _| {
        on_activate(idx);
    });
    widget.add_controller(gesture);
}

fn make_empty_label(text: &str) -> Label {
    let lbl = Label::new(Some(text));
    lbl.add_css_class("launcher-empty");
    lbl.set_halign(Align::Center);
    lbl.set_valign(Align::Center);
    lbl.set_vexpand(true);
    lbl.set_margin_top(48);
    lbl.set_margin_bottom(48);
    lbl
}

fn make_app_row(app: &DesktopApp, selected: bool) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 10);
    row.add_css_class("launcher-row");
    if selected {
        row.add_css_class("selected");
    }
    row.set_focusable(false);

    let icon_name = if app.icon.trim().is_empty() {
        "application-x-executable"
    } else {
        app.icon.as_str()
    };
    let icon = Image::from_icon_name(icon_name);
    icon.set_pixel_size(28);
    icon.set_focusable(false);

    let text_col = gtk4::Box::new(Orientation::Vertical, 1);
    text_col.set_hexpand(true);
    text_col.set_valign(Align::Center);

    let title = Label::new(Some(&app.name));
    title.add_css_class("launcher-row-title");
    title.set_halign(Align::Start);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    title.set_single_line_mode(true);
    text_col.append(&title);

    let subtitle_text = if !app.generic_name.trim().is_empty() {
        app.generic_name.as_str()
    } else {
        app.comment.as_str()
    };
    if !subtitle_text.trim().is_empty() {
        let sub = Label::new(Some(subtitle_text));
        sub.add_css_class("launcher-row-sub");
        sub.set_halign(Align::Start);
        sub.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        sub.set_single_line_mode(true);
        text_col.append(&sub);
    }

    row.append(&icon);
    row.append(&text_col);
    row
}

fn make_window_row(win: &WindowEntry, icon_name: &str, selected: bool) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 10);
    row.add_css_class("launcher-row");
    if selected {
        row.add_css_class("selected");
    }
    row.set_focusable(false);

    let icon = Image::from_icon_name(icon_name);
    icon.set_pixel_size(26);
    icon.set_focusable(false);

    let text_col = gtk4::Box::new(Orientation::Vertical, 1);
    text_col.set_hexpand(true);
    text_col.set_valign(Align::Center);

    let title_str = if win.title.trim().is_empty() {
        win.class.as_str()
    } else {
        win.title.as_str()
    };
    let title = Label::new(Some(title_str));
    title.add_css_class("launcher-row-title");
    title.set_halign(Align::Start);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    title.set_single_line_mode(true);

    let ws_label = if win.workspace_name.trim().is_empty() {
        format!("WS {}", win.workspace_id)
    } else {
        format!("WS {}", win.workspace_name)
    };
    let sub_str = if win.class.trim().is_empty() {
        ws_label
    } else {
        format!("{} · {ws_label}", win.class)
    };
    let sub = Label::new(Some(&sub_str));
    sub.add_css_class("launcher-row-sub");
    sub.set_halign(Align::Start);
    sub.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    sub.set_single_line_mode(true);

    text_col.append(&title);
    text_col.append(&sub);
    row.append(&icon);
    row.append(&text_col);
    row
}

fn make_delete_button<F>(on_delete: F) -> gtk4::Button
where
    F: Fn() + 'static,
{
    let btn = gtk4::Button::with_label("✕");
    btn.add_css_class("launcher-del-btn");
    btn.set_focusable(false);
    btn.set_valign(Align::Center);
    btn.connect_clicked(move |_| {
        on_delete();
    });
    btn
}

fn make_clipboard_row<F>(
    entry: &ClipboardEntry,
    selected: bool,
    cached_tex: Option<&gdk4::MemoryTexture>,
    on_delete: F,
) -> (gtk4::Box, gtk4::Box, Option<(Picture, Label)>)
where
    F: Fn() + 'static,
{
    let row = gtk4::Box::new(Orientation::Horizontal, 8);
    row.add_css_class("launcher-row");
    if selected {
        row.add_css_class("selected");
    }
    row.set_focusable(false);

    let content_box = gtk4::Box::new(Orientation::Horizontal, 10);
    content_box.set_hexpand(true);
    content_box.set_focusable(false);

    let mut target = None;
    if entry.is_image {
        let pic = Picture::new();
        pic.add_css_class("launcher-thumb");
        pic.set_size_request(40, 40);
        pic.set_content_fit(ContentFit::Cover);
        pic.set_can_shrink(true);
        pic.set_focusable(false);
        if let Some(tex) = cached_tex {
            pic.set_paintable(Some(tex));
        }
        content_box.append(&pic);

        let lbl = Label::new(Some(&entry.preview));
        lbl.add_css_class("launcher-row-title");
        lbl.set_hexpand(true);
        lbl.set_halign(Align::Start);
        lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        lbl.set_single_line_mode(true);
        content_box.append(&lbl);

        target = Some((pic, lbl));
    } else {
        let icon = Image::from_icon_name("edit-copy-symbolic");
        icon.set_pixel_size(20);
        icon.set_focusable(false);
        content_box.append(&icon);

        let lbl = Label::new(Some(&entry.preview));
        lbl.add_css_class("launcher-row-title");
        lbl.set_hexpand(true);
        lbl.set_halign(Align::Start);
        lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        lbl.set_single_line_mode(true);
        content_box.append(&lbl);
    }

    let del_btn = make_delete_button(on_delete);
    row.append(&content_box);
    row.append(&del_btn);
    (row, content_box, target)
}

fn make_clipboard_tile<F>(
    entry: &ClipboardEntry,
    selected: bool,
    cached_tex: Option<&gdk4::MemoryTexture>,
    on_delete: F,
) -> (gtk4::Box, Picture, Label)
where
    F: Fn() + 'static,
{
    let tile = gtk4::Box::new(Orientation::Vertical, 6);
    tile.add_css_class("launcher-tile");
    if selected {
        tile.add_css_class("selected");
    }
    tile.set_focusable(false);

    let pic = Picture::new();
    pic.add_css_class("launcher-thumb");
    pic.set_size_request(176, 108);
    pic.set_content_fit(ContentFit::Contain);
    pic.set_can_shrink(true);
    pic.set_focusable(false);
    if let Some(tex) = cached_tex {
        pic.set_paintable(Some(tex));
    }

    let bottom = gtk4::Box::new(Orientation::Horizontal, 4);
    let lbl = Label::new(Some(&entry.preview));
    lbl.add_css_class("launcher-row-sub");
    lbl.set_hexpand(true);
    lbl.set_halign(Align::Start);
    lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    lbl.set_single_line_mode(true);

    let del_btn = make_delete_button(on_delete);
    bottom.append(&lbl);
    bottom.append(&del_btn);

    tile.append(&pic);
    tile.append(&bottom);
    (tile, pic, lbl)
}

fn rebuild_results<FClose>(
    state: &Rc<RefCell<LauncherUiState>>,
    query_raw: &str,
    novpn_badge: &Label,
    container: &ResultsContainer,
    close_cb: &Rc<FClose>,
) where
    FClose: Fn() + 'static + Clone,
{
    // Snapshot state without holding RefCell across GTK widget mutations.
    enum RenderSnapshot {
        Loading,
        Apps(Vec<(usize, DesktopApp)>),
        Windows(Vec<(usize, WindowEntry, String)>),
        Clipboard(Vec<(usize, ClipboardEntry, Option<gdk4::MemoryTexture>)>),
    }

    let (mode, snap) = {
        let st = state.borrow();
        let parsed = parse_launcher_query(query_raw, st.has_novpn);
        let novpn_visible = st.mode == LauncherMode::Drun && parsed.novpn_prefix;
        drop(st);

        novpn_badge.set_visible(novpn_visible);

        let st = state.borrow();
        if st.loading {
            (st.mode, RenderSnapshot::Loading)
        } else {
            match st.mode {
                LauncherMode::Drun => {
                    let matched = filter_and_sort_apps(&st.apps, &parsed.term, &st.history);
                    let items: Vec<(usize, DesktopApp)> = matched
                        .into_iter()
                        .take(DRUN_RENDER_LIMIT)
                        .filter_map(|app| {
                            st.apps
                                .iter()
                                .position(|a| a.id == app.id)
                                .map(|idx| (idx, app.clone()))
                        })
                        .collect();
                    (st.mode, RenderSnapshot::Apps(items))
                }
                LauncherMode::Window => {
                    let matched = filter_and_sort_windows(&st.windows, &parsed.term);
                    let items: Vec<(usize, WindowEntry, String)> = matched
                        .into_iter()
                        .filter_map(|win| {
                            st.windows
                                .iter()
                                .position(|w| w.address == win.address)
                                .map(|idx| {
                                    let icon = resolve_window_icon(win, &st.apps);
                                    (idx, win.clone(), icon)
                                })
                        })
                        .collect();
                    (st.mode, RenderSnapshot::Windows(items))
                }
                LauncherMode::Clipboard | LauncherMode::ClipboardImages => {
                    let matched = filter_clipboard_entries(&st.clipboard, &parsed.term);
                    let items: Vec<(usize, ClipboardEntry, Option<gdk4::MemoryTexture>)> = matched
                        .into_iter()
                        .filter_map(|entry| {
                            st.clipboard
                                .iter()
                                .position(|c| c.id == entry.id)
                                .map(|idx| {
                                    let tex = st.thumbnails.get(&entry.id).cloned();
                                    (idx, entry.clone(), tex)
                                })
                        })
                        .collect();
                    (st.mode, RenderSnapshot::Clipboard(items))
                }
            }
        }
    };

    container.clear();

    let mut new_indices = Vec::new();
    let mut new_widgets: Vec<Widget> = Vec::new();
    let mut new_targets: HashMap<String, (glib::WeakRef<Picture>, glib::WeakRef<Label>)> =
        HashMap::new();

    match snap {
        RenderSnapshot::Loading => {
            let empty = make_empty_label(tr("Loading…", "Загрузка…"));
            match container {
                ResultsContainer::List(b) => b.append(&empty),
                ResultsContainer::Grid(g) => g.insert(&empty, -1),
            }
        }
        RenderSnapshot::Apps(items) => {
            if items.is_empty() {
                if let ResultsContainer::List(b) = container {
                    b.append(&make_empty_label(tr("No applications found", "Приложения не найдены")));
                }
            } else if let ResultsContainer::List(b) = container {
                for (row_pos, (orig_idx, app)) in items.into_iter().enumerate() {
                    let row = make_app_row(&app, row_pos == 0);
                    let st_ref = Rc::clone(state);
                    let close_ref = Rc::clone(close_cb);
                    let novpn_active = novpn_badge.is_visible();
                    attach_row_click(row.upcast_ref(), row_pos, move |idx| {
                        activate_at_index(&st_ref, idx, novpn_active, &*close_ref);
                    });
                    b.append(&row);
                    new_indices.push(orig_idx);
                    new_widgets.push(row.upcast());
                }
            }
        }
        RenderSnapshot::Windows(items) => {
            if items.is_empty() {
                if let ResultsContainer::List(b) = container {
                    b.append(&make_empty_label(tr("No open windows", "Открытых окон нет")));
                }
            } else if let ResultsContainer::List(b) = container {
                for (row_pos, (orig_idx, win, icon)) in items.into_iter().enumerate() {
                    let row = make_window_row(&win, &icon, row_pos == 0);
                    let st_ref = Rc::clone(state);
                    let close_ref = Rc::clone(close_cb);
                    attach_row_click(row.upcast_ref(), row_pos, move |idx| {
                        activate_at_index(&st_ref, idx, false, &*close_ref);
                    });
                    b.append(&row);
                    new_indices.push(orig_idx);
                    new_widgets.push(row.upcast());
                }
            }
        }
        RenderSnapshot::Clipboard(items) => {
            if items.is_empty() {
                let msg = if mode == LauncherMode::ClipboardImages {
                    tr("No clipboard images", "Нет изображений в буфере")
                } else {
                    tr("Clipboard history is empty", "История буфера пуста")
                };
                let empty = make_empty_label(msg);
                match container {
                    ResultsContainer::List(b) => b.append(&empty),
                    ResultsContainer::Grid(g) => g.insert(&empty, -1),
                }
            } else {
                for (row_pos, (orig_idx, entry, cached_tex)) in items.into_iter().enumerate() {
                    let entry_id = entry.id.clone();
                    let entry_raw = entry.raw_line.clone();
                    let st_del = Rc::clone(state);
                    let badge_del = novpn_badge.clone();
                    let close_del = Rc::clone(close_cb);

                    match container {
                        ResultsContainer::List(b) => {
                            let b_clone = b.clone();
                            let query_str = query_raw.to_string();
                            let (row, content_box, target) = make_clipboard_row(
                                &entry,
                                row_pos == 0,
                                cached_tex.as_ref(),
                                move || {
                                    delete_entry_by_id(
                                        &st_del,
                                        &entry_id,
                                        &entry_raw,
                                        &query_str,
                                        &badge_del,
                                        &ResultsContainer::List(b_clone.clone()),
                                        &close_del,
                                    );
                                },
                            );
                            if let Some((pic, lbl)) = target {
                                new_targets
                                    .insert(entry.id.clone(), (pic.downgrade(), lbl.downgrade()));
                            }
                            let st_act = Rc::clone(state);
                            let close_act = Rc::clone(close_cb);
                            attach_row_click(content_box.upcast_ref(), row_pos, move |idx| {
                                activate_at_index(&st_act, idx, false, &*close_act);
                            });
                            b.append(&row);
                            new_indices.push(orig_idx);
                            new_widgets.push(row.upcast());
                        }
                        ResultsContainer::Grid(g) => {
                            let g_clone = g.clone();
                            let query_str = query_raw.to_string();
                            let (tile, pic, lbl) = make_clipboard_tile(
                                &entry,
                                row_pos == 0,
                                cached_tex.as_ref(),
                                move || {
                                    delete_entry_by_id(
                                        &st_del,
                                        &entry_id,
                                        &entry_raw,
                                        &query_str,
                                        &badge_del,
                                        &ResultsContainer::Grid(g_clone.clone()),
                                        &close_del,
                                    );
                                },
                            );
                            new_targets
                                .insert(entry.id.clone(), (pic.downgrade(), lbl.downgrade()));
                            let st_act = Rc::clone(state);
                            let close_act = Rc::clone(close_cb);
                            attach_row_click(pic.upcast_ref(), row_pos, move |idx| {
                                activate_at_index(&st_act, idx, false, &*close_act);
                            });
                            let st_act_lbl = Rc::clone(state);
                            let close_act_lbl = Rc::clone(close_cb);
                            attach_row_click(lbl.upcast_ref(), row_pos, move |idx| {
                                activate_at_index(&st_act_lbl, idx, false, &*close_act_lbl);
                            });
                            g.insert(&tile, -1);
                            new_indices.push(orig_idx);
                            new_widgets.push(tile.upcast());
                        }
                    }
                }
            }
        }
    }

    let mut st = state.borrow_mut();
    st.filtered_indices = new_indices;
    st.selected_idx = 0;
    st.row_widgets = new_widgets;
    st.image_targets = new_targets;
}

fn delete_entry_by_id<FClose>(
    state: &Rc<RefCell<LauncherUiState>>,
    id: &str,
    raw_line: &str,
    query_raw: &str,
    novpn_badge: &Label,
    container: &ResultsContainer,
    close_cb: &Rc<FClose>,
) where
    FClose: Fn() + 'static + Clone,
{
    {
        let mut st = state.borrow_mut();
        st.clipboard.retain(|e| e.id != id);
        st.thumbnails.remove(id);
    }
    let id_bg = id.to_string();
    let raw_bg = raw_line.to_string();
    std::thread::spawn(move || {
        let _ = delete_clipboard_entry(&raw_bg, &id_bg);
    });
    rebuild_results(state, query_raw, novpn_badge, container, close_cb);
}

fn activate_at_index<FClose>(
    state: &Rc<RefCell<LauncherUiState>>,
    visible_idx: usize,
    use_novpn: bool,
    close_cb: &FClose,
) where
    FClose: Fn() + 'static,
{
    enum PendingAction {
        App(Box<DesktopApp>, bool),
        Window(String),
        Clipboard(String),
    }

    let action = {
        let mut st = state.borrow_mut();
        if st.acted {
            return;
        }
        let Some(&orig_idx) = st.filtered_indices.get(visible_idx) else {
            return;
        };
        let act = match st.mode {
            LauncherMode::Drun => st
                .apps
                .get(orig_idx)
                .cloned()
                .map(|app| PendingAction::App(Box::new(app), use_novpn)),
            LauncherMode::Window => st
                .windows
                .get(orig_idx)
                .map(|w| PendingAction::Window(w.address.clone())),
            LauncherMode::Clipboard | LauncherMode::ClipboardImages => st
                .clipboard
                .get(orig_idx)
                .map(|c| PendingAction::Clipboard(c.id.clone())),
        };
        if act.is_some() {
            st.acted = true;
        }
        act
    };

    let Some(act) = action else {
        return;
    };

    close_cb();

    match act {
        PendingAction::App(app, novpn) => {
            bump_history_in_memory(&app.id);
            std::thread::spawn(move || {
                let _ = launch_desktop_app(&app, novpn);
            });
        }
        PendingAction::Window(address) => {
            std::thread::spawn(move || {
                let _ = focus_window(&address);
            });
        }
        PendingAction::Clipboard(id) => {
            std::thread::spawn(move || {
                let _ = copy_clipboard_entry(&id);
            });
        }
    }
}

fn spawn_thumbnail_worker(
    entries: Vec<ClipboardEntry>,
    stop_flag: Arc<AtomicBool>,
    tx: async_channel::Sender<LauncherMsg>,
) {
    std::thread::spawn(move || {
        for entry in entries {
            if stop_flag.load(Ordering::Acquire) {
                return;
            }
            if !entry.is_image {
                continue;
            }
            let Some((thumb_path, label)) = resolve_image_entry(&entry) else {
                continue;
            };
            if stop_flag.load(Ordering::Acquire) {
                return;
            }
            let Ok(img) = image::open(&thumb_path) else {
                continue;
            };
            let rgba_img = img.to_rgba8();
            let width = rgba_img.width();
            let height = rgba_img.height();
            let rgba = rgba_img.into_raw();
            if tx
                .send_blocking(LauncherMsg::ThumbnailReady {
                    id: entry.id,
                    width,
                    height,
                    rgba,
                    label,
                })
                .is_err()
            {
                return;
            }
        }
    });
}

/// Builds the Layer-Shell modal launcher view for the requested [`LauncherMode`].
pub fn build_launcher_view<FClose>(mode: LauncherMode, close_cb: FClose) -> (gtk4::Box, i32, i32)
where
    FClose: Fn() + 'static + Clone,
{
    let close_rc = Rc::new(close_cb);
    let modal_w = match mode {
        LauncherMode::Drun | LauncherMode::Window => 620,
        LauncherMode::Clipboard | LauncherMode::ClipboardImages => 680,
    };

    let (cached_apps, cached_history, cached_novpn) = get_cached_snapshot();
    let drun_ready = mode != LauncherMode::Drun || is_index_initialized();
    let initial_loading = match mode {
        LauncherMode::Drun => !drun_ready,
        LauncherMode::Window | LauncherMode::Clipboard | LauncherMode::ClipboardImages => true,
    };

    let stop_flag = Arc::new(AtomicBool::new(false));
    let state = Rc::new(RefCell::new(LauncherUiState {
        mode,
        apps: cached_apps,
        history: cached_history,
        has_novpn: cached_novpn,
        windows: Vec::new(),
        clipboard: Vec::new(),
        filtered_indices: Vec::new(),
        selected_idx: 0,
        row_widgets: Vec::new(),
        image_targets: HashMap::new(),
        thumbnails: HashMap::new(),
        loading: initial_loading,
        acted: false,
    }));

    let root = gtk4::Box::new(Orientation::Vertical, 0);
    root.add_css_class("launcher-backdrop");
    root.set_hexpand(true);
    root.set_vexpand(true);
    root.set_halign(Align::Fill);
    root.set_valign(Align::Fill);

    let modal = gtk4::Box::new(Orientation::Vertical, 10);
    modal.add_css_class("launcher-modal");
    modal.set_size_request(modal_w, MODAL_HEIGHT);
    modal.set_hexpand(false);
    modal.set_vexpand(false);
    modal.set_halign(Align::Center);
    modal.set_valign(Align::Center);

    // Top search bar
    let inputbar = gtk4::Box::new(Orientation::Horizontal, 8);
    inputbar.add_css_class("launcher-inputbar");

    let mode_ico = Label::new(Some(mode_icon(mode)));
    mode_ico.add_css_class("launcher-mode-ico");
    mode_ico.set_valign(Align::Center);

    let novpn_badge = Label::new(Some("󰖂 noVPN"));
    novpn_badge.add_css_class("launcher-novpn-badge");
    novpn_badge.set_valign(Align::Center);
    novpn_badge.set_visible(false);

    let entry = gtk4::Entry::new();
    entry.add_css_class("launcher-entry");
    entry.set_hexpand(true);
    entry.set_placeholder_text(Some(mode_placeholder(mode)));

    inputbar.append(&mode_ico);
    inputbar.append(&novpn_badge);
    inputbar.append(&entry);
    modal.append(&inputbar);

    // Results ScrolledWindow
    let scroll = ScrolledWindow::new();
    scroll.add_css_class("launcher-scroll");
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_vexpand(true);

    let container = match mode {
        LauncherMode::ClipboardImages => {
            let flow = FlowBox::new();
            flow.add_css_class("launcher-grid");
            flow.set_min_children_per_line(3);
            flow.set_max_children_per_line(3);
            flow.set_homogeneous(true);
            flow.set_selection_mode(SelectionMode::None);
            flow.set_row_spacing(8);
            flow.set_column_spacing(8);
            flow.set_valign(Align::Start);
            scroll.set_child(Some(&flow));
            ResultsContainer::Grid(flow)
        }
        _ => {
            let list = gtk4::Box::new(Orientation::Vertical, 4);
            list.add_css_class("launcher-list");
            scroll.set_child(Some(&list));
            ResultsContainer::List(list)
        }
    };
    let container_rc = Rc::new(container);
    modal.append(&scroll);

    // Footer
    let footer = Label::new(Some(mode_footer_text(mode, cached_novpn)));
    footer.add_css_class("launcher-footer");
    footer.set_halign(Align::Start);
    modal.append(&footer);

    root.append(&modal);

    // Initial render for Drun (instant from RAM) or loading placeholder
    rebuild_results(&state, "", &novpn_badge, &container_rc, &close_rc);

    // Autofocus Entry after map
    {
        let entry_weak = entry.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(e) = entry_weak.upgrade() {
                e.grab_focus();
            }
        });
    }

    // Live filtering on Entry text changes
    {
        let st_ref = Rc::clone(&state);
        let badge_ref = novpn_badge.clone();
        let cont_ref = Rc::clone(&container_rc);
        let close_ref = Rc::clone(&close_rc);
        entry.connect_changed(move |e| {
            let text = e.text();
            rebuild_results(&st_ref, text.as_str(), &badge_ref, &cont_ref, &close_ref);
        });
    }

    // Async background loading channel
    let (tx, rx) = async_channel::unbounded::<LauncherMsg>();
    {
        let st_ref = Rc::clone(&state);
        let entry_weak = entry.downgrade();
        let badge_ref = novpn_badge.clone();
        let cont_ref = Rc::clone(&container_rc);
        let close_ref = Rc::clone(&close_rc);
        let footer_ref = footer.clone();
        let tx_thumb = tx.clone();
        let stop_thumb = Arc::clone(&stop_flag);

        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                match msg {
                    LauncherMsg::DrunLoaded {
                        apps,
                        history,
                        has_novpn,
                    } => {
                        {
                            let mut st = st_ref.borrow_mut();
                            st.apps = apps;
                            st.history = history;
                            st.has_novpn = has_novpn;
                            st.loading = false;
                        }
                        footer_ref.set_text(mode_footer_text(LauncherMode::Drun, has_novpn));
                        let q = entry_weak
                            .upgrade()
                            .map(|e| e.text().to_string())
                            .unwrap_or_default();
                        rebuild_results(&st_ref, &q, &badge_ref, &cont_ref, &close_ref);
                    }
                    LauncherMsg::WindowsLoaded(windows) => {
                        {
                            let mut st = st_ref.borrow_mut();
                            st.windows = windows;
                            st.loading = false;
                        }
                        let q = entry_weak
                            .upgrade()
                            .map(|e| e.text().to_string())
                            .unwrap_or_default();
                        rebuild_results(&st_ref, &q, &badge_ref, &cont_ref, &close_ref);
                    }
                    LauncherMsg::ClipboardLoaded(entries) => {
                        let entries_for_worker = entries.clone();
                        {
                            let mut st = st_ref.borrow_mut();
                            st.clipboard = entries;
                            st.loading = false;
                        }
                        let q = entry_weak
                            .upgrade()
                            .map(|e| e.text().to_string())
                            .unwrap_or_default();
                        rebuild_results(&st_ref, &q, &badge_ref, &cont_ref, &close_ref);
                        spawn_thumbnail_worker(
                            entries_for_worker,
                            Arc::clone(&stop_thumb),
                            tx_thumb.clone(),
                        );
                    }
                    LauncherMsg::ThumbnailReady {
                        id,
                        width,
                        height,
                        rgba,
                        label,
                    } => {
                        let stride = (width as usize).saturating_mul(4);
                        let texture = gdk4::MemoryTexture::new(
                            width as i32,
                            height as i32,
                            gdk4::MemoryFormat::R8g8b8a8,
                            &glib::Bytes::from_owned(rgba),
                            stride,
                        );
                        let target = {
                            let mut st = st_ref.borrow_mut();
                            st.thumbnails.insert(id.clone(), texture.clone());
                            if let Some(entry) = st.clipboard.iter_mut().find(|e| e.id == id) {
                                entry.preview = label.clone();
                            }
                            st.image_targets.get(&id).cloned()
                        };
                        if let Some((pic_weak, lbl_weak)) = target {
                            if let Some(pic) = pic_weak.upgrade() {
                                pic.set_paintable(Some(&texture));
                            }
                            if let Some(lbl) = lbl_weak.upgrade() {
                                lbl.set_text(&label);
                            }
                        }
                    }
                }
            }
        });
    }

    // Spawn initial background fetch if needed
    match mode {
        LauncherMode::Drun if !drun_ready => {
            let tx_bg = tx.clone();
            std::thread::spawn(move || {
                let apps = scan_desktop_apps();
                let history = load_history_from(&history_file_path());
                let has_novpn = inerium_tools::desktop::command_in_path("novpn");
                let _ = tx_bg.send_blocking(LauncherMsg::DrunLoaded {
                    apps,
                    history,
                    has_novpn,
                });
                refresh_index_async();
            });
        }
        LauncherMode::Drun => {}
        LauncherMode::Window => {
            let tx_bg = tx.clone();
            std::thread::spawn(move || {
                let wins = list_windows();
                let _ = tx_bg.send_blocking(LauncherMsg::WindowsLoaded(wins));
            });
        }
        LauncherMode::Clipboard | LauncherMode::ClipboardImages => {
            let images_only = mode == LauncherMode::ClipboardImages;
            let tx_bg = tx.clone();
            std::thread::spawn(move || {
                let entries = list_clipboard_entries(images_only);
                let _ = tx_bg.send_blocking(LauncherMsg::ClipboardLoaded(entries));
            });
        }
    }

    // Keyboard navigation in Capture phase
    let key_ctrl = EventControllerKey::new();
    key_ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let st_ref = Rc::clone(&state);
        let scroll_ref = scroll.clone();
        let cont_ref = Rc::clone(&container_rc);
        let badge_ref = novpn_badge.clone();
        let entry_ref = entry.clone();
        let close_ref = Rc::clone(&close_rc);

        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            let ctrl = mods.contains(ModifierType::CONTROL_MASK);
            let shift = mods.contains(ModifierType::SHIFT_MASK);
            let is_grid = mode == LauncherMode::ClipboardImages;
            let vert_step: isize = if is_grid { 3 } else { 1 };

            match key {
                Key::Escape => {
                    close_ref();
                    glib::Propagation::Stop
                }
                Key::Up => {
                    move_selection(&st_ref, &scroll_ref, &cont_ref, -vert_step);
                    glib::Propagation::Stop
                }
                Key::Down => {
                    move_selection(&st_ref, &scroll_ref, &cont_ref, vert_step);
                    glib::Propagation::Stop
                }
                Key::ISO_Left_Tab => {
                    move_selection(&st_ref, &scroll_ref, &cont_ref, -1);
                    glib::Propagation::Stop
                }
                Key::Tab => {
                    move_selection(&st_ref, &scroll_ref, &cont_ref, 1);
                    glib::Propagation::Stop
                }
                Key::p | Key::P | Key::k | Key::K if ctrl => {
                    move_selection(&st_ref, &scroll_ref, &cont_ref, -vert_step);
                    glib::Propagation::Stop
                }
                Key::n | Key::N | Key::j | Key::J if ctrl => {
                    move_selection(&st_ref, &scroll_ref, &cont_ref, vert_step);
                    glib::Propagation::Stop
                }
                Key::Left if is_grid && entry_ref.text().is_empty() => {
                    move_selection(&st_ref, &scroll_ref, &cont_ref, -1);
                    glib::Propagation::Stop
                }
                Key::Right if is_grid && entry_ref.text().is_empty() => {
                    move_selection(&st_ref, &scroll_ref, &cont_ref, 1);
                    glib::Propagation::Stop
                }
                Key::Return | Key::KP_Enter => {
                    let (selected_idx, has_novpn) = {
                        let st = st_ref.borrow();
                        (st.selected_idx, st.has_novpn)
                    };
                    let parsed = parse_launcher_query(entry_ref.text().as_str(), has_novpn);
                    let use_novpn = parsed.novpn_prefix || (has_novpn && shift);
                    activate_at_index(&st_ref, selected_idx, use_novpn, &*close_ref);
                    glib::Propagation::Stop
                }
                Key::Delete
                    if shift
                        && matches!(
                            mode,
                            LauncherMode::Clipboard | LauncherMode::ClipboardImages
                        ) =>
                {
                    let to_delete = {
                        let st = st_ref.borrow();
                        st.filtered_indices
                            .get(st.selected_idx)
                            .and_then(|&orig_idx| st.clipboard.get(orig_idx))
                            .map(|c| (c.id.clone(), c.raw_line.clone()))
                    };
                    if let Some((id, raw_line)) = to_delete {
                        delete_entry_by_id(
                            &st_ref,
                            &id,
                            &raw_line,
                            entry_ref.text().as_str(),
                            &badge_ref,
                            &cont_ref,
                            &close_ref,
                        );
                    }
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
    }
    root.add_controller(key_ctrl);

    // Click outside modal closes launcher
    {
        let modal_weak = modal.downgrade();
        let close_ref = Rc::clone(&close_rc);
        let click = GestureClick::new();
        click.connect_released(move |gesture, _, x, y| {
            if let Some(target) = gesture.widget()
                && let Some(m) = modal_weak.upgrade()
                && let Some(rect) = m.compute_bounds(&target)
            {
                let rx = f64::from(rect.x());
                let ry = f64::from(rect.y());
                let rw = f64::from(rect.width());
                let rh = f64::from(rect.height());
                if x >= rx && x <= rx + rw && y >= ry && y <= ry + rh {
                    return;
                }
            }
            close_ref();
        });
        root.add_controller(click);
    }

    // Cleanly stop thumbnail worker and close channel on destroy
    {
        let stop_on_destroy = Arc::clone(&stop_flag);
        root.connect_destroy(move |_| {
            stop_on_destroy.store(true, Ordering::Release);
            tx.close();
        });
    }

    (root, modal_w, MODAL_HEIGHT)
}
