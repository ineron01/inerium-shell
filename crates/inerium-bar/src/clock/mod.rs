pub mod model;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gdk4::Key;
use gio::prelude::*;
use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, EventControllerKey,
    EventControllerMotion, EventControllerScroll, EventControllerScrollFlags, GestureClick, Grid,
    Label, Orientation, PropagationPhase,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use inerium_i18n::Lang;
use inerium_tools::bar::{BarConfig, BarPosition, BuiltinModuleConfig, render_module_template};

const SAFE_ZONE_PAD: f64 = 65.0;
const SAFE_ZONE_OPEN_GRACE: Duration = Duration::from_millis(250);
const SAFE_ZONE_LEAVE_DELAY: Duration = Duration::from_millis(180);

/// Accumulates vertical scroll deltas (normalizing touchpad surface pixels) and returns whole steps.
pub fn accumulate_scroll_steps(acc: &mut f64, dy: f64, is_surface_unit: bool) -> i32 {
    let delta = if is_surface_unit { dy / 40.0 } else { dy };
    *acc += delta;
    let steps = (*acc).trunc() as i32;
    *acc -= f64::from(steps);
    steps
}

/// Formats the clock label for horizontal or vertical bar layouts.
pub fn format_clock_text(
    dt: &model::LocalDateTime,
    detailed: bool,
    show_seconds: bool,
    lang: Lang,
    vertical: bool,
) -> String {
    if !vertical {
        return model::format_clock_label(dt, detailed, show_seconds, lang);
    }

    let time_str = if show_seconds {
        format!("{:02}\n{:02}\n{:02}", dt.hour, dt.minute, dt.second)
    } else {
        format!("{:02}\n{:02}", dt.hour, dt.minute)
    };

    if detailed {
        format!("{time_str}\n{:02}.{:02}", dt.day, dt.month)
    } else {
        time_str
    }
}

/// Formats the clock label respecting `[modules.clock]` `format` and `format_icons`.
pub fn format_clock_with_config(
    dt: &model::LocalDateTime,
    detailed: bool,
    show_seconds: bool,
    lang: Lang,
    vertical: bool,
    cfg: Option<&BuiltinModuleConfig>,
) -> String {
    let default_text = format_clock_text(dt, detailed, show_seconds, lang, vertical);
    let Some(tpl) = cfg
        .and_then(|c| c.format.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return default_text;
    };

    let time_str = if show_seconds {
        format!("{:02}:{:02}:{:02}", dt.hour, dt.minute, dt.second)
    } else {
        format!("{:02}:{:02}", dt.hour, dt.minute)
    };
    let date_str = format!("{:02}.{:02}.{:04}", dt.day, dt.month, dt.year);
    let icon = cfg
        .and_then(|c| c.format_icons.as_ref())
        .and_then(|fi| fi.pick_by_key("default"))
        .unwrap_or("󰥔");

    render_module_template(
        tpl,
        &[
            ("icon", icon),
            ("time", &time_str),
            ("date", &date_str),
            ("text", &default_text),
        ],
    )
}

/// Checks whether `(x, y)` lies within the card's SafeZone (including the bar clock area).
#[allow(clippy::too_many_arguments)]
pub fn is_point_in_safe_zone(
    x: f64,
    y: f64,
    rx: f64,
    ry: f64,
    rw: f64,
    rh: f64,
    pad: f64,
    root_w: f64,
    root_h: f64,
    edge: BarPosition,
) -> bool {
    let in_x = x >= rx - pad && x <= rx + rw + pad;
    let in_y = y >= ry - pad && y <= ry + rh + pad;
    match edge {
        BarPosition::Top => in_x && y >= 0.0 && y <= ry + rh + pad,
        BarPosition::Bottom => in_x && y >= ry - pad && y <= root_h,
        BarPosition::Left => in_y && x >= 0.0 && x <= rx + rw + pad,
        BarPosition::Right => in_y && x >= rx - pad && x <= root_w,
    }
}

struct ClockWidgetSlot {
    container: glib::WeakRef<GtkBox>,
    label: glib::WeakRef<Label>,
    vertical: bool,
}

struct CalendarPopupSlot {
    window: ApplicationWindow,
    date_btn: Button,
    month_label: Label,
    weekday_labels: Vec<Label>,
    day_cells: Vec<Label>,
    hint_label: Label,
    close_timer: Option<glib::SourceId>,
}

struct ClockInner {
    app: Application,
    detailed: bool,
    show_seconds: bool,
    mod_cfg: Option<BuiltinModuleConfig>,
    month_offset: i32,
    widgets: Vec<ClockWidgetSlot>,
    calendar_popup: Option<CalendarPopupSlot>,
    tick_source: Option<glib::SourceId>,
    locale_monitor: Option<gio::FileMonitor>,
}

/// Manages per-monitor bar clock widgets, aligned timers, live EN/RU localization,
/// and the Layer::Overlay calendar popup.
pub struct ClockController {
    inner: Rc<RefCell<ClockInner>>,
}

impl Drop for ClockController {
    fn drop(&mut self) {
        let (tick_source, locale_monitor, popup) = {
            let mut st = self.inner.borrow_mut();
            (
                st.tick_source.take(),
                st.locale_monitor.take(),
                st.calendar_popup.take(),
            )
        };

        if let Some(source_id) = tick_source {
            source_id.remove();
        }
        if let Some(monitor) = locale_monitor {
            monitor.cancel();
        }
        if let Some(p) = popup {
            if let Some(timer_id) = p.close_timer {
                timer_id.remove();
            }
            p.window.close();
        }
    }
}

impl ClockController {
    /// Creates a new `ClockController`, starts the aligned tick timer and `locale.conf` watcher.
    pub fn new(app: Application) -> Rc<Self> {
        Lang::reinit();

        let inner = Rc::new(RefCell::new(ClockInner {
            app,
            detailed: false,
            show_seconds: false,
            mod_cfg: None,
            month_offset: 0,
            widgets: Vec::new(),
            calendar_popup: None,
            tick_source: None,
            locale_monitor: None,
        }));

        let locale_monitor = start_locale_watcher(&inner);
        inner.borrow_mut().locale_monitor = locale_monitor;

        schedule_next_tick(&inner);

        Rc::new(Self { inner })
    }

    /// Applies `[modules.clock]` options from `config` and refreshes live clock widgets.
    pub fn sync_config(&self, config: &BarConfig) {
        let mod_cfg = config.modules.get("clock").cloned();
        {
            let mut st = self.inner.borrow_mut();
            st.detailed = mod_cfg.as_ref().and_then(|c| c.detailed).unwrap_or(false);
            st.show_seconds = mod_cfg.as_ref().and_then(|c| c.show_seconds).unwrap_or(false);
            st.mod_cfg = mod_cfg;
        }
        refresh_clock_widgets(&self.inner);
        schedule_next_tick(&self.inner);
    }

    /// Attaches a clock island widget to `center_box` bound to `monitor`.
    pub fn attach(
        &self,
        monitor: &gdk4::Monitor,
        center_box: &GtkBox,
        position: BarPosition,
        bar_offset: i32,
        config: &BarConfig,
    ) {
        let lang = Lang::get();
        let (dt, _, _) = model::local_now();
        let mod_cfg = config.modules.get("clock").cloned();

        let (detailed, show_seconds, cfg_snapshot, seconds_changed) = {
            let mut st = self.inner.borrow_mut();
            let prev_seconds = st.show_seconds;
            if let Some(ref c) = mod_cfg {
                if let Some(d) = c.detailed {
                    st.detailed = d;
                }
                if let Some(s) = c.show_seconds {
                    st.show_seconds = s;
                }
            }
            st.mod_cfg = mod_cfg.clone();
            (
                st.detailed,
                st.show_seconds,
                st.mod_cfg.clone(),
                st.show_seconds != prev_seconds,
            )
        };
        if seconds_changed {
            schedule_next_tick(&self.inner);
        }

        let container = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .css_classes(["bar-island", "clock-btn"])
            .focusable(false)
            .build();
        container.set_tooltip_text(Some(clock_tooltip(lang)));

        let vertical = position.is_vertical();
        let label_text = format_clock_with_config(
            &dt,
            detailed,
            show_seconds,
            lang,
            vertical,
            cfg_snapshot.as_ref(),
        );
        let label = Label::builder()
            .label(&label_text)
            .focusable(false)
            .build();
        if vertical {
            label.set_hexpand(true);
            label.set_halign(Align::Center);
            label.set_xalign(0.5);
            label.set_justify(gtk4::Justification::Center);
        }
        container.append(&label);

        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        let mmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click_middle.clone());
        let rmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click_right.clone());
        let click = GestureClick::builder().button(0).build();
        let weak_inner = Rc::downgrade(&self.inner);
        let target_monitor = monitor.clone();
        click.connect_released(move |gesture, _, _, _| {
            let Some(strong) = weak_inner.upgrade() else {
                return;
            };
            match gesture.current_button() {
                1 => {
                    if let Some(ref cmd) = lmb_cmd {
                        crate::ipc::spawn_shell_action(cmd);
                    } else {
                        toggle_calendar_popup(&strong, &target_monitor, position, bar_offset);
                    }
                }
                2 => {
                    if let Some(ref cmd) = mmb_cmd {
                        crate::ipc::spawn_shell_action(cmd);
                    } else {
                        {
                            let mut st = strong.borrow_mut();
                            st.show_seconds = !st.show_seconds;
                        }
                        refresh_clock_widgets(&strong);
                        schedule_next_tick(&strong);
                    }
                }
                3 => {
                    if let Some(ref cmd) = rmb_cmd {
                        crate::ipc::spawn_shell_action(cmd);
                    } else {
                        {
                            let mut st = strong.borrow_mut();
                            st.detailed = !st.detailed;
                        }
                        refresh_clock_widgets(&strong);
                    }
                }
                _ => {}
            }
        });
        container.add_controller(click);

        let up_cmd = mod_cfg.as_ref().and_then(|c| c.on_scroll_up.clone());
        let down_cmd = mod_cfg.as_ref().and_then(|c| c.on_scroll_down.clone());
        if up_cmd.is_some() || down_cmd.is_some() {
            let scroll = EventControllerScroll::new(
                EventControllerScrollFlags::VERTICAL | EventControllerScrollFlags::DISCRETE,
            );
            scroll.connect_scroll(move |_, _, dy| {
                if dy < 0.0
                    && let Some(ref cmd) = up_cmd
                {
                    crate::ipc::spawn_shell_action(cmd);
                    return glib::Propagation::Stop;
                }
                if dy > 0.0
                    && let Some(ref cmd) = down_cmd
                {
                    crate::ipc::spawn_shell_action(cmd);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            container.add_controller(scroll);
        }

        center_box.append(&container);

        let mut st = self.inner.borrow_mut();
        st.widgets.retain(|w| w.label.upgrade().is_some());
        st.widgets.push(ClockWidgetSlot {
            container: container.downgrade(),
            label: label.downgrade(),
            vertical,
        });
    }

    /// Refreshes clock labels, tooltips, and any open calendar popup for the active locale.
    pub fn refresh_locale(&self) {
        refresh_all(&self.inner);
    }
}

fn clock_tooltip(lang: Lang) -> &'static str {
    match lang {
        Lang::Ru => "ЛКМ: Календарь · СКМ: Секунды · ПКМ: Формат",
        Lang::En => "LMB: Calendar · MMB: Seconds · RMB: Format",
    }
}

fn calendar_hint(lang: Lang) -> &'static str {
    match lang {
        Lang::Ru => "Колесо / ← → месяцы · Home сегодня · Esc закрыть",
        Lang::En => "Scroll / ← → months · Home today · Esc close",
    }
}

fn schedule_next_tick(inner: &Rc<RefCell<ClockInner>>) {
    let (_, unix_secs, subsec_ms) = model::local_now();
    let show_seconds = {
        let mut st = inner.borrow_mut();
        if let Some(prev) = st.tick_source.take() {
            prev.remove();
        }
        st.show_seconds
    };

    let delay = model::next_tick_delay_ms(unix_secs, subsec_ms, show_seconds);
    let weak = Rc::downgrade(inner);
    let source_id = glib::timeout_add_local_once(Duration::from_millis(delay), move || {
        if let Some(strong) = weak.upgrade() {
            strong.borrow_mut().tick_source = None;
            refresh_all(&strong);
            schedule_next_tick(&strong);
        }
    });
    inner.borrow_mut().tick_source = Some(source_id);
}

fn refresh_all(inner: &Rc<RefCell<ClockInner>>) {
    refresh_clock_widgets(inner);
    refresh_calendar_popup(inner);
}

fn refresh_clock_widgets(inner: &Rc<RefCell<ClockInner>>) {
    let (dt, _, _) = model::local_now();
    let lang = Lang::get();
    let tooltip = clock_tooltip(lang);

    let (detailed, show_seconds, mod_cfg, targets) = {
        let mut st = inner.borrow_mut();
        let mut targets = Vec::with_capacity(st.widgets.len());
        st.widgets.retain(|slot| {
            let Some(lbl) = slot.label.upgrade() else {
                return false;
            };
            targets.push((lbl, slot.container.upgrade(), slot.vertical));
            true
        });
        (st.detailed, st.show_seconds, st.mod_cfg.clone(), targets)
    };

    for (lbl, cont, vertical) in targets {
        let text = format_clock_with_config(
            &dt,
            detailed,
            show_seconds,
            lang,
            vertical,
            mod_cfg.as_ref(),
        );
        lbl.set_label(&text);
        if let Some(c) = cont {
            c.set_tooltip_text(Some(tooltip));
        }
    }
}

fn refresh_calendar_popup(inner: &Rc<RefCell<ClockInner>>) {
    let (dt, _, _) = model::local_now();
    let lang = Lang::get();

    let st = inner.borrow();
    let Some(popup) = st.calendar_popup.as_ref() else {
        return;
    };

    let full_date = model::format_full_date(&dt, lang);
    popup.date_btn.set_label(&full_date);

    let grid = model::build_calendar_grid(&dt, st.month_offset, lang);
    popup.month_label.set_label(&grid.month_title);
    popup.hint_label.set_label(calendar_hint(lang));

    for (lbl, header) in popup.weekday_labels.iter().zip(grid.weekday_headers.iter()) {
        lbl.set_label(header);
    }

    for (lbl, cell) in popup.day_cells.iter().zip(grid.cells.iter()) {
        lbl.set_label(&cell.day.to_string());
        if cell.in_current_month {
            lbl.remove_css_class("other-month");
        } else {
            lbl.add_css_class("other-month");
        }
        if cell.is_weekend {
            lbl.add_css_class("weekend");
        } else {
            lbl.remove_css_class("weekend");
        }
        if cell.is_today {
            lbl.add_css_class("today");
        } else {
            lbl.remove_css_class("today");
        }
    }
}

fn close_calendar_popup(inner: &Rc<RefCell<ClockInner>>) {
    let popup = inner.borrow_mut().calendar_popup.take();
    if let Some(p) = popup {
        if let Some(timer_id) = p.close_timer {
            timer_id.remove();
        }
        p.window.close();
    }
}

fn cancel_safe_zone_timer(inner: &Rc<RefCell<ClockInner>>) {
    let timer = {
        let mut st = inner.borrow_mut();
        st.calendar_popup
            .as_mut()
            .and_then(|p| p.close_timer.take())
    };
    if let Some(timer_id) = timer {
        timer_id.remove();
    }
}

fn schedule_safe_zone_close(inner: &Rc<RefCell<ClockInner>>) {
    let already_scheduled = {
        let st = inner.borrow();
        let Some(popup) = st.calendar_popup.as_ref() else {
            return;
        };
        popup.close_timer.is_some()
    };
    if already_scheduled {
        return;
    }

    let weak = Rc::downgrade(inner);
    let source_id = glib::timeout_add_local_once(SAFE_ZONE_LEAVE_DELAY, move || {
        if let Some(strong) = weak.upgrade() {
            {
                let mut st = strong.borrow_mut();
                if let Some(p) = st.calendar_popup.as_mut() {
                    p.close_timer = None;
                }
            }
            close_calendar_popup(&strong);
        }
    });

    let mut st = inner.borrow_mut();
    if let Some(p) = st.calendar_popup.as_mut() {
        p.close_timer = Some(source_id);
    } else {
        drop(st);
        source_id.remove();
    }
}

fn toggle_calendar_popup(
    inner: &Rc<RefCell<ClockInner>>,
    target_monitor: &gdk4::Monitor,
    position: BarPosition,
    bar_offset: i32,
) {
    let is_open = inner.borrow().calendar_popup.is_some();
    if is_open {
        close_calendar_popup(inner);
        return;
    }

    let app = {
        let mut st = inner.borrow_mut();
        st.month_offset = 0;
        st.app.clone()
    };

    let window = ApplicationWindow::builder()
        .application(&app)
        .css_classes(["calendar-backdrop"])
        .build();

    window.init_layer_shell();
    window.set_namespace(Some("inerium-bar-calendar"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    window.set_exclusive_zone(-1);
    window.set_anchor(Edge::Top, true);
    window.set_anchor(Edge::Bottom, true);
    window.set_anchor(Edge::Left, true);
    window.set_anchor(Edge::Right, true);
    window.set_monitor(Some(target_monitor));

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();

    let card = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .css_classes(["calendar-popup"])
        .halign(Align::Center)
        .build();
    card.set_vexpand(true);
    match position {
        BarPosition::Top => {
            card.set_halign(Align::Center);
            card.set_valign(Align::Start);
            card.set_margin_top(bar_offset);
            card.set_margin_bottom(0);
            card.set_margin_start(0);
            card.set_margin_end(0);
        }
        BarPosition::Bottom => {
            card.set_halign(Align::Center);
            card.set_valign(Align::End);
            card.set_margin_top(0);
            card.set_margin_bottom(bar_offset);
            card.set_margin_start(0);
            card.set_margin_end(0);
        }
        BarPosition::Left => {
            card.set_halign(Align::Start);
            card.set_valign(Align::Center);
            card.set_margin_start(bar_offset);
            card.set_margin_end(0);
            card.set_margin_top(0);
            card.set_margin_bottom(0);
        }
        BarPosition::Right => {
            card.set_halign(Align::End);
            card.set_valign(Align::Center);
            card.set_margin_start(0);
            card.set_margin_end(bar_offset);
            card.set_margin_top(0);
            card.set_margin_bottom(0);
        }
    }

    // Full current date header button (click resets month_offset = 0)
    let date_btn = Button::builder()
        .css_classes(["cal-date-btn"])
        .focusable(false)
        .build();
    let weak_date = Rc::downgrade(inner);
    date_btn.connect_clicked(move |_| {
        if let Some(strong) = weak_date.upgrade() {
            strong.borrow_mut().month_offset = 0;
            refresh_calendar_popup(&strong);
        }
    });
    card.append(&date_btn);

    // Month navigation row
    let nav_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let prev_btn = Button::builder()
        .label("‹")
        .css_classes(["cal-nav-btn"])
        .focusable(false)
        .build();
    let weak_prev = Rc::downgrade(inner);
    prev_btn.connect_clicked(move |_| {
        if let Some(strong) = weak_prev.upgrade() {
            strong.borrow_mut().month_offset -= 1;
            refresh_calendar_popup(&strong);
        }
    });

    let month_label = Label::builder()
        .css_classes(["cal-month-title"])
        .hexpand(true)
        .halign(Align::Center)
        .build();

    let next_btn = Button::builder()
        .label("›")
        .css_classes(["cal-nav-btn"])
        .focusable(false)
        .build();
    let weak_next = Rc::downgrade(inner);
    next_btn.connect_clicked(move |_| {
        if let Some(strong) = weak_next.upgrade() {
            strong.borrow_mut().month_offset += 1;
            refresh_calendar_popup(&strong);
        }
    });

    nav_row.append(&prev_btn);
    nav_row.append(&month_label);
    nav_row.append(&next_btn);
    card.append(&nav_row);

    // 7-column calendar grid: row 0 = weekdays, rows 1..=6 = 42 day cells
    let grid_widget = Grid::builder()
        .column_homogeneous(true)
        .row_spacing(4)
        .column_spacing(4)
        .build();

    let mut weekday_labels = Vec::with_capacity(7);
    for col in 0..7i32 {
        let lbl = Label::builder()
            .css_classes(["cal-weekday"])
            .halign(Align::Center)
            .build();
        if col >= 5 {
            lbl.add_css_class("weekend");
        }
        grid_widget.attach(&lbl, col, 0, 1, 1);
        weekday_labels.push(lbl);
    }

    let mut day_cells = Vec::with_capacity(42);
    for row in 0..6i32 {
        for col in 0..7i32 {
            let lbl = Label::builder()
                .css_classes(["cal-day"])
                .halign(Align::Center)
                .valign(Align::Center)
                .build();
            grid_widget.attach(&lbl, col, row + 1, 1, 1);
            day_cells.push(lbl);
        }
    }
    card.append(&grid_widget);

    let hint_label = Label::builder()
        .css_classes(["cal-hint"])
        .halign(Align::Center)
        .build();
    card.append(&hint_label);

    root.append(&card);
    window.set_child(Some(&root));

    // Scroll wheel and touchpad on calendar window shift months
    let scroll = EventControllerScroll::builder()
        .flags(EventControllerScrollFlags::VERTICAL)
        .propagation_phase(PropagationPhase::Capture)
        .build();
    let scroll_acc = Rc::new(Cell::new(0.0_f64));
    let scroll_acc_move = Rc::clone(&scroll_acc);
    let weak_scroll = Rc::downgrade(inner);
    scroll.connect_scroll(move |ctrl, _, dy| {
        let mut acc = scroll_acc_move.get();
        let steps = accumulate_scroll_steps(
            &mut acc,
            dy,
            ctrl.unit() == gdk4::ScrollUnit::Surface,
        );
        scroll_acc_move.set(acc);
        if steps != 0
            && let Some(strong) = weak_scroll.upgrade()
        {
            strong.borrow_mut().month_offset -= steps;
            refresh_calendar_popup(&strong);
        }
        glib::Propagation::Stop
    });
    let scroll_acc_end = Rc::clone(&scroll_acc);
    scroll.connect_scroll_end(move |_| {
        scroll_acc_end.set(0.0);
    });
    window.add_controller(scroll);

    // SafeZone auto-close on pointer leave
    let opened_at = Instant::now();
    let motion = EventControllerMotion::new();

    let card_enter = card.downgrade();
    let root_enter = root.downgrade();
    let weak_enter = Rc::downgrade(inner);
    motion.connect_enter(move |_, x, y| {
        let Some(strong) = weak_enter.upgrade() else {
            return;
        };
        if let (Some(c), Some(r)) = (card_enter.upgrade(), root_enter.upgrade())
            && let Some(rect) = c.compute_bounds(&r)
        {
            if is_point_in_safe_zone(
                x,
                y,
                f64::from(rect.x()),
                f64::from(rect.y()),
                f64::from(rect.width()),
                f64::from(rect.height()),
                SAFE_ZONE_PAD,
                f64::from(r.width()),
                f64::from(r.height()),
                position,
            ) {
                cancel_safe_zone_timer(&strong);
            } else if opened_at.elapsed() >= SAFE_ZONE_OPEN_GRACE {
                schedule_safe_zone_close(&strong);
            }
        }
    });

    let card_motion = card.downgrade();
    let root_motion = root.downgrade();
    let weak_motion = Rc::downgrade(inner);
    motion.connect_motion(move |_, x, y| {
        let Some(strong) = weak_motion.upgrade() else {
            return;
        };
        if let (Some(c), Some(r)) = (card_motion.upgrade(), root_motion.upgrade())
            && let Some(rect) = c.compute_bounds(&r)
        {
            if is_point_in_safe_zone(
                x,
                y,
                f64::from(rect.x()),
                f64::from(rect.y()),
                f64::from(rect.width()),
                f64::from(rect.height()),
                SAFE_ZONE_PAD,
                f64::from(r.width()),
                f64::from(r.height()),
                position,
            ) {
                cancel_safe_zone_timer(&strong);
            } else if opened_at.elapsed() >= SAFE_ZONE_OPEN_GRACE {
                schedule_safe_zone_close(&strong);
            }
        }
    });

    let weak_leave = Rc::downgrade(inner);
    motion.connect_leave(move |_| {
        if opened_at.elapsed() >= SAFE_ZONE_OPEN_GRACE
            && let Some(strong) = weak_leave.upgrade()
        {
            schedule_safe_zone_close(&strong);
        }
    });
    root.add_controller(motion);

    // Keyboard navigation (Esc / Left / Right / Home)
    let key_ctrl = EventControllerKey::builder()
        .propagation_phase(PropagationPhase::Capture)
        .build();
    let weak_key = Rc::downgrade(inner);
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        let Some(strong) = weak_key.upgrade() else {
            return glib::Propagation::Proceed;
        };
        match key {
            Key::Escape => {
                close_calendar_popup(&strong);
                glib::Propagation::Stop
            }
            Key::Left => {
                strong.borrow_mut().month_offset -= 1;
                refresh_calendar_popup(&strong);
                glib::Propagation::Stop
            }
            Key::Right => {
                strong.borrow_mut().month_offset += 1;
                refresh_calendar_popup(&strong);
                glib::Propagation::Stop
            }
            Key::Home => {
                strong.borrow_mut().month_offset = 0;
                refresh_calendar_popup(&strong);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    window.add_controller(key_ctrl);

    // Click outside card closes popup
    let card_weak = card.downgrade();
    let weak_click = Rc::downgrade(inner);
    let backdrop_click = GestureClick::builder().button(0).build();
    backdrop_click.connect_released(move |gesture, _, x, y| {
        if let Some(target) = gesture.widget()
            && let Some(c) = card_weak.upgrade()
            && let Some(rect) = c.compute_bounds(&target)
        {
            let rx = f64::from(rect.x());
            let ry = f64::from(rect.y());
            let rw = f64::from(rect.width());
            let rh = f64::from(rect.height());
            if x >= rx && x <= rx + rw && y >= ry && y <= ry + rh {
                return;
            }
        }
        if let Some(strong) = weak_click.upgrade() {
            close_calendar_popup(&strong);
        }
    });
    root.add_controller(backdrop_click);

    // Close on focus loss after window becomes active
    let was_active = Rc::new(Cell::new(false));
    let weak_active = Rc::downgrade(inner);
    window.connect_is_active_notify(move |win| {
        if win.is_active() {
            was_active.set(true);
        } else if was_active.get()
            && let Some(strong) = weak_active.upgrade()
        {
            close_calendar_popup(&strong);
        }
    });

    // Clear slot if window is destroyed externally
    let weak_destroy = Rc::downgrade(inner);
    window.connect_destroy(move |win| {
        let timer = if let Some(strong) = weak_destroy.upgrade()
            && let Ok(mut st) = strong.try_borrow_mut()
            && st.calendar_popup.as_ref().is_some_and(|p| p.window == *win)
        {
            st.calendar_popup.take().and_then(|p| p.close_timer)
        } else {
            None
        };
        if let Some(timer_id) = timer {
            timer_id.remove();
        }
    });

    {
        let mut st = inner.borrow_mut();
        st.calendar_popup = Some(CalendarPopupSlot {
            window: window.clone(),
            date_btn,
            month_label,
            weekday_labels,
            day_cells,
            hint_label,
            close_timer: None,
        });
    }

    refresh_calendar_popup(inner);
    window.present();
}

fn start_locale_watcher(inner: &Rc<RefCell<ClockInner>>) -> Option<gio::FileMonitor> {
    let home = std::env::var_os("HOME")?;
    let config_dir = PathBuf::from(home).join(".config");
    let gdir = gio::File::for_path(&config_dir);
    let monitor = gdir
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        .ok()?;

    let weak = Rc::downgrade(inner);
    monitor.connect_changed(move |_, file, other_file, event| {
        let is_target = file
            .basename()
            .is_some_and(|b| b == Path::new("locale.conf"))
            || other_file
                .as_ref()
                .and_then(|f| f.basename())
                .is_some_and(|b| b == Path::new("locale.conf"));

        if !is_target
            || !matches!(
                event,
                gio::FileMonitorEvent::ChangesDoneHint
                    | gio::FileMonitorEvent::Created
                    | gio::FileMonitorEvent::MovedIn
                    | gio::FileMonitorEvent::Renamed
                    | gio::FileMonitorEvent::Changed
            )
        {
            return;
        }

        let old_lang = Lang::get();
        let new_lang = Lang::reinit();
        if old_lang != new_lang
            && let Some(strong) = weak.upgrade()
        {
            refresh_all(&strong);
        }
    });

    Some(monitor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulate_scroll_steps_discrete_and_surface() {
        let mut acc = 0.0;
        assert_eq!(accumulate_scroll_steps(&mut acc, 1.0, false), 1);
        assert_eq!(acc, 0.0);
        assert_eq!(accumulate_scroll_steps(&mut acc, -1.0, false), -1);
        assert_eq!(acc, 0.0);

        // Surface pixel deltas: 40.0 px per step
        assert_eq!(accumulate_scroll_steps(&mut acc, 20.0, true), 0);
        assert_eq!(accumulate_scroll_steps(&mut acc, 20.0, true), 1);
        assert_eq!(acc, 0.0);

        assert_eq!(accumulate_scroll_steps(&mut acc, -50.0, true), -1);
        assert!((acc - (-0.25)).abs() < 1e-9);
    }

    #[test]
    fn format_clock_text_vertical_variants() {
        let dt = model::LocalDateTime {
            year: 2026,
            month: 12,
            day: 14,
            weekday: 0,
            hour: 9,
            minute: 5,
            second: 7,
        };
        assert_eq!(format_clock_text(&dt, false, false, Lang::En, false), "09:05");
        assert_eq!(format_clock_text(&dt, false, false, Lang::En, true), "09\n05");
        assert_eq!(
            format_clock_text(&dt, false, true, Lang::Ru, true),
            "09\n05\n07"
        );
        assert_eq!(
            format_clock_text(&dt, true, false, Lang::Ru, true),
            "09\n05\n14.12"
        );
        assert_eq!(
            format_clock_text(&dt, true, true, Lang::En, true),
            "09\n05\n07\n14.12"
        );
    }

    #[test]
    fn is_point_in_safe_zone_checks_card_pad_and_bar_clock_area() {
        // Top bar: card at (100, 40) size 200x220, pad 65, root 1920x1080 -> x in [35, 365], y in [0, 325]
        assert!(is_point_in_safe_zone(150.0, 100.0, 100.0, 40.0, 200.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Top));
        // Clock area above card (y = 0..40)
        assert!(is_point_in_safe_zone(200.0, 10.0, 100.0, 40.0, 200.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Top));
        // Left/right pad
        assert!(is_point_in_safe_zone(35.0, 40.0, 100.0, 40.0, 200.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Top));
        assert!(!is_point_in_safe_zone(34.9, 40.0, 100.0, 40.0, 200.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Top));
        // Bottom pad
        assert!(is_point_in_safe_zone(200.0, 325.0, 100.0, 40.0, 200.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Top));
        assert!(!is_point_in_safe_zone(200.0, 325.1, 100.0, 40.0, 200.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Top));

        // Bottom bar: card at (100, 820) size 200x220, pad 65, root 1920x1080 -> x in [35, 365], y in [755, 1080]
        assert!(is_point_in_safe_zone(150.0, 900.0, 100.0, 820.0, 200.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Bottom));
        // Clock area below card (y = 1040..1080)
        assert!(is_point_in_safe_zone(200.0, 1070.0, 100.0, 820.0, 200.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Bottom));
        // Top pad boundary
        assert!(is_point_in_safe_zone(200.0, 755.0, 100.0, 820.0, 200.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Bottom));
        assert!(!is_point_in_safe_zone(200.0, 754.9, 100.0, 820.0, 200.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Bottom));
        // Below root_h
        assert!(!is_point_in_safe_zone(200.0, 1080.1, 100.0, 820.0, 200.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Bottom));

        // Left bar: card at (46, 400) size 240x220, pad 65, root 1920x1080 -> x in [0, 351], y in [335, 685]
        assert!(is_point_in_safe_zone(100.0, 500.0, 46.0, 400.0, 240.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Left));
        // Clock area to the left of card (x = 0..46)
        assert!(is_point_in_safe_zone(12.0, 500.0, 46.0, 400.0, 240.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Left));
        // Top/bottom pad
        assert!(is_point_in_safe_zone(100.0, 335.0, 46.0, 400.0, 240.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Left));
        assert!(!is_point_in_safe_zone(100.0, 334.9, 46.0, 400.0, 240.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Left));
        // Right pad
        assert!(is_point_in_safe_zone(351.0, 500.0, 46.0, 400.0, 240.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Left));
        assert!(!is_point_in_safe_zone(351.1, 500.0, 46.0, 400.0, 240.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Left));

        // Right bar: card at (1634, 400) size 240x220, pad 65, root 1920x1080 -> x in [1569, 1920], y in [335, 685]
        assert!(is_point_in_safe_zone(1700.0, 500.0, 1634.0, 400.0, 240.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Right));
        // Clock area to the right of card (x = 1874..1920)
        assert!(is_point_in_safe_zone(1905.0, 500.0, 1634.0, 400.0, 240.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Right));
        // Left pad
        assert!(is_point_in_safe_zone(1569.0, 500.0, 1634.0, 400.0, 240.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Right));
        assert!(!is_point_in_safe_zone(1568.9, 500.0, 1634.0, 400.0, 240.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Right));
        // Beyond root_w
        assert!(!is_point_in_safe_zone(1920.1, 500.0, 1634.0, 400.0, 240.0, 220.0, 65.0, 1920.0, 1080.0, BarPosition::Right));
    }

    #[test]
    fn format_clock_with_config_applies_template_and_preserves_default() {
        let dt = model::LocalDateTime {
            year: 2026,
            month: 12,
            day: 17,
            weekday: 3,
            hour: 18,
            minute: 30,
            second: 45,
        };
        assert_eq!(
            format_clock_with_config(&dt, false, false, Lang::En, false, None),
            "18:30"
        );
        let cfg = BuiltinModuleConfig {
            format: Some("{icon} {time} ({date})".to_string()),
            ..Default::default()
        };
        assert_eq!(
            format_clock_with_config(&dt, false, true, Lang::En, false, Some(&cfg)),
            "󰥔 18:30:45 (17.12.2026)"
        );
    }
}
