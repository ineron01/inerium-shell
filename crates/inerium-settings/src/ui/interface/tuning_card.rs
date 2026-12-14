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
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::{OnceLock, mpsc};
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, ColorDialog, ColorDialogButton, Label, Orientation, Scale, Switch, gio,
    glib,
};
use inerium_theme::{
    AppearanceConfig, DEFAULT_BORDER_GRADIENT, DEFAULT_BORDER_GRADIENT_ANGLE,
};

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;

static HYPRCTL_TX: OnceLock<mpsc::Sender<AppearanceConfig>> = OnceLock::new();

fn notify_appearance_sockets() {
    let runtime_path = inerium_tools::sys::runtime_dir();
    let timeout = Duration::from_millis(300);

    for sock_name in ["inerium-bar.sock", "inerium-popups.sock", "inerium-notifyd.sock"] {
        let sock_path = runtime_path.join(sock_name);
        let Ok(mut stream) = UnixStream::connect(&sock_path) else {
            continue;
        };
        let _ = stream.set_write_timeout(Some(timeout));
        let _ = stream.set_read_timeout(Some(timeout));
        if let Err(e) = stream.write_all(b"reload-appearance\n") {
            eprintln!(
                "[inerium-settings] failed to notify {}: {e}",
                sock_path.display()
            );
            continue;
        }
        let mut buf = [0u8; 16];
        let _ = stream.read(&mut buf);
    }
}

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
                    let lua_code = inerium_theme::build_hyprctl_eval_code(&latest);
                    match Command::new("hyprctl")
                        .args(["eval", &lua_code])
                        .stdin(Stdio::null())
                        .output()
                    {
                        Ok(out) => {
                            let stdout = String::from_utf8_lossy(&out.stdout);
                            let stderr = String::from_utf8_lossy(&out.stderr);
                            if !out.status.success() || stdout.trim() != "ok" {
                                eprintln!(
                                    "[inerium-settings] hyprctl eval failed (code={:?}): stdout={:?}, stderr={:?}",
                                    out.status.code(),
                                    stdout.trim(),
                                    stderr.trim()
                                );
                            }
                        }
                        Err(e) => {
                            eprintln!("[inerium-settings] failed to run hyprctl eval: {e}");
                        }
                    }

                    if let Err(e) = inerium_theme::write_appearance_css(&latest) {
                        eprintln!("[inerium-settings] failed to write appearance.css: {e}");
                    }
                    notify_appearance_sockets();
                }
            });
        tx
    });
    let _ = tx.send(cfg);
}

fn round_opacity(val: f64, min: f64, max: f64) -> f32 {
    if !val.is_finite() {
        return min as f32;
    }
    ((val.clamp(min, max) * 100.0).round() / 100.0) as f32
}

fn color_str_to_gdk_rgba(s: &str) -> gtk4::gdk::RGBA {
    let rgba = inerium_theme::Rgba::parse(s);
    gtk4::gdk::RGBA::new(
        f32::from(rgba.0) / 255.0,
        f32::from(rgba.1) / 255.0,
        f32::from(rgba.2) / 255.0,
        1.0,
    )
}

fn gdk_rgba_to_hex(rgba: &gtk4::gdk::RGBA) -> String {
    let r = (rgba.red().clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgba.green().clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgba.blue().clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn load_current_theme_secondary() -> (String, String) {
    let theme_id = inerium_theme::get_current_theme_id();
    let theme = inerium_theme::load_theme_by_id(&theme_id)
        .unwrap_or_else(|_| inerium_theme::get_fallback_theme(true));
    let secondary = theme.palette.get_border_active_secondary().to_string();
    (theme_id, secondary)
}

fn merge_tuning_into_config(
    base: &AppearanceConfig,
    tuning: &AppearanceConfig,
    border_secondary_update: Option<(&str, Option<&str>)>,
) -> AppearanceConfig {
    let mut merged = base.clone();
    merged.gaps_in = tuning.gaps_in;
    merged.gaps_out = tuning.gaps_out;
    merged.border_size = tuning.border_size;
    merged.rounding = tuning.rounding;
    merged.blur_enabled = tuning.blur_enabled;
    merged.blur_size = tuning.blur_size;
    merged.blur_passes = tuning.blur_passes;
    merged.active_opacity = tuning.active_opacity;
    merged.inactive_opacity = tuning.inactive_opacity;
    merged.border_gradient = tuning.border_gradient;
    merged.border_gradient_angle = tuning.border_gradient_angle;
    if let Some((tid, val)) = border_secondary_update {
        match val {
            Some(hex) => {
                merged
                    .border_secondary_overrides
                    .insert(tid.to_string(), hex.to_string());
            }
            None => {
                merged.border_secondary_overrides.remove(tid);
            }
        }
    }
    merged
}

fn save_appearance_files(
    tuning: &AppearanceConfig,
    border_secondary_update: Option<(&str, Option<&str>)>,
) -> Result<AppearanceConfig, String> {
    let disk = inerium_theme::load_appearance_config();
    let merged = merge_tuning_into_config(&disk, tuning, border_secondary_update);
    inerium_theme::save_appearance_config(&merged)?;
    inerium_theme::write_appearance_lua(&merged)?;
    inerium_theme::write_appearance_css(&merged)?;
    Ok(merged)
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
            let res = gio::spawn_blocking(move || save_appearance_files(&cfg, None).map(|_| ())).await;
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
    border_grad_sw: glib::WeakRef<Switch>,
    border_angle_row: glib::WeakRef<Box>,
    border_angle_scale: glib::WeakRef<Scale>,
    border_angle_val: glib::WeakRef<Label>,
    border_secondary_row: glib::WeakRef<Box>,
    border_secondary_btn: glib::WeakRef<ColorDialogButton>,
    border_secondary_reset: glib::WeakRef<Button>,
}

fn sync_border_secondary_ui(
    cfg: &AppearanceConfig,
    theme_id: &str,
    fallback_secondary: &str,
    refs: &TuningRefs,
) {
    let override_hex = cfg.border_secondary_overrides.get(theme_id);
    let active_color = override_hex.map(String::as_str).unwrap_or(fallback_secondary);
    let rgba = color_str_to_gdk_rgba(active_color);

    if let Some(btn) = refs.border_secondary_btn.upgrade() {
        btn.set_rgba(&rgba);
    }
    if let Some(reset_btn) = refs.border_secondary_reset.upgrade() {
        reset_btn.set_sensitive(override_hex.is_some());
    }
}

fn apply_geometry_to_ui(
    cfg: &AppearanceConfig,
    theme_id: &str,
    fallback_secondary: &str,
    refs: &TuningRefs,
    syncing: &Cell<bool>,
) {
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
    if let Some(sw) = refs.border_grad_sw.upgrade() {
        sw.set_active(cfg.border_gradient);
    }
    if let Some(row) = refs.border_angle_row.upgrade() {
        row.set_sensitive(cfg.border_gradient);
    }
    if let Some(s) = refs.border_angle_scale.upgrade() {
        s.set_value(f64::from(cfg.border_gradient_angle));
    }
    if let Some(l) = refs.border_angle_val.upgrade() {
        l.set_text(&format!("{}°", cfg.border_gradient_angle));
    }
    if let Some(row) = refs.border_secondary_row.upgrade() {
        row.set_sensitive(cfg.border_gradient);
    }
    sync_border_secondary_ui(cfg, theme_id, fallback_secondary, refs);
    syncing.set(false);
}

fn build_slider_row(title: &str, min: f64, max: f64, step: f64) -> (Box, Scale, Label) {
    let row = Box::new(Orientation::Horizontal, 10);

    let lbl = Label::new(Some(title));
    lbl.add_css_class("card-meta");
    lbl.set_xalign(0.0);
    lbl.set_width_chars(14);
    lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&lbl);

    let scale = Scale::with_range(Orientation::Horizontal, min, max, step);
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.set_round_digits(if step < 1.0 { 2 } else { 0 });
    crate::ui::guard_scale_scroll(&scale);
    row.append(&scale);

    let val_lbl = Label::new(Some("0"));
    val_lbl.add_css_class("card-title");
    val_lbl.set_width_chars(5);
    val_lbl.set_xalign(1.0);
    row.append(&val_lbl);

    (row, scale, val_lbl)
}

pub fn build_tuning_card(status_cb: &StatusCallback, lang: Lang) -> Box {
    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");

    let state = Rc::new(RefCell::new(AppearanceConfig::default()));
    let current_theme_id = Rc::new(RefCell::new(String::new()));
    let fallback_secondary = Rc::new(RefCell::new("#727169".to_string()));
    let syncing = Rc::new(Cell::new(true));
    let save_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let theme_generation = Rc::new(Cell::new(0u64));
    let color_apply_generation = Rc::new(Cell::new(0u64));

    // Header
    let header = Box::new(Orientation::Horizontal, 8);
    header.set_valign(Align::Center);
    let title = Label::new(Some(tr(
        lang,
        "Window Geometry & Effects",
        "Геометрия и эффекты окон",
    )));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    header.append(&title);

    let reset_geom_btn = Button::with_label(tr(lang, "Reset geometry", "Сбросить геометрию"));
    reset_geom_btn.add_css_class("btn-secondary");
    header.append(&reset_geom_btn);
    card.append(&header);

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

    // Active border gradient controls
    let border_grad_row = Box::new(Orientation::Horizontal, 10);
    let border_grad_lbl = Label::new(Some(tr(
        lang,
        "Active border gradient",
        "Градиент активной рамки",
    )));
    border_grad_lbl.add_css_class("card-meta");
    border_grad_lbl.set_xalign(0.0);
    border_grad_lbl.set_hexpand(true);
    let border_grad_sw = Switch::new();
    border_grad_sw.add_css_class("setup-switch");
    border_grad_sw.set_valign(Align::Center);
    border_grad_row.append(&border_grad_lbl);
    border_grad_row.append(&border_grad_sw);

    let (border_angle_row, border_angle_scale, border_angle_val) =
        build_slider_row(tr(lang, "Gradient angle", "Угол градиента"), 0.0, 360.0, 5.0);

    let border_secondary_row = Box::new(Orientation::Horizontal, 10);
    border_secondary_row.set_valign(Align::Center);
    let border_secondary_lbl = Label::new(Some(tr(
        lang,
        "Secondary border color",
        "Второй цвет рамки",
    )));
    border_secondary_lbl.add_css_class("card-meta");
    border_secondary_lbl.set_xalign(0.0);
    border_secondary_lbl.set_hexpand(true);

    let color_dialog = ColorDialog::new();
    color_dialog.set_with_alpha(false);
    let border_secondary_btn = ColorDialogButton::new(Some(color_dialog));
    border_secondary_btn.set_valign(Align::Center);

    let border_secondary_reset = Button::with_label(tr(lang, "Reset", "Сбросить"));
    border_secondary_reset.add_css_class("flat-btn");
    border_secondary_reset.set_valign(Align::Center);
    border_secondary_reset.set_sensitive(false);

    border_secondary_row.append(&border_secondary_lbl);
    border_secondary_row.append(&border_secondary_btn);
    border_secondary_row.append(&border_secondary_reset);

    card.append(&gaps_in_row);
    card.append(&gaps_out_row);
    card.append(&border_row);
    card.append(&rounding_row);
    card.append(&blur_row);
    card.append(&blur_size_row);
    card.append(&blur_passes_row);
    card.append(&active_op_row);
    card.append(&inactive_op_row);
    card.append(&opacity_hint);
    card.append(&border_grad_row);
    card.append(&border_angle_row);
    card.append(&border_secondary_row);

    let refs = TuningRefs {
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
        border_grad_sw: border_grad_sw.downgrade(),
        border_angle_row: border_angle_row.downgrade(),
        border_angle_scale: border_angle_scale.downgrade(),
        border_angle_val: border_angle_val.downgrade(),
        border_secondary_row: border_secondary_row.downgrade(),
        border_secondary_btn: border_secondary_btn.downgrade(),
        border_secondary_reset: border_secondary_reset.downgrade(),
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
                let _ = gio::spawn_blocking(move || save_appearance_files(&cfg, None)).await;
            });
        }
    });

    // Initial async load
    {
        let card_weak = card.downgrade();
        let state_c = Rc::clone(&state);
        let theme_id_c = Rc::clone(&current_theme_id);
        let fallback_c = Rc::clone(&fallback_secondary);
        let syncing_c = Rc::clone(&syncing);
        let gen_c = Rc::clone(&theme_generation);
        let my_gen = gen_c.get().wrapping_add(1);
        gen_c.set(my_gen);
        let refs_c = refs.clone();
        glib::MainContext::default().spawn_local(async move {
            let Ok((cfg, (tid, sec))) = gio::spawn_blocking(|| {
                (
                    inerium_theme::load_appearance_config(),
                    load_current_theme_secondary(),
                )
            })
            .await
            else {
                return;
            };
            if card_weak.upgrade().is_none() || gen_c.get() != my_gen {
                return;
            }
            *state_c.borrow_mut() = cfg.clone();
            *theme_id_c.borrow_mut() = tid.clone();
            *fallback_c.borrow_mut() = sec.clone();
            apply_geometry_to_ui(&cfg, &tid, &sec, &refs_c, &syncing_c);
        });
    }

    // Sync secondary border color when active theme changes
    {
        let card_weak = card.downgrade();
        let state_c = Rc::clone(&state);
        let theme_id_c = Rc::clone(&current_theme_id);
        let fallback_c = Rc::clone(&fallback_secondary);
        let syncing_c = Rc::clone(&syncing);
        let gen_c = Rc::clone(&theme_generation);
        let refs_c = refs.clone();
        crate::theme::add_theme_listener(move || {
            if card_weak.upgrade().is_none() {
                return false;
            }
            let card_inner = card_weak.clone();
            let state_inner = Rc::clone(&state_c);
            let theme_id_inner = Rc::clone(&theme_id_c);
            let fallback_inner = Rc::clone(&fallback_c);
            let syncing_inner = Rc::clone(&syncing_c);
            let gen_inner = Rc::clone(&gen_c);
            let refs_inner = refs_c.clone();
            let my_gen = gen_inner.get().wrapping_add(1);
            gen_inner.set(my_gen);

            glib::MainContext::default().spawn_local(async move {
                let Ok((tid, sec)) = gio::spawn_blocking(load_current_theme_secondary).await
                else {
                    return;
                };
                if card_inner.upgrade().is_none() || gen_inner.get() != my_gen {
                    return;
                }
                *theme_id_inner.borrow_mut() = tid.clone();
                *fallback_inner.borrow_mut() = sec.clone();
                let cfg_snapshot = state_inner.borrow().clone();
                syncing_inner.set(true);
                sync_border_secondary_ui(&cfg_snapshot, &tid, &sec, &refs_inner);
                syncing_inner.set(false);
            });
            true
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

    // Active border gradient switch
    {
        let state_c = Rc::clone(&state);
        let syncing_c = Rc::clone(&syncing);
        let timer_c = Rc::clone(&save_timer);
        let angle_row_weak = border_angle_row.downgrade();
        let sec_row_weak = border_secondary_row.downgrade();
        let status_c = status_cb.clone();
        border_grad_sw.connect_state_set(move |_, active| {
            if let Some(row) = angle_row_weak.upgrade() {
                row.set_sensitive(active);
            }
            if let Some(row) = sec_row_weak.upgrade() {
                row.set_sensitive(active);
            }
            if !syncing_c.get() {
                let cfg_snapshot = {
                    let mut st = state_c.borrow_mut();
                    st.border_gradient = active;
                    st.clone()
                };
                send_hyprctl_live(cfg_snapshot.clone());
                schedule_save_config(&timer_c, cfg_snapshot, &status_c, lang);
            }
            glib::Propagation::Proceed
        });
    }

    // Active border gradient angle slider
    {
        let state_c = Rc::clone(&state);
        let syncing_c = Rc::clone(&syncing);
        let timer_c = Rc::clone(&save_timer);
        let lbl_weak = border_angle_val.downgrade();
        let status_c = status_cb.clone();
        border_angle_scale.connect_value_changed(move |s| {
            let v = (s.value().round() as u16).min(360);
            if let Some(l) = lbl_weak.upgrade() {
                l.set_text(&format!("{v}°"));
            }
            if syncing_c.get() {
                return;
            }
            let cfg_snapshot = {
                let mut st = state_c.borrow_mut();
                st.border_gradient_angle = v;
                st.clone()
            };
            send_hyprctl_live(cfg_snapshot.clone());
            schedule_save_config(&timer_c, cfg_snapshot, &status_c, lang);
        });
    }

    // Shared async applier for secondary border color changes
    let apply_secondary_color = {
        let card_weak = card.downgrade();
        let state_c = Rc::clone(&state);
        let theme_id_c = Rc::clone(&current_theme_id);
        let fallback_c = Rc::clone(&fallback_secondary);
        let syncing_c = Rc::clone(&syncing);
        let timer_c = Rc::clone(&save_timer);
        let gen_c = Rc::clone(&color_apply_generation);
        let refs_c = refs.clone();
        let status_c = status_cb.clone();

        move |new_hex: Option<String>| {
            if syncing_c.get() {
                return;
            }
            if let Some(id) = timer_c.borrow_mut().take() {
                id.remove();
            }
            let tid = theme_id_c.borrow().clone();
            if tid.is_empty() {
                return;
            }

            let cfg_snapshot = {
                let mut st = state_c.borrow_mut();
                match new_hex.as_ref() {
                    Some(hex) => {
                        st.border_secondary_overrides
                            .insert(tid.clone(), hex.clone());
                    }
                    None => {
                        st.border_secondary_overrides.remove(&tid);
                    }
                }
                st.clone()
            };

            let fallback = fallback_c.borrow().clone();
            syncing_c.set(true);
            sync_border_secondary_ui(&cfg_snapshot, &tid, &fallback, &refs_c);
            syncing_c.set(false);

            let my_gen = gen_c.get().wrapping_add(1);
            gen_c.set(my_gen);
            let card_inner = card_weak.clone();
            let gen_inner = Rc::clone(&gen_c);
            let status_inner = status_c.clone();

            glib::MainContext::default().spawn_local(async move {
                let cfg_bg = cfg_snapshot.clone();
                let tid_bg = tid.clone();
                let new_hex_bg = new_hex;
                let res = gio::spawn_blocking(move || {
                    let merged =
                        save_appearance_files(&cfg_bg, Some((&tid_bg, new_hex_bg.as_deref())))?;
                    inerium_theme::set_theme_by_id(&tid_bg)?;
                    inerium_theme::write_appearance_lua(&merged)
                })
                .await;

                if card_inner.upgrade().is_none() || gen_inner.get() != my_gen {
                    return;
                }

                match res {
                    Ok(Ok(())) => {
                        send_hyprctl_live(cfg_snapshot);
                        crate::theme::reload_theme();
                    }
                    Ok(Err(e)) => status_inner.error(&format!(
                        "{}: {e}",
                        tr(
                            lang,
                            "Failed to apply border color",
                            "Ошибка применения цвета рамки"
                        )
                    )),
                    Err(e) => status_inner.error(&format!("Task error: {e:?}")),
                }
            });
        }
    };

    // Secondary border color picker
    {
        let apply_c = apply_secondary_color.clone();
        border_secondary_btn.connect_rgba_notify(move |btn| {
            let hex = gdk_rgba_to_hex(&btn.rgba());
            apply_c(Some(hex));
        });
    }

    // Secondary border color reset button
    {
        let apply_c = apply_secondary_color;
        border_secondary_reset.connect_clicked(move |_| {
            apply_c(None);
        });
    }

    // Reset geometry button
    {
        let card_weak = card.downgrade();
        let state_c = Rc::clone(&state);
        let theme_id_c = Rc::clone(&current_theme_id);
        let fallback_c = Rc::clone(&fallback_secondary);
        let syncing_c = Rc::clone(&syncing);
        let timer_c = Rc::clone(&save_timer);
        let refs_c = refs.clone();
        let status_c = status_cb.clone();
        reset_geom_btn.connect_clicked(move |_| {
            if let Some(id) = timer_c.borrow_mut().take() {
                id.remove();
            }
            let tid = theme_id_c.borrow().clone();
            let fallback = fallback_c.borrow().clone();
            let (cfg_snapshot, had_secondary_override) = {
                let mut st = state_c.borrow_mut();
                let had_override = !tid.is_empty()
                    && st.border_secondary_overrides.contains_key(&tid);
                let mut fresh = AppearanceConfig {
                    accent_overrides: st.accent_overrides.clone(),
                    border_secondary_overrides: st.border_secondary_overrides.clone(),
                    font_ui: st.font_ui.clone(),
                    font_mono: st.font_mono.clone(),
                    font_size: st.font_size,
                    cursor_theme: st.cursor_theme.clone(),
                    cursor_size: st.cursor_size,
                    border_gradient: DEFAULT_BORDER_GRADIENT,
                    border_gradient_angle: DEFAULT_BORDER_GRADIENT_ANGLE,
                    ..Default::default()
                };
                if !tid.is_empty() {
                    fresh.border_secondary_overrides.remove(&tid);
                }
                *st = fresh.clone();
                (fresh, had_override)
            };
            apply_geometry_to_ui(&cfg_snapshot, &tid, &fallback, &refs_c, &syncing_c);
            send_hyprctl_live(cfg_snapshot.clone());
            let card_inner = card_weak.clone();
            let status_inner = status_c.clone();
            glib::MainContext::default().spawn_local(async move {
                let cfg_bg = cfg_snapshot.clone();
                let tid_bg = tid.clone();
                let res = gio::spawn_blocking(move || {
                    let border_update = if tid_bg.is_empty() {
                        None
                    } else {
                        Some((tid_bg.as_str(), None))
                    };
                    let merged = save_appearance_files(&cfg_bg, border_update)?;
                    if had_secondary_override && !tid_bg.is_empty() {
                        inerium_theme::set_theme_by_id(&tid_bg)?;
                        inerium_theme::write_appearance_lua(&merged)?;
                    }
                    Ok::<(), String>(())
                })
                .await;
                if card_inner.upgrade().is_none() {
                    return;
                }
                match res {
                    Ok(Ok(())) => {
                        if had_secondary_override {
                            crate::theme::reload_theme();
                        }
                        status_inner.ok(tr(
                            lang,
                            "Window geometry reset to defaults",
                            "Геометрия окон сброшена по умолчанию",
                        ));
                    }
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
    fn opacity_rounds_to_two_decimals_and_clamps() {
        assert!((round_opacity(0.956, 0.70, 1.00) - 0.96).abs() < 1e-5);
        assert!((round_opacity(0.50, 0.70, 1.00) - 0.70).abs() < 1e-5);
        assert!((round_opacity(1.20, 0.60, 1.00) - 1.00).abs() < 1e-5);
        assert!((round_opacity(f64::NAN, 0.60, 1.00) - 0.60).abs() < 1e-5);
    }

    #[test]
    fn color_roundtrip_between_hex_and_gdk_rgba() {
        let rgba = color_str_to_gdk_rgba("#7fb4ca");
        assert_eq!(gdk_rgba_to_hex(&rgba), "#7fb4ca");

        let rgba_func = color_str_to_gdk_rgba("rgba(18, 34, 51, 0.8)");
        assert_eq!(gdk_rgba_to_hex(&rgba_func), "#122233");
    }

    #[test]
    fn merge_tuning_into_config_preserves_other_cards_overrides() {
        let mut base = AppearanceConfig {
            font_ui: Some("Inter".to_string()),
            font_mono: Some("JetBrainsMono Nerd Font".to_string()),
            font_size: Some(11.5),
            cursor_theme: Some("Bibata-Modern-Ice".to_string()),
            cursor_size: Some(24),
            ..Default::default()
        };
        base.accent_overrides
            .insert("kanagawa-dragon".to_string(), "#7fb4ca".to_string());
        base.border_secondary_overrides
            .insert("nord".to_string(), "#88c0d0".to_string());

        let tuning = AppearanceConfig {
            gaps_in: 8,
            gaps_out: 12,
            border_size: 2,
            rounding: 14,
            blur_enabled: false,
            blur_size: 10,
            blur_passes: 4,
            active_opacity: 0.92,
            inactive_opacity: 0.80,
            border_gradient: false,
            border_gradient_angle: 135,
            ..Default::default()
        };

        let merged_geom = merge_tuning_into_config(&base, &tuning, None);
        assert_eq!(merged_geom.gaps_in, 8);
        assert_eq!(merged_geom.border_gradient_angle, 135);
        assert!(!merged_geom.border_gradient);
        assert_eq!(merged_geom.font_ui.as_deref(), Some("Inter"));
        assert_eq!(
            merged_geom.font_mono.as_deref(),
            Some("JetBrainsMono Nerd Font")
        );
        assert_eq!(merged_geom.font_size, Some(11.5));
        assert_eq!(
            merged_geom.cursor_theme.as_deref(),
            Some("Bibata-Modern-Ice")
        );
        assert_eq!(merged_geom.cursor_size, Some(24));
        assert_eq!(
            merged_geom.accent_overrides.get("kanagawa-dragon").map(String::as_str),
            Some("#7fb4ca")
        );
        assert_eq!(
            merged_geom.border_secondary_overrides.get("nord").map(String::as_str),
            Some("#88c0d0")
        );

        let merged_set = merge_tuning_into_config(
            &merged_geom,
            &tuning,
            Some(("kanagawa-dragon", Some("#ff00aa"))),
        );
        assert_eq!(
            merged_set
                .border_secondary_overrides
                .get("kanagawa-dragon")
                .map(String::as_str),
            Some("#ff00aa")
        );
        assert_eq!(
            merged_set
                .border_secondary_overrides
                .get("nord")
                .map(String::as_str),
            Some("#88c0d0")
        );

        let merged_reset =
            merge_tuning_into_config(&merged_set, &tuning, Some(("kanagawa-dragon", None)));
        assert!(!merged_reset
            .border_secondary_overrides
            .contains_key("kanagawa-dragon"));
        assert_eq!(
            merged_reset
                .border_secondary_overrides
                .get("nord")
                .map(String::as_str),
            Some("#88c0d0")
        );
        assert_eq!(merged_reset.font_ui.as_deref(), Some("Inter"));
    }
}
