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
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gtk4::gdk as gdk4;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DragSource, DrawingArea, DropTarget, Entry, GestureDrag,
    Orientation, Popover, gio, glib,
};

static EYEDROPPER_ACTIVE: AtomicBool = AtomicBool::new(false);

struct EyedropperGuard;

impl Drop for EyedropperGuard {
    fn drop(&mut self) {
        EYEDROPPER_ACTIVE.store(false, Ordering::Release);
    }
}

const SV_WIDTH: i32 = 216;
const SV_HEIGHT: i32 = 144;
const HUE_WIDTH: i32 = 216;
const HUE_HEIGHT: i32 = 16;

/// Converts 8-bit RGB channels to HSV (`h` in `[0.0, 360.0)`, `s` and `v` in `[0.0, 1.0]`).
pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let rf = f64::from(r) / 255.0;
    let gf = f64::from(g) / 255.0;
    let bf = f64::from(b) / 255.0;

    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;

    let v = max;
    let s = if max > 0.0 { delta / max } else { 0.0 };

    let mut h = if delta <= 1e-12 {
        0.0
    } else if (max - rf).abs() <= 1e-12 {
        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
    } else if (max - gf).abs() <= 1e-12 {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };

    h = h.rem_euclid(360.0);
    if h >= 360.0 || !h.is_finite() {
        h = 0.0;
    }

    (h, s.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
}

/// Converts HSV (`h` wrapped to `[0.0, 360.0)`, `s`/`v` clamped to `[0.0, 1.0]`) to 8-bit RGB.
pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> (u8, u8, u8) {
    let h = if h.is_finite() {
        let wrapped = h.rem_euclid(360.0);
        if wrapped >= 360.0 { 0.0 } else { wrapped }
    } else {
        0.0
    };
    let s = if s.is_finite() { s.clamp(0.0, 1.0) } else { 0.0 };
    let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };

    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;

    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };

    let to_u8 = |val: f64| -> u8 { ((val + m).clamp(0.0, 1.0) * 255.0).round() as u8 };
    (to_u8(r1), to_u8(g1), to_u8(b1))
}

/// Formats an RGB tuple as a lowercase `#rrggbb` hex string.
pub fn format_hex(rgb: (u8, u8, u8)) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2)
}

/// Parses `#RGB`, `RGB`, `#RRGGBB`, or `RRGGBB` into an RGB tuple.
pub fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let norm = inerium_theme::normalize_accent_hex(raw)?;
    let r = u8::from_str_radix(norm.get(1..3)?, 16).ok()?;
    let g = u8::from_str_radix(norm.get(3..5)?, 16).ok()?;
    let b = u8::from_str_radix(norm.get(5..7)?, 16).ok()?;
    Some((r, g, b))
}

/// Parses the last non-empty trimmed line of `hyprpicker -n` stdout into an RGB tuple.
pub fn parse_hyprpicker_output(stdout: &str) -> Option<(u8, u8, u8)> {
    let last_line = stdout
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())?;
    parse_hex_rgb(last_line)
}

fn build_drag_swatch_texture(rgb: (u8, u8, u8)) -> gdk4::MemoryTexture {
    const SIZE: usize = 24;
    let mut pixels = vec![0_u8; SIZE * SIZE * 4];
    for (idx, px) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = idx % SIZE;
        let y = idx / SIZE;
        let is_border = x == 0 || y == 0 || x == SIZE - 1 || y == SIZE - 1;
        *px = if is_border {
            [255, 255, 255, 200]
        } else {
            [rgb.0, rgb.1, rgb.2, 255]
        };
    }
    let bytes = glib::Bytes::from_owned(pixels);
    gdk4::MemoryTexture::new(
        SIZE as i32,
        SIZE as i32,
        gdk4::MemoryFormat::R8g8b8a8,
        &bytes,
        SIZE * 4,
    )
}

/// Extracts a deduplicated list of key RGB presets from a theme palette.
pub fn extract_palette_presets(palette: &inerium_theme::Palette) -> Vec<(u8, u8, u8)> {
    let candidates = [
        palette.get_primary(),
        palette.accent_green.as_str(),
        palette.accent_blue.as_str(),
        palette.accent_amber.as_str(),
        palette.accent_red.as_str(),
        palette.accent_aqua.as_str(),
        palette.accent_purple.as_str(),
        palette.bg_surface.as_str(),
        palette.text_heading.as_str(),
    ];

    let mut out = Vec::with_capacity(candidates.len());
    for raw in candidates {
        if let Some(rgb) = parse_hex_rgb(raw)
            && !out.contains(&rgb)
        {
            out.push(rgb);
        }
    }
    out
}

fn load_active_theme_presets() -> Vec<(u8, u8, u8)> {
    let id = inerium_theme::get_current_theme_id();
    let cfg = inerium_theme::load_theme_by_id(&id)
        .unwrap_or_else(|_| inerium_theme::get_fallback_theme(inerium_theme::is_dark_theme()));
    extract_palette_presets(&cfg.palette)
}

fn is_six_digit_hex_input(raw: &str) -> bool {
    let trimmed = raw.trim();
    let hex_part = trimmed.strip_prefix('#').unwrap_or(trimmed);
    hex_part.len() == 6 && hex_part.bytes().all(|b| b.is_ascii_hexdigit())
}

fn draw_rounded_swatch(cr: &gtk4::cairo::Context, width: i32, height: i32, rgb: (u8, u8, u8), radius: f64) {
    let w = f64::from(width);
    let h = f64::from(height);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let r = radius.min(w * 0.5).min(h * 0.5);
    let deg = std::f64::consts::PI / 180.0;

    cr.new_sub_path();
    cr.arc(w - r, r, r, -90.0 * deg, 0.0);
    cr.arc(w - r, h - r, r, 0.0, 90.0 * deg);
    cr.arc(r, h - r, r, 90.0 * deg, 180.0 * deg);
    cr.arc(r, r, r, 180.0 * deg, 270.0 * deg);
    cr.close_path();

    cr.set_source_rgb(
        f64::from(rgb.0) / 255.0,
        f64::from(rgb.1) / 255.0,
        f64::from(rgb.2) / 255.0,
    );
    let _ = cr.fill_preserve();

    cr.set_source_rgba(1.0, 1.0, 1.0, 0.14);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

struct PickerState {
    h: f64,
    s: f64,
    v: f64,
    rgb: (u8, u8, u8),
    syncing: bool,
    hex_dirty: bool,
}

type ColorCallback = Rc<dyn Fn((u8, u8, u8))>;

#[derive(Default)]
struct PickerCallbacks {
    on_change: Vec<ColorCallback>,
    on_commit: Vec<ColorCallback>,
}

struct PickerInner {
    popover: Popover,
    btn_swatch: DrawingArea,
    sv_area: DrawingArea,
    hue_area: DrawingArea,
    preview_swatch: DrawingArea,
    hex_entry: Entry,
    presets_box: GtkBox,
    state: RefCell<PickerState>,
    callbacks: RefCell<PickerCallbacks>,
}

impl PickerInner {
    fn queue_redraw_all(&self) {
        self.btn_swatch.queue_draw();
        self.sv_area.queue_draw();
        self.hue_area.queue_draw();
        self.preview_swatch.queue_draw();
    }

    fn set_hex_entry_text_silently(&self, rgb: (u8, u8, u8)) {
        {
            self.state.borrow_mut().syncing = true;
        }
        self.hex_entry.set_text(&format_hex(rgb));
        {
            self.state.borrow_mut().syncing = false;
        }
    }

    fn emit_changed(&self, rgb: (u8, u8, u8)) {
        let cbs = self.callbacks.borrow().on_change.clone();
        for cb in cbs {
            cb(rgb);
        }
    }

    fn emit_committed(&self, rgb: (u8, u8, u8)) {
        let cbs = self.callbacks.borrow().on_commit.clone();
        for cb in cbs {
            cb(rgb);
        }
    }

    fn apply_sv_at(&self, x: f64, y: f64, commit: bool) {
        let w = f64::from(self.sv_area.width().max(1));
        let h_px = f64::from(self.sv_area.height().max(1));
        let new_s = (x / w).clamp(0.0, 1.0);
        let new_v = (1.0 - (y / h_px)).clamp(0.0, 1.0);

        let rgb = {
            let mut st = self.state.borrow_mut();
            st.s = new_s;
            st.v = new_v;
            st.rgb = hsv_to_rgb(st.h, st.s, st.v);
            st.hex_dirty = false;
            st.rgb
        };

        self.set_hex_entry_text_silently(rgb);
        self.queue_redraw_all();
        self.emit_changed(rgb);
        if commit {
            self.emit_committed(rgb);
        }
    }

    fn apply_hue_at(&self, x: f64, commit: bool) {
        let w = f64::from(self.hue_area.width().max(1));
        let frac = (x / w).clamp(0.0, 1.0);
        let new_h = (frac * 360.0).min(359.999_9);

        let rgb = {
            let mut st = self.state.borrow_mut();
            st.h = new_h;
            st.rgb = hsv_to_rgb(st.h, st.s, st.v);
            st.hex_dirty = false;
            st.rgb
        };

        self.set_hex_entry_text_silently(rgb);
        self.queue_redraw_all();
        self.emit_changed(rgb);
        if commit {
            self.emit_committed(rgb);
        }
    }

    fn apply_external_rgb(&self, rgb: (u8, u8, u8)) {
        let (h, s, v) = rgb_to_hsv(rgb.0, rgb.1, rgb.2);
        {
            let mut st = self.state.borrow_mut();
            st.h = h;
            st.s = s;
            st.v = v;
            st.rgb = rgb;
            st.hex_dirty = false;
        }
        self.set_hex_entry_text_silently(rgb);
        self.queue_redraw_all();
        self.emit_changed(rgb);
        self.emit_committed(rgb);
    }

    fn populate_presets(inner_weak: &Weak<Self>, presets: &[(u8, u8, u8)]) {
        let Some(inner) = inner_weak.upgrade() else {
            return;
        };
        while let Some(child) = inner.presets_box.first_child() {
            inner.presets_box.remove(&child);
        }
        for &rgb in presets {
            let preset_btn = Button::new();
            preset_btn.add_css_class("color-preset-btn");
            preset_btn.set_tooltip_text(Some(&format_hex(rgb)));

            let swatch = DrawingArea::builder()
                .content_width(16)
                .content_height(16)
                .build();
            swatch.set_draw_func(move |_, cr, w, h| {
                draw_rounded_swatch(cr, w, h, rgb, 4.0);
            });
            preset_btn.set_child(Some(&swatch));

            let weak_c = inner_weak.clone();
            preset_btn.connect_clicked(move |_| {
                if let Some(inner) = weak_c.upgrade() {
                    inner.apply_external_rgb(rgb);
                }
            });
            inner.presets_box.append(&preset_btn);
        }
    }
}

/// Compact color picker button with a custom Cairo SV/Hue popover, HEX input, and theme presets.
#[derive(Clone)]
pub struct IneriumColorPicker {
    button: Button,
    inner: Rc<PickerInner>,
}

/// Weak reference to an [`IneriumColorPicker`] to avoid reference cycles in UI state structs.
#[derive(Clone)]
pub struct WeakColorPicker {
    button: glib::WeakRef<Button>,
    inner: Weak<PickerInner>,
}

impl WeakColorPicker {
    pub fn upgrade(&self) -> Option<IneriumColorPicker> {
        let button = self.button.upgrade()?;
        let inner = self.inner.upgrade()?;
        Some(IneriumColorPicker { button, inner })
    }
}

impl IneriumColorPicker {
    pub fn new(initial: (u8, u8, u8)) -> Self {
        Self::build_picker(initial, true)
    }

    pub fn new_manual_presets(initial: (u8, u8, u8)) -> Self {
        Self::build_picker(initial, false)
    }

    fn build_picker(initial: (u8, u8, u8), auto_presets: bool) -> Self {
        let (h, s, v) = rgb_to_hsv(initial.0, initial.1, initial.2);

        let button = Button::new();
        button.add_css_class("color-picker-btn");
        button.set_valign(Align::Center);

        let btn_swatch = DrawingArea::builder()
            .content_width(36)
            .content_height(22)
            .build();
        button.set_child(Some(&btn_swatch));

        let popover = Popover::new();
        popover.add_css_class("color-popover");
        popover.set_has_arrow(false);
        popover.set_parent(&button);

        let pop_box = GtkBox::new(Orientation::Vertical, 10);

        let sv_area = DrawingArea::builder()
            .content_width(SV_WIDTH)
            .content_height(SV_HEIGHT)
            .build();
        sv_area.add_css_class("color-sv-area");
        pop_box.append(&sv_area);

        let hue_area = DrawingArea::builder()
            .content_width(HUE_WIDTH)
            .content_height(HUE_HEIGHT)
            .build();
        hue_area.add_css_class("color-hue-area");
        pop_box.append(&hue_area);

        let hex_row = GtkBox::new(Orientation::Horizontal, 8);
        hex_row.set_valign(Align::Center);
        let preview_swatch = DrawingArea::builder()
            .content_width(26)
            .content_height(26)
            .build();
        let hex_entry = Entry::builder()
            .max_length(7)
            .width_chars(8)
            .placeholder_text("#rrggbb")
            .text(format_hex(initial))
            .hexpand(true)
            .build();
        hex_entry.add_css_class("setup-entry");
        hex_entry.add_css_class("color-hex-entry");

        let eyedropper_btn = Button::with_label("󰈊");
        eyedropper_btn.add_css_class("color-eyedropper-btn");
        eyedropper_btn.set_tooltip_text(Some(inerium_i18n::tr(
            "Pick color from screen",
            "Выбрать цвет с экрана",
        )));

        hex_row.append(&preview_swatch);
        hex_row.append(&hex_entry);
        hex_row.append(&eyedropper_btn);
        pop_box.append(&hex_row);

        let presets_box = GtkBox::new(Orientation::Horizontal, 5);
        presets_box.set_halign(Align::Start);
        pop_box.append(&presets_box);

        popover.set_child(Some(&pop_box));

        let inner = Rc::new(PickerInner {
            popover: popover.clone(),
            btn_swatch: btn_swatch.clone(),
            sv_area: sv_area.clone(),
            hue_area: hue_area.clone(),
            preview_swatch: preview_swatch.clone(),
            hex_entry: hex_entry.clone(),
            presets_box,
            state: RefCell::new(PickerState {
                h,
                s,
                v,
                rgb: initial,
                syncing: false,
                hex_dirty: false,
            }),
            callbacks: RefCell::new(PickerCallbacks::default()),
        });
        let inner_weak = Rc::downgrade(&inner);

        // Root button swatch draw
        {
            let weak_c = inner_weak.clone();
            btn_swatch.set_draw_func(move |_, cr, w, h| {
                let Some(inner) = weak_c.upgrade() else {
                    return;
                };
                let rgb = inner.state.borrow().rgb;
                draw_rounded_swatch(cr, w, h, rgb, 5.0);
            });
        }

        // Preview swatch draw
        {
            let weak_c = inner_weak.clone();
            preview_swatch.set_draw_func(move |_, cr, w, h| {
                let Some(inner) = weak_c.upgrade() else {
                    return;
                };
                let rgb = inner.state.borrow().rgb;
                draw_rounded_swatch(cr, w, h, rgb, 5.0);
            });
        }

        // SV square draw
        {
            let weak_c = inner_weak.clone();
            sv_area.set_draw_func(move |_, cr, width, height| {
                let Some(inner) = weak_c.upgrade() else {
                    return;
                };
                let (hue, sat, val) = {
                    let st = inner.state.borrow();
                    (st.h, st.s, st.v)
                };
                let w = f64::from(width);
                let h_px = f64::from(height);
                if w <= 0.0 || h_px <= 0.0 {
                    return;
                }

                let (hr, hg, hb) = hsv_to_rgb(hue, 1.0, 1.0);
                cr.set_source_rgb(
                    f64::from(hr) / 255.0,
                    f64::from(hg) / 255.0,
                    f64::from(hb) / 255.0,
                );
                let _ = cr.paint();

                let white_grad = gtk4::cairo::LinearGradient::new(0.0, 0.0, w, 0.0);
                white_grad.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 1.0);
                white_grad.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
                let _ = cr.set_source(&white_grad);
                let _ = cr.paint();

                let black_grad = gtk4::cairo::LinearGradient::new(0.0, 0.0, 0.0, h_px);
                black_grad.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
                black_grad.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
                let _ = cr.set_source(&black_grad);
                let _ = cr.paint();

                let cx = (sat * w).clamp(0.0, w);
                let cy = ((1.0 - val) * h_px).clamp(0.0, h_px);
                cr.new_sub_path();
                cr.arc(cx, cy, 6.0, 0.0, std::f64::consts::TAU);
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.75);
                cr.set_line_width(2.0);
                let _ = cr.stroke();

                cr.new_sub_path();
                cr.arc(cx, cy, 5.0, 0.0, std::f64::consts::TAU);
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
                cr.set_line_width(1.5);
                let _ = cr.stroke();
            });
        }

        // Hue bar draw
        {
            let weak_c = inner_weak.clone();
            hue_area.set_draw_func(move |_, cr, width, height| {
                let Some(inner) = weak_c.upgrade() else {
                    return;
                };
                let hue = inner.state.borrow().h;
                let w = f64::from(width);
                let h_px = f64::from(height);
                if w <= 0.0 || h_px <= 0.0 {
                    return;
                }

                let grad = gtk4::cairo::LinearGradient::new(0.0, 0.0, w, 0.0);
                grad.add_color_stop_rgb(0.0, 1.0, 0.0, 0.0);
                grad.add_color_stop_rgb(1.0 / 6.0, 1.0, 1.0, 0.0);
                grad.add_color_stop_rgb(2.0 / 6.0, 0.0, 1.0, 0.0);
                grad.add_color_stop_rgb(3.0 / 6.0, 0.0, 1.0, 1.0);
                grad.add_color_stop_rgb(4.0 / 6.0, 0.0, 0.0, 1.0);
                grad.add_color_stop_rgb(5.0 / 6.0, 1.0, 0.0, 1.0);
                grad.add_color_stop_rgb(1.0, 1.0, 0.0, 0.0);
                let _ = cr.set_source(&grad);
                let _ = cr.paint();

                let mx = ((hue / 360.0) * w).clamp(2.0, (w - 2.0).max(2.0));
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.8);
                cr.set_line_width(3.0);
                cr.move_to(mx, 0.0);
                cr.line_to(mx, h_px);
                let _ = cr.stroke();

                cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
                cr.set_line_width(1.5);
                cr.move_to(mx, 0.0);
                cr.line_to(mx, h_px);
                let _ = cr.stroke();
            });
        }

        // SV drag gesture
        {
            let drag = GestureDrag::new();
            let start_pos = Rc::new(RefCell::new((0.0_f64, 0.0_f64)));

            let weak_b = inner_weak.clone();
            let start_b = Rc::clone(&start_pos);
            drag.connect_drag_begin(move |_, x, y| {
                *start_b.borrow_mut() = (x, y);
                if let Some(inner) = weak_b.upgrade() {
                    inner.apply_sv_at(x, y, false);
                }
            });

            let weak_u = inner_weak.clone();
            let start_u = Rc::clone(&start_pos);
            drag.connect_drag_update(move |_, dx, dy| {
                let (sx, sy) = *start_u.borrow();
                if let Some(inner) = weak_u.upgrade() {
                    inner.apply_sv_at(sx + dx, sy + dy, false);
                }
            });

            let weak_e = inner_weak.clone();
            let start_e = Rc::clone(&start_pos);
            drag.connect_drag_end(move |_, dx, dy| {
                let (sx, sy) = *start_e.borrow();
                if let Some(inner) = weak_e.upgrade() {
                    inner.apply_sv_at(sx + dx, sy + dy, true);
                }
            });

            sv_area.add_controller(drag);
        }

        // Hue drag gesture
        {
            let drag = GestureDrag::new();
            let start_x = Rc::new(RefCell::new(0.0_f64));

            let weak_b = inner_weak.clone();
            let start_b = Rc::clone(&start_x);
            drag.connect_drag_begin(move |_, x, _| {
                *start_b.borrow_mut() = x;
                if let Some(inner) = weak_b.upgrade() {
                    inner.apply_hue_at(x, false);
                }
            });

            let weak_u = inner_weak.clone();
            let start_u = Rc::clone(&start_x);
            drag.connect_drag_update(move |_, dx, _| {
                let sx = *start_u.borrow();
                if let Some(inner) = weak_u.upgrade() {
                    inner.apply_hue_at(sx + dx, false);
                }
            });

            let weak_e = inner_weak.clone();
            let start_e = Rc::clone(&start_x);
            drag.connect_drag_end(move |_, dx, _| {
                let sx = *start_e.borrow();
                if let Some(inner) = weak_e.upgrade() {
                    inner.apply_hue_at(sx + dx, true);
                }
            });

            hue_area.add_controller(drag);
        }

        // HEX entry change & activate
        {
            let weak_c = inner_weak.clone();
            hex_entry.connect_changed(move |entry| {
                let Some(inner) = weak_c.upgrade() else {
                    return;
                };
                if inner.state.borrow().syncing {
                    return;
                }
                let raw = entry.text();
                if !is_six_digit_hex_input(&raw) {
                    return;
                }
                let Some(rgb) = parse_hex_rgb(&raw) else {
                    return;
                };
                let (h, s, v) = rgb_to_hsv(rgb.0, rgb.1, rgb.2);
                {
                    let mut st = inner.state.borrow_mut();
                    st.h = h;
                    st.s = s;
                    st.v = v;
                    st.rgb = rgb;
                    st.hex_dirty = true;
                }
                inner.queue_redraw_all();
                inner.emit_changed(rgb);
            });
        }

        {
            let weak_c = inner_weak.clone();
            hex_entry.connect_activate(move |entry| {
                let Some(inner) = weak_c.upgrade() else {
                    return;
                };
                let raw = entry.text();
                if let Some(rgb) = parse_hex_rgb(&raw) {
                    let (h, s, v) = rgb_to_hsv(rgb.0, rgb.1, rgb.2);
                    let prev_rgb = {
                        let mut st = inner.state.borrow_mut();
                        let prev = st.rgb;
                        st.h = h;
                        st.s = s;
                        st.v = v;
                        st.rgb = rgb;
                        st.hex_dirty = false;
                        prev
                    };
                    inner.set_hex_entry_text_silently(rgb);
                    inner.queue_redraw_all();
                    if prev_rgb != rgb {
                        inner.emit_changed(rgb);
                    }
                    inner.emit_committed(rgb);
                }
            });
        }

        // Popover closed: commit pending HEX edit if user didn't press Enter
        {
            let weak_c = inner_weak.clone();
            popover.connect_closed(move |_| {
                let Some(inner) = weak_c.upgrade() else {
                    return;
                };
                let (dirty, rgb) = {
                    let mut st = inner.state.borrow_mut();
                    let dirty = st.hex_dirty;
                    st.hex_dirty = false;
                    (dirty, st.rgb)
                };
                if dirty {
                    inner.emit_committed(rgb);
                }
            });
        }

        // Button click toggles popover
        {
            let weak_c = inner_weak.clone();
            button.connect_clicked(move |_| {
                let Some(inner) = weak_c.upgrade() else {
                    return;
                };
                let is_open = inner.popover.is_visible();
                if is_open {
                    inner.popover.popdown();
                } else {
                    inner.popover.popup();
                }
            });
        }

        // Eyedropper (hyprpicker -n)
        {
            let weak_c = inner_weak.clone();
            eyedropper_btn.connect_clicked(move |_| {
                if EYEDROPPER_ACTIVE
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    return;
                }
                let guard = EyedropperGuard;

                let Some(inner) = weak_c.upgrade() else {
                    return;
                };
                inner.popover.popdown();

                let weak_task = weak_c.clone();
                glib::timeout_add_local_once(Duration::from_millis(120), move || {
                    glib::MainContext::default().spawn_local(async move {
                        let res = gio::spawn_blocking(move || {
                            let _guard = guard;
                            Command::new("hyprpicker")
                                .arg("-n")
                                .stdin(Stdio::null())
                                .output()
                        })
                        .await;

                        if let Ok(Ok(output)) = res
                            && output.status.success()
                        {
                            let stdout = String::from_utf8_lossy(&output.stdout);
                            if let Some(rgb) = parse_hyprpicker_output(&stdout)
                                && let Some(inner) = weak_task.upgrade()
                            {
                                inner.apply_external_rgb(rgb);
                            }
                        }
                    });
                });
            });
        }

        // Drag-and-Drop HEX color between color picker buttons
        {
            let drag_source = DragSource::builder().actions(gdk4::DragAction::COPY).build();
            let btn_weak_p = button.downgrade();
            let weak_p = inner_weak.clone();
            drag_source.connect_prepare(move |_, _, _| {
                let btn = btn_weak_p.upgrade()?;
                if !btn.is_sensitive() {
                    return None;
                }
                let inner = weak_p.upgrade()?;
                let rgb = inner.state.borrow().rgb;
                Some(gdk4::ContentProvider::for_value(&format_hex(rgb).to_value()))
            });

            let weak_b = inner_weak.clone();
            drag_source.connect_drag_begin(move |source, _| {
                let Some(inner) = weak_b.upgrade() else {
                    return;
                };
                let rgb = inner.state.borrow().rgb;
                let tex = build_drag_swatch_texture(rgb);
                source.set_icon(Some(&tex), 12, 12);
            });
            button.add_controller(drag_source);

            let drop_target = DropTarget::new(glib::Type::STRING, gdk4::DragAction::COPY);
            let btn_weak_e = button.downgrade();
            drop_target.connect_enter(move |_, _, _| {
                if let Some(btn) = btn_weak_e.upgrade()
                    && btn.is_sensitive()
                {
                    btn.add_css_class("drop-hover");
                    gdk4::DragAction::COPY
                } else {
                    gdk4::DragAction::empty()
                }
            });

            let btn_weak_l = button.downgrade();
            drop_target.connect_leave(move |_| {
                if let Some(btn) = btn_weak_l.upgrade() {
                    btn.remove_css_class("drop-hover");
                }
            });

            let btn_weak_d = button.downgrade();
            let weak_d = inner_weak.clone();
            drop_target.connect_drop(move |_, value, _, _| {
                let Some(btn) = btn_weak_d.upgrade() else {
                    return false;
                };
                btn.remove_css_class("drop-hover");
                if !btn.is_sensitive() {
                    return false;
                }
                let Ok(raw) = value.get::<String>() else {
                    return false;
                };
                let Some(rgb) = parse_hex_rgb(&raw) else {
                    return false;
                };
                let Some(inner) = weak_d.upgrade() else {
                    return false;
                };
                inner.apply_external_rgb(rgb);
                true
            });
            button.add_controller(drop_target);
        }

        // Keepalive Rc<PickerInner> tied to button lifetime + mandatory popover unparent on destroy
        {
            let keepalive = Rc::clone(&inner);
            let popover_c = popover;
            button.connect_destroy(move |_| {
                popover_c.popdown();
                if popover_c.parent().is_some() {
                    popover_c.unparent();
                }
                let _ = &keepalive;
            });
        }

        if auto_presets {
            // Async initial preset load (no blocking I/O on GTK main thread)
            {
                let weak_c = inner_weak.clone();
                glib::MainContext::default().spawn_local(async move {
                    let Ok(presets) = gio::spawn_blocking(load_active_theme_presets).await else {
                        return;
                    };
                    PickerInner::populate_presets(&weak_c, &presets);
                });
            }

            // Theme change listener to refresh presets asynchronously
            {
                let weak_c = inner_weak;
                crate::theme::add_theme_listener(move || {
                    if weak_c.upgrade().is_none() {
                        return false;
                    }
                    let weak_inner = weak_c.clone();
                    glib::MainContext::default().spawn_local(async move {
                        let Ok(presets) = gio::spawn_blocking(load_active_theme_presets).await
                        else {
                            return;
                        };
                        PickerInner::populate_presets(&weak_inner, &presets);
                    });
                    true
                });
            }
        }

        Self { button, inner }
    }

    pub fn set_presets(&self, presets: &[(u8, u8, u8)]) {
        let weak = Rc::downgrade(&self.inner);
        PickerInner::populate_presets(&weak, presets);
    }

    pub fn widget(&self) -> &Button {
        &self.button
    }

    #[allow(dead_code)]
    pub fn rgb(&self) -> (u8, u8, u8) {
        self.inner.state.borrow().rgb
    }

    pub fn set_rgb(&self, rgb: (u8, u8, u8)) {
        let (h, s, v) = rgb_to_hsv(rgb.0, rgb.1, rgb.2);
        {
            let mut st = self.inner.state.borrow_mut();
            st.h = h;
            st.s = s;
            st.v = v;
            st.rgb = rgb;
            st.hex_dirty = false;
        }
        self.inner.set_hex_entry_text_silently(rgb);
        self.inner.queue_redraw_all();
    }

    pub fn set_sensitive(&self, sensitive: bool) {
        self.button.set_sensitive(sensitive);
    }

    pub fn downgrade(&self) -> WeakColorPicker {
        WeakColorPicker {
            button: self.button.downgrade(),
            inner: Rc::downgrade(&self.inner),
        }
    }

    pub fn connect_changed(&self, f: impl Fn((u8, u8, u8)) + 'static) {
        self.inner
            .callbacks
            .borrow_mut()
            .on_change
            .push(Rc::new(f));
    }

    #[allow(dead_code)]
    pub fn connect_committed(&self, f: impl Fn((u8, u8, u8)) + 'static) {
        self.inner
            .callbacks
            .borrow_mut()
            .on_commit
            .push(Rc::new(f));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_hsv_roundtrip_primaries_and_grays() {
        let samples = [
            (0, 0, 0),
            (255, 255, 255),
            (128, 128, 128),
            (255, 0, 0),
            (0, 255, 0),
            (0, 0, 255),
            (255, 255, 0),
            (0, 255, 255),
            (255, 0, 255),
            (135, 169, 135),
            (37, 99, 235),
        ];

        for (r, g, b) in samples {
            let (h, s, v) = rgb_to_hsv(r, g, b);
            assert!((0.0..360.0).contains(&h), "h out of range for ({r},{g},{b}): {h}");
            assert!((0.0..=1.0).contains(&s));
            assert!((0.0..=1.0).contains(&v));
            assert_eq!(hsv_to_rgb(h, s, v), (r, g, b));
        }
    }

    #[test]
    fn hsv_to_rgb_handles_non_finite_and_out_of_bounds() {
        assert_eq!(hsv_to_rgb(f64::NAN, 0.5, 0.5), hsv_to_rgb(0.0, 0.5, 0.5));
        assert_eq!(hsv_to_rgb(120.0, f64::INFINITY, 1.0), (255, 255, 255));
        assert_eq!(hsv_to_rgb(120.0, 1.0, f64::NEG_INFINITY), (0, 0, 0));
        assert_eq!(hsv_to_rgb(360.0, 1.0, 1.0), (255, 0, 0));
        assert_eq!(hsv_to_rgb(-60.0, 1.0, 1.0), (255, 0, 255));
        assert_eq!(hsv_to_rgb(0.0, 2.5, 2.5), (255, 0, 0));
        assert_eq!(hsv_to_rgb(0.0, -1.0, -1.0), (0, 0, 0));
    }

    #[test]
    fn format_and_parse_hex_rgb() {
        assert_eq!(format_hex((0x0a, 0xbc, 0xff)), "#0abcff");
        assert_eq!(parse_hex_rgb("#abc"), Some((0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_hex_rgb("abc"), Some((0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_hex_rgb("#87A987"), Some((0x87, 0xa9, 0x87)));
        assert_eq!(parse_hex_rgb(" 0f8 "), Some((0x00, 0xff, 0x88)));
        assert_eq!(parse_hex_rgb("invalid"), None);
        assert_eq!(parse_hex_rgb("#12345"), None);
    }

    #[test]
    fn extract_palette_presets_deduplicates_preserving_order() {
        let mut palette = inerium_theme::get_fallback_theme(true).palette;
        // Force a duplicate between accent_primary and accent_blue
        palette.accent_primary = Some(palette.accent_blue.clone());
        let presets = extract_palette_presets(&palette);
        assert!(!presets.is_empty());
        assert_eq!(
            presets.first().copied(),
            parse_hex_rgb(palette.get_primary())
        );
        // Ensure no duplicates exist
        for (i, &c) in presets.iter().enumerate() {
            assert!(!presets[i + 1..].contains(&c));
        }
    }

    #[test]
    fn parse_hyprpicker_output_handles_valid_multiline_and_garbage() {
        assert_eq!(parse_hyprpicker_output("#aabbcc\n"), Some((0xaa, 0xbb, 0xcc)));
        assert_eq!(
            parse_hyprpicker_output("warning: something\n  #123456  \n\n"),
            Some((0x12, 0x34, 0x56))
        );
        assert_eq!(parse_hyprpicker_output(""), None);
        assert_eq!(parse_hyprpicker_output("   \n  \n"), None);
        assert_eq!(parse_hyprpicker_output("not-a-hex\n"), None);
    }
}
