#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! GTK4 Layer-Shell toast stack UI, async image decoding, and hover-pause timers.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gdk4::prelude::*;
use gtk4::prelude::*;
use gtk4::{Application, ApplicationWindow};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use inerium_tools::format::strip_notification_markup;
use inerium_tools::notifications::{
    NotificationAction, NotificationPosition, NotificationUrgency, NotificationsConfig,
    StoredNotification,
};

use crate::model::{DaemonSignal, UiEvent};

pub const MAX_VISIBLE_TOASTS: usize = 5;
pub const MIN_RESUME_MS: u32 = 500;
const ICON_DECODE_DIM: u32 = 80;
const ICON_DISPLAY_PX: i32 = 40;
const COMPACT_ICON_DISPLAY_PX: i32 = 30;
const THEME_ICON_PX: i32 = 36;
const COMPACT_THEME_ICON_PX: i32 = 28;

/// Computes Layer-Shell `(top, bottom, left, right, margin_top, margin_bottom, margin_left, margin_right)`
/// parameters from the configured [`NotificationPosition`] and offsets.
#[allow(clippy::type_complexity)]
pub fn layout_params(
    position: NotificationPosition,
    margin_x: i32,
    margin_y: i32,
) -> (bool, bool, bool, bool, i32, i32, i32, i32) {
    match position {
        NotificationPosition::TopRight => (true, false, false, true, margin_y, 0, 0, margin_x),
        NotificationPosition::TopLeft => (true, false, true, false, margin_y, 0, margin_x, 0),
        NotificationPosition::TopCenter => (true, false, false, false, margin_y, 0, 0, 0),
        NotificationPosition::BottomRight => (false, true, false, true, 0, margin_y, 0, margin_x),
        NotificationPosition::BottomLeft => (false, true, true, false, 0, margin_y, margin_x, 0),
        NotificationPosition::BottomCenter => (false, true, false, false, 0, margin_y, 0, 0),
    }
}

fn is_bottom_position(position: NotificationPosition) -> bool {
    matches!(
        position,
        NotificationPosition::BottomRight
            | NotificationPosition::BottomLeft
            | NotificationPosition::BottomCenter
    )
}

/// Returns non-`default` actions with non-empty labels to render as toast buttons.
/// If only a `"default"` action exists, returns an empty `Vec` because clicking the
/// toast itself invokes `"default"`.
pub fn visible_action_buttons(actions: &[NotificationAction]) -> Vec<&NotificationAction> {
    actions
        .iter()
        .filter(|action| action.key != "default" && !action.label.trim().is_empty())
        .collect()
}

/// Returns `true` when the notification carries a `"default"` action.
pub fn has_default_action(actions: &[NotificationAction]) -> bool {
    actions.iter().any(|action| action.key == "default")
}

pub fn label_max_width_chars(width_px: i32, compact: bool) -> (i32, i32) {
    let summary_chars = if compact {
        ((width_px - 110) / 9).max(12)
    } else {
        ((width_px - 64) / 9).max(14)
    };
    let body_chars = ((width_px - 56) / 8).max(16);
    (summary_chars, body_chars)
}

struct ActiveToast {
    id: u32,
    urgency: NotificationUrgency,
    card: gtk4::Box,
    summary_label: gtk4::Label,
    body_label: Option<gtk4::Label>,
    remaining_ms: Option<u32>,
    started_at: Option<Instant>,
    timer_id: Option<glib::SourceId>,
    hovered: bool,
}

struct BuiltToastCard {
    card: gtk4::Box,
    summary_label: gtk4::Label,
    body_label: Option<gtk4::Label>,
}

struct ToastState {
    window: Option<ApplicationWindow>,
    stack_box: Option<gtk4::Box>,
    toasts: Vec<ActiveToast>,
    config: NotificationsConfig,
}

/// Manages the Layer-Shell toast stack window and active notification cards.
pub struct ToastManager {
    app: Application,
    sig_tx: async_channel::Sender<DaemonSignal>,
    inner: Rc<RefCell<ToastState>>,
}

impl ToastManager {
    /// Creates a new `ToastManager` bound to the given `gtk4::Application`, signal channel,
    /// and initial [`NotificationsConfig`].
    pub fn new(
        app: Application,
        sig_tx: async_channel::Sender<DaemonSignal>,
        config: NotificationsConfig,
    ) -> Self {
        Self {
            app,
            sig_tx,
            inner: Rc::new(RefCell::new(ToastState {
                window: None,
                stack_box: None,
                toasts: Vec::new(),
                config: config.normalized(),
            })),
        }
    }

    /// Processes a backend `UiEvent` on the GTK main thread.
    pub fn handle_event(&self, event: UiEvent) {
        match event {
            UiEvent::ShowToast {
                notification,
                timeout_ms,
            } => self.show_toast(notification, timeout_ms),
            UiEvent::HideToast { id } => {
                remove_toast_by_id(&self.inner, id);
            }
            UiEvent::ClearToasts => {
                clear_all_toasts(&self.inner);
            }
            UiEvent::ClearNonCriticalToasts => {
                clear_non_critical_toasts(&self.inner);
            }
            UiEvent::ReloadConfig(new_cfg) => {
                let normalized = new_cfg.normalized();
                let (summary_chars, body_chars) =
                    label_max_width_chars(normalized.width, normalized.compact);
                let mut st = self.inner.borrow_mut();
                st.config = normalized.clone();
                for toast in &st.toasts {
                    toast.card.set_size_request(normalized.width, -1);
                    toast.summary_label.set_max_width_chars(summary_chars);
                    if let Some(body) = &toast.body_label {
                        body.set_max_width_chars(body_chars);
                    }
                    if normalized.compact {
                        toast.card.add_css_class("compact");
                    } else {
                        toast.card.remove_css_class("compact");
                    }
                }
                if let (Some(win), Some(stack)) = (st.window.as_ref(), st.stack_box.as_ref()) {
                    apply_window_layout(win, stack, &normalized);
                    win.queue_resize();
                }
            }
            UiEvent::ReloadTheme | UiEvent::ReloadAppearance | UiEvent::Shutdown => {}
        }
    }

    fn show_toast(&self, notification: StoredNotification, timeout_ms: Option<u32>) {
        let id = notification.id;
        let urgency = notification.urgency;

        let mut cards_to_remove: Vec<gtk4::Box> = Vec::new();
        let mut evicted_id: Option<u32> = None;
        let stack_for_removal: Option<gtk4::Box>;

        {
            let mut st = self.inner.borrow_mut();
            if let Some(pos) = st.toasts.iter().position(|t| t.id == id) {
                let mut old = st.toasts.remove(pos);
                if let Some(source_id) = old.timer_id.take() {
                    source_id.remove();
                }
                cards_to_remove.push(old.card);
            }

            if st.toasts.len() >= MAX_VISIBLE_TOASTS {
                let evict_pos = st
                    .toasts
                    .iter()
                    .position(|t| t.urgency != NotificationUrgency::Critical)
                    .unwrap_or(0);
                let mut evicted = st.toasts.remove(evict_pos);
                if let Some(source_id) = evicted.timer_id.take() {
                    source_id.remove();
                }
                evicted_id = Some(evicted.id);
                cards_to_remove.push(evicted.card);
            }
            stack_for_removal = st.stack_box.clone();
        }

        if let Some(eid) = evicted_id {
            let _ = self.sig_tx.try_send(DaemonSignal::ToastExpired { id: eid });
        }
        if let Some(stack) = stack_for_removal {
            for old_card in cards_to_remove {
                stack.remove(&old_card);
            }
        }

        let cfg = self.inner.borrow().config.clone();
        let built = self.build_toast_card(&notification, &cfg);
        let card = built.card;
        let timer_id = timeout_ms.map(|ms| {
            spawn_expiry_timer(Rc::downgrade(&self.inner), self.sig_tx.clone(), id, ms)
        });

        let (win_to_present, stack_to_insert) = {
            let mut st = self.inner.borrow_mut();
            let (win, stack) = ensure_window(&self.app, &mut st);
            st.toasts.push(ActiveToast {
                id,
                urgency,
                card: card.clone(),
                summary_label: built.summary_label,
                body_label: built.body_label,
                remaining_ms: timeout_ms,
                started_at: timeout_ms.map(|_| Instant::now()),
                timer_id,
                hovered: false,
            });
            (win, stack)
        };

        if is_bottom_position(cfg.position) {
            stack_to_insert.append(&card);
        } else {
            stack_to_insert.prepend(&card);
        }
        win_to_present.present();
    }

    fn attach_text_click(&self, widget: &impl IsA<gtk4::Widget>, id: u32, default_action: bool, is_resident: bool) {
        let left_click = gtk4::GestureClick::new();
        left_click.set_button(1);
        let weak_click = Rc::downgrade(&self.inner);
        let sig_click = self.sig_tx.clone();
        left_click.connect_released(move |_, _, _, _| {
            if (!default_action || !is_resident)
                && let Some(state_rc) = weak_click.upgrade()
            {
                remove_toast_by_id(&state_rc, id);
            }
            let sig = if default_action {
                DaemonSignal::InvokeAction {
                    id,
                    action_key: "default".to_string(),
                }
            } else {
                DaemonSignal::ToastDismissed { id }
            };
            let _ = sig_click.try_send(sig);
        });
        widget.add_controller(left_click);
    }

    fn build_toast_card(
        &self,
        notification: &StoredNotification,
        cfg: &NotificationsConfig,
    ) -> BuiltToastCard {
        let id = notification.id;
        let is_resident = notification.resident;
        let compact = cfg.compact;
        let (summary_chars, body_chars) = label_max_width_chars(cfg.width, compact);
        let card = gtk4::Box::new(gtk4::Orientation::Vertical, if compact { 4 } else { 6 });
        card.set_size_request(cfg.width, -1);
        card.add_css_class("notify-toast");
        if compact {
            card.add_css_class("compact");
        }
        match notification.urgency {
            NotificationUrgency::Low => card.add_css_class("urgency-low"),
            NotificationUrgency::Normal => card.add_css_class("urgency-normal"),
            NotificationUrgency::Critical => card.add_css_class("urgency-critical"),
        }

        let top_row = gtk4::Box::new(gtk4::Orientation::Horizontal, if compact { 8 } else { 10 });
        if let Some(icon_widget) = build_icon_widget(notification, compact) {
            top_row.append(&icon_widget);
        }

        let content_col = gtk4::Box::new(gtk4::Orientation::Vertical, if compact { 2 } else { 3 });
        content_col.set_hexpand(true);

        let app_label = gtk4::Label::new(Some(&notification.app_name));
        app_label.add_css_class("notify-app");
        app_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        if notification.app_name.trim().is_empty() {
            app_label.set_visible(false);
        }

        let close_btn = gtk4::Button::with_label("✕");
        close_btn.add_css_class("notify-close-btn");
        close_btn.set_valign(gtk4::Align::Start);
        let weak_close = Rc::downgrade(&self.inner);
        let sig_close = self.sig_tx.clone();
        close_btn.connect_clicked(move |_| {
            if let Some(state_rc) = weak_close.upgrade() {
                remove_toast_by_id(&state_rc, id);
            }
            let _ = sig_close.try_send(DaemonSignal::ToastDismissed { id });
        });

        let summary_label = gtk4::Label::new(Some(&notification.summary));
        summary_label.add_css_class("notify-summary");
        summary_label.set_xalign(0.0);
        summary_label.set_wrap(true);
        summary_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        summary_label.set_lines(2);
        summary_label.set_max_width_chars(summary_chars);
        summary_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        let default_action = has_default_action(&notification.actions);
        let mut body_label_ref = None;

        if compact {
            let header_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            summary_label.set_hexpand(true);
            self.attach_text_click(&summary_label, id, default_action, is_resident);
            header_row.append(&summary_label);

            app_label.set_xalign(1.0);
            app_label.set_valign(gtk4::Align::Start);
            app_label.set_max_width_chars(14);
            header_row.append(&app_label);
            header_row.append(&close_btn);
            content_col.append(&header_row);

            let clean_body = strip_notification_markup(&notification.body);
            if !clean_body.trim().is_empty() {
                let body_label = gtk4::Label::new(Some(clean_body.trim()));
                body_label.add_css_class("notify-body");
                body_label.set_xalign(0.0);
                body_label.set_wrap(true);
                body_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
                body_label.set_lines(4);
                body_label.set_max_width_chars(body_chars);
                body_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                self.attach_text_click(&body_label, id, default_action, is_resident);
                content_col.append(&body_label);
                body_label_ref = Some(body_label);
            }
        } else {
            let header_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            app_label.set_xalign(0.0);
            app_label.set_hexpand(true);
            header_row.append(&app_label);
            header_row.append(&close_btn);
            content_col.append(&header_row);

            let text_area = gtk4::Box::new(gtk4::Orientation::Vertical, 3);
            text_area.append(&summary_label);

            let clean_body = strip_notification_markup(&notification.body);
            if !clean_body.trim().is_empty() {
                let body_label = gtk4::Label::new(Some(clean_body.trim()));
                body_label.add_css_class("notify-body");
                body_label.set_xalign(0.0);
                body_label.set_wrap(true);
                body_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
                body_label.set_lines(5);
                body_label.set_max_width_chars(body_chars);
                body_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                text_area.append(&body_label);
                body_label_ref = Some(body_label);
            }
            self.attach_text_click(&text_area, id, default_action, is_resident);
            content_col.append(&text_area);
        }

        if let Some(pct) = notification.progress {
            let bar = gtk4::ProgressBar::new();
            bar.add_css_class("notify-progress");
            bar.set_fraction((f64::from(pct) / 100.0).clamp(0.0, 1.0));
            content_col.append(&bar);
        }

        top_row.append(&content_col);
        card.append(&top_row);

        let buttons = visible_action_buttons(&notification.actions);
        if !buttons.is_empty() {
            let actions_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            actions_row.set_homogeneous(true);
            for action in buttons {
                let btn = gtk4::Button::with_label(&action.label);
                btn.add_css_class("notify-action-btn");
                let weak_act = Rc::downgrade(&self.inner);
                let sig_act = self.sig_tx.clone();
                let key = action.key.clone();
                btn.connect_clicked(move |_| {
                    if !is_resident
                        && let Some(state_rc) = weak_act.upgrade()
                    {
                        remove_toast_by_id(&state_rc, id);
                    }
                    let _ = sig_act.try_send(DaemonSignal::InvokeAction {
                        id,
                        action_key: key.clone(),
                    });
                });
                actions_row.append(&btn);
            }
            card.append(&actions_row);
        }

        let right_click = gtk4::GestureClick::new();
        right_click.set_button(3);
        let weak_rclick = Rc::downgrade(&self.inner);
        let sig_rclick = self.sig_tx.clone();
        right_click.connect_released(move |_, _, _, _| {
            if let Some(state_rc) = weak_rclick.upgrade() {
                remove_toast_by_id(&state_rc, id);
            }
            let _ = sig_rclick.try_send(DaemonSignal::ToastDismissed { id });
        });
        card.add_controller(right_click);

        let motion = gtk4::EventControllerMotion::new();
        let weak_enter = Rc::downgrade(&self.inner);
        motion.connect_enter(move |_, _, _| {
            let Some(state_rc) = weak_enter.upgrade() else {
                return;
            };
            let mut st = state_rc.borrow_mut();
            if let Some(toast) = st.toasts.iter_mut().find(|t| t.id == id) {
                toast.hovered = true;
                if let Some(source_id) = toast.timer_id.take() {
                    source_id.remove();
                }
                if let (Some(rem), Some(started)) = (toast.remaining_ms, toast.started_at.take()) {
                    let elapsed = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
                    toast.remaining_ms = Some(rem.saturating_sub(elapsed));
                }
            }
        });

        let weak_leave = Rc::downgrade(&self.inner);
        let sig_leave = self.sig_tx.clone();
        motion.connect_leave(move |_| {
            let Some(state_rc) = weak_leave.upgrade() else {
                return;
            };
            let mut st = state_rc.borrow_mut();
            if let Some(toast) = st.toasts.iter_mut().find(|t| t.id == id) {
                toast.hovered = false;
                if let Some(rem) = toast.remaining_ms {
                    let resume_ms = rem.max(MIN_RESUME_MS);
                    if let Some(old_id) = toast.timer_id.take() {
                        old_id.remove();
                    }
                    toast.remaining_ms = Some(resume_ms);
                    toast.started_at = Some(Instant::now());
                    toast.timer_id = Some(spawn_expiry_timer(
                        Rc::downgrade(&state_rc),
                        sig_leave.clone(),
                        id,
                        resume_ms,
                    ));
                }
            }
        });
        card.add_controller(motion);

        BuiltToastCard {
            card,
            summary_label,
            body_label: body_label_ref,
        }
    }
}

impl Drop for ToastManager {
    fn drop(&mut self) {
        clear_all_toasts(&self.inner);
    }
}

fn apply_window_layout(win: &ApplicationWindow, stack: &gtk4::Box, cfg: &NotificationsConfig) {
    let (top, bottom, left, right, m_top, m_bottom, m_left, m_right) =
        layout_params(cfg.position, cfg.margin_x, cfg.margin_y);
    win.set_anchor(Edge::Top, top);
    win.set_anchor(Edge::Bottom, bottom);
    win.set_anchor(Edge::Left, left);
    win.set_anchor(Edge::Right, right);
    win.set_margin(Edge::Top, m_top);
    win.set_margin(Edge::Bottom, m_bottom);
    win.set_margin(Edge::Left, m_left);
    win.set_margin(Edge::Right, m_right);
    win.set_default_width(cfg.width);
    stack.set_size_request(cfg.width, -1);
    stack.set_spacing(if cfg.compact { 6 } else { 8 });
}

fn ensure_window(app: &Application, st: &mut ToastState) -> (ApplicationWindow, gtk4::Box) {
    if let (Some(win), Some(stack)) = (st.window.as_ref(), st.stack_box.as_ref()) {
        return (win.clone(), stack.clone());
    }

    let win = ApplicationWindow::builder()
        .application(app)
        .default_width(st.config.width)
        .resizable(false)
        .build();
    win.add_css_class("notify-window");
    win.init_layer_shell();
    win.set_namespace(Some("inerium-notify"));
    win.set_layer(Layer::Overlay);
    win.set_keyboard_mode(KeyboardMode::None);
    win.set_exclusive_zone(0);

    let stack = gtk4::Box::new(gtk4::Orientation::Vertical, if st.config.compact { 6 } else { 8 });
    stack.add_css_class("notify-stack");
    apply_window_layout(&win, &stack, &st.config);
    win.set_child(Some(&stack));

    st.window = Some(win.clone());
    st.stack_box = Some(stack.clone());
    (win, stack)
}

fn remove_toast_by_id(state_rc: &Rc<RefCell<ToastState>>, id: u32) {
    let (removed_card, stack_opt, win_to_close) = {
        let mut st = state_rc.borrow_mut();
        let Some(pos) = st.toasts.iter().position(|t| t.id == id) else {
            return;
        };
        let mut toast = st.toasts.remove(pos);
        if let Some(source_id) = toast.timer_id.take() {
            source_id.remove();
        }
        if st.toasts.is_empty() {
            let win = st.window.take();
            let _ = st.stack_box.take();
            (Some(toast.card), None, win)
        } else {
            (Some(toast.card), st.stack_box.clone(), None)
        }
    };

    if let (Some(stack), Some(card)) = (stack_opt, removed_card) {
        stack.remove(&card);
    }
    if let Some(win) = win_to_close {
        win.close();
    }
}

fn clear_all_toasts(state_rc: &Rc<RefCell<ToastState>>) {
    let win_to_close = {
        let mut st = state_rc.borrow_mut();
        for mut toast in st.toasts.drain(..) {
            if let Some(source_id) = toast.timer_id.take() {
                source_id.remove();
            }
        }
        let _ = st.stack_box.take();
        st.window.take()
    };

    if let Some(win) = win_to_close {
        win.close();
    }
}

fn clear_non_critical_toasts(state_rc: &Rc<RefCell<ToastState>>) {
    let (removed_cards, stack_opt, win_to_close) = {
        let mut st = state_rc.borrow_mut();
        let mut kept = Vec::with_capacity(st.toasts.len());
        let mut removed_cards = Vec::new();
        for mut toast in st.toasts.drain(..) {
            if toast.urgency == NotificationUrgency::Critical {
                kept.push(toast);
            } else {
                if let Some(source_id) = toast.timer_id.take() {
                    source_id.remove();
                }
                removed_cards.push(toast.card);
            }
        }
        st.toasts = kept;

        if st.toasts.is_empty() {
            let _ = st.stack_box.take();
            (removed_cards, None, st.window.take())
        } else {
            (removed_cards, st.stack_box.clone(), None)
        }
    };

    if let Some(win) = win_to_close {
        win.close();
    } else if let Some(stack) = stack_opt {
        for card in removed_cards {
            stack.remove(&card);
        }
    }
}

fn spawn_expiry_timer(
    weak_state: Weak<RefCell<ToastState>>,
    sig_tx: async_channel::Sender<DaemonSignal>,
    id: u32,
    duration_ms: u32,
) -> glib::SourceId {
    glib::timeout_add_local_once(Duration::from_millis(u64::from(duration_ms)), move || {
        let Some(state_rc) = weak_state.upgrade() else {
            return;
        };

        let (removed_card, stack_opt, win_to_close, expired) = {
            let mut st = state_rc.borrow_mut();
            let Some(pos) = st.toasts.iter().position(|t| t.id == id && !t.hovered) else {
                return;
            };
            let mut toast = st.toasts.remove(pos);
            toast.timer_id = None;
            if st.toasts.is_empty() {
                let win = st.window.take();
                let _ = st.stack_box.take();
                (Some(toast.card), None, win, true)
            } else {
                (Some(toast.card), st.stack_box.clone(), None, true)
            }
        };

        if let (Some(stack), Some(card)) = (stack_opt, removed_card) {
            stack.remove(&card);
        }
        if let Some(win) = win_to_close {
            win.close();
        }
        if expired {
            let _ = sig_tx.try_send(DaemonSignal::ToastExpired { id });
        }
    })
}

fn build_icon_widget(notification: &StoredNotification, compact: bool) -> Option<gtk4::Widget> {
    let icon_px = if compact {
        COMPACT_ICON_DISPLAY_PX
    } else {
        ICON_DISPLAY_PX
    };
    let theme_px = if compact {
        COMPACT_THEME_ICON_PX
    } else {
        THEME_ICON_PX
    };
    let abs_image_path = notification
        .image_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && std::path::Path::new(s).is_absolute())
        .map(PathBuf::from);
    let abs_app_icon = {
        let s = notification.app_icon.trim();
        (!s.is_empty() && std::path::Path::new(s).is_absolute()).then(|| PathBuf::from(s))
    };
    let file_path = abs_image_path.or(abs_app_icon);

    if let Some(path) = file_path {
        let image = gtk4::Image::new();
        image.add_css_class("notify-icon");
        image.set_pixel_size(icon_px);
        image.set_valign(gtk4::Align::Start);
        image.set_visible(false);

        let fallback_icon_name = {
            let s = notification.app_icon.trim();
            (!s.is_empty() && !std::path::Path::new(s).is_absolute()).then(|| s.to_string())
        };

        let img_weak = image.downgrade();
        glib::spawn_future_local(async move {
            let decoded = gio::spawn_blocking(move || decode_thumbnail_rgba(&path))
                .await
                .ok()
                .flatten();

            let Some(img) = img_weak.upgrade() else {
                return;
            };

            if let Some((width, height, rgba)) = decoded
                && let (Ok(w_i32), Ok(h_i32)) = (i32::try_from(width), i32::try_from(height))
            {
                let stride = (width as usize).saturating_mul(4);
                let texture = gdk4::MemoryTexture::new(
                    w_i32,
                    h_i32,
                    gdk4::MemoryFormat::R8g8b8a8,
                    &glib::Bytes::from_owned(rgba),
                    stride,
                );
                img.set_paintable(Some(&texture));
                img.set_visible(true);
                return;
            }

            if let Some(ref icon_name) = fallback_icon_name
                && let Some(display) = gdk4::Display::default()
                && gtk4::IconTheme::for_display(&display).has_icon(icon_name)
            {
                img.set_icon_name(Some(icon_name));
                img.set_visible(true);
            }
        });

        return Some(image.upcast());
    }

    let display = gdk4::Display::default()?;
    let theme = gtk4::IconTheme::for_display(&display);

    let theme_icon_name = notification
        .image_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !std::path::Path::new(s).is_absolute() && theme.has_icon(s))
        .or_else(|| {
            let s = notification.app_icon.trim();
            (!s.is_empty() && !std::path::Path::new(s).is_absolute() && theme.has_icon(s))
                .then_some(s)
        });

    if let Some(icon_name) = theme_icon_name {
        let image = gtk4::Image::from_icon_name(icon_name);
        image.add_css_class("notify-icon");
        image.set_pixel_size(theme_px);
        image.set_valign(gtk4::Align::Start);
        return Some(image.upcast());
    }

    None
}

fn decode_thumbnail_rgba(path: &PathBuf) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::open(path).ok()?;
    let thumb = img.resize_to_fill(
        ICON_DECODE_DIM,
        ICON_DECODE_DIM,
        image::imageops::FilterType::Triangle,
    );
    let rgba = thumb.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h, rgba.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(key: &str, label: &str) -> NotificationAction {
        NotificationAction {
            key: key.to_string(),
            label: label.to_string(),
        }
    }

    #[test]
    fn layout_params_maps_all_six_positions() {
        assert_eq!(
            layout_params(NotificationPosition::TopRight, 12, 10),
            (true, false, false, true, 10, 0, 0, 12)
        );
        assert_eq!(
            layout_params(NotificationPosition::TopLeft, 12, 10),
            (true, false, true, false, 10, 0, 12, 0)
        );
        assert_eq!(
            layout_params(NotificationPosition::TopCenter, 12, 10),
            (true, false, false, false, 10, 0, 0, 0)
        );
        assert_eq!(
            layout_params(NotificationPosition::BottomRight, 12, 10),
            (false, true, false, true, 0, 10, 0, 12)
        );
        assert_eq!(
            layout_params(NotificationPosition::BottomLeft, 12, 10),
            (false, true, true, false, 0, 10, 12, 0)
        );
        assert_eq!(
            layout_params(NotificationPosition::BottomCenter, 12, 10),
            (false, true, false, false, 0, 10, 0, 0)
        );
    }

    #[test]
    fn visible_action_buttons_filters_default_and_empty() {
        let only_default = vec![act("default", "Open")];
        assert!(visible_action_buttons(&only_default).is_empty());
        assert!(has_default_action(&only_default));

        let mixed = vec![
            act("default", "Open"),
            act("reply", "Reply"),
            act("blank", "   "),
            act("archive", "Archive"),
        ];
        let visible = visible_action_buttons(&mixed);
        assert_eq!(visible.len(), 2);
        assert_eq!(visible.first().map(|a| a.key.as_str()), Some("reply"));
        assert_eq!(visible.get(1).map(|a| a.key.as_str()), Some("archive"));
    }

    #[test]
    fn label_max_width_chars_scales_with_width() {
        let (s_320, b_320) = label_max_width_chars(320, false);
        let (s_360, b_360) = label_max_width_chars(360, false);
        let (s_compact, b_compact) = label_max_width_chars(320, true);
        assert!(s_360 > s_320);
        assert!(b_360 > b_320);
        assert!(s_compact < s_320);
        assert_eq!(b_compact, b_320);
        let (s_min, b_min) = label_max_width_chars(240, true);
        assert!(s_min >= 12);
        assert!(b_min >= 16);
    }
}
