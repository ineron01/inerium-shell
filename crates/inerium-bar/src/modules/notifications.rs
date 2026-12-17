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
use std::rc::Rc;
use std::sync::mpsc;
use std::thread::JoinHandle;

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, GestureClick, Label};
use inerium_i18n::Lang;
use inerium_tools::notifications::NotifyStatus;

use crate::ipc;
use crate::monitors::BarWindowContext;

const NOTIF_POLL_INTERVAL_SECS: u32 = 15;
const ICON_DND_ON: &str = "󰂛";
const ICON_DND_OFF: &str = "󰂚";

enum NotifWorkerMsg {
    Refresh,
    ToggleDnd,
}

type NotifyListener = Box<dyn Fn(&NotifyStatus)>;

struct NotifyHubInner {
    status: NotifyStatus,
    listeners: Vec<NotifyListener>,
    worker_tx: Option<mpsc::Sender<NotifWorkerMsg>>,
    worker_handle: Option<JoinHandle<()>>,
    poll_source: Option<glib::SourceId>,
}

/// Unified background poller and state broadcaster shared by `notifications` and `dnd` modules.
pub struct NotifyStateHub {
    inner: Rc<RefCell<NotifyHubInner>>,
}

impl Drop for NotifyStateHub {
    fn drop(&mut self) {
        let (poll_source, worker_handle) = {
            let mut st = self.inner.borrow_mut();
            st.worker_tx = None;
            st.listeners.clear();
            (st.poll_source.take(), st.worker_handle.take())
        };
        if let Some(source_id) = poll_source {
            source_id.remove();
        }
        if let Some(handle) = worker_handle {
            let _ = handle.join();
        }
    }
}

impl NotifyStateHub {
    /// Creates the shared hub with a single worker thread and 15-second fallback timer.
    pub fn new() -> Rc<Self> {
        let (worker_tx, worker_rx) = mpsc::channel::<NotifWorkerMsg>();
        let (ui_tx, ui_rx) = async_channel::unbounded::<NotifyStatus>();

        let worker_handle = std::thread::Builder::new()
            .name("inerium-bar-notify".to_string())
            .spawn(move || {
                let initial = inerium_tools::notifications::get_status().unwrap_or_default();
                let _ = ui_tx.send_blocking(initial);

                while let Ok(msg) = worker_rx.recv() {
                    match msg {
                        NotifWorkerMsg::Refresh => {
                            let status =
                                inerium_tools::notifications::get_status().unwrap_or_default();
                            let _ = ui_tx.send_blocking(status);
                        }
                        NotifWorkerMsg::ToggleDnd => {
                            inerium_tools::tools::dnd::toggle_dnd();
                            let status =
                                inerium_tools::notifications::get_status().unwrap_or_default();
                            let _ = ui_tx.send_blocking(status);
                        }
                    }
                }
            })
            .ok();

        let inner = Rc::new(RefCell::new(NotifyHubInner {
            status: NotifyStatus::default(),
            listeners: Vec::new(),
            worker_tx: Some(worker_tx),
            worker_handle,
            poll_source: None,
        }));

        let weak_for_rx = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(status) = ui_rx.recv().await {
                let Some(strong) = weak_for_rx.upgrade() else {
                    break;
                };
                let mut st = strong.borrow_mut();
                st.status = status.clone();
                for listener in &st.listeners {
                    listener(&status);
                }
            }
        });

        let weak_for_timer = Rc::downgrade(&inner);
        let source_id = glib::timeout_add_seconds_local(NOTIF_POLL_INTERVAL_SECS, move || {
            let Some(strong) = weak_for_timer.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if let Some(tx) = strong.borrow().worker_tx.clone() {
                let _ = tx.send(NotifWorkerMsg::Refresh);
            }
            glib::ControlFlow::Continue
        });
        inner.borrow_mut().poll_source = Some(source_id);

        Rc::new(Self { inner })
    }

    /// Subscribes a UI callback to `NotifyStatus` updates (invoked immediately with current state).
    pub fn subscribe(&self, cb: impl Fn(&NotifyStatus) + 'static) {
        let mut st = self.inner.borrow_mut();
        cb(&st.status);
        st.listeners.push(Box::new(cb));
    }

    /// Returns the latest cached `NotifyStatus`.
    pub fn current_status(&self) -> NotifyStatus {
        self.inner.borrow().status.clone()
    }

    /// Requests an asynchronous status refresh on the shared worker thread.
    pub fn trigger_refresh(&self) {
        if let Some(tx) = self.inner.borrow().worker_tx.clone() {
            let _ = tx.send(NotifWorkerMsg::Refresh);
        }
    }

    /// Toggles Do-Not-Disturb asynchronously on the shared worker thread.
    pub fn trigger_toggle_dnd(&self) {
        if let Some(tx) = self.inner.borrow().worker_tx.clone() {
            let _ = tx.send(NotifWorkerMsg::ToggleDnd);
        }
    }
}

struct NotificationsInner {
    status: NotifyStatus,
    buttons: Vec<(glib::WeakRef<Button>, glib::WeakRef<Label>, bool)>,
}

/// Shared notifications & DND controller across all monitor bar windows.
pub struct NotificationsController {
    inner: Rc<RefCell<NotificationsInner>>,
    hub: Rc<NotifyStateHub>,
}

impl Drop for NotificationsController {
    fn drop(&mut self) {
        self.inner.borrow_mut().buttons.clear();
    }
}

/// Formats the unread badge suffix appended after the bell glyph.
pub fn format_notifications_label(status: &NotifyStatus) -> String {
    if status.dnd {
        String::new()
    } else if status.history_enabled && status.unread > 0 {
        if status.unread > 99 {
            " 99+".to_string()
        } else {
            format!(" {}", status.unread)
        }
    } else {
        String::new()
    }
}

/// Formats the notifications button text for horizontal or vertical bar layouts.
pub fn format_notifications_text(status: &NotifyStatus, vertical: bool) -> String {
    let icon = if status.dnd { ICON_DND_ON } else { ICON_DND_OFF };
    if !vertical {
        let suffix = format_notifications_label(status);
        return format!("{icon}{suffix}");
    }

    if !status.dnd && status.history_enabled && status.unread > 0 {
        if status.unread > 99 {
            format!("{icon}\n99+")
        } else {
            format!("{icon}\n{}", status.unread)
        }
    } else {
        icon.to_string()
    }
}

/// Formats the localized tooltip for the notifications bar button.
pub fn format_notifications_tooltip(status: &NotifyStatus, lang: Lang) -> String {
    let dnd_str = match (status.dnd, lang) {
        (true, Lang::En) => "On",
        (false, Lang::En) => "Off",
        (true, Lang::Ru) => "Вкл",
        (false, Lang::Ru) => "Выкл",
    };

    if status.history_enabled {
        match lang {
            Lang::En => format!(
                "Notifications · DND: {dnd_str}\nUnread: {} · Total: {}\nLMB: Notification Center · RMB: Toggle DND",
                status.unread, status.total
            ),
            Lang::Ru => format!(
                "Уведомления · Не беспокоить: {dnd_str}\nНепрочитано: {} · Всего: {}\nЛКМ: Центр уведомлений · ПКМ: Не беспокоить",
                status.unread, status.total
            ),
        }
    } else {
        match lang {
            Lang::En => format!(
                "Notifications · DND: {dnd_str}\nHistory disabled\nLMB / RMB: Toggle DND"
            ),
            Lang::Ru => format!(
                "Уведомления · Не беспокоить: {dnd_str}\nИстория отключена\nЛКМ / ПКМ: Не беспокоить"
            ),
        }
    }
}

impl NotificationsController {
    /// Creates the shared controller backed by the unified [`NotifyStateHub`].
    pub fn new(hub: Rc<NotifyStateHub>) -> Rc<Self> {
        let inner = Rc::new(RefCell::new(NotificationsInner {
            status: hub.current_status(),
            buttons: Vec::new(),
        }));

        let weak_inner = Rc::downgrade(&inner);
        hub.subscribe(move |status| {
            if let Some(strong) = weak_inner.upgrade() {
                apply_state(&strong, status.clone());
            }
        });

        Rc::new(Self { inner, hub })
    }

    /// Attaches a notifications button to `container` and wires LMB/RMB handlers.
    pub fn attach(self: &Rc<Self>, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let vertical = ctx.resolved.position.is_vertical();
        let lbl = Label::new(None);
        if vertical {
            lbl.set_hexpand(true);
            lbl.set_halign(gtk4::Align::Center);
            lbl.set_xalign(0.5);
            lbl.set_justify(gtk4::Justification::Center);
        }

        let btn = Button::builder()
            .focusable(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "notifications-btn",
            ])
            .build();
        btn.set_child(Some(&lbl));
        self.register_button(&btn, &lbl, vertical);

        let mod_cfg = ctx.config.modules.get("notifications").cloned();
        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        let ctrl_lmb = Rc::downgrade(self);
        let win_lmb = ctx.window.downgrade();
        let btn_lmb = btn.downgrade();
        let conn_lmb = ctx.connector.clone();
        let resolved_lmb = ctx.resolved.clone();
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
                return;
            }
            let Some(ctrl) = ctrl_lmb.upgrade() else {
                return;
            };
            let history_enabled = ctrl.inner.borrow().status.history_enabled;
            if history_enabled {
                let anchor = win_lmb
                    .upgrade()
                    .zip(btn_lmb.upgrade())
                    .and_then(|(w, b)| super::widget_popup_anchor(&w, &b, &resolved_lmb));
                ipc::send_popup_command_anchored_async(
                    "notifications",
                    anchor,
                    Some(&conn_lmb),
                    resolved_lmb.position,
                );
            } else {
                ctrl.trigger_toggle_dnd();
            }
        });

        let rmb_cmd = mod_cfg.and_then(|c| c.on_click_right);
        let ctrl_rmb = Rc::downgrade(self);
        let rmb = GestureClick::builder().button(3).build();
        rmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            if let Some(ref cmd) = rmb_cmd {
                ipc::spawn_shell_action(cmd);
            } else if let Some(ctrl) = ctrl_rmb.upgrade() {
                ctrl.trigger_toggle_dnd();
            }
        });
        btn.add_controller(rmb);

        container.append(&btn);
    }

    /// Triggers an asynchronous status refresh from the shared hub.
    #[allow(dead_code)]
    pub fn trigger_refresh(&self) {
        self.hub.trigger_refresh();
    }

    /// Toggles DND state asynchronously via the shared hub.
    pub fn trigger_toggle_dnd(&self) {
        self.hub.trigger_toggle_dnd();
    }

    /// Updates localized tooltips on all live notification buttons.
    pub fn refresh_locale(&self) {
        let (status, buttons) = {
            let mut st = self.inner.borrow_mut();
            st.buttons
                .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
            let buttons: Vec<Button> = st.buttons.iter().filter_map(|(b, _, _)| b.upgrade()).collect();
            (st.status.clone(), buttons)
        };
        let tooltip = format_notifications_tooltip(&status, Lang::get());
        for btn in buttons {
            btn.set_tooltip_text(Some(&tooltip));
        }
    }

    fn register_button(&self, btn: &Button, lbl: &Label, vertical: bool) {
        let status = {
            let mut st = self.inner.borrow_mut();
            st.buttons
                .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
            st.buttons
                .push((btn.downgrade(), lbl.downgrade(), vertical));
            st.status.clone()
        };
        update_button(btn, lbl, &status, Lang::get(), vertical);
    }
}

fn apply_state(inner: &Rc<RefCell<NotificationsInner>>, status: NotifyStatus) {
    let buttons: Vec<(Button, Label, bool)> = {
        let mut st = inner.borrow_mut();
        st.status = status.clone();
        st.buttons
            .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
        st.buttons
            .iter()
            .filter_map(|(b, l, v)| Some((b.upgrade()?, l.upgrade()?, *v)))
            .collect()
    };

    let lang = Lang::get();
    for (btn, lbl, vertical) in buttons {
        update_button(&btn, &lbl, &status, lang, vertical);
    }
}

fn update_button(
    btn: &Button,
    lbl: &Label,
    status: &NotifyStatus,
    lang: Lang,
    vertical: bool,
) {
    lbl.set_label(&format_notifications_text(status, vertical));

    if status.dnd {
        btn.add_css_class("on");
    } else {
        btn.remove_css_class("on");
    }

    if !status.dnd && status.history_enabled && status.unread > 0 {
        btn.add_css_class("has-unread");
    } else {
        btn.remove_css_class("has-unread");
    }

    btn.set_tooltip_text(Some(&format_notifications_tooltip(status, lang)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_notifications_label_handles_dnd_unread_and_cap() {
        assert_eq!(
            format_notifications_label(&NotifyStatus {
                dnd: true,
                unread: 5,
                total: 10,
                history_enabled: true,
            }),
            ""
        );
        assert_eq!(
            format_notifications_label(&NotifyStatus {
                dnd: false,
                unread: 0,
                total: 3,
                history_enabled: true,
            }),
            ""
        );
        assert_eq!(
            format_notifications_label(&NotifyStatus {
                dnd: false,
                unread: 7,
                total: 12,
                history_enabled: true,
            }),
            " 7"
        );
        assert_eq!(
            format_notifications_label(&NotifyStatus {
                dnd: false,
                unread: 120,
                total: 150,
                history_enabled: true,
            }),
            " 99+"
        );
        assert_eq!(
            format_notifications_label(&NotifyStatus {
                dnd: false,
                unread: 4,
                total: 4,
                history_enabled: false,
            }),
            ""
        );
    }

    #[test]
    fn format_notifications_text_handles_vertical_layout() {
        assert_eq!(
            format_notifications_text(
                &NotifyStatus {
                    dnd: false,
                    unread: 5,
                    total: 5,
                    history_enabled: true,
                },
                true
            ),
            format!("{ICON_DND_OFF}\n5")
        );
        assert_eq!(
            format_notifications_text(
                &NotifyStatus {
                    dnd: false,
                    unread: 120,
                    total: 120,
                    history_enabled: true,
                },
                true
            ),
            format!("{ICON_DND_OFF}\n99+")
        );
        assert_eq!(
            format_notifications_text(
                &NotifyStatus {
                    dnd: true,
                    unread: 5,
                    total: 5,
                    history_enabled: true,
                },
                true
            ),
            ICON_DND_ON
        );
        assert_eq!(
            format_notifications_text(
                &NotifyStatus {
                    dnd: false,
                    unread: 0,
                    total: 0,
                    history_enabled: true,
                },
                true
            ),
            ICON_DND_OFF
        );
    }

    #[test]
    fn format_notifications_tooltip_handles_history_and_locales() {
        let active = NotifyStatus {
            dnd: false,
            unread: 2,
            total: 5,
            history_enabled: true,
        };
        let en = format_notifications_tooltip(&active, Lang::En);
        assert!(en.contains("DND: Off"));
        assert!(en.contains("Unread: 2"));
        assert!(en.contains("Total: 5"));
        assert!(en.contains("LMB: Notification Center · RMB: Toggle DND"));

        let ru = format_notifications_tooltip(&active, Lang::Ru);
        assert!(ru.contains("Не беспокоить: Выкл"));
        assert!(ru.contains("Непрочитано: 2"));
        assert!(ru.contains("Всего: 5"));
        assert!(ru.contains("ЛКМ: Центр уведомлений · ПКМ: Не беспокоить"));

        let no_hist = NotifyStatus {
            dnd: true,
            unread: 0,
            total: 0,
            history_enabled: false,
        };
        let en_nh = format_notifications_tooltip(&no_hist, Lang::En);
        assert!(en_nh.contains("DND: On"));
        assert!(en_nh.contains("History disabled"));
        assert!(en_nh.contains("LMB / RMB: Toggle DND"));

        let ru_nh = format_notifications_tooltip(&no_hist, Lang::Ru);
        assert!(ru_nh.contains("Не беспокоить: Вкл"));
        assert!(ru_nh.contains("История отключена"));
        assert!(ru_nh.contains("ЛКМ / ПКМ: Не беспокоить"));
    }
}
