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
use std::f64::consts::TAU;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, DrawingArea, FlowBox, GestureClick, GestureDrag, Label, Orientation,
    Revealer, RevealerTransitionType, SelectionMode, ToggleButton, gio, glib,
};
use inerium_tools::desktop::wallpaper::apply_wallpaper;

use crate::bg_generator::{
    BackgroundSpec, BgMode, GradientDirection, GradientStop, MAX_STOPS, MIN_STOPS,
    normalized_stops, sample_gradient, suggest_new_stop_pos,
};
use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;
use crate::ui::color_picker::IneriumColorPicker;
use crate::ui::interface::wallpaper_card::WallpaperCardHandle;

const CANVAS_PAD: f64 = 14.0;
const STOP_HIT_RADIUS: f64 = 15.0;

pub fn stop_canvas_coords(pos: f32, dir: GradientDirection, w: f64, h: f64) -> (f64, f64) {
    let p = if pos.is_finite() {
        f64::from(pos.clamp(0.0, 1.0))
    } else {
        0.0
    };
    let pad = CANVAS_PAD;
    match dir {
        GradientDirection::Vertical => (w * 0.5, pad + p * (h - 2.0 * pad)),
        GradientDirection::Horizontal => (pad + p * (w - 2.0 * pad), h * 0.5),
        GradientDirection::Diagonal => (pad + p * (w - 2.0 * pad), pad + p * (h - 2.0 * pad)),
        GradientDirection::Radial => {
            let cx = w * 0.5;
            let cy = h * 0.5;
            (cx + p * (w - pad - cx), cy + p * (h - pad - cy))
        }
    }
}

pub fn canvas_coords_to_pos(x: f64, y: f64, dir: GradientDirection, w: f64, h: f64) -> f32 {
    let pad = CANVAS_PAD;
    let t = match dir {
        GradientDirection::Vertical => {
            let span = (h - 2.0 * pad).max(1.0);
            (y - pad) / span
        }
        GradientDirection::Horizontal => {
            let span = (w - 2.0 * pad).max(1.0);
            (x - pad) / span
        }
        GradientDirection::Diagonal => {
            let span_x = w - 2.0 * pad;
            let span_y = h - 2.0 * pad;
            let denom = (span_x * span_x + span_y * span_y).max(1.0);
            ((x - pad) * span_x + (y - pad) * span_y) / denom
        }
        GradientDirection::Radial => {
            let cx = w * 0.5;
            let cy = h * 0.5;
            let max_r = (w - pad - cx).hypot(h - pad - cy).max(1.0);
            (x - cx).hypot(y - cy) / max_r
        }
    };
    if t.is_finite() {
        t.clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

pub fn hit_test_stop(
    stops: &[GradientStop],
    dir: GradientDirection,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    hit_radius: f64,
) -> Option<usize> {
    let mut best_idx: Option<usize> = None;
    let mut best_dist = hit_radius;
    for (idx, stop) in stops.iter().enumerate() {
        let (sx, sy) = stop_canvas_coords(stop.pos, dir, w, h);
        let dist = (x - sx).hypot(y - sy);
        if dist <= best_dist {
            best_dist = dist;
            best_idx = Some(idx);
        }
    }
    best_idx
}

struct CustomBgState {
    mode: Cell<BgMode>,
    solid_color: Cell<(u8, u8, u8)>,
    stops: RefCell<Vec<GradientStop>>,
    direction: Cell<GradientDirection>,
    selected_stop: Cell<Option<usize>>,
    dragged_stop: Cell<Option<usize>>,
    drag_start: Cell<(f64, f64)>,
    stop_pct_labels: RefCell<Vec<glib::WeakRef<Label>>>,
    is_generating: Cell<bool>,
    syncing: Cell<bool>,
}

impl CustomBgState {
    fn spec(&self) -> BackgroundSpec {
        BackgroundSpec {
            mode: self.mode.get(),
            solid_color: self.solid_color.get(),
            stops: self.stops.borrow().clone(),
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
    stops: &'static [(f32, (u8, u8, u8))],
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
        stops: &[(0.0, (0x1f, 0x1f, 0x28)), (1.0, (0x2a, 0x2a, 0x37))],
        direction: GradientDirection::Diagonal,
    },
    GradientPreset {
        name: "Obsidian",
        stops: &[(0.0, (0x10, 0x10, 0x14)), (1.0, (0x24, 0x24, 0x2c))],
        direction: GradientDirection::Vertical,
    },
    GradientPreset {
        name: "Nordic",
        stops: &[(0.0, (0x1b, 0x22, 0x2c)), (1.0, (0x2e, 0x3c, 0x4f))],
        direction: GradientDirection::Diagonal,
    },
    GradientPreset {
        name: "Aurora",
        stops: &[
            (0.0, (0x0f, 0x1c, 0x2e)),
            (0.5, (0x1a, 0x4b, 0x4e)),
            (1.0, (0x2a, 0x23, 0x47)),
        ],
        direction: GradientDirection::Diagonal,
    },
    GradientPreset {
        name: "Sunset",
        stops: &[
            (0.0, (0x26, 0x14, 0x28)),
            (0.55, (0x54, 0x22, 0x32)),
            (1.0, (0x7a, 0x3c, 0x28)),
        ],
        direction: GradientDirection::Horizontal,
    },
    GradientPreset {
        name: "Cyber",
        stops: &[
            (0.0, (0x10, 0x14, 0x26)),
            (0.45, (0x22, 0x2d, 0x52)),
            (1.0, (0x1a, 0x4a, 0x5c)),
        ],
        direction: GradientDirection::Radial,
    },
];

type RebuildStopsFn = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

fn invoke_rebuild(cell: &RebuildStopsFn) {
    let cb = cell.borrow().as_ref().cloned();
    if let Some(cb) = cb {
        cb();
    }
}

fn sort_stops_preserving_index(stops: &mut Vec<GradientStop>, tracked: usize) -> usize {
    let mut indexed: Vec<(usize, GradientStop)> = stops.drain(..).enumerate().collect();
    indexed.sort_by(|a, b| a.1.pos.total_cmp(&b.1.pos));
    let mut new_idx = 0;
    for (pos_idx, (orig_idx, stop)) in indexed.into_iter().enumerate() {
        if orig_idx == tracked {
            new_idx = pos_idx;
        }
        stops.push(stop);
    }
    new_idx
}

fn clear_flowbox(flow: &FlowBox) {
    while let Some(child) = flow.first_child() {
        flow.remove(&child);
    }
}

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
        solid_color: Cell::new((0x18, 0x16, 0x16)),
        stops: RefCell::new(vec![
            GradientStop {
                pos: 0.0,
                color: (0x1f, 0x1f, 0x28),
            },
            GradientStop {
                pos: 1.0,
                color: (0x2a, 0x2a, 0x37),
            },
        ]),
        direction: Cell::new(GradientDirection::Diagonal),
        selected_stop: Cell::new(None),
        dragged_stop: Cell::new(None),
        drag_start: Cell::new((0.0, 0.0)),
        stop_pct_labels: RefCell::new(Vec::new()),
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

    // Solid color row
    let solid_color_row = Box::new(Orientation::Horizontal, 8);
    solid_color_row.set_visible(false);
    let solid_lbl = Label::new(Some(tr(lang, "Color:", "Цвет:")));
    solid_lbl.add_css_class("card-meta");
    let solid_color_btn = IneriumColorPicker::new(state.solid_color.get());
    solid_color_row.append(&solid_lbl);
    solid_color_row.append(solid_color_btn.widget());
    body.append(&solid_color_row);

    // Color stops section (Gradient mode)
    let stops_section = Box::new(Orientation::Vertical, 6);
    let stops_header = Box::new(Orientation::Horizontal, 8);
    let stops_lbl = Label::new(Some(tr(lang, "Color stops", "Цветовые точки")));
    stops_lbl.add_css_class("card-meta");
    stops_lbl.set_xalign(0.0);
    stops_lbl.set_hexpand(true);
    stops_header.append(&stops_lbl);

    let add_stop_btn = Button::with_label(tr(lang, "+ Add stop", "+ Точка"));
    add_stop_btn.add_css_class("flat-btn");
    stops_header.append(&add_stop_btn);
    stops_section.append(&stops_header);

    let stops_flow = FlowBox::new();
    stops_flow.set_selection_mode(SelectionMode::None);
    stops_flow.set_min_children_per_line(2);
    stops_flow.set_max_children_per_line(4);
    stops_flow.set_row_spacing(6);
    stops_flow.set_column_spacing(6);
    stops_section.append(&stops_flow);
    body.append(&stops_section);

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
        (GradientDirection::Vertical, dir_v_btn),
        (GradientDirection::Horizontal, dir_h_btn),
        (GradientDirection::Diagonal, dir_d_btn),
        (GradientDirection::Radial, dir_r_btn),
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
        .content_height(156)
        .hexpand(true)
        .build();
    {
        let state_draw = Rc::clone(&state);
        preview_area.set_draw_func(move |_, cr, width, height| {
            let w = f64::from(width);
            let h = f64::from(height);

            match state_draw.mode.get() {
                BgMode::Solid => {
                    let s = state_draw.solid_color.get();
                    cr.set_source_rgb(
                        f64::from(s.0) / 255.0,
                        f64::from(s.1) / 255.0,
                        f64::from(s.2) / 255.0,
                    );
                    let _ = cr.paint();
                }
                BgMode::Gradient => {
                    let raw_stops = state_draw.stops.borrow().clone();
                    let sorted = normalized_stops(&raw_stops);
                    let dir = state_draw.direction.get();

                    match dir {
                        GradientDirection::Vertical => {
                            let pat = gtk4::cairo::LinearGradient::new(0.0, 0.0, 0.0, h);
                            for stop in &sorted {
                                pat.add_color_stop_rgb(
                                    f64::from(stop.pos),
                                    f64::from(stop.color.0) / 255.0,
                                    f64::from(stop.color.1) / 255.0,
                                    f64::from(stop.color.2) / 255.0,
                                );
                            }
                            let _ = cr.set_source(&pat);
                            let _ = cr.paint();
                        }
                        GradientDirection::Horizontal => {
                            let pat = gtk4::cairo::LinearGradient::new(0.0, 0.0, w, 0.0);
                            for stop in &sorted {
                                pat.add_color_stop_rgb(
                                    f64::from(stop.pos),
                                    f64::from(stop.color.0) / 255.0,
                                    f64::from(stop.color.1) / 255.0,
                                    f64::from(stop.color.2) / 255.0,
                                );
                            }
                            let _ = cr.set_source(&pat);
                            let _ = cr.paint();
                        }
                        GradientDirection::Diagonal => {
                            let pat = gtk4::cairo::LinearGradient::new(0.0, 0.0, w, h);
                            for stop in &sorted {
                                pat.add_color_stop_rgb(
                                    f64::from(stop.pos),
                                    f64::from(stop.color.0) / 255.0,
                                    f64::from(stop.color.1) / 255.0,
                                    f64::from(stop.color.2) / 255.0,
                                );
                            }
                            let _ = cr.set_source(&pat);
                            let _ = cr.paint();
                        }
                        GradientDirection::Radial => {
                            let cx = w * 0.5;
                            let cy = h * 0.5;
                            let max_r = (cx * cx + cy * cy).sqrt().max(1.0);
                            let pat = gtk4::cairo::RadialGradient::new(cx, cy, 0.0, cx, cy, max_r);
                            for stop in &sorted {
                                pat.add_color_stop_rgb(
                                    f64::from(stop.pos),
                                    f64::from(stop.color.0) / 255.0,
                                    f64::from(stop.color.1) / 255.0,
                                    f64::from(stop.color.2) / 255.0,
                                );
                            }
                            let _ = cr.set_source(&pat);
                            let _ = cr.paint();
                        }
                    }

                    // Dashed guide line from pos=0.0 to pos=1.0
                    let (x0, y0) = stop_canvas_coords(0.0, dir, w, h);
                    let (x1, y1) = stop_canvas_coords(1.0, dir, w, h);
                    let _ = cr.save();
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
                    cr.set_line_width(1.5);
                    cr.set_dash(&[4.0, 4.0], 0.0);
                    cr.move_to(x0, y0);
                    cr.line_to(x1, y1);
                    let _ = cr.stroke();
                    let _ = cr.restore();

                    // Stop markers
                    let selected = state_draw.selected_stop.get();
                    let dragged = state_draw.dragged_stop.get();
                    for (idx, stop) in raw_stops.iter().enumerate() {
                        let (sx, sy) = stop_canvas_coords(stop.pos, dir, w, h);
                        let is_active = dragged == Some(idx) || selected == Some(idx);
                        let radius = if is_active { 10.0 } else { 8.0 };

                        cr.arc(sx, sy, radius, 0.0, TAU);
                        cr.set_source_rgb(
                            f64::from(stop.color.0) / 255.0,
                            f64::from(stop.color.1) / 255.0,
                            f64::from(stop.color.2) / 255.0,
                        );
                        let _ = cr.fill();

                        cr.arc(sx, sy, radius + 1.0, 0.0, TAU);
                        cr.set_source_rgba(0.0, 0.0, 0.0, 0.75);
                        cr.set_line_width(2.5);
                        let _ = cr.stroke();

                        cr.arc(sx, sy, radius, 0.0, TAU);
                        cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
                        cr.set_line_width(1.6);
                        let _ = cr.stroke();
                    }
                }
            }
        });
    }
    preview_frame.append(&preview_area);
    body.append(&preview_frame);

    let canvas_hint = Label::new(Some(tr(
        lang,
        "Drag stops on canvas to reposition · Double-click canvas to add a stop",
        "Перетаскивайте точки по холсту · Двойной клик по холсту добавляет точку",
    )));
    canvas_hint.add_css_class("card-muted");
    canvas_hint.set_xalign(0.0);
    canvas_hint.set_wrap(true);
    body.append(&canvas_hint);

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

    // Helper to rebuild the stop chips FlowBox
    let rebuild_stops_ui: RebuildStopsFn = Rc::new(RefCell::new(None));
    {
        let state_c = Rc::clone(&state);
        let stops_flow_w = stops_flow.downgrade();
        let add_btn_w = add_stop_btn.downgrade();
        let preview_w = preview_area.downgrade();
        let rebuild_self_w = Rc::downgrade(&rebuild_stops_ui);

        let f: Rc<dyn Fn()> = Rc::new(move || {
            let Some(flow) = stops_flow_w.upgrade() else {
                return;
            };
            clear_flowbox(&flow);

            let stops_snapshot = state_c.stops.borrow().clone();
            let can_remove = stops_snapshot.len() > MIN_STOPS;
            let selected = state_c.selected_stop.get();

            if let Some(add_btn) = add_btn_w.upgrade() {
                add_btn.set_sensitive(stops_snapshot.len() < MAX_STOPS);
            }

            let mut pct_labels = Vec::with_capacity(stops_snapshot.len());

            for (idx, stop) in stops_snapshot.iter().enumerate() {
                let chip = Box::new(Orientation::Horizontal, 4);
                chip.add_css_class("bg-stop-chip");
                if selected == Some(idx) {
                    chip.add_css_class("selected");
                }

                let picker = IneriumColorPicker::new(stop.color);
                let pct = (stop.pos * 100.0).round() as u32;
                let pct_lbl = Label::new(Some(&format!("{pct}%")));
                pct_lbl.add_css_class("color-hex-entry");

                let del_btn = Button::with_label("✕");
                del_btn.add_css_class("panel-zone-btn");
                del_btn.set_visible(can_remove);
                del_btn.set_sensitive(can_remove);

                chip.append(picker.widget());
                chip.append(&pct_lbl);
                chip.append(&del_btn);
                flow.insert(&chip, -1);

                pct_labels.push(pct_lbl.downgrade());

                // Color picker changed
                {
                    let state_p = Rc::clone(&state_c);
                    let preview_p = preview_w.clone();
                    let chip_w = chip.downgrade();
                    let flow_w = stops_flow_w.clone();
                    picker.connect_changed(move |rgb| {
                        if state_p.syncing.get() {
                            return;
                        }
                        {
                            let mut stops = state_p.stops.borrow_mut();
                            if let Some(s) = stops.get_mut(idx) {
                                s.color = rgb;
                            }
                        }
                        state_p.selected_stop.set(Some(idx));
                        if let Some(fl) = flow_w.upgrade() {
                            let mut child = fl.first_child();
                            while let Some(fc) = child {
                                if let Some(inner) = fc.first_child() {
                                    inner.remove_css_class("selected");
                                }
                                child = fc.next_sibling();
                            }
                        }
                        if let Some(cw) = chip_w.upgrade() {
                            cw.add_css_class("selected");
                        }
                        if let Some(p) = preview_p.upgrade() {
                            p.queue_draw();
                        }
                    });
                }

                // Delete stop button
                {
                    let state_d = Rc::clone(&state_c);
                    let rebuild_d = rebuild_self_w.clone();
                    let preview_d = preview_w.clone();
                    del_btn.connect_clicked(move |_| {
                        let removed = {
                            let mut stops = state_d.stops.borrow_mut();
                            if stops.len() > MIN_STOPS && idx < stops.len() {
                                stops.remove(idx);
                                true
                            } else {
                                false
                            }
                        };
                        if removed {
                            let len = state_d.stops.borrow().len();
                            let next_sel = state_d.selected_stop.get().and_then(|s| {
                                if len == 0 {
                                    None
                                } else {
                                    Some(s.min(len - 1))
                                }
                            });
                            state_d.selected_stop.set(next_sel);
                            if let Some(cell) = rebuild_d.upgrade() {
                                invoke_rebuild(&cell);
                            }
                            if let Some(p) = preview_d.upgrade() {
                                p.queue_draw();
                            }
                        }
                    });
                }
            }

            *state_c.stop_pct_labels.borrow_mut() = pct_labels;
        });
        *rebuild_stops_ui.borrow_mut() = Some(f);
    }

    // Shared UI sync helper (uses WeakRefs to avoid reference cycles)
    let sync_ui: Rc<dyn Fn()> = {
        let state_c = Rc::clone(&state);
        let solid_btn_w = solid_btn.downgrade();
        let grad_btn_w = grad_btn.downgrade();
        let solid_row_w = solid_color_row.downgrade();
        let stops_sec_w = stops_section.downgrade();
        let dir_row_w = dir_row.downgrade();
        let solid_p_w = solid_presets_box.downgrade();
        let grad_p_w = grad_presets_box.downgrade();
        let hint_w = canvas_hint.downgrade();
        let solid_c_w = solid_color_btn.downgrade();
        let preview_w = preview_area.downgrade();
        let rebuild_w = Rc::clone(&rebuild_stops_ui);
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
            if let Some(w) = solid_row_w.upgrade() {
                w.set_visible(is_solid);
            }
            if let Some(w) = stops_sec_w.upgrade() {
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
            if let Some(w) = hint_w.upgrade() {
                w.set_visible(!is_solid);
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
            if let Some(btn) = solid_c_w.upgrade() {
                btn.set_rgb(state_c.solid_color.get());
            }
            state_c.syncing.set(false);

            if !is_solid {
                invoke_rebuild(&rebuild_w);
            }

            if let Some(p) = preview_w.upgrade() {
                p.queue_draw();
            }
        })
    };

    // Initial stops UI population
    sync_ui();

    // Add stop button signal
    {
        let state_c = Rc::clone(&state);
        let rebuild_c = Rc::clone(&rebuild_stops_ui);
        let preview_w = preview_area.downgrade();
        add_stop_btn.connect_clicked(move |_| {
            let new_idx_opt = {
                let mut stops = state_c.stops.borrow_mut();
                if stops.len() >= MAX_STOPS {
                    None
                } else {
                    let pos = suggest_new_stop_pos(&stops);
                    let sorted = normalized_stops(&stops);
                    let (rf, gf, bf) = sample_gradient(&sorted, pos);
                    let color = (
                        rf.round().clamp(0.0, 255.0) as u8,
                        gf.round().clamp(0.0, 255.0) as u8,
                        bf.round().clamp(0.0, 255.0) as u8,
                    );
                    let tracked = stops.len();
                    stops.push(GradientStop { pos, color });
                    Some(sort_stops_preserving_index(&mut stops, tracked))
                }
            };
            if let Some(new_idx) = new_idx_opt {
                state_c.selected_stop.set(Some(new_idx));
                invoke_rebuild(&rebuild_c);
                if let Some(p) = preview_w.upgrade() {
                    p.queue_draw();
                }
            }
        });
    }

    // Canvas drag gesture for moving stops
    {
        let drag = GestureDrag::new();
        {
            let state_c = Rc::clone(&state);
            let preview_w = preview_area.downgrade();
            drag.connect_drag_begin(move |_, x, y| {
                if state_c.mode.get() != BgMode::Gradient {
                    return;
                }
                let Some(p) = preview_w.upgrade() else {
                    return;
                };
                let w = f64::from(p.width());
                let h = f64::from(p.height());
                let dir = state_c.direction.get();
                let hit = {
                    let stops = state_c.stops.borrow();
                    hit_test_stop(&stops, dir, x, y, w, h, STOP_HIT_RADIUS)
                };
                if let Some(idx) = hit {
                    state_c.dragged_stop.set(Some(idx));
                    state_c.selected_stop.set(Some(idx));
                    state_c.drag_start.set((x, y));
                    p.queue_draw();
                }
            });
        }
        {
            let state_c = Rc::clone(&state);
            let preview_w = preview_area.downgrade();
            drag.connect_drag_update(move |_, dx, dy| {
                let Some(idx) = state_c.dragged_stop.get() else {
                    return;
                };
                let Some(p) = preview_w.upgrade() else {
                    return;
                };
                let w = f64::from(p.width());
                let h = f64::from(p.height());
                let (sx, sy) = state_c.drag_start.get();
                let new_pos = canvas_coords_to_pos(sx + dx, sy + dy, state_c.direction.get(), w, h);

                {
                    let mut stops = state_c.stops.borrow_mut();
                    if let Some(s) = stops.get_mut(idx) {
                        s.pos = new_pos;
                    }
                }
                if let Some(lbl) = state_c
                    .stop_pct_labels
                    .borrow()
                    .get(idx)
                    .and_then(|wr| wr.upgrade())
                {
                    let pct = (new_pos * 100.0).round() as u32;
                    lbl.set_text(&format!("{pct}%"));
                }
                p.queue_draw();
            });
        }
        {
            let state_c = Rc::clone(&state);
            let rebuild_c = Rc::clone(&rebuild_stops_ui);
            let preview_w = preview_area.downgrade();
            drag.connect_drag_end(move |_, _, _| {
                let Some(idx) = state_c.dragged_stop.take() else {
                    return;
                };
                let new_idx = {
                    let mut stops = state_c.stops.borrow_mut();
                    sort_stops_preserving_index(&mut stops, idx)
                };
                state_c.selected_stop.set(Some(new_idx));
                invoke_rebuild(&rebuild_c);
                if let Some(p) = preview_w.upgrade() {
                    p.queue_draw();
                }
            });
        }
        preview_area.add_controller(drag);
    }

    // Double-click on canvas to add a stop
    {
        let click = GestureClick::new();
        click.set_button(1);
        let state_c = Rc::clone(&state);
        let rebuild_c = Rc::clone(&rebuild_stops_ui);
        let preview_w = preview_area.downgrade();
        click.connect_pressed(move |_, n_press, x, y| {
            if n_press != 2 || state_c.mode.get() != BgMode::Gradient {
                return;
            }
            let Some(p) = preview_w.upgrade() else {
                return;
            };
            let w = f64::from(p.width());
            let h = f64::from(p.height());
            let dir = state_c.direction.get();

            let new_idx_opt = {
                let mut stops = state_c.stops.borrow_mut();
                if stops.len() >= MAX_STOPS
                    || hit_test_stop(&stops, dir, x, y, w, h, STOP_HIT_RADIUS).is_some()
                {
                    None
                } else {
                    let pos = canvas_coords_to_pos(x, y, dir, w, h);
                    let sorted = normalized_stops(&stops);
                    let (rf, gf, bf) = sample_gradient(&sorted, pos);
                    let color = (
                        rf.round().clamp(0.0, 255.0) as u8,
                        gf.round().clamp(0.0, 255.0) as u8,
                        bf.round().clamp(0.0, 255.0) as u8,
                    );
                    let tracked = stops.len();
                    stops.push(GradientStop { pos, color });
                    Some(sort_stops_preserving_index(&mut stops, tracked))
                }
            };
            if let Some(new_idx) = new_idx_opt {
                state_c.selected_stop.set(Some(new_idx));
                invoke_rebuild(&rebuild_c);
                p.queue_draw();
            }
        });
        preview_area.add_controller(click);
    }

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

    // Solid color picker signal
    {
        let state_c = Rc::clone(&state);
        let preview_w = preview_area.downgrade();
        solid_color_btn.connect_changed(move |rgb| {
            if state_c.syncing.get() {
                return;
            }
            state_c.solid_color.set(rgb);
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
            state_c.solid_color.set(color);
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
        let stops_slice = preset.stops;
        let dir = preset.direction;
        btn.connect_clicked(move |_| {
            state_c.mode.set(BgMode::Gradient);
            state_c.direction.set(dir);
            state_c.selected_stop.set(None);
            *state_c.stops.borrow_mut() = stops_slice
                .iter()
                .map(|&(pos, color)| GradientStop { pos, color })
                .collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_canvas_coords_roundtrip_all_directions() {
        let w = 320.0;
        let h = 156.0;
        let dirs = [
            GradientDirection::Vertical,
            GradientDirection::Horizontal,
            GradientDirection::Diagonal,
            GradientDirection::Radial,
        ];
        for dir in dirs {
            for &pos in &[0.0f32, 0.25, 0.5, 0.75, 1.0] {
                let (x, y) = stop_canvas_coords(pos, dir, w, h);
                let back = canvas_coords_to_pos(x, y, dir, w, h);
                assert!(
                    (back - pos).abs() < 1e-4,
                    "roundtrip mismatch for {dir:?} at {pos}: got {back}"
                );
            }
        }
    }

    #[test]
    fn test_hit_test_stop() {
        let w = 300.0;
        let h = 156.0;
        let stops = vec![
            GradientStop {
                pos: 0.0,
                color: (0, 0, 0),
            },
            GradientStop {
                pos: 0.5,
                color: (128, 128, 128),
            },
            GradientStop {
                pos: 0.5,
                color: (200, 200, 200),
            },
            GradientStop {
                pos: 1.0,
                color: (255, 255, 255),
            },
        ];

        let (x0, y0) = stop_canvas_coords(0.0, GradientDirection::Horizontal, w, h);
        assert_eq!(
            hit_test_stop(&stops, GradientDirection::Horizontal, x0 + 4.0, y0 - 3.0, w, h, 15.0),
            Some(0)
        );

        // On coincident stops, later index (drawn on top) wins
        let (xm, ym) = stop_canvas_coords(0.5, GradientDirection::Horizontal, w, h);
        assert_eq!(
            hit_test_stop(&stops, GradientDirection::Horizontal, xm, ym, w, h, 15.0),
            Some(2)
        );

        // Outside hit radius returns None
        assert_eq!(
            hit_test_stop(&stops, GradientDirection::Horizontal, xm, ym + 30.0, w, h, 15.0),
            None
        );
    }
}
