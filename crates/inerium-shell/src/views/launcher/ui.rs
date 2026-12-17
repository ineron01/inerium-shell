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
use std::collections::{HashMap, HashSet};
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
use inerium_tools::desktop::load_launcher_config;

use super::calc::{
    copy_text_to_clipboard, eval_calc_query, filter_run_suggestions, launch_run_command,
    parse_run_query, scan_path_executables,
};
use super::clipboard::{
    ClipboardEntry, copy_clipboard_entry, decode_clipboard_text, delete_clipboard_entry,
    filter_clipboard_entries, list_clipboard_entries, pin_text_to, pins_file_path,
    resolve_image_entry, unpin_key_from, wipe_clipboard_history,
};
use super::desktop::{
    DesktopApp, extract_exec_bin, filter_and_sort_apps, history_file_path, launch_desktop_app,
    load_history_from, scan_desktop_apps,
};
use super::windows::{WindowEntry, filter_and_sort_windows, focus_window, list_windows};
use super::{
    LauncherMode, bump_history_in_memory, get_cached_path_bins, get_cached_snapshot,
    is_index_initialized, parse_launcher_query, refresh_index_async,
};

const RUN_SUGGESTIONS_LIMIT: usize = 25;
const LONG_TEXT_PREVIEW_THRESHOLD: usize = 80;

enum LauncherMsg {
    DrunLoaded {
        apps: Vec<DesktopApp>,
        history: HashMap<String, u32>,
        path_bins: Vec<String>,
        has_novpn: bool,
    },
    WindowsLoaded {
        generation: u64,
        windows: Vec<WindowEntry>,
    },
    ClipboardLoaded {
        generation: u64,
        images_only: bool,
        entries: Vec<ClipboardEntry>,
    },
    ClipboardTextDecoded {
        id: String,
        text: String,
    },
    ThumbnailReady {
        generation: u64,
        id: String,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        label: String,
    },
}

#[derive(Clone)]
enum VisibleItem {
    CalcResult(String),
    CalcError,
    RunCommand(String),
    App(usize),
    Window(usize),
    Clipboard(usize),
}

enum ResultsContainer<'a> {
    List(&'a gtk4::Box),
    Grid(&'a FlowBox),
}

impl<'a> ResultsContainer<'a> {
    fn widget(&self) -> &Widget {
        match self {
            Self::List(b) => b.upcast_ref(),
            Self::Grid(g) => g.upcast_ref(),
        }
    }
}

fn clear_box(b: &gtk4::Box) {
    while let Some(child) = b.first_child() {
        b.remove(&child);
    }
}

fn clear_flow(g: &FlowBox) {
    while let Some(child) = g.first_child() {
        g.remove(&child);
    }
}

struct LauncherUiState {
    mode: LauncherMode,
    drun_limit: usize,
    show_actions: bool,
    apps: Vec<DesktopApp>,
    history: HashMap<String, u32>,
    path_bins: Vec<String>,
    has_novpn: bool,
    windows: Vec<WindowEntry>,
    clipboard: Vec<ClipboardEntry>,
    visible_items: Vec<VisibleItem>,
    selected_idx: usize,
    row_widgets: Vec<Widget>,
    image_targets: HashMap<String, (glib::WeakRef<Picture>, glib::WeakRef<Label>)>,
    thumbnails: HashMap<String, gdk4::MemoryTexture>,
    decoded_texts: HashMap<String, String>,
    decode_in_flight: HashSet<String>,
    loading: bool,
    acted: bool,
    load_gen: u64,
    stop_flag: Arc<AtomicBool>,
}

struct UiCtx {
    entry: gtk4::Entry,
    mode_ico: Label,
    novpn_badge: Label,
    clear_btn: gtk4::Button,
    scroll: ScrolledWindow,
    list_box: gtk4::Box,
    flow_box: FlowBox,
    preview_scroll: ScrolledWindow,
    preview_label: Label,
    footer: Label,
    tab_buttons: Vec<(LauncherMode, gtk4::Button)>,
    tx: async_channel::Sender<LauncherMsg>,
    close_cb: Rc<dyn Fn()>,
}

impl UiCtx {
    fn active_container(&self, mode: LauncherMode) -> ResultsContainer<'_> {
        match mode {
            LauncherMode::ClipboardImages => ResultsContainer::Grid(&self.flow_box),
            _ => ResultsContainer::List(&self.list_box),
        }
    }
}

fn mode_icon(mode: LauncherMode) -> &'static str {
    match mode {
        LauncherMode::Drun => "󰀻",
        LauncherMode::Window => "󱂬",
        LauncherMode::Clipboard => "󰅍",
        LauncherMode::ClipboardImages => "󰋩",
    }
}

fn mode_tab_label(mode: LauncherMode) -> &'static str {
    match mode {
        LauncherMode::Drun => tr("Apps", "Приложения"),
        LauncherMode::Window => tr("Windows", "Окна"),
        LauncherMode::Clipboard => tr("Clipboard", "Буфер"),
        LauncherMode::ClipboardImages => tr("Images", "Картинки"),
    }
}

fn next_mode(mode: LauncherMode) -> LauncherMode {
    match mode {
        LauncherMode::Drun => LauncherMode::Window,
        LauncherMode::Window => LauncherMode::Clipboard,
        LauncherMode::Clipboard => LauncherMode::ClipboardImages,
        LauncherMode::ClipboardImages => LauncherMode::Drun,
    }
}

fn prev_mode(mode: LauncherMode) -> LauncherMode {
    match mode {
        LauncherMode::Drun => LauncherMode::ClipboardImages,
        LauncherMode::Window => LauncherMode::Drun,
        LauncherMode::Clipboard => LauncherMode::Window,
        LauncherMode::ClipboardImages => LauncherMode::Clipboard,
    }
}

fn mode_placeholder(mode: LauncherMode) -> &'static str {
    match mode {
        LauncherMode::Drun => tr(
            "Search apps, =calc, >run…",
            "Поиск приложений, =калькулятор, >команда…",
        ),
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
            "Enter: Launch · Shift+Enter: noVPN · =calc · >run · Ctrl+Tab: Mode · Esc: Close",
            "Enter: Запуск · Shift+Enter: noVPN · =кальк · >команда · Ctrl+Tab: Режим · Esc: Закрыть",
        ),
        LauncherMode::Drun => tr(
            "Enter: Launch · =calc · >run · Ctrl+Tab: Mode · Esc: Close",
            "Enter: Запуск · =кальк · >команда · Ctrl+Tab: Режим · Esc: Закрыть",
        ),
        LauncherMode::Window => tr(
            "Enter: Focus · Ctrl+Tab: Mode · Tab / ↑↓: Navigate · Esc: Close",
            "Enter: Переключить · Ctrl+Tab: Режим · Tab / ↑↓: Навигация · Esc: Закрыть",
        ),
        LauncherMode::Clipboard | LauncherMode::ClipboardImages => tr(
            "Enter: Copy · Shift+Del: Delete · Ctrl+Tab: Mode · Esc: Close",
            "Enter: Копировать · Shift+Del: Удалить · Ctrl+Tab: Режим · Esc: Закрыть",
        ),
    }
}

fn resolve_window_icon(win: &WindowEntry, apps: &[DesktopApp]) -> String {
    let class_lower = win.class.trim().to_lowercase();
    let init_lower = win.initial_class.trim().to_lowercase();

    for app in apps {
        if app.is_action {
            continue;
        }
        let id_stem = app
            .id
            .strip_suffix(".desktop")
            .unwrap_or(&app.id)
            .to_lowercase();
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

fn scroll_widget_into_view(
    scroll: &ScrolledWindow,
    container: &ResultsContainer<'_>,
    widget: &Widget,
) {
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

fn sync_clipboard_preview(state: &Rc<RefCell<LauncherUiState>>, ctx: &Rc<UiCtx>) {
    enum PreviewAction {
        Hide,
        Show(String),
        DecodeAndMaybeShow(String, Option<String>),
    }

    let action = {
        let mut st = state.borrow_mut();
        if st.mode != LauncherMode::Clipboard {
            PreviewAction::Hide
        } else if let Some(VisibleItem::Clipboard(orig_idx)) = st.visible_items.get(st.selected_idx)
            && let Some(entry) = st.clipboard.get(*orig_idx).cloned()
            && !entry.is_image
        {
            let full_opt = entry
                .full_text
                .clone()
                .or_else(|| st.decoded_texts.get(&entry.id).cloned());
            if let Some(full) = full_opt {
                if full.contains('\n')
                    || full.chars().count() > LONG_TEXT_PREVIEW_THRESHOLD
                    || entry.preview.ends_with('…')
                {
                    PreviewAction::Show(full)
                } else {
                    PreviewAction::Hide
                }
            } else {
                let need_decode = st.decode_in_flight.insert(entry.id.clone());
                let fallback = entry
                    .preview
                    .ends_with('…')
                    .then(|| entry.preview.clone());
                if need_decode {
                    PreviewAction::DecodeAndMaybeShow(entry.id, fallback)
                } else if let Some(fb) = fallback {
                    PreviewAction::Show(fb)
                } else {
                    PreviewAction::Hide
                }
            }
        } else {
            PreviewAction::Hide
        }
    };

    match action {
        PreviewAction::Hide => {
            ctx.preview_scroll.set_visible(false);
        }
        PreviewAction::Show(text) => {
            ctx.preview_label.set_text(&text);
            ctx.preview_scroll.set_visible(true);
        }
        PreviewAction::DecodeAndMaybeShow(id, fallback) => {
            if let Some(fb) = fallback {
                ctx.preview_label.set_text(&fb);
                ctx.preview_scroll.set_visible(true);
            } else {
                ctx.preview_scroll.set_visible(false);
            }
            let tx = ctx.tx.clone();
            std::thread::spawn(move || {
                let text = decode_clipboard_text(&id).unwrap_or_default();
                let _ = tx.send_blocking(LauncherMsg::ClipboardTextDecoded { id, text });
            });
        }
    }
}

fn update_selection(state: &Rc<RefCell<LauncherUiState>>, ctx: &Rc<UiCtx>, new_idx: usize) {
    let (mode, prev_widget, next_widget) = {
        let mut st = state.borrow_mut();
        let len = st.row_widgets.len();
        if len == 0 {
            st.selected_idx = 0;
            drop(st);
            sync_clipboard_preview(state, ctx);
            return;
        }
        let clamped = new_idx.min(len.saturating_sub(1));
        let prev = st.row_widgets.get(st.selected_idx).cloned();
        st.selected_idx = clamped;
        let next = st.row_widgets.get(clamped).cloned();
        (st.mode, prev, next)
    };

    if let Some(w) = prev_widget {
        w.remove_css_class("selected");
    }
    if let Some(w) = next_widget {
        w.add_css_class("selected");
        let container = ctx.active_container(mode);
        scroll_widget_into_view(&ctx.scroll, &container, &w);
    }
    sync_clipboard_preview(state, ctx);
}

fn move_selection(state: &Rc<RefCell<LauncherUiState>>, ctx: &Rc<UiCtx>, delta: isize) {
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
    update_selection(state, ctx, next);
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

fn make_calc_row(expr: &str, output: &Result<String, String>) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 10);
    row.add_css_class("launcher-row");
    row.add_css_class("launcher-calc-row");
    row.add_css_class("selected");
    row.set_focusable(false);

    let icon = Label::new(Some("󰃬"));
    icon.add_css_class("launcher-mode-ico");
    icon.set_valign(Align::Center);

    let text_col = gtk4::Box::new(Orientation::Vertical, 1);
    text_col.set_hexpand(true);
    text_col.set_valign(Align::Center);

    let (title_text, sub_text) = match output {
        Ok(res) => (
            format!("= {res}"),
            if expr.is_empty() {
                tr("Enter to copy result", "Enter: скопировать результат").to_string()
            } else {
                format!(
                    "{expr}  ·  {}",
                    tr("Enter to copy", "Enter: скопировать")
                )
            },
        ),
        Err(err) => (
            if expr.is_empty() {
                tr("Calculator", "Калькулятор").to_string()
            } else {
                err.clone()
            },
            tr(
                "Supports + - * / % ^, (), pi, e, sqrt, abs, sin, cos, tan, log, ln",
                "Доступно: + - * / % ^, (), pi, e, sqrt, abs, sin, cos, tan, log, ln",
            )
            .to_string(),
        ),
    };

    let title = Label::new(Some(&title_text));
    title.add_css_class("launcher-row-title");
    title.set_halign(Align::Start);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    title.set_single_line_mode(true);

    let sub = Label::new(Some(&sub_text));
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

fn make_run_row(title_text: &str, sub_text: &str, selected: bool) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 10);
    row.add_css_class("launcher-row");
    if selected {
        row.add_css_class("selected");
    }
    row.set_focusable(false);

    let icon = Image::from_icon_name("utilities-terminal-symbolic");
    icon.set_pixel_size(24);
    icon.set_focusable(false);

    let text_col = gtk4::Box::new(Orientation::Vertical, 1);
    text_col.set_hexpand(true);
    text_col.set_valign(Align::Center);

    let title = Label::new(Some(title_text));
    title.add_css_class("launcher-row-title");
    title.set_halign(Align::Start);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    title.set_single_line_mode(true);
    text_col.append(&title);

    if !sub_text.is_empty() {
        let sub = Label::new(Some(sub_text));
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

fn make_app_row(app: &DesktopApp, selected: bool) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 10);
    row.add_css_class("launcher-row");
    if app.is_action {
        row.add_css_class("launcher-action-row");
    }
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
    icon.set_pixel_size(if app.is_action { 24 } else { 28 });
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

    let subtitle_text = if app.is_action {
        tr("Desktop Action", "Действие приложения")
    } else if !app.generic_name.trim().is_empty() {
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
    btn.set_tooltip_text(Some(tr("Delete entry", "Удалить запись")));
    btn.connect_clicked(move |_| {
        on_delete();
    });
    btn
}

fn make_pin_button<F>(pinned: bool, on_pin: F) -> gtk4::Button
where
    F: Fn() + 'static,
{
    let btn = gtk4::Button::with_label("󰐃");
    btn.add_css_class("launcher-pin-btn");
    if pinned {
        btn.add_css_class("pinned");
    }
    btn.set_focusable(false);
    btn.set_valign(Align::Center);
    btn.set_tooltip_text(Some(if pinned {
        tr("Unpin", "Открепить")
    } else {
        tr("Pin", "Закрепить")
    }));
    btn.connect_clicked(move |_| {
        on_pin();
    });
    btn
}

fn make_clipboard_row<FPin, FDel>(
    entry: &ClipboardEntry,
    selected: bool,
    cached_tex: Option<&gdk4::MemoryTexture>,
    on_pin: FPin,
    on_delete: FDel,
) -> (gtk4::Box, gtk4::Box, Option<(Picture, Label)>)
where
    FPin: Fn() + 'static,
    FDel: Fn() + 'static,
{
    let row = gtk4::Box::new(Orientation::Horizontal, 8);
    row.add_css_class("launcher-row");
    if entry.is_pinned {
        row.add_css_class("pinned");
    }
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
        let icon_name = if entry.is_pinned {
            "view-pin-symbolic"
        } else {
            "edit-copy-symbolic"
        };
        let icon = Image::from_icon_name(icon_name);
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

    row.append(&content_box);
    if !entry.is_image {
        let pin_btn = make_pin_button(entry.is_pinned, on_pin);
        row.append(&pin_btn);
    }
    if !entry.is_pinned {
        let del_btn = make_delete_button(on_delete);
        row.append(&del_btn);
    }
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

fn rebuild_results(state: &Rc<RefCell<LauncherUiState>>, ctx: &Rc<UiCtx>, query_raw: &str) {
    enum RenderSnapshot {
        Calc {
            expr: String,
            output: Result<String, String>,
        },
        Run {
            cmd_line: String,
            suggestions: Vec<String>,
        },
        Loading,
        Apps(Vec<(usize, DesktopApp)>),
        Windows(Vec<(usize, WindowEntry, String)>),
        Clipboard(Vec<(usize, ClipboardEntry, Option<gdk4::MemoryTexture>)>),
    }

    let (mode, novpn_visible, snap) = {
        let st = state.borrow();
        let is_text_mode = st.mode != LauncherMode::ClipboardImages;

        if is_text_mode && let Some(calc) = eval_calc_query(query_raw) {
            (
                st.mode,
                false,
                RenderSnapshot::Calc {
                    expr: calc.expr,
                    output: calc.output,
                },
            )
        } else if is_text_mode && let Some(run_q) = parse_run_query(query_raw, st.has_novpn) {
            let suggestions =
                filter_run_suggestions(&st.path_bins, &run_q.cmd_line, RUN_SUGGESTIONS_LIMIT)
                    .into_iter()
                    .map(str::to_string)
                    .collect();
            (
                st.mode,
                run_q.novpn_prefix,
                RenderSnapshot::Run {
                    cmd_line: run_q.cmd_line,
                    suggestions,
                },
            )
        } else {
            let parsed = parse_launcher_query(query_raw, st.has_novpn);
            let novpn_vis = st.mode == LauncherMode::Drun && parsed.novpn_prefix;

            let snap = if st.loading {
                RenderSnapshot::Loading
            } else {
                match st.mode {
                    LauncherMode::Drun => {
                        let visible_apps: Vec<DesktopApp> = st
                            .apps
                            .iter()
                            .filter(|a| st.show_actions || !a.is_action)
                            .cloned()
                            .collect();
                        let matched =
                            filter_and_sort_apps(&visible_apps, &parsed.term, &st.history);
                        let items: Vec<(usize, DesktopApp)> = matched
                            .into_iter()
                            .take(st.drun_limit)
                            .filter_map(|app| {
                                st.apps
                                    .iter()
                                    .position(|a| a.id == app.id)
                                    .map(|idx| (idx, app.clone()))
                            })
                            .collect();
                        RenderSnapshot::Apps(items)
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
                        RenderSnapshot::Windows(items)
                    }
                    LauncherMode::Clipboard | LauncherMode::ClipboardImages => {
                        let matched = filter_clipboard_entries(&st.clipboard, &parsed.term);
                        let items: Vec<(usize, ClipboardEntry, Option<gdk4::MemoryTexture>)> =
                            matched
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
                        RenderSnapshot::Clipboard(items)
                    }
                }
            };
            (st.mode, novpn_vis, snap)
        }
    };

    ctx.novpn_badge.set_visible(novpn_visible);
    clear_box(&ctx.list_box);
    clear_flow(&ctx.flow_box);

    let mut new_visible: Vec<VisibleItem> = Vec::new();
    let mut new_widgets: Vec<Widget> = Vec::new();
    let mut new_targets: HashMap<String, (glib::WeakRef<Picture>, glib::WeakRef<Label>)> =
        HashMap::new();

    // Ensure `scroll` shows the right widget (list for calc/run even in non-image modes).
    let show_grid = matches!(
        snap,
        RenderSnapshot::Clipboard(_) | RenderSnapshot::Loading
    ) && mode == LauncherMode::ClipboardImages;
    if show_grid {
        if ctx.scroll.child().as_ref() != Some(ctx.flow_box.upcast_ref()) {
            ctx.scroll.set_child(Some(&ctx.flow_box));
        }
    } else if ctx.scroll.child().as_ref() != Some(ctx.list_box.upcast_ref()) {
        ctx.scroll.set_child(Some(&ctx.list_box));
    }

    match snap {
        RenderSnapshot::Calc { expr, output } => {
            let row = make_calc_row(&expr, &output);
            let st_ref = Rc::clone(state);
            let ctx_ref = Rc::clone(ctx);
            attach_row_click(row.upcast_ref(), 0, move |idx| {
                activate_at_index(&st_ref, &ctx_ref, idx, false);
            });
            ctx.list_box.append(&row);
            new_visible.push(match output {
                Ok(res) => VisibleItem::CalcResult(res),
                Err(_) => VisibleItem::CalcError,
            });
            new_widgets.push(row.upcast());
        }
        RenderSnapshot::Run {
            cmd_line,
            suggestions,
        } => {
            let mut row_pos = 0usize;
            if !cmd_line.is_empty() {
                let title = format!("{}: {cmd_line}", tr("Run", "Запустить"));
                let sub = tr(
                    "Execute via uwsm app (Shift+Enter: noVPN)",
                    "Запуск через uwsm app (Shift+Enter: noVPN)",
                );
                let row = make_run_row(&title, sub, true);
                let st_ref = Rc::clone(state);
                let ctx_ref = Rc::clone(ctx);
                let novpn_active = ctx.novpn_badge.is_visible();
                attach_row_click(row.upcast_ref(), row_pos, move |idx| {
                    activate_at_index(&st_ref, &ctx_ref, idx, novpn_active);
                });
                ctx.list_box.append(&row);
                new_visible.push(VisibleItem::RunCommand(cmd_line.clone()));
                new_widgets.push(row.upcast());
                row_pos += 1;
            }
            for bin in suggestions {
                if bin == cmd_line {
                    continue;
                }
                let row = make_run_row(&bin, tr("PATH executable", "Команда из $PATH"), row_pos == 0);
                let st_ref = Rc::clone(state);
                let ctx_ref = Rc::clone(ctx);
                let novpn_active = ctx.novpn_badge.is_visible();
                attach_row_click(row.upcast_ref(), row_pos, move |idx| {
                    activate_at_index(&st_ref, &ctx_ref, idx, novpn_active);
                });
                ctx.list_box.append(&row);
                new_visible.push(VisibleItem::RunCommand(bin));
                new_widgets.push(row.upcast());
                row_pos += 1;
            }
            if new_visible.is_empty() {
                ctx.list_box.append(&make_empty_label(tr(
                    "Type a command to execute…",
                    "Введите команду для запуска…",
                )));
            }
        }
        RenderSnapshot::Loading => {
            let empty = make_empty_label(tr("Loading…", "Загрузка…"));
            if show_grid {
                ctx.flow_box.insert(&empty, -1);
            } else {
                ctx.list_box.append(&empty);
            }
        }
        RenderSnapshot::Apps(items) => {
            if items.is_empty() {
                ctx.list_box.append(&make_empty_label(tr(
                    "No applications found",
                    "Приложения не найдены",
                )));
            } else {
                for (row_pos, (orig_idx, app)) in items.into_iter().enumerate() {
                    let row = make_app_row(&app, row_pos == 0);
                    let st_ref = Rc::clone(state);
                    let ctx_ref = Rc::clone(ctx);
                    let novpn_active = ctx.novpn_badge.is_visible();
                    attach_row_click(row.upcast_ref(), row_pos, move |idx| {
                        activate_at_index(&st_ref, &ctx_ref, idx, novpn_active);
                    });
                    ctx.list_box.append(&row);
                    new_visible.push(VisibleItem::App(orig_idx));
                    new_widgets.push(row.upcast());
                }
            }
        }
        RenderSnapshot::Windows(items) => {
            if items.is_empty() {
                ctx.list_box
                    .append(&make_empty_label(tr("No open windows", "Открытых окон нет")));
            } else {
                for (row_pos, (orig_idx, win, icon)) in items.into_iter().enumerate() {
                    let row = make_window_row(&win, &icon, row_pos == 0);
                    let st_ref = Rc::clone(state);
                    let ctx_ref = Rc::clone(ctx);
                    attach_row_click(row.upcast_ref(), row_pos, move |idx| {
                        activate_at_index(&st_ref, &ctx_ref, idx, false);
                    });
                    ctx.list_box.append(&row);
                    new_visible.push(VisibleItem::Window(orig_idx));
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
                if show_grid {
                    ctx.flow_box.insert(&empty, -1);
                } else {
                    ctx.list_box.append(&empty);
                }
            } else {
                for (row_pos, (orig_idx, entry, cached_tex)) in items.into_iter().enumerate() {
                    let entry_id = entry.id.clone();
                    let entry_raw = entry.raw_line.clone();
                    let entry_pin_key = entry.pin_key.clone();
                    let entry_full_text = entry.full_text.clone();
                    let entry_is_pinned = entry.is_pinned;

                    if show_grid {
                        let st_del = Rc::clone(state);
                        let ctx_del = Rc::clone(ctx);
                        let (tile, pic, lbl) = make_clipboard_tile(
                            &entry,
                            row_pos == 0,
                            cached_tex.as_ref(),
                            move || {
                                delete_entry_by_id(&st_del, &ctx_del, &entry_id, &entry_raw);
                            },
                        );
                        new_targets.insert(entry.id.clone(), (pic.downgrade(), lbl.downgrade()));

                        let st_act = Rc::clone(state);
                        let ctx_act = Rc::clone(ctx);
                        attach_row_click(pic.upcast_ref(), row_pos, move |idx| {
                            activate_at_index(&st_act, &ctx_act, idx, false);
                        });
                        let st_act_lbl = Rc::clone(state);
                        let ctx_act_lbl = Rc::clone(ctx);
                        attach_row_click(lbl.upcast_ref(), row_pos, move |idx| {
                            activate_at_index(&st_act_lbl, &ctx_act_lbl, idx, false);
                        });
                        ctx.flow_box.insert(&tile, -1);
                        new_visible.push(VisibleItem::Clipboard(orig_idx));
                        new_widgets.push(tile.upcast());
                    } else {
                        let st_pin = Rc::clone(state);
                        let ctx_pin = Rc::clone(ctx);
                        let id_for_pin = entry_id.clone();
                        let st_del = Rc::clone(state);
                        let ctx_del = Rc::clone(ctx);
                        let id_for_del = entry_id.clone();
                        let (row, content_box, target) = make_clipboard_row(
                            &entry,
                            row_pos == 0,
                            cached_tex.as_ref(),
                            move || {
                                toggle_pin_entry(
                                    &st_pin,
                                    &ctx_pin,
                                    entry_is_pinned,
                                    &id_for_pin,
                                    entry_pin_key.as_deref(),
                                    entry_full_text.as_deref(),
                                );
                            },
                            move || {
                                delete_entry_by_id(&st_del, &ctx_del, &id_for_del, &entry_raw);
                            },
                        );
                        if let Some((pic, lbl)) = target {
                            new_targets
                                .insert(entry.id.clone(), (pic.downgrade(), lbl.downgrade()));
                        }
                        let st_act = Rc::clone(state);
                        let ctx_act = Rc::clone(ctx);
                        attach_row_click(content_box.upcast_ref(), row_pos, move |idx| {
                            activate_at_index(&st_act, &ctx_act, idx, false);
                        });
                        ctx.list_box.append(&row);
                        new_visible.push(VisibleItem::Clipboard(orig_idx));
                        new_widgets.push(row.upcast());
                    }
                }
            }
        }
    }

    {
        let mut st = state.borrow_mut();
        st.visible_items = new_visible;
        st.selected_idx = 0;
        st.row_widgets = new_widgets;
        st.image_targets = new_targets;
    }
    sync_clipboard_preview(state, ctx);
}

fn toggle_pin_entry(
    state: &Rc<RefCell<LauncherUiState>>,
    ctx: &Rc<UiCtx>,
    is_pinned: bool,
    entry_id: &str,
    pin_key: Option<&str>,
    full_text: Option<&str>,
) {
    let (generation, decoded_cached) = {
        let st = state.borrow();
        (st.load_gen, st.decoded_texts.get(entry_id).cloned())
    };
    let tx = ctx.tx.clone();

    if is_pinned {
        let Some(key) = pin_key.map(str::to_string) else {
            return;
        };
        std::thread::spawn(move || {
            let _ = unpin_key_from(&pins_file_path(), &key);
            let entries = list_clipboard_entries(false);
            let _ = tx.send_blocking(LauncherMsg::ClipboardLoaded {
                generation,
                images_only: false,
                entries,
            });
        });
    } else {
        let id = entry_id.to_string();
        let text_known = full_text.map(str::to_string).or(decoded_cached);
        std::thread::spawn(move || {
            let text_opt = text_known.or_else(|| decode_clipboard_text(&id));
            if let Some(text) = text_opt
                && !text.is_empty()
            {
                let _ = pin_text_to(&pins_file_path(), text, Some(id));
                let entries = list_clipboard_entries(false);
                let _ = tx.send_blocking(LauncherMsg::ClipboardLoaded {
                    generation,
                    images_only: false,
                    entries,
                });
            }
        });
    }
}

fn delete_entry_by_id(
    state: &Rc<RefCell<LauncherUiState>>,
    ctx: &Rc<UiCtx>,
    id: &str,
    raw_line: &str,
) {
    {
        let mut st = state.borrow_mut();
        st.clipboard.retain(|e| e.id != id);
        st.thumbnails.remove(id);
        st.decoded_texts.remove(id);
    }
    let id_bg = id.to_string();
    let raw_bg = raw_line.to_string();
    std::thread::spawn(move || {
        let _ = delete_clipboard_entry(&raw_bg, &id_bg);
    });
    let q = ctx.entry.text().to_string();
    rebuild_results(state, ctx, &q);
}

fn clear_all_clipboard(state: &Rc<RefCell<LauncherUiState>>, ctx: &Rc<UiCtx>) {
    let old_stop = {
        let mut st = state.borrow_mut();
        st.load_gen = st.load_gen.wrapping_add(1);
        st.clipboard.retain(|e| e.is_pinned);
        st.thumbnails.clear();
        st.decoded_texts.clear();
        st.decode_in_flight.clear();
        std::mem::replace(&mut st.stop_flag, Arc::new(AtomicBool::new(false)))
    };
    old_stop.store(true, Ordering::Release);

    std::thread::spawn(|| {
        let _ = wipe_clipboard_history();
    });

    let q = ctx.entry.text().to_string();
    rebuild_results(state, ctx, &q);
}

fn activate_at_index(
    state: &Rc<RefCell<LauncherUiState>>,
    ctx: &Rc<UiCtx>,
    visible_idx: usize,
    use_novpn: bool,
) {
    enum PendingAction {
        CopyText(String),
        RunCmd(String, bool),
        App(Box<DesktopApp>, bool),
        Window(String),
        Clipboard(String),
    }

    let action = {
        let mut st = state.borrow_mut();
        if st.acted {
            return;
        }
        let Some(item) = st.visible_items.get(visible_idx).cloned() else {
            return;
        };
        let act = match item {
            VisibleItem::CalcResult(res) => Some(PendingAction::CopyText(res)),
            VisibleItem::CalcError => None,
            VisibleItem::RunCommand(cmd) => Some(PendingAction::RunCmd(cmd, use_novpn)),
            VisibleItem::App(orig_idx) => st
                .apps
                .get(orig_idx)
                .cloned()
                .map(|app| PendingAction::App(Box::new(app), use_novpn)),
            VisibleItem::Window(orig_idx) => st
                .windows
                .get(orig_idx)
                .map(|w| PendingAction::Window(w.address.clone())),
            VisibleItem::Clipboard(orig_idx) => st.clipboard.get(orig_idx).map(|c| {
                if let Some(full) = c.full_text.as_ref() {
                    PendingAction::CopyText(full.clone())
                } else {
                    PendingAction::Clipboard(c.id.clone())
                }
            }),
        };
        if act.is_some() {
            st.acted = true;
        }
        act
    };

    let Some(act) = action else {
        return;
    };

    (ctx.close_cb)();

    match act {
        PendingAction::CopyText(text) => {
            std::thread::spawn(move || {
                let _ = copy_text_to_clipboard(&text);
            });
        }
        PendingAction::RunCmd(cmd, novpn) => {
            std::thread::spawn(move || {
                let _ = launch_run_command(&cmd, novpn);
            });
        }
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
    generation: u64,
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
                    generation,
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

fn trigger_mode_load(state: &Rc<RefCell<LauncherUiState>>, ctx: &Rc<UiCtx>, mode: LauncherMode) {
    let (generation, has_novpn, drun_ready) = {
        let mut st = state.borrow_mut();
        st.load_gen = st.load_gen.wrapping_add(1);
        let old_stop = std::mem::replace(&mut st.stop_flag, Arc::new(AtomicBool::new(false)));
        old_stop.store(true, Ordering::Release);

        let drun_ready = is_index_initialized();
        match mode {
            LauncherMode::Drun => {
                if drun_ready {
                    let (apps, history, has_novpn) = get_cached_snapshot();
                    let path_bins = get_cached_path_bins();
                    st.apps = apps;
                    st.history = history;
                    st.path_bins = path_bins;
                    st.has_novpn = has_novpn;
                    st.loading = false;
                } else {
                    st.loading = true;
                }
            }
            LauncherMode::Window | LauncherMode::Clipboard | LauncherMode::ClipboardImages => {
                st.loading = true;
            }
        }
        (st.load_gen, st.has_novpn, drun_ready)
    };

    for (tab_mode, btn) in &ctx.tab_buttons {
        if *tab_mode == mode {
            btn.add_css_class("active");
        } else {
            btn.remove_css_class("active");
        }
    }
    ctx.mode_ico.set_text(mode_icon(mode));
    ctx.entry.set_placeholder_text(Some(mode_placeholder(mode)));
    ctx.clear_btn.set_visible(matches!(
        mode,
        LauncherMode::Clipboard | LauncherMode::ClipboardImages
    ));
    ctx.footer.set_text(mode_footer_text(mode, has_novpn));

    let tx_bg = ctx.tx.clone();
    match mode {
        LauncherMode::Drun if !drun_ready => {
            std::thread::spawn(move || {
                let apps = scan_desktop_apps();
                let history = load_history_from(&history_file_path());
                let path_bins = scan_path_executables();
                let has_novpn = inerium_tools::desktop::command_in_path("novpn");
                let _ = tx_bg.send_blocking(LauncherMsg::DrunLoaded {
                    apps,
                    history,
                    path_bins,
                    has_novpn,
                });
                refresh_index_async();
            });
        }
        LauncherMode::Drun => {}
        LauncherMode::Window => {
            std::thread::spawn(move || {
                let wins = list_windows();
                let _ = tx_bg.send_blocking(LauncherMsg::WindowsLoaded {
                    generation,
                    windows: wins,
                });
            });
        }
        LauncherMode::Clipboard | LauncherMode::ClipboardImages => {
            let images_only = mode == LauncherMode::ClipboardImages;
            std::thread::spawn(move || {
                let entries = list_clipboard_entries(images_only);
                let _ = tx_bg.send_blocking(LauncherMsg::ClipboardLoaded {
                    generation,
                    images_only,
                    entries,
                });
            });
        }
    }
}

fn switch_mode(state: &Rc<RefCell<LauncherUiState>>, ctx: &Rc<UiCtx>, new_mode: LauncherMode) {
    let cur_mode = state.borrow().mode;
    if cur_mode != new_mode {
        {
            let mut st = state.borrow_mut();
            st.mode = new_mode;
            st.decode_in_flight.clear();
        }
        trigger_mode_load(state, ctx, new_mode);
        let q = ctx.entry.text().to_string();
        rebuild_results(state, ctx, &q);
    }
    ctx.entry.grab_focus();
    ctx.entry.set_position(-1);
}

/// Builds the Layer-Shell modal launcher view for the requested [`LauncherMode`].
pub fn build_launcher_view<FClose>(mode: LauncherMode, close_cb: FClose) -> (gtk4::Box, i32, i32)
where
    FClose: Fn() + 'static + Clone,
{
    let cfg = load_launcher_config();
    let modal_w = cfg.width;
    let modal_h = cfg.height;

    let close_rc: Rc<dyn Fn()> = Rc::new(close_cb);
    let (cached_apps, cached_history, cached_novpn) = get_cached_snapshot();
    let cached_bins = get_cached_path_bins();
    let drun_ready = is_index_initialized();
    let initial_loading = match mode {
        LauncherMode::Drun => !drun_ready,
        LauncherMode::Window | LauncherMode::Clipboard | LauncherMode::ClipboardImages => true,
    };

    let stop_flag = Arc::new(AtomicBool::new(false));
    let state = Rc::new(RefCell::new(LauncherUiState {
        mode,
        drun_limit: cfg.drun_limit,
        show_actions: cfg.show_actions,
        apps: cached_apps,
        history: cached_history,
        path_bins: cached_bins,
        has_novpn: cached_novpn,
        windows: Vec::new(),
        clipboard: Vec::new(),
        visible_items: Vec::new(),
        selected_idx: 0,
        row_widgets: Vec::new(),
        image_targets: HashMap::new(),
        thumbnails: HashMap::new(),
        decoded_texts: HashMap::new(),
        decode_in_flight: HashSet::new(),
        loading: initial_loading,
        acted: false,
        load_gen: 0,
        stop_flag: Arc::clone(&stop_flag),
    }));

    let root = gtk4::Box::new(Orientation::Vertical, 0);
    root.add_css_class("launcher-backdrop");
    root.set_hexpand(true);
    root.set_vexpand(true);
    root.set_halign(Align::Fill);
    root.set_valign(Align::Fill);

    let modal = gtk4::Box::new(Orientation::Vertical, 8);
    modal.add_css_class("launcher-modal");
    modal.set_size_request(modal_w, modal_h);
    modal.set_hexpand(true);
    modal.set_vexpand(true);
    modal.set_halign(Align::Center);
    modal.set_valign(Align::Center);

    // Mode tabs + Clear All header
    let header_bar = gtk4::Box::new(Orientation::Horizontal, 6);
    header_bar.add_css_class("launcher-tabs");

    let modes = [
        LauncherMode::Drun,
        LauncherMode::Window,
        LauncherMode::Clipboard,
        LauncherMode::ClipboardImages,
    ];
    let mut tab_buttons = Vec::with_capacity(modes.len());
    for tab_mode in modes {
        let btn = gtk4::Button::with_label(mode_tab_label(tab_mode));
        btn.add_css_class("launcher-tab");
        if tab_mode == mode {
            btn.add_css_class("active");
        }
        btn.set_focusable(false);
        header_bar.append(&btn);
        tab_buttons.push((tab_mode, btn));
    }

    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    header_bar.append(&spacer);

    let clear_btn = gtk4::Button::with_label(tr("Clear All", "Очистить всё"));
    clear_btn.add_css_class("launcher-clear-btn");
    clear_btn.set_focusable(false);
    clear_btn.set_visible(matches!(
        mode,
        LauncherMode::Clipboard | LauncherMode::ClipboardImages
    ));
    header_bar.append(&clear_btn);
    modal.append(&header_bar);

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

    let list_box = gtk4::Box::new(Orientation::Vertical, 4);
    list_box.add_css_class("launcher-list");

    let flow_box = FlowBox::new();
    flow_box.add_css_class("launcher-grid");
    flow_box.set_min_children_per_line(3);
    flow_box.set_max_children_per_line(3);
    flow_box.set_homogeneous(true);
    flow_box.set_selection_mode(SelectionMode::None);
    flow_box.set_row_spacing(8);
    flow_box.set_column_spacing(8);
    flow_box.set_valign(Align::Start);

    if mode == LauncherMode::ClipboardImages {
        scroll.set_child(Some(&flow_box));
    } else {
        scroll.set_child(Some(&list_box));
    }
    modal.append(&scroll);

    // Long text clipboard preview panel
    let preview_scroll = ScrolledWindow::new();
    preview_scroll.add_css_class("launcher-preview");
    preview_scroll.set_policy(PolicyType::Automatic, PolicyType::Automatic);
    preview_scroll.set_min_content_height(64);
    preview_scroll.set_max_content_height(110);
    preview_scroll.set_propagate_natural_height(true);
    preview_scroll.set_visible(false);

    let preview_label = Label::new(None);
    preview_label.add_css_class("launcher-preview-text");
    preview_label.set_xalign(0.0);
    preview_label.set_yalign(0.0);
    preview_label.set_wrap(true);
    preview_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    preview_label.set_selectable(false);
    preview_scroll.set_child(Some(&preview_label));
    modal.append(&preview_scroll);

    // Footer
    let footer = Label::new(Some(mode_footer_text(mode, cached_novpn)));
    footer.add_css_class("launcher-footer");
    footer.set_halign(Align::Start);
    footer.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    modal.append(&footer);

    root.append(&modal);

    let (tx, rx) = async_channel::unbounded::<LauncherMsg>();
    let ctx = Rc::new(UiCtx {
        entry: entry.clone(),
        mode_ico,
        novpn_badge,
        clear_btn: clear_btn.clone(),
        scroll,
        list_box,
        flow_box,
        preview_scroll,
        preview_label,
        footer,
        tab_buttons: tab_buttons.clone(),
        tx: tx.clone(),
        close_cb: close_rc,
    });

    // Wire tab click handlers
    for (tab_mode, btn) in &tab_buttons {
        let st_tab = Rc::clone(&state);
        let ctx_tab = Rc::clone(&ctx);
        let target_mode = *tab_mode;
        btn.connect_clicked(move |_| {
            switch_mode(&st_tab, &ctx_tab, target_mode);
        });
    }

    // Wire Clear All button
    {
        let st_clr = Rc::clone(&state);
        let ctx_clr = Rc::clone(&ctx);
        clear_btn.connect_clicked(move |_| {
            clear_all_clipboard(&st_clr, &ctx_clr);
        });
    }

    // Trigger initial data load & initial render
    trigger_mode_load(&state, &ctx, mode);
    rebuild_results(&state, &ctx, "");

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
        let ctx_ref = Rc::clone(&ctx);
        entry.connect_changed(move |e| {
            let text = e.text();
            rebuild_results(&st_ref, &ctx_ref, text.as_str());
        });
    }

    // Async background loading channel
    {
        let st_ref = Rc::clone(&state);
        let ctx_ref = Rc::clone(&ctx);
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                match msg {
                    LauncherMsg::DrunLoaded {
                        apps,
                        history,
                        path_bins,
                        has_novpn,
                    } => {
                        let should_rebuild = {
                            let mut st = st_ref.borrow_mut();
                            st.apps = apps;
                            st.history = history;
                            st.path_bins = path_bins;
                            st.has_novpn = has_novpn;
                            if st.mode == LauncherMode::Drun {
                                st.loading = false;
                                true
                            } else {
                                false
                            }
                        };
                        if should_rebuild {
                            ctx_ref
                                .footer
                                .set_text(mode_footer_text(LauncherMode::Drun, has_novpn));
                            let q = ctx_ref.entry.text().to_string();
                            rebuild_results(&st_ref, &ctx_ref, &q);
                        }
                    }
                    LauncherMsg::WindowsLoaded { generation, windows } => {
                        let should_rebuild = {
                            let mut st = st_ref.borrow_mut();
                            if st.load_gen == generation && st.mode == LauncherMode::Window {
                                st.windows = windows;
                                st.loading = false;
                                true
                            } else {
                                false
                            }
                        };
                        if should_rebuild {
                            let q = ctx_ref.entry.text().to_string();
                            rebuild_results(&st_ref, &ctx_ref, &q);
                        }
                    }
                    LauncherMsg::ClipboardLoaded {
                        generation,
                        images_only,
                        entries,
                    } => {
                        let (should_rebuild, entries_for_worker, stop_thumb) = {
                            let mut st = st_ref.borrow_mut();
                            let mode_matches = (images_only
                                && st.mode == LauncherMode::ClipboardImages)
                                || (!images_only && st.mode == LauncherMode::Clipboard);
                            if st.load_gen == generation && mode_matches {
                                let cloned = entries.clone();
                                st.clipboard = entries;
                                st.loading = false;
                                (true, cloned, Arc::clone(&st.stop_flag))
                            } else {
                                (false, Vec::new(), Arc::clone(&st.stop_flag))
                            }
                        };
                        if should_rebuild {
                            let q = ctx_ref.entry.text().to_string();
                            rebuild_results(&st_ref, &ctx_ref, &q);
                            spawn_thumbnail_worker(
                                generation,
                                entries_for_worker,
                                stop_thumb,
                                ctx_ref.tx.clone(),
                            );
                        }
                    }
                    LauncherMsg::ClipboardTextDecoded { id, text } => {
                        {
                            let mut st = st_ref.borrow_mut();
                            st.decode_in_flight.remove(&id);
                            st.decoded_texts.insert(id, text);
                        }
                        sync_clipboard_preview(&st_ref, &ctx_ref);
                    }
                    LauncherMsg::ThumbnailReady {
                        generation,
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
                            if st.load_gen != generation {
                                None
                            } else {
                                st.thumbnails.insert(id.clone(), texture.clone());
                                if let Some(entry) = st.clipboard.iter_mut().find(|e| e.id == id) {
                                    entry.preview = label.clone();
                                }
                                st.image_targets.get(&id).cloned()
                            }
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

    // Keyboard navigation in Capture phase
    let key_ctrl = EventControllerKey::new();
    key_ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let st_ref = Rc::clone(&state);
        let ctx_ref = Rc::clone(&ctx);

        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            let ctrl = mods.contains(ModifierType::CONTROL_MASK);
            let shift = mods.contains(ModifierType::SHIFT_MASK);
            let alt = mods.contains(ModifierType::ALT_MASK);
            let cur_mode = st_ref.borrow().mode;
            let is_grid = cur_mode == LauncherMode::ClipboardImages;
            let vert_step: isize = if is_grid { 3 } else { 1 };

            match key {
                Key::Escape => {
                    (ctx_ref.close_cb)();
                    glib::Propagation::Stop
                }
                Key::_1 if alt => {
                    switch_mode(&st_ref, &ctx_ref, LauncherMode::Drun);
                    glib::Propagation::Stop
                }
                Key::_2 if alt => {
                    switch_mode(&st_ref, &ctx_ref, LauncherMode::Window);
                    glib::Propagation::Stop
                }
                Key::_3 if alt => {
                    switch_mode(&st_ref, &ctx_ref, LauncherMode::Clipboard);
                    glib::Propagation::Stop
                }
                Key::_4 if alt => {
                    switch_mode(&st_ref, &ctx_ref, LauncherMode::ClipboardImages);
                    glib::Propagation::Stop
                }
                Key::Tab if ctrl && shift => {
                    switch_mode(&st_ref, &ctx_ref, prev_mode(cur_mode));
                    glib::Propagation::Stop
                }
                Key::ISO_Left_Tab if ctrl => {
                    switch_mode(&st_ref, &ctx_ref, prev_mode(cur_mode));
                    glib::Propagation::Stop
                }
                Key::Tab if ctrl => {
                    switch_mode(&st_ref, &ctx_ref, next_mode(cur_mode));
                    glib::Propagation::Stop
                }
                Key::Up => {
                    move_selection(&st_ref, &ctx_ref, -vert_step);
                    glib::Propagation::Stop
                }
                Key::Down => {
                    move_selection(&st_ref, &ctx_ref, vert_step);
                    glib::Propagation::Stop
                }
                Key::ISO_Left_Tab => {
                    move_selection(&st_ref, &ctx_ref, -1);
                    glib::Propagation::Stop
                }
                Key::Tab => {
                    move_selection(&st_ref, &ctx_ref, 1);
                    glib::Propagation::Stop
                }
                Key::p | Key::P | Key::k | Key::K if ctrl => {
                    move_selection(&st_ref, &ctx_ref, -vert_step);
                    glib::Propagation::Stop
                }
                Key::n | Key::N | Key::j | Key::J if ctrl => {
                    move_selection(&st_ref, &ctx_ref, vert_step);
                    glib::Propagation::Stop
                }
                Key::Left if is_grid && ctx_ref.entry.text().is_empty() => {
                    move_selection(&st_ref, &ctx_ref, -1);
                    glib::Propagation::Stop
                }
                Key::Right if is_grid && ctx_ref.entry.text().is_empty() => {
                    move_selection(&st_ref, &ctx_ref, 1);
                    glib::Propagation::Stop
                }
                Key::Return | Key::KP_Enter => {
                    let (selected_idx, has_novpn) = {
                        let st = st_ref.borrow();
                        (st.selected_idx, st.has_novpn)
                    };
                    let raw = ctx_ref.entry.text();
                    let parsed_run = parse_run_query(raw.as_str(), has_novpn);
                    let parsed = parse_launcher_query(raw.as_str(), has_novpn);
                    let use_novpn = parsed_run.is_some_and(|r| r.novpn_prefix)
                        || parsed.novpn_prefix
                        || (has_novpn && shift);
                    activate_at_index(&st_ref, &ctx_ref, selected_idx, use_novpn);
                    glib::Propagation::Stop
                }
                Key::Delete
                    if shift
                        && matches!(
                            cur_mode,
                            LauncherMode::Clipboard | LauncherMode::ClipboardImages
                        ) =>
                {
                    let to_delete = {
                        let st = st_ref.borrow();
                        match st.visible_items.get(st.selected_idx) {
                            Some(VisibleItem::Clipboard(orig_idx)) => st
                                .clipboard
                                .get(*orig_idx)
                                .filter(|c| !c.is_pinned)
                                .map(|c| (c.id.clone(), c.raw_line.clone())),
                            _ => None,
                        }
                    };
                    if let Some((id, raw_line)) = to_delete {
                        delete_entry_by_id(&st_ref, &ctx_ref, &id, &raw_line);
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
        let close_ref = Rc::clone(&ctx.close_cb);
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
        let st_on_destroy = Rc::clone(&state);
        root.connect_destroy(move |_| {
            st_on_destroy
                .borrow()
                .stop_flag
                .store(true, Ordering::Release);
            tx.close();
        });
    }

    (root, modal_w, modal_h)
}
