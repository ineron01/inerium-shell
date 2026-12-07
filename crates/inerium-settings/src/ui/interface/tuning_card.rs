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
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::{OnceLock, mpsc};
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, ColorDialog, ColorDialogButton, Label, Orientation, Scale, Switch, gio,
    glib,
};
use inerium_theme::AppearanceConfig;

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;

static HYPRCTL_TX: OnceLock<mpsc::Sender<AppearanceConfig>> = OnceLock::new();

fn send_hyprctl_live(cfg: AppearanceConfig) {
    let tx = HYPRCTL_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<AppearanceConfig>();
        let _ = std::thread::Builder::new()
            .name("inerium-appearance-live".into())
            .spawn(move || {
                while let Ok(mut latest) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        latest = newer;
                    }
                    let batch = inerium_theme::build_hyprctl_batch_args(&latest);
                    let _ = Command::new("hyprctl")
                        .args(["--batch", &batch])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
            });
        tx
    });
    let _ = tx.send(cfg);
}

fn rgb_to_hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn hex_to_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let norm = inerium_theme::normalize_accent_hex(hex)?;
    let r = u8::from_str_radix(norm.get(1..3)?, 16).ok()?;
    let g = u8::from_str_radix(norm.get(3..5)?, 16).ok()?;
    let b = u8::from_str_radix(norm.get(5..7)?, 16).ok()?;
    Some((r, g, b))
}

fn rgba_to_rgb(rgba: &gdk4::RGBA) -> (u8, u8, u8) {
    let ch = |v: f32| -> u8 {
        if v.is_finite() {
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        } else {
            0
        }
    };
    (ch(rgba.red()), ch(rgba.green()), ch(rgba.blue()))
}

fn rgb_to_rgba(r: u8, g: u8, b: u8) -> gdk4::RGBA {
    gdk4::RGBA::new(
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        1.0,
    )
}

fn rgba_to_hex(rgba: &gdk4::RGBA) -> String {
    let (r, g, b) = rgba_to_rgb(rgba);
    rgb_to_hex(r, g, b)
}

fn hex_to_rgba(hex: &str) -> Option<gdk4::RGBA> {
    hex_to_rgb(hex).map(|(r, g, b)| rgb_to_rgba(r, g, b))
}

fn round_opacity(val: f64, min: f64, max: f64) -> f32 {
    if !val.is_finite() {
        return min as f32;
    }
    ((val.clamp(min, max) * 100.0).round() / 100.0) as f32
}

fn variant_label_text(variant: &str, lang: Lang) -> &'static str {
    if variant.eq_ignore_ascii_case("light") {
        tr(lang, "Light", "Светлая")
    } else {
        tr(lang, "Dark", "Тёмная")
    }
}

fn save_appearance_and_lua(cfg: &AppearanceConfig) -> Result<(), String> {
    inerium_theme::save_appearance_config(cfg)?;
    inerium_theme::write_appearance_lua(cfg)
}

fn schedule_save_config(
    timer_slot: &Rc<RefCell<Option<glib::SourceId>>>,
    cfg: AppearanceConfig,
    status_cb: &StatusCallback,
    lang: Lang,
) {
    if let Some(old) = timer_slot.borrow_mut().take() {
        old.remove();
    }
    let slot_clear = Rc::clone(timer_slot);
    let status_cb = status_cb.clone();
    let source_id = glib::timeout_add_local_once(Duration::from_millis(250), move || {
        *slot_clear.borrow_mut() = None;
        glib::MainContext::default().spawn_local(async move {
            let res = gio::spawn_blocking(move || save_appearance_and_lua(&cfg)).await;
            match res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => status_cb.error(&format!(
                    "{}: {e}",
                    tr(
                        lang,
                        "Failed to save appearance",
                        "Ошибка сохранения внешнего вида"
                    )
                )),
                Err(e) => status_cb.error(&format!("Task error: {e:?}")),
            }
        });
    });
    *timer_slot.borrow_mut() = Some(source_id);
}

#[derive(Clone)]
struct TuningRefs {
    variant_lbl: glib::WeakRef<Label>,
    color_btn: glib::WeakRef<ColorDialogButton>,
    reset_accent_btn: glib::WeakRef<Button>,
    accent_badge: glib::WeakRef<Label>,
    gaps_in_scale: glib::WeakRef<Scale>,
    gaps_in_val: glib::WeakRef<Label>,
    gaps_out_scale: glib::WeakRef<Scale>,
    gaps_out_val: glib::WeakRef<Label>,
    border_scale: glib::WeakRef<Scale>,
    border_val: glib::WeakRef<Label>,
    rounding_scale: glib::WeakRef<Scale>,
    rounding_val: glib::WeakRef<Label>,
    blur_sw: glib::WeakRef<Switch>,
    blur_size_scale: glib::WeakRef<Scale>,
    blur_size_val: glib::WeakRef<Label>,
    blur_passes_scale: glib::WeakRef<Scale>,
    blur_passes_val: glib::WeakRef<Label>,
    active_op_scale: glib::WeakRef<Scale>,
    active_op_val: glib::WeakRef<Label>,
    inactive_op_scale: glib::WeakRef<Scale>,
    inactive_op_val: glib::WeakRef<Label>,
}

fn update_accent_ui(
    refs: &TuningRefs,
    cfg: &AppearanceConfig,
    variant: &str,
    theme_primary: &str,
    syncing: &Cell<bool>,
    lang: Lang,
) {
    syncing.set(true);
    if let Some(lbl) = refs.variant_lbl.upgrade() {
        lbl.set_text(variant_label_text(variant, lang));
    }

    let override_hex = cfg.accent_for_variant(variant);
    let display_hex = override_hex.unwrap_or(theme_primary);
    if let Some(btn) = refs.color_btn.upgrade()
        && let Some(rgba) = hex_to_rgba(display_hex)
    {
        btn.set_rgba(&rgba);
    }

    if let Some(badge) = refs.accent_badge.upgrade() {
        if let Some(hex) = override_hex {
            badge.set_text(hex);
        } else {
            badge.set_text(tr(lang, "Theme default", "По умолчанию темы"));
        }
    }

    if let Some(reset_btn) = refs.reset_accent_btn.upgrade() {
        reset_btn.set_sensitive(override_hex.is_some());
    }
    syncing.set(false);
}

fn apply_geometry_to_ui(cfg: &AppearanceConfig, refs: &TuningRefs, syncing: &Cell<bool>) {
    syncing.set(true);
    if let Some(s) = refs.gaps_in_scale.upgrade() {
        s.set_value(f64::from(cfg.gaps_in));
    }
    if let Some(l) = refs.gaps_in_val.upgrade() {
        l.set_text(&cfg.gaps_in.to_string());
    }
    if let Some(s) = refs.gaps_out_scale.upgrade() {
        s.set_value(f64::from(cfg.gaps_out));
    }
    if let Some(l) = refs.gaps_out_val.upgrade() {
        l.set_text(&cfg.gaps_out.to_string());
    }
    if let Some(s) = refs.border_scale.upgrade() {
        s.set_value(f64::from(cfg.border_size));
    }
    if let Some(l) = refs.border_val.upgrade() {
        l.set_text(&cfg.border_size.to_string());
    }
    if let Some(s) = refs.rounding_scale.upgrade() {
        s.set_value(f64::from(cfg.rounding));
    }
    if let Some(l) = refs.rounding_val.upgrade() {
        l.set_text(&cfg.rounding.to_string());
    }
    if let Some(sw) = refs.blur_sw.upgrade() {
        sw.set_active(cfg.blur_enabled);
    }
    if let Some(s) = refs.blur_size_scale.upgrade() {
        s.set_value(f64::from(cfg.blur_size));
        s.set_sensitive(cfg.blur_enabled);
    }
    if let Some(l) = refs.blur_size_val.upgrade() {
        l.set_text(&cfg.blur_size.to_string());
    }
    if let Some(s) = refs.blur_passes_scale.upgrade() {
        s.set_value(f64::from(cfg.blur_passes));
        s.set_sensitive(cfg.blur_enabled);
    }
    if let Some(l) = refs.blur_passes_val.upgrade() {
        l.set_text(&cfg.blur_passes.to_string());
    }
    if let Some(s) = refs.active_op_scale.upgrade() {
        s.set_value(f64::from(cfg.active_opacity));
    }
    if let Some(l) = refs.active_op_val.upgrade() {
        l.set_text(&format!("{:.2}", cfg.active_opacity));
    }
    if let Some(s) = refs.inactive_op_scale.upgrade() {
        s.set_value(f64::from(cfg.inactive_opacity));
    }
    if let Some(l) = refs.inactive_op_val.upgrade() {
        l.set_text(&format!("{:.2}", cfg.inactive_opacity));
    }
    syncing.set(false);
}

fn build_slider_row(title: &str, min: f64, max: f64, step: f64) -> (Box, Scale, Label) {
    let row = Box::new(Orientation::Horizontal, 10);

    let lbl = Label::new(Some(title));
    lbl.add_css_class("card-meta");
    lbl.set_xalign(0.0);
    lbl.set_width_chars(18);
    row.append(&lbl);

    let scale = Scale::with_range(Orientation::Horizontal, min, max, step);
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.set_round_digits(if step < 1.0 { 2 } else { 0 });
    row.append(&scale);

    let val_lbl = Label::new(Some("0"));
    val_lbl.add_css_class("card-title");
    val_lbl.set_width_chars(5);
    val_lbl.set_xalign(1.0);
    row.append(&val_lbl);

    (row, scale, val_lbl)
}

#[allow(clippy::too_many_arguments)]
fn apply_accent_async(
    cfg: AppearanceConfig,
    prev_cfg: AppearanceConfig,
    state: Rc<RefCell<AppearanceConfig>>,
    current_variant: Rc<RefCell<String>>,
    theme_primary_hex: Rc<RefCell<String>>,
    syncing: Rc<Cell<bool>>,
    refs: TuningRefs,
    is_applying: Rc<Cell<bool>>,
    status_cb: StatusCallback,
    lang: Lang,
) {
    is_applying.set(true);
    if let Some(btn) = refs.color_btn.upgrade() {
        btn.set_sensitive(false);
    }
    if let Some(btn) = refs.reset_accent_btn.upgrade() {
        btn.set_sensitive(false);
    }

    glib::MainContext::default().spawn_local(async move {
        let cfg_for_bg = cfg.clone();
        let res = gio::spawn_blocking(move || -> Result<(), String> {
            save_appearance_and_lua(&cfg_for_bg)?;
            let id = inerium_theme::get_current_theme_id();
            inerium_theme::set_theme_by_id(&id).map(|_| ())
        })
        .await;

        is_applying.set(false);
        if let Some(btn) = refs.color_btn.upgrade() {
            btn.set_sensitive(true);
        }

        let variant = current_variant.borrow().clone();
        let primary = theme_primary_hex.borrow().clone();

        match res {
            Ok(Ok(())) => {
                crate::theme::reload_theme();
                if let Some(btn) = refs.reset_accent_btn.upgrade() {
                    btn.set_sensitive(cfg.accent_for_variant(&variant).is_some());
                }
                status_cb.ok(tr(lang, "Accent color applied", "Цвет акцента применён"));
            }
            Ok(Err(e)) => {
                *state.borrow_mut() = prev_cfg.clone();
                update_accent_ui(&refs, &prev_cfg, &variant, &primary, &syncing, lang);
                status_cb.error(&format!(
                    "{}: {e}",
                    tr(
                        lang,
                        "Failed to apply accent",
                        "Ошибка применения акцента"
                    )
                ));
            }
            Err(e) => {
                *state.borrow_mut() = prev_cfg.clone();
                update_accent_ui(&refs, &prev_cfg, &variant, &primary, &syncing, lang);
                status_cb.error(&format!("Task error: {e:?}"));
            }
        }
    });
}

fn load_current_theme_meta() -> (String, String) {
    let id = inerium_theme::get_current_theme_id();
    let cfg = inerium_theme::load_theme_by_id(&id)
        .unwrap_or_else(|_| inerium_theme::get_fallback_theme(inerium_theme::is_dark_theme()));
    (
        cfg.theme.variant.clone(),
        cfg.palette.get_primary().to_string(),
    )
}

pub fn build_tuning_card(status_cb: &StatusCallback, lang: Lang) -> Box {
    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");

    let state = Rc::new(RefCell::new(AppearanceConfig::default()));
    let current_variant = Rc::new(RefCell::new("dark".to_string()));
    let theme_primary_hex = Rc::new(RefCell::new("#87a987".to_string()));
    let syncing = Rc::new(Cell::new(true));
    let is_applying_accent = Rc::new(Cell::new(false));
    let save_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

    // Header
    let title = Label::new(Some(tr(
        lang,
        "Accent & Hyprland Geometry",
        "Акцент и геометрия окон Hyprland",
    )));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    card.append(&title);

    // Subsection A: Accent Color
    let accent_sub = Box::new(Orientation::Vertical, 8);
    accent_sub.add_css_class("setup-subcard");

    let accent_head = Box::new(Orientation::Horizontal, 8);
    let accent_title = Label::new(Some(tr(lang, "Accent Color", "Цвет акцента")));
    accent_title.add_css_class("section-label");
    accent_title.set_xalign(0.0);
    accent_title.set_hexpand(true);
    accent_head.append(&accent_title);

    let variant_lbl = Label::new(Some(variant_label_text(&current_variant.borrow(), lang)));
    variant_lbl.add_css_class("kbd-badge");
    accent_head.append(&variant_lbl);
    accent_sub.append(&accent_head);

    let accent_row = Box::new(Orientation::Horizontal, 10);
    accent_row.set_valign(Align::Center);

    let dialog = ColorDialog::builder().with_alpha(false).build();
    let color_btn = ColorDialogButton::new(Some(dialog));
    accent_row.append(&color_btn);

    let accent_badge = Label::new(Some(tr(lang, "Theme default", "По умолчанию темы")));
    accent_badge.add_css_class("kbd-pill");
    accent_badge.set_xalign(0.0);
    accent_badge.set_hexpand(true);
    accent_row.append(&accent_badge);

    let reset_accent_btn = Button::with_label(tr(lang, "Reset", "Сбросить"));
    reset_accent_btn.add_css_class("flat-btn");
    reset_accent_btn.set_sensitive(false);
    accent_row.append(&reset_accent_btn);

    accent_sub.append(&accent_row);
    card.append(&accent_sub);

    // Subsection B: Window Geometry & Blur
    let geom_sub = Box::new(Orientation::Vertical, 8);
    geom_sub.add_css_class("setup-subcard");

    let geom_head = Box::new(Orientation::Horizontal, 8);
    let geom_title = Label::new(Some(tr(
        lang,
        "Window Geometry & Blur",
        "Геометрия и эффекты окон",
    )));
    geom_title.add_css_class("section-label");
    geom_title.set_xalign(0.0);
    geom_title.set_hexpand(true);
    geom_head.append(&geom_title);

    let reset_geom_btn = Button::with_label(tr(lang, "Reset geometry", "Сбросить геометрию"));
    reset_geom_btn.add_css_class("btn-secondary");
    geom_head.append(&reset_geom_btn);
    geom_sub.append(&geom_head);

    let (gaps_in_row, gaps_in_scale, gaps_in_val) =
        build_slider_row(tr(lang, "Inner gaps", "Внутренние отступы"), 0.0, 24.0, 1.0);
    let (gaps_out_row, gaps_out_scale, gaps_out_val) =
        build_slider_row(tr(lang, "Outer gaps", "Внешние отступы"), 0.0, 32.0, 1.0);
    let (border_row, border_scale, border_val) =
        build_slider_row(tr(lang, "Border size", "Толщина рамки"), 0.0, 6.0, 1.0);
    let (rounding_row, rounding_scale, rounding_val) =
        build_slider_row(tr(lang, "Corner rounding", "Скругление углов"), 0.0, 24.0, 1.0);

    let blur_row = Box::new(Orientation::Horizontal, 10);
    let blur_lbl = Label::new(Some(tr(lang, "Window blur", "Размытие окон")));
    blur_lbl.add_css_class("card-meta");
    blur_lbl.set_xalign(0.0);
    blur_lbl.set_hexpand(true);
    let blur_sw = Switch::new();
    blur_sw.add_css_class("setup-switch");
    blur_sw.set_valign(Align::Center);
    blur_row.append(&blur_lbl);
    blur_row.append(&blur_sw);

    let (blur_size_row, blur_size_scale, blur_size_val) =
        build_slider_row(tr(lang, "Blur size", "Размер размытия"), 1.0, 16.0, 1.0);
    let (blur_passes_row, blur_passes_scale, blur_passes_val) =
        build_slider_row(tr(lang, "Blur passes", "Проходы размытия"), 1.0, 6.0, 1.0);
    let (active_op_row, active_op_scale, active_op_val) = build_slider_row(
        tr(lang, "Active opacity", "Прозрачность активного"),
        0.70,
        1.00,
        0.01,
    );
    let (inactive_op_row, inactive_op_scale, inactive_op_val) = build_slider_row(
        tr(lang, "Inactive opacity", "Прозрачность неактивного"),
        0.60,
        1.00,
        0.01,
    );

    let opacity_hint = Label::new(Some(tr(
        lang,
        "Note: browsers, terminals, and media players stay opaque (opacity = \"1.0 override\" in windowrules.lua).",
        "Примечание: браузеры, терминалы и плееры остаются непрозрачными (opacity = \"1.0 override\" в windowrules.lua).",
    )));
    opacity_hint.add_css_class("card-muted");
    opacity_hint.set_xalign(0.0);
    opacity_hint.set_wrap(true);

    geom_sub.append(&gaps_in_row);
    geom_sub.append(&gaps_out_row);
    geom_sub.append(&border_row);
    geom_sub.append(&rounding_row);
    geom_sub.append(&blur_row);
    geom_sub.append(&blur_size_row);
    geom_sub.append(&blur_passes_row);
    geom_sub.append(&active_op_row);
    geom_sub.append(&inactive_op_row);
    geom_sub.append(&opacity_hint);
    card.append(&geom_sub);

    let refs = TuningRefs {
        variant_lbl: variant_lbl.downgrade(),
        color_btn: color_btn.downgrade(),
        reset_accent_btn: reset_accent_btn.downgrade(),
        accent_badge: accent_badge.downgrade(),
        gaps_in_scale: gaps_in_scale.downgrade(),
        gaps_in_val: gaps_in_val.downgrade(),
        gaps_out_scale: gaps_out_scale.downgrade(),
        gaps_out_val: gaps_out_val.downgrade(),
        border_scale: border_scale.downgrade(),
        border_val: border_val.downgrade(),
        rounding_scale: rounding_scale.downgrade(),
        rounding_val: rounding_val.downgrade(),
        blur_sw: blur_sw.downgrade(),
        blur_size_scale: blur_size_scale.downgrade(),
        blur_size_val: blur_size_val.downgrade(),
        blur_passes_scale: blur_passes_scale.downgrade(),
        blur_passes_val: blur_passes_val.downgrade(),
        active_op_scale: active_op_scale.downgrade(),
        active_op_val: active_op_val.downgrade(),
        inactive_op_scale: inactive_op_scale.downgrade(),
        inactive_op_val: inactive_op_val.downgrade(),
    };

    // Destroy cleanup for debounce timer: flush any pending geometry save asynchronously.
    let timer_destroy = Rc::clone(&save_timer);
    let state_destroy = Rc::clone(&state);
    card.connect_destroy(move |_| {
        if let Some(id) = timer_destroy.borrow_mut().take() {
            id.remove();
            let cfg = state_destroy.borrow().clone();
            let hold = gio::Application::default().map(|a| a.hold());
            glib::MainContext::default().spawn_local(async move {
                let _hold = hold;
                let _ = gio::spawn_blocking(move || save_appearance_and_lua(&cfg)).await;
            });
        }
    });

    // Initial async load
    {
        let card_weak = card.downgrade();
        let state_c = Rc::clone(&state);
        let variant_c = Rc::clone(&current_variant);
        let primary_c = Rc::clone(&theme_primary_hex);
        let syncing_c = Rc::clone(&syncing);
        let refs_c = refs.clone();
        glib::MainContext::default().spawn_local(async move {
            let Ok((cfg, (variant, primary))) = gio::spawn_blocking(|| {
                (inerium_theme::load_appearance_config(), load_current_theme_meta())
            })
            .await
            else {
                return;
            };
            if card_weak.upgrade().is_none() {
                return;
            }
            *state_c.borrow_mut() = cfg.clone();
            *variant_c.borrow_mut() = variant.clone();
            *primary_c.borrow_mut() = primary.clone();
            apply_geometry_to_ui(&cfg, &refs_c, &syncing_c);
            update_accent_ui(&refs_c, &cfg, &variant, &primary, &syncing_c, lang);
        });
    }

    // Theme change listener (deferred via spawn_local to avoid re-entrant RefCell borrow)
    {
        let card_weak = card.downgrade();
        let state_c = Rc::clone(&state);
        let variant_c = Rc::clone(&current_variant);
        let primary_c = Rc::clone(&theme_primary_hex);
        let syncing_c = Rc::clone(&syncing);
        let refs_c = refs.clone();
        crate::theme::add_theme_listener(move || {
            if card_weak.upgrade().is_none() {
                return false;
            }
            let card_inner = card_weak.clone();
            let state_inner = Rc::clone(&state_c);
            let variant_inner = Rc::clone(&variant_c);
            let primary_inner = Rc::clone(&primary_c);
            let syncing_inner = Rc::clone(&syncing_c);
            let refs_inner = refs_c.clone();
            glib::MainContext::default().spawn_local(async move {
                let Ok((cfg, (variant, primary))) = gio::spawn_blocking(|| {
                    (inerium_theme::load_appearance_config(), load_current_theme_meta())
                })
                .await
                else {
                    return;
                };
                if card_inner.upgrade().is_none() {
                    return;
                }
                {
                    let mut st = state_inner.borrow_mut();
                    st.accent_dark = cfg.accent_dark.clone();
                    st.accent_light = cfg.accent_light.clone();
                }
                *variant_inner.borrow_mut() = variant.clone();
                *primary_inner.borrow_mut() = primary.clone();
                let snapshot = state_inner.borrow().clone();
                update_accent_ui(&refs_inner, &snapshot, &variant, &primary, &syncing_inner, lang);
            });
            true
        });
    }

    // Accent color picker signal
    {
        let state_c = Rc::clone(&state);
        let variant_c = Rc::clone(&current_variant);
        let primary_c = Rc::clone(&theme_primary_hex);
        let syncing_c = Rc::clone(&syncing);
        let applying_c = Rc::clone(&is_applying_accent);
        let timer_c = Rc::clone(&save_timer);
        let refs_c = refs.clone();
        let status_c = status_cb.clone();
        color_btn.connect_rgba_notify(move |btn| {
            if syncing_c.get() || applying_c.get() {
                return;
            }
            if let Some(id) = timer_c.borrow_mut().take() {
                id.remove();
            }
            let hex = rgba_to_hex(&btn.rgba());
            let (prev_cfg, cfg_snapshot) = {
                let mut st = state_c.borrow_mut();
                let prev = st.clone();
                if variant_c.borrow().eq_ignore_ascii_case("light") {
                    st.accent_light = Some(hex.clone());
                } else {
                    st.accent_dark = Some(hex.clone());
                }
                (prev, st.clone())
            };
            if let Some(badge) = refs_c.accent_badge.upgrade() {
                badge.set_text(&hex);
            }
            apply_accent_async(
                cfg_snapshot,
                prev_cfg,
                Rc::clone(&state_c),
                Rc::clone(&variant_c),
                Rc::clone(&primary_c),
                Rc::clone(&syncing_c),
                refs_c.clone(),
                Rc::clone(&applying_c),
                status_c.clone(),
                lang,
            );
        });
    }

    // Reset accent button signal
    {
        let state_c = Rc::clone(&state);
        let variant_c = Rc::clone(&current_variant);
        let primary_c = Rc::clone(&theme_primary_hex);
        let syncing_c = Rc::clone(&syncing);
        let applying_c = Rc::clone(&is_applying_accent);
        let timer_c = Rc::clone(&save_timer);
        let refs_c = refs.clone();
        let status_c = status_cb.clone();
        reset_accent_btn.connect_clicked(move |_| {
            if applying_c.get() {
                return;
            }
            if let Some(id) = timer_c.borrow_mut().take() {
                id.remove();
            }
            let (prev_cfg, cfg_snapshot) = {
                let mut st = state_c.borrow_mut();
                let prev = st.clone();
                if variant_c.borrow().eq_ignore_ascii_case("light") {
                    st.accent_light = None;
                } else {
                    st.accent_dark = None;
                }
                (prev, st.clone())
            };
            let variant = variant_c.borrow().clone();
            let primary = primary_c.borrow().clone();
            update_accent_ui(&refs_c, &cfg_snapshot, &variant, &primary, &syncing_c, lang);
            apply_accent_async(
                cfg_snapshot,
                prev_cfg,
                Rc::clone(&state_c),
                Rc::clone(&variant_c),
                Rc::clone(&primary_c),
                Rc::clone(&syncing_c),
                refs_c.clone(),
                Rc::clone(&applying_c),
                status_c.clone(),
                lang,
            );
        });
    }

    // Helper macro-free binder for integer sliders
    let connect_int_slider = |scale: &Scale,
                              val_lbl: &Label,
                              min: u32,
                              max: u32,
                              setter: fn(&mut AppearanceConfig, u32)| {
        let state_c = Rc::clone(&state);
        let syncing_c = Rc::clone(&syncing);
        let timer_c = Rc::clone(&save_timer);
        let lbl_weak = val_lbl.downgrade();
        let status_c = status_cb.clone();
        scale.connect_value_changed(move |s| {
            let v = (s.value().round() as u32).clamp(min, max);
            if let Some(l) = lbl_weak.upgrade() {
                l.set_text(&v.to_string());
            }
            if syncing_c.get() {
                return;
            }
            let cfg_snapshot = {
                let mut st = state_c.borrow_mut();
                setter(&mut st, v);
                st.clone()
            };
            send_hyprctl_live(cfg_snapshot.clone());
            schedule_save_config(&timer_c, cfg_snapshot, &status_c, lang);
        });
    };

    connect_int_slider(&gaps_in_scale, &gaps_in_val, 0, 24, |c, v| c.gaps_in = v);
    connect_int_slider(&gaps_out_scale, &gaps_out_val, 0, 32, |c, v| c.gaps_out = v);
    connect_int_slider(&border_scale, &border_val, 0, 6, |c, v| c.border_size = v);
    connect_int_slider(&rounding_scale, &rounding_val, 0, 24, |c, v| c.rounding = v);
    connect_int_slider(&blur_size_scale, &blur_size_val, 1, 16, |c, v| {
        c.blur_size = v;
    });
    connect_int_slider(&blur_passes_scale, &blur_passes_val, 1, 6, |c, v| {
        c.blur_passes = v;
    });

    // Blur switch
    {
        let state_c = Rc::clone(&state);
        let syncing_c = Rc::clone(&syncing);
        let timer_c = Rc::clone(&save_timer);
        let size_weak = blur_size_scale.downgrade();
        let passes_weak = blur_passes_scale.downgrade();
        let status_c = status_cb.clone();
        blur_sw.connect_state_set(move |_, active| {
            if let Some(s) = size_weak.upgrade() {
                s.set_sensitive(active);
            }
            if let Some(s) = passes_weak.upgrade() {
                s.set_sensitive(active);
            }
            if !syncing_c.get() {
                let cfg_snapshot = {
                    let mut st = state_c.borrow_mut();
                    st.blur_enabled = active;
                    st.clone()
                };
                send_hyprctl_live(cfg_snapshot.clone());
                schedule_save_config(&timer_c, cfg_snapshot, &status_c, lang);
            }
            glib::Propagation::Proceed
        });
    }

    // Opacity sliders
    let connect_opacity_slider = |scale: &Scale,
                                  val_lbl: &Label,
                                  min: f64,
                                  max: f64,
                                  setter: fn(&mut AppearanceConfig, f32)| {
        let state_c = Rc::clone(&state);
        let syncing_c = Rc::clone(&syncing);
        let timer_c = Rc::clone(&save_timer);
        let lbl_weak = val_lbl.downgrade();
        let status_c = status_cb.clone();
        scale.connect_value_changed(move |s| {
            let v = round_opacity(s.value(), min, max);
            if let Some(l) = lbl_weak.upgrade() {
                l.set_text(&format!("{v:.2}"));
            }
            if syncing_c.get() {
                return;
            }
            let cfg_snapshot = {
                let mut st = state_c.borrow_mut();
                setter(&mut st, v);
                st.clone()
            };
            send_hyprctl_live(cfg_snapshot.clone());
            schedule_save_config(&timer_c, cfg_snapshot, &status_c, lang);
        });
    };

    connect_opacity_slider(&active_op_scale, &active_op_val, 0.70, 1.00, |c, v| {
        c.active_opacity = v;
    });
    connect_opacity_slider(&inactive_op_scale, &inactive_op_val, 0.60, 1.00, |c, v| {
        c.inactive_opacity = v;
    });

    // Reset geometry button
    {
        let state_c = Rc::clone(&state);
        let syncing_c = Rc::clone(&syncing);
        let timer_c = Rc::clone(&save_timer);
        let refs_c = refs.clone();
        let status_c = status_cb.clone();
        reset_geom_btn.connect_clicked(move |_| {
            if let Some(id) = timer_c.borrow_mut().take() {
                id.remove();
            }
            let cfg_snapshot = {
                let mut st = state_c.borrow_mut();
                let fresh = AppearanceConfig {
                    accent_dark: st.accent_dark.clone(),
                    accent_light: st.accent_light.clone(),
                    ..Default::default()
                };
                *st = fresh.clone();
                fresh
            };
            apply_geometry_to_ui(&cfg_snapshot, &refs_c, &syncing_c);
            send_hyprctl_live(cfg_snapshot.clone());
            let status_inner = status_c.clone();
            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || save_appearance_and_lua(&cfg_snapshot)).await;
                match res {
                    Ok(Ok(())) => status_inner.ok(tr(
                        lang,
                        "Window geometry reset to defaults",
                        "Геометрия окон сброшена по умолчанию",
                    )),
                    Ok(Err(e)) => status_inner.error(&format!(
                        "{}: {e}",
                        tr(
                            lang,
                            "Failed to save geometry",
                            "Ошибка сохранения геометрии"
                        )
                    )),
                    Err(e) => status_inner.error(&format!("Task error: {e:?}")),
                }
            });
        });
    }

    card
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_hex_roundtrip() {
        let hex = rgb_to_hex(135, 169, 135);
        assert_eq!(hex, "#87a987");
        assert_eq!(hex_to_rgb(&hex), Some((135, 169, 135)));
        assert_eq!(hex_to_rgb("#abc"), Some((0xaa, 0xbb, 0xcc)));
        assert_eq!(hex_to_rgb("invalid"), None);
    }

    #[test]
    fn rgba_hex_roundtrip() {
        let rgba = hex_to_rgba("#2563eb").expect("valid hex");
        assert_eq!(rgba_to_hex(&rgba), "#2563eb");

        let black = hex_to_rgba("#000000").expect("black");
        assert_eq!(rgba_to_hex(&black), "#000000");

        let white = hex_to_rgba("#ffffff").expect("white");
        assert_eq!(rgba_to_hex(&white), "#ffffff");
    }

    #[test]
    fn opacity_rounds_to_two_decimals_and_clamps() {
        assert!((round_opacity(0.956, 0.70, 1.00) - 0.96).abs() < 1e-5);
        assert!((round_opacity(0.50, 0.70, 1.00) - 0.70).abs() < 1e-5);
        assert!((round_opacity(1.20, 0.60, 1.00) - 1.00).abs() < 1e-5);
        assert!((round_opacity(f64::NAN, 0.60, 1.00) - 0.60).abs() < 1e-5);
    }
}
