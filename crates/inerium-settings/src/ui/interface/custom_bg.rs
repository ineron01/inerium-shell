#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::Cell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, DrawingArea, FlowBox, Label, Orientation, Revealer,
    RevealerTransitionType, SelectionMode, ToggleButton, gio, glib,
};
use inerium_tools::desktop::wallpaper::apply_wallpaper;

use crate::bg_generator::{BackgroundSpec, BgMode, GradientDirection};
use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;
use crate::ui::color_picker::IneriumColorPicker;
use crate::ui::interface::wallpaper_card::WallpaperCardHandle;

struct CustomBgState {
    mode: Cell<BgMode>,
    color_start: Cell<(u8, u8, u8)>,
    color_end: Cell<(u8, u8, u8)>,
    direction: Cell<GradientDirection>,
    is_generating: Cell<bool>,
    syncing: Cell<bool>,
}

impl CustomBgState {
    fn spec(&self) -> BackgroundSpec {
        BackgroundSpec {
            mode: self.mode.get(),
            color_start: self.color_start.get(),
            color_end: self.color_end.get(),
            direction: self.direction.get(),
        }
    }
}

struct SolidPreset {
    name: &'static str,
    color: (u8, u8, u8),
}

struct GradientPreset {
    name: &'static str,
    start: (u8, u8, u8),
    end: (u8, u8, u8),
    direction: GradientDirection,
}

const SOLID_PRESETS: &[SolidPreset] = &[
    SolidPreset {
        name: "Obsidian",
        color: (0x18, 0x16, 0x16),
    },
    SolidPreset {
        name: "Sumi",
        color: (0x1f, 0x1f, 0x28),
    },
    SolidPreset {
        name: "Slate",
        color: (0x22, 0x26, 0x2e),
    },
    SolidPreset {
        name: "Navy",
        color: (0x16, 0x1b, 0x26),
    },
    SolidPreset {
        name: "Snow",
        color: (0xeb, 0xec, 0xf0),
    },
];

const GRADIENT_PRESETS: &[GradientPreset] = &[
    GradientPreset {
        name: "Kanagawa",
        start: (0x1f, 0x1f, 0x28),
        end: (0x2a, 0x2a, 0x37),
        direction: GradientDirection::Diagonal,
    },
    GradientPreset {
        name: "Obsidian",
        start: (0x10, 0x10, 0x14),
        end: (0x24, 0x24, 0x2c),
        direction: GradientDirection::Vertical,
    },
    GradientPreset {
        name: "Nordic",
        start: (0x1b, 0x22, 0x2c),
        end: (0x2e, 0x3c, 0x4f),
        direction: GradientDirection::Diagonal,
    },
    GradientPreset {
        name: "Sunset",
        start: (0x2c, 0x16, 0x24),
        end: (0x4b, 0x26, 0x22),
        direction: GradientDirection::Horizontal,
    },
    GradientPreset {
        name: "Cyber",
        start: (0x12, 0x16, 0x29),
        end: (0x21, 0x38, 0x4f),
        direction: GradientDirection::Radial,
    },
];

fn connect_generate_action(
    btn: &Button,
    other_btn: &Button,
    state: &Rc<CustomBgState>,
    wallpaper_handle: &WallpaperCardHandle,
    status_cb: &StatusCallback,
    lang: Lang,
    save_to_wallpapers: bool,
) {
    let state_c = Rc::clone(state);
    let current_monitor = Rc::clone(&wallpaper_handle.current_monitor);
    let refresh = Rc::clone(&wallpaper_handle.refresh);
    let status_cb_c = status_cb.clone();
    let btn_w = btn.downgrade();
    let other_w = other_btn.downgrade();

    btn.connect_clicked(move |_| {
        if state_c.is_generating.get() {
            return;
        }
        state_c.is_generating.set(true);
        if let Some(b) = btn_w.upgrade() {
            b.set_sensitive(false);
        }
        if let Some(b) = other_w.upgrade() {
            b.set_sensitive(false);
        }

        let spec = state_c.spec();
        let target_mon = current_monitor();
        let status_bg = status_cb_c.clone();
        let state_done = Rc::clone(&state_c);
        let refresh_done = Rc::clone(&refresh);
        let btn_w_done = btn_w.clone();
        let other_w_done = other_w.clone();

        glib::MainContext::default().spawn_local(async move {
            let res = gio::spawn_blocking(move || {
                let path = if save_to_wallpapers {
                    spec.generate_in_wallpapers()?
                } else {
                    spec.generate_in_cache()?
                };
                apply_wallpaper(&path, target_mon.as_deref(), false)?;
                Ok::<_, String>(path)
            })
            .await
            .unwrap_or_else(|e| Err(format!("Task panicked: {e:?}")));

            state_done.is_generating.set(false);
            if let Some(b) = btn_w_done.upgrade() {
                b.set_sensitive(true);
            }
            if let Some(b) = other_w_done.upgrade() {
                b.set_sensitive(true);
            }

            match res {
                Ok(_) => {
                    refresh_done();
                    if save_to_wallpapers {
                        status_bg.ok(tr(
                            lang,
                            "Custom wallpaper saved & applied",
                            "Обои сохранены и применены",
                        ));
                    } else {
                        status_bg.ok(tr(
                            lang,
                            "Custom background applied",
                            "Сгенерированный фон применён",
                        ));
                    }
                }
                Err(e) => status_bg.error(&e),
            }
        });
    });
}

pub fn build_custom_bg_card(
    wallpaper_handle: &WallpaperCardHandle,
    status_cb: &StatusCallback,
    lang: Lang,
) -> Box {
    let card = Box::new(Orientation::Vertical, 8);
    card.add_css_class("setup-card");

    let state = Rc::new(CustomBgState {
        mode: Cell::new(BgMode::Gradient),
        color_start: Cell::new((0x1f, 0x1f, 0x28)),
        color_end: Cell::new((0x2a, 0x2a, 0x37)),
        direction: Cell::new(GradientDirection::Diagonal),
        is_generating: Cell::new(false),
        syncing: Cell::new(false),
    });

    // Header
    let head = Box::new(Orientation::Horizontal, 8);
    let info = Box::new(Orientation::Vertical, 2);
    info.set_hexpand(true);

    let title = Label::new(Some(tr(lang, "Background Studio", "Студия фонов")));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    info.append(&title);

    let sub = Label::new(Some(tr(
        lang,
        "Generate solid or dithered gradient wallpapers",
        "Генерация однотонных и градиентных обоев с дизерингом",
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

    // Collapsible studio body
    let revealer = Revealer::builder()
        .transition_type(RevealerTransitionType::SlideDown)
        .transition_duration(180)
        .reveal_child(false)
        .build();

    let body = Box::new(Orientation::Vertical, 10);
    body.set_margin_top(6);

    // Mode switcher (Solid / Gradient)
    let mode_row = Box::new(Orientation::Horizontal, 10);
    let mode_lbl = Label::new(Some(tr(lang, "Mode", "Режим")));
    mode_lbl.add_css_class("card-meta");
    mode_lbl.set_xalign(0.0);
    mode_lbl.set_hexpand(true);
    mode_row.append(&mode_lbl);

    let mode_group = Box::new(Orientation::Horizontal, 2);
    mode_group.add_css_class("seg-group");
    let solid_btn = Button::with_label(tr(lang, "Solid", "Однотонный"));
    solid_btn.add_css_class("seg-btn");
    let grad_btn = Button::with_label(tr(lang, "Gradient", "Градиент"));
    grad_btn.add_css_class("seg-btn");
    grad_btn.add_css_class("active");
    mode_group.append(&solid_btn);
    mode_group.append(&grad_btn);
    mode_row.append(&mode_group);
    body.append(&mode_row);

    // Color pickers row
    let colors_row = FlowBox::new();
    colors_row.set_selection_mode(SelectionMode::None);
    colors_row.set_min_children_per_line(1);
    colors_row.set_max_children_per_line(2);
    colors_row.set_row_spacing(6);
    colors_row.set_column_spacing(12);

    let start_box = Box::new(Orientation::Horizontal, 6);
    let start_lbl = Label::new(Some(tr(lang, "Start color:", "Цвет 1:")));
    start_lbl.add_css_class("card-meta");
    let start_color_btn = IneriumColorPicker::new(state.color_start.get());
    start_box.append(&start_lbl);
    start_box.append(start_color_btn.widget());

    let end_box = Box::new(Orientation::Horizontal, 6);
    let end_lbl = Label::new(Some(tr(lang, "End color:", "Цвет 2:")));
    end_lbl.add_css_class("card-meta");
    let end_color_btn = IneriumColorPicker::new(state.color_end.get());
    end_box.append(&end_lbl);
    end_box.append(end_color_btn.widget());

    colors_row.insert(&start_box, -1);
    colors_row.insert(&end_box, -1);
    body.append(&colors_row);

    // Gradient direction row
    let dir_row = Box::new(Orientation::Vertical, 4);
    let dir_lbl = Label::new(Some(tr(lang, "Direction", "Направление")));
    dir_lbl.add_css_class("card-meta");
    dir_lbl.set_xalign(0.0);
    dir_row.append(&dir_lbl);

    let dir_group = FlowBox::new();
    dir_group.add_css_class("seg-group");
    dir_group.set_selection_mode(SelectionMode::None);
    dir_group.set_min_children_per_line(2);
    dir_group.set_max_children_per_line(4);
    dir_group.set_row_spacing(2);
    dir_group.set_column_spacing(2);
    let dir_v_btn = Button::with_label(tr(lang, "Vertical", "Вертикальный"));
    let dir_h_btn = Button::with_label(tr(lang, "Horizontal", "Горизонтальный"));
    let dir_d_btn = Button::with_label(tr(lang, "Diagonal", "Диагональный"));
    let dir_r_btn = Button::with_label(tr(lang, "Radial", "Радиальный"));
    let dir_buttons = [
        (GradientDirection::Vertical, dir_v_btn.clone()),
        (GradientDirection::Horizontal, dir_h_btn.clone()),
        (GradientDirection::Diagonal, dir_d_btn.clone()),
        (GradientDirection::Radial, dir_r_btn.clone()),
    ];
    for (dir, btn) in &dir_buttons {
        btn.add_css_class("seg-btn");
        if *dir == GradientDirection::Diagonal {
            btn.add_css_class("active");
        }
        dir_group.insert(btn, -1);
    }
    dir_row.append(&dir_group);
    body.append(&dir_row);

    // Presets rows
    let solid_presets_box = Box::new(Orientation::Vertical, 4);
    solid_presets_box.set_visible(false);
    let solid_p_lbl = Label::new(Some(tr(lang, "Presets:", "Пресеты:")));
    solid_p_lbl.add_css_class("card-muted");
    solid_p_lbl.set_xalign(0.0);
    solid_presets_box.append(&solid_p_lbl);
    let solid_presets_flow = FlowBox::new();
    solid_presets_flow.set_selection_mode(SelectionMode::None);
    solid_presets_flow.set_min_children_per_line(2);
    solid_presets_flow.set_max_children_per_line(6);
    solid_presets_flow.set_row_spacing(6);
    solid_presets_flow.set_column_spacing(6);
    solid_presets_box.append(&solid_presets_flow);

    let grad_presets_box = Box::new(Orientation::Vertical, 4);
    let grad_p_lbl = Label::new(Some(tr(lang, "Presets:", "Пресеты:")));
    grad_p_lbl.add_css_class("card-muted");
    grad_p_lbl.set_xalign(0.0);
    grad_presets_box.append(&grad_p_lbl);
    let grad_presets_flow = FlowBox::new();
    grad_presets_flow.set_selection_mode(SelectionMode::None);
    grad_presets_flow.set_min_children_per_line(2);
    grad_presets_flow.set_max_children_per_line(6);
    grad_presets_flow.set_row_spacing(6);
    grad_presets_flow.set_column_spacing(6);
    grad_presets_box.append(&grad_presets_flow);

    body.append(&solid_presets_box);
    body.append(&grad_presets_box);

    // Live Cairo preview
    let preview_frame = Box::new(Orientation::Vertical, 0);
    preview_frame.add_css_class("bg-preview-frame");
    preview_frame.set_overflow(gtk4::Overflow::Hidden);
    let preview_area = DrawingArea::builder()
        .content_height(128)
        .hexpand(true)
        .build();
    {
        let state_draw = Rc::clone(&state);
        preview_area.set_draw_func(move |_, cr, width, height| {
            let w = f64::from(width);
            let h = f64::from(height);
            let s = state_draw.color_start.get();
            let e = state_draw.color_end.get();
            let sr = f64::from(s.0) / 255.0;
            let sg = f64::from(s.1) / 255.0;
            let sb = f64::from(s.2) / 255.0;

            match state_draw.mode.get() {
                BgMode::Solid => {
                    cr.set_source_rgb(sr, sg, sb);
                    let _ = cr.paint();
                }
                BgMode::Gradient => {
                    let er = f64::from(e.0) / 255.0;
                    let eg = f64::from(e.1) / 255.0;
                    let eb = f64::from(e.2) / 255.0;

                    match state_draw.direction.get() {
                        GradientDirection::Vertical => {
                            let pat = gtk4::cairo::LinearGradient::new(0.0, 0.0, 0.0, h);
                            pat.add_color_stop_rgb(0.0, sr, sg, sb);
                            pat.add_color_stop_rgb(1.0, er, eg, eb);
                            let _ = cr.set_source(&pat);
                            let _ = cr.paint();
                        }
                        GradientDirection::Horizontal => {
                            let pat = gtk4::cairo::LinearGradient::new(0.0, 0.0, w, 0.0);
                            pat.add_color_stop_rgb(0.0, sr, sg, sb);
                            pat.add_color_stop_rgb(1.0, er, eg, eb);
                            let _ = cr.set_source(&pat);
                            let _ = cr.paint();
                        }
                        GradientDirection::Diagonal => {
                            let pat = gtk4::cairo::LinearGradient::new(0.0, 0.0, w, h);
                            pat.add_color_stop_rgb(0.0, sr, sg, sb);
                            pat.add_color_stop_rgb(1.0, er, eg, eb);
                            let _ = cr.set_source(&pat);
                            let _ = cr.paint();
                        }
                        GradientDirection::Radial => {
                            let cx = w * 0.5;
                            let cy = h * 0.5;
                            let max_r = (cx * cx + cy * cy).sqrt().max(1.0);
                            let pat = gtk4::cairo::RadialGradient::new(cx, cy, 0.0, cx, cy, max_r);
                            pat.add_color_stop_rgb(0.0, sr, sg, sb);
                            pat.add_color_stop_rgb(1.0, er, eg, eb);
                            let _ = cr.set_source(&pat);
                            let _ = cr.paint();
                        }
                    }
                }
            }
        });
    }
    preview_frame.append(&preview_area);
    body.append(&preview_frame);

    // Action buttons row
    let actions_row = Box::new(Orientation::Horizontal, 8);
    actions_row.set_halign(Align::End);
    let apply_btn = Button::with_label(tr(lang, "Apply", "Применить"));
    apply_btn.add_css_class("btn-secondary");
    let save_apply_btn = Button::with_label(tr(lang, "Save & Apply", "Сохранить и применить"));
    save_apply_btn.add_css_class("btn-primary");
    actions_row.append(&apply_btn);
    actions_row.append(&save_apply_btn);
    body.append(&actions_row);

    revealer.set_child(Some(&body));
    card.append(&revealer);

    // Toggle revealer
    {
        let rev_weak = revealer.downgrade();
        toggle_btn.connect_toggled(move |btn| {
            let expanded = btn.is_active();
            if let Some(rev) = rev_weak.upgrade() {
                rev.set_reveal_child(expanded);
            }
            btn.set_label(if expanded {
                tr(lang, "Hide ▴", "Скрыть ▴")
            } else {
                tr(lang, "Customize ▾", "Настроить ▾")
            });
        });
    }

    // Shared UI sync helper (uses WeakRefs to avoid reference cycles)
    let sync_ui: Rc<dyn Fn()> = {
        let state_c = Rc::clone(&state);
        let solid_btn_w = solid_btn.downgrade();
        let grad_btn_w = grad_btn.downgrade();
        let end_box_w = end_box.downgrade();
        let dir_row_w = dir_row.downgrade();
        let solid_p_w = solid_presets_box.downgrade();
        let grad_p_w = grad_presets_box.downgrade();
        let start_lbl_w = start_lbl.downgrade();
        let start_c_w = start_color_btn.downgrade();
        let end_c_w = end_color_btn.downgrade();
        let preview_w = preview_area.downgrade();
        let dir_btns_w: Vec<(GradientDirection, glib::WeakRef<Button>)> = dir_buttons
            .iter()
            .map(|(d, b)| (*d, b.downgrade()))
            .collect();

        Rc::new(move || {
            let is_solid = state_c.mode.get() == BgMode::Solid;
            if let Some(b) = solid_btn_w.upgrade() {
                if is_solid {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
            if let Some(b) = grad_btn_w.upgrade() {
                if !is_solid {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
            if let Some(w) = end_box_w.upgrade() {
                w.set_visible(!is_solid);
            }
            if let Some(w) = dir_row_w.upgrade() {
                w.set_visible(!is_solid);
            }
            if let Some(w) = solid_p_w.upgrade() {
                w.set_visible(is_solid);
            }
            if let Some(w) = grad_p_w.upgrade() {
                w.set_visible(!is_solid);
            }
            if let Some(lbl) = start_lbl_w.upgrade() {
                lbl.set_text(if is_solid {
                    tr(lang, "Color:", "Цвет:")
                } else {
                    tr(lang, "Start color:", "Цвет 1:")
                });
            }

            let cur_dir = state_c.direction.get();
            for (d, bw) in &dir_btns_w {
                if let Some(b) = bw.upgrade() {
                    if *d == cur_dir {
                        b.add_css_class("active");
                    } else {
                        b.remove_css_class("active");
                    }
                }
            }

            state_c.syncing.set(true);
            if let Some(btn) = start_c_w.upgrade() {
                btn.set_rgb(state_c.color_start.get());
            }
            if let Some(btn) = end_c_w.upgrade() {
                btn.set_rgb(state_c.color_end.get());
            }
            state_c.syncing.set(false);

            if let Some(p) = preview_w.upgrade() {
                p.queue_draw();
            }
        })
    };

    // Mode signals
    {
        let state_c = Rc::clone(&state);
        let sync_c = Rc::clone(&sync_ui);
        solid_btn.connect_clicked(move |_| {
            state_c.mode.set(BgMode::Solid);
            sync_c();
        });
    }
    {
        let state_c = Rc::clone(&state);
        let sync_c = Rc::clone(&sync_ui);
        grad_btn.connect_clicked(move |_| {
            state_c.mode.set(BgMode::Gradient);
            sync_c();
        });
    }

    // Color picker signals
    {
        let state_c = Rc::clone(&state);
        let preview_w = preview_area.downgrade();
        start_color_btn.connect_changed(move |rgb| {
            if state_c.syncing.get() {
                return;
            }
            state_c.color_start.set(rgb);
            if let Some(p) = preview_w.upgrade() {
                p.queue_draw();
            }
        });
    }
    {
        let state_c = Rc::clone(&state);
        let preview_w = preview_area.downgrade();
        end_color_btn.connect_changed(move |rgb| {
            if state_c.syncing.get() {
                return;
            }
            state_c.color_end.set(rgb);
            if let Some(p) = preview_w.upgrade() {
                p.queue_draw();
            }
        });
    }

    // Direction signals
    for (dir, btn) in dir_buttons {
        let state_c = Rc::clone(&state);
        let sync_c = Rc::clone(&sync_ui);
        btn.connect_clicked(move |_| {
            state_c.direction.set(dir);
            sync_c();
        });
    }

    // Populate Solid presets
    for preset in SOLID_PRESETS {
        let btn = Button::with_label(preset.name);
        btn.add_css_class("bg-preset-chip");
        let state_c = Rc::clone(&state);
        let sync_c = Rc::clone(&sync_ui);
        let color = preset.color;
        btn.connect_clicked(move |_| {
            state_c.mode.set(BgMode::Solid);
            state_c.color_start.set(color);
            sync_c();
        });
        solid_presets_flow.insert(&btn, -1);
    }

    // Populate Gradient presets
    for preset in GRADIENT_PRESETS {
        let btn = Button::with_label(preset.name);
        btn.add_css_class("bg-preset-chip");
        let state_c = Rc::clone(&state);
        let sync_c = Rc::clone(&sync_ui);
        let start = preset.start;
        let end = preset.end;
        let dir = preset.direction;
        btn.connect_clicked(move |_| {
            state_c.mode.set(BgMode::Gradient);
            state_c.color_start.set(start);
            state_c.color_end.set(end);
            state_c.direction.set(dir);
            sync_c();
        });
        grad_presets_flow.insert(&btn, -1);
    }

    // Apply (cache) & Save & Apply (wallpapers dir + refresh strip)
    connect_generate_action(
        &apply_btn,
        &save_apply_btn,
        &state,
        wallpaper_handle,
        status_cb,
        lang,
        false,
    );
    connect_generate_action(
        &save_apply_btn,
        &apply_btn,
        &state,
        wallpaper_handle,
        status_cb,
        lang,
        true,
    );

    card
}
