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
use gtk4::{Box as GtkBox, Button, GestureClick};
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

struct NotificationsInner {
    status: NotifyStatus,
    buttons: Vec<glib::WeakRef<Button>>,
    worker_tx: Option<mpsc::Sender<NotifWorkerMsg>>,
    worker_handle: Option<JoinHandle<()>>,
    poll_source: Option<glib::SourceId>,
}

/// Shared notifications & DND controller across all monitor bar windows.
pub struct NotificationsController {
    inner: Rc<RefCell<NotificationsInner>>,
}

impl Drop for NotificationsController {
    fn drop(&mut self) {
        let (poll_source, worker_handle) = {
            let mut st = self.inner.borrow_mut();
            st.worker_tx = None;
            st.buttons.clear();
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
    /// Creates the shared controller, spawns its worker thread, and starts the 15s fallback timer.
    pub fn new() -> Rc<Self> {
        let (worker_tx, worker_rx) = mpsc::channel::<NotifWorkerMsg>();
        let (ui_tx, ui_rx) = async_channel::unbounded::<NotifyStatus>();

        let worker_handle = std::thread::spawn(move || {
            let initial = inerium_tools::notifications::get_status().unwrap_or_default();
            let _ = ui_tx.send_blocking(initial);

            while let Ok(msg) = worker_rx.recv() {
                match msg {
                    NotifWorkerMsg::Refresh => {
                        let status = inerium_tools::notifications::get_status().unwrap_or_default();
                        let _ = ui_tx.send_blocking(status);
                    }
                    NotifWorkerMsg::ToggleDnd => {
                        inerium_tools::tools::dnd::toggle_dnd();
                        let status = inerium_tools::notifications::get_status().unwrap_or_default();
                        let _ = ui_tx.send_blocking(status);
                    }
                }
            }
        });

        let inner = Rc::new(RefCell::new(NotificationsInner {
            status: NotifyStatus::default(),
            buttons: Vec::new(),
            worker_tx: Some(worker_tx),
            worker_handle: Some(worker_handle),
            poll_source: None,
        }));

        let weak_for_rx = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(status) = ui_rx.recv().await {
                if let Some(strong) = weak_for_rx.upgrade() {
                    apply_state(&strong, status);
                } else {
                    break;
                }
            }
        });

        let weak_for_timer = Rc::downgrade(&inner);
        let source_id = glib::timeout_add_seconds_local(NOTIF_POLL_INTERVAL_SECS, move || {
            let Some(strong) = weak_for_timer.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let tx = strong.borrow().worker_tx.clone();
            if let Some(tx) = tx {
                let _ = tx.send(NotifWorkerMsg::Refresh);
            }
            glib::ControlFlow::Continue
        });
        inner.borrow_mut().poll_source = Some(source_id);

        Rc::new(Self { inner })
    }

    /// Attaches a notifications button to `container` and wires LMB/RMB handlers.
    pub fn attach(self: &Rc<Self>, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let btn = Button::builder()
            .focusable(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "notifications-btn",
            ])
            .build();
        self.register_button(&btn);

        let mod_cfg = ctx.config.modules.get("notifications").cloned();
        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        let ctrl_lmb = Rc::downgrade(self);
        let win_lmb = ctx.window.downgrade();
        let btn_lmb = btn.downgrade();
        let conn_lmb = ctx.connector.clone();
        let margin_x = ctx.resolved.margin_x;
        let edge = ctx.resolved.position;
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
                let center_x = win_lmb
                    .upgrade()
                    .zip(btn_lmb.upgrade())
                    .and_then(|(w, b)| super::widget_monitor_center_x(&w, &b, margin_x));
                ipc::send_popup_command_async("notifications", center_x, Some(&conn_lmb), edge);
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

    /// Triggers an asynchronous status refresh from the worker thread.
    pub fn trigger_refresh(&self) {
        let tx = self.inner.borrow().worker_tx.clone();
        if let Some(tx) = tx {
            let _ = tx.send(NotifWorkerMsg::Refresh);
        }
    }

    /// Toggles DND state asynchronously in the worker thread.
    pub fn trigger_toggle_dnd(&self) {
        let tx = self.inner.borrow().worker_tx.clone();
        if let Some(tx) = tx {
            let _ = tx.send(NotifWorkerMsg::ToggleDnd);
        }
    }

    /// Updates localized tooltips on all live notification buttons.
    pub fn refresh_locale(&self) {
        let (status, buttons) = {
            let mut st = self.inner.borrow_mut();
            st.buttons.retain(|w| w.upgrade().is_some());
            let buttons: Vec<Button> = st.buttons.iter().filter_map(|w| w.upgrade()).collect();
            (st.status.clone(), buttons)
        };
        let tooltip = format_notifications_tooltip(&status, Lang::get());
        for btn in buttons {
            btn.set_tooltip_text(Some(&tooltip));
        }
    }

    fn register_button(&self, btn: &Button) {
        let status = {
            let mut st = self.inner.borrow_mut();
            st.buttons.retain(|w| w.upgrade().is_some());
            st.buttons.push(btn.downgrade());
            st.status.clone()
        };
        update_button(btn, &status, Lang::get());
    }
}

fn apply_state(inner: &Rc<RefCell<NotificationsInner>>, status: NotifyStatus) {
    let buttons: Vec<Button> = {
        let mut st = inner.borrow_mut();
        st.status = status.clone();
        st.buttons.retain(|w| w.upgrade().is_some());
        st.buttons.iter().filter_map(|w| w.upgrade()).collect()
    };

    let lang = Lang::get();
    for btn in buttons {
        update_button(&btn, &status, lang);
    }
}

fn update_button(btn: &Button, status: &NotifyStatus, lang: Lang) {
    let icon = if status.dnd { ICON_DND_ON } else { ICON_DND_OFF };
    let suffix = format_notifications_label(status);
    btn.set_label(&format!("{icon}{suffix}"));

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
