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
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, Label, Orientation, Revealer, RevealerTransitionType, Scale, Switch,
    ToggleButton, gio, glib,
};
use inerium_tools::notifications::{
    DEFAULT_MAX_HISTORY, MAX_MAX_HISTORY, MIN_MAX_HISTORY, NotificationsConfig,
    load_notifications_config, save_notifications_config, send_reload_config,
};

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;

/// Rounds `val` to the nearest multiple of 5 within `MIN_MAX_HISTORY..=MAX_MAX_HISTORY`,
/// falling back to `DEFAULT_MAX_HISTORY` for non-finite inputs.
pub fn snap_history_limit(val: f64) -> usize {
    if !val.is_finite() {
        return DEFAULT_MAX_HISTORY;
    }
    let clamped = val.clamp(MIN_MAX_HISTORY as f64, MAX_MAX_HISTORY as f64);
    let snapped = ((clamped / 5.0).round() as usize).saturating_mul(5);
    snapped.clamp(MIN_MAX_HISTORY, MAX_MAX_HISTORY)
}

#[derive(Clone)]
struct CardCtx {
    state: Rc<RefCell<NotificationsConfig>>,
    syncing: Rc<Cell<bool>>,
    loaded: Rc<Cell<bool>>,
    pending: Rc<RefCell<Option<NotificationsConfig>>>,
    in_flight: Rc<Cell<bool>>,
    save_timer: Rc<RefCell<Option<glib::SourceId>>>,
    status_cb: StatusCallback,
    lang: Lang,
}

fn cancel_save_timer(timer: &Rc<RefCell<Option<glib::SourceId>>>) {
    if let Some(id) = timer.borrow_mut().take() {
        id.remove();
    }
}

fn save_and_reload(cfg: &NotificationsConfig) -> Result<(), String> {
    save_notifications_config(cfg)?;
    let _ = send_reload_config();
    Ok(())
}

fn enqueue_save(ctx: &CardCtx, cfg: NotificationsConfig) {
    *ctx.pending.borrow_mut() = Some(cfg);
    if ctx.in_flight.get() {
        return;
    }
    ctx.in_flight.set(true);

    let pending_c = Rc::clone(&ctx.pending);
    let in_flight_c = Rc::clone(&ctx.in_flight);
    let status_c = ctx.status_cb.clone();
    let lang = ctx.lang;
    let hold = gio::Application::default().map(|a| a.hold());

    glib::MainContext::default().spawn_local(async move {
        let _hold = hold;
        loop {
            let next_cfg = pending_c.borrow_mut().take();
            let Some(next_cfg) = next_cfg else {
                break;
            };
            let res = gio::spawn_blocking(move || save_and_reload(&next_cfg)).await;
            match res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => status_c.error(&format!(
                    "{}: {e}",
                    tr(
                        lang,
                        "Failed to save notification settings",
                        "Ошибка сохранения настроек уведомлений"
                    )
                )),
                Err(e) => status_c.error(&format!("Task error: {e:?}")),
            }
        }
        in_flight_c.set(false);
    });
}

fn schedule_debounced_save(ctx: &CardCtx) {
    cancel_save_timer(&ctx.save_timer);
    let ctx_c = ctx.clone();
    let id = glib::timeout_add_local_once(Duration::from_millis(200), move || {
        *ctx_c.save_timer.borrow_mut() = None;
        let snapshot = ctx_c.state.borrow().clone();
        enqueue_save(&ctx_c, snapshot);
    });
    *ctx.save_timer.borrow_mut() = Some(id);
}

#[derive(Clone)]
struct CardWidgets {
    sw: glib::WeakRef<Switch>,
    limit_row: glib::WeakRef<Box>,
    scale: glib::WeakRef<Scale>,
    val_lbl: glib::WeakRef<Label>,
    reset_btn: glib::WeakRef<Button>,
}

fn sync_widgets(
    ctx: &CardCtx,
    widgets: &CardWidgets,
    cfg: &NotificationsConfig,
    set_sensitive: Option<bool>,
) {
    let (Some(sw), Some(limit_row), Some(scale), Some(val_lbl), Some(reset_btn)) = (
        widgets.sw.upgrade(),
        widgets.limit_row.upgrade(),
        widgets.scale.upgrade(),
        widgets.val_lbl.upgrade(),
        widgets.reset_btn.upgrade(),
    ) else {
        return;
    };

    ctx.syncing.set(true);
    sw.set_active(cfg.history_enabled);
    limit_row.set_visible(cfg.history_enabled);
    scale.set_value(cfg.max_history as f64);
    val_lbl.set_text(&cfg.max_history.to_string());
    if let Some(sens) = set_sensitive {
        sw.set_sensitive(sens);
        scale.set_sensitive(sens);
        reset_btn.set_sensitive(sens);
    }
    ctx.syncing.set(false);
}

pub fn build_notifications_card(status_cb: &StatusCallback, lang: Lang) -> Box {
    let card = Box::new(Orientation::Vertical, 8);
    card.add_css_class("setup-card");

    let initial_cfg = NotificationsConfig::default();
    let ctx = CardCtx {
        state: Rc::new(RefCell::new(initial_cfg.clone())),
        syncing: Rc::new(Cell::new(true)),
        loaded: Rc::new(Cell::new(false)),
        pending: Rc::new(RefCell::new(None)),
        in_flight: Rc::new(Cell::new(false)),
        save_timer: Rc::new(RefCell::new(None)),
        status_cb: status_cb.clone(),
        lang,
    };

    // Card header
    let head = Box::new(Orientation::Horizontal, 8);
    let info = Box::new(Orientation::Vertical, 2);
    info.set_hexpand(true);

    let title = Label::new(Some(tr(lang, "Notifications", "Уведомления")));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    info.append(&title);

    let sub = Label::new(Some(tr(
        lang,
        "Notification history & Notification Center (~/.config/inerium/notifications.toml)",
        "История уведомлений и Центр уведомлений (~/.config/inerium/notifications.toml)",
    )));
    sub.add_css_class("card-muted");
    sub.set_xalign(0.0);
    sub.set_wrap(true);
    info.append(&sub);
    head.append(&info);

    let toggle_btn = ToggleButton::builder()
        .label(tr(lang, "Customize ▾", "Настроить ▾"))
        .active(false)
        .valign(Align::Center)
        .build();
    toggle_btn.add_css_class("flat-btn");
    head.append(&toggle_btn);
    card.append(&head);

    // Collapsible body
    let revealer = Revealer::builder()
        .transition_type(RevealerTransitionType::SlideDown)
        .transition_duration(180)
        .reveal_child(false)
        .build();

    let body = Box::new(Orientation::Vertical, 10);
    body.set_margin_top(6);

    // 1. Subcard: history toggle + limit slider
    let subcard = Box::new(Orientation::Vertical, 8);
    subcard.add_css_class("setup-subcard");

    let sw_row = Box::new(Orientation::Horizontal, 8);
    let sw_lbl = Label::new(Some(tr(
        lang,
        "Save notification history",
        "Сохранять историю уведомлений",
    )));
    sw_lbl.add_css_class("card-meta");
    sw_lbl.set_xalign(0.0);
    sw_lbl.set_hexpand(true);
    sw_row.append(&sw_lbl);

    let sw = Switch::builder()
        .active(initial_cfg.history_enabled)
        .valign(Align::Center)
        .sensitive(false)
        .build();
    sw.add_css_class("setup-switch");
    sw_row.append(&sw);
    subcard.append(&sw_row);

    let hint_lbl = Label::new(Some(tr(
        lang,
        "When disabled, notifications are not stored and clicking the panel bell toggles Do Not Disturb directly.",
        "Если отключено, история не сохраняется, а клик по колокольчику на панели сразу переключает режим «Не беспокоить».",
    )));
    hint_lbl.add_css_class("card-muted");
    hint_lbl.set_xalign(0.0);
    hint_lbl.set_wrap(true);
    subcard.append(&hint_lbl);

    let limit_row = Box::new(Orientation::Horizontal, 8);
    limit_row.set_visible(initial_cfg.history_enabled);

    let limit_lbl = Label::new(Some(tr(lang, "History limit", "Лимит истории")));
    limit_lbl.add_css_class("card-meta");
    limit_lbl.set_xalign(0.0);
    limit_lbl.set_hexpand(true);
    limit_row.append(&limit_lbl);

    let scale = Scale::with_range(
        Orientation::Horizontal,
        MIN_MAX_HISTORY as f64,
        MAX_MAX_HISTORY as f64,
        5.0,
    );
    scale.set_draw_value(false);
    scale.set_round_digits(0);
    scale.set_size_request(180, -1);
    scale.set_value(initial_cfg.max_history as f64);
    scale.set_sensitive(false);
    crate::ui::guard_scale_scroll(&scale);
    limit_row.append(&scale);

    let val_lbl = Label::new(Some(&initial_cfg.max_history.to_string()));
    val_lbl.add_css_class("card-meta");
    val_lbl.set_width_chars(4);
    val_lbl.set_xalign(1.0);
    limit_row.append(&val_lbl);

    subcard.append(&limit_row);
    body.append(&subcard);

    // 2. Bottom row: Reset to defaults
    let bottom_row = Box::new(Orientation::Horizontal, 8);
    bottom_row.set_halign(Align::End);
    let reset_btn = Button::with_label(tr(lang, "Reset to defaults", "Сбросить по умолчанию"));
    reset_btn.add_css_class("btn-secondary");
    reset_btn.set_sensitive(false);
    bottom_row.append(&reset_btn);
    body.append(&bottom_row);

    revealer.set_child(Some(&body));
    card.append(&revealer);

    // Toggle revealer
    {
        let rev_weak = revealer.downgrade();
        toggle_btn.connect_toggled(move |btn| {
            let active = btn.is_active();
            if let Some(rev) = rev_weak.upgrade() {
                rev.set_reveal_child(active);
            }
            btn.set_label(if active {
                tr(lang, "Hide ▴", "Скрыть ▴")
            } else {
                tr(lang, "Customize ▾", "Настроить ▾")
            });
        });
    }

    // Switch handler (immediate save)
    {
        let ctx_c = ctx.clone();
        let limit_weak = limit_row.downgrade();
        sw.connect_state_set(move |_, enabled| {
            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return glib::Propagation::Proceed;
            }
            cancel_save_timer(&ctx_c.save_timer);
            let snapshot = {
                let mut st = ctx_c.state.borrow_mut();
                st.history_enabled = enabled;
                st.clone()
            };
            if let Some(row) = limit_weak.upgrade() {
                row.set_visible(enabled);
            }
            enqueue_save(&ctx_c, snapshot);
            glib::Propagation::Proceed
        });
    }

    // Slider handler (debounced 200ms save)
    {
        let ctx_c = ctx.clone();
        let val_weak = val_lbl.downgrade();
        scale.connect_value_changed(move |s| {
            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return;
            }
            let snapped = snap_history_limit(s.value());
            if let Some(lbl) = val_weak.upgrade() {
                lbl.set_text(&snapped.to_string());
            }
            {
                let mut st = ctx_c.state.borrow_mut();
                if st.max_history == snapped {
                    return;
                }
                st.max_history = snapped;
            }
            schedule_debounced_save(&ctx_c);
        });
    }

    let widgets = CardWidgets {
        sw: sw.downgrade(),
        limit_row: limit_row.downgrade(),
        scale: scale.downgrade(),
        val_lbl: val_lbl.downgrade(),
        reset_btn: reset_btn.downgrade(),
    };

    // Reset button handler (immediate save)
    {
        let ctx_c = ctx.clone();
        let widgets_c = widgets.clone();
        reset_btn.connect_clicked(move |_| {
            if !ctx_c.loaded.get() {
                return;
            }
            cancel_save_timer(&ctx_c.save_timer);
            let defaults = NotificationsConfig::default();
            *ctx_c.state.borrow_mut() = defaults.clone();

            sync_widgets(&ctx_c, &widgets_c, &defaults, None);

            enqueue_save(&ctx_c, defaults);
            ctx_c.status_cb.ok(tr(
                lang,
                "Notification settings reset to defaults",
                "Настройки уведомлений сброшены по умолчанию",
            ));
        });
    }

    // Flush pending debounced slider save on destroy
    {
        let timer_destroy = Rc::clone(&ctx.save_timer);
        let state_destroy = Rc::clone(&ctx.state);
        card.connect_destroy(move |_| {
            if let Some(id) = timer_destroy.borrow_mut().take() {
                id.remove();
                let cfg = state_destroy.borrow().clone();
                let hold = gio::Application::default().map(|a| a.hold());
                glib::MainContext::default().spawn_local(async move {
                    let _hold = hold;
                    let _ = gio::spawn_blocking(move || save_and_reload(&cfg)).await;
                });
            }
        });
    }

    // Initial async load
    {
        let ctx_c = ctx;
        let card_weak = card.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(cfg) = gio::spawn_blocking(load_notifications_config).await else {
                return;
            };
            if card_weak.upgrade().is_none() {
                return;
            }
            *ctx_c.state.borrow_mut() = cfg.clone();
            ctx_c.loaded.set(true);

            sync_widgets(&ctx_c, &widgets, &cfg, Some(true));
        });
    }

    card
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_history_limit_rounds_to_5_clamps_and_handles_nan() {
        assert_eq!(snap_history_limit(f64::NAN), DEFAULT_MAX_HISTORY);
        assert_eq!(snap_history_limit(f64::INFINITY), DEFAULT_MAX_HISTORY);
        assert_eq!(snap_history_limit(f64::NEG_INFINITY), DEFAULT_MAX_HISTORY);
        assert_eq!(snap_history_limit(0.0), MIN_MAX_HISTORY);
        assert_eq!(snap_history_limit(-20.0), MIN_MAX_HISTORY);
        assert_eq!(snap_history_limit(7.4), 5);
        assert_eq!(snap_history_limit(7.6), 10);
        assert_eq!(snap_history_limit(52.0), 50);
        assert_eq!(snap_history_limit(53.0), 55);
        assert_eq!(snap_history_limit(999.0), MAX_MAX_HISTORY);
    }
}
