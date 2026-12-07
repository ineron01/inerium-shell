pub mod model;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gdk4::Key;
use gio::prelude::*;
use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, EventControllerKey,
    EventControllerScroll, EventControllerScrollFlags, GestureClick, Grid, Label, Orientation,
    PropagationPhase,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use inerium_i18n::Lang;

use crate::monitors::{BAR_HEIGHT, BAR_MARGIN_TOP};

struct ClockWidgetSlot {
    container: glib::WeakRef<GtkBox>,
    label: glib::WeakRef<Label>,
}

struct CalendarPopupSlot {
    window: ApplicationWindow,
    date_btn: Button,
    month_label: Label,
    weekday_labels: Vec<Label>,
    day_cells: Vec<Label>,
    hint_label: Label,
}

struct ClockInner {
    app: Application,
    detailed: bool,
    show_seconds: bool,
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

    /// Attaches a clock island widget to `center_box` bound to `monitor`.
    pub fn attach(&self, monitor: &gdk4::Monitor, center_box: &GtkBox) {
        let lang = Lang::get();
        let (dt, _, _) = model::local_now();

        let (detailed, show_seconds) = {
            let st = self.inner.borrow();
            (st.detailed, st.show_seconds)
        };

        let container = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .css_classes(["bar-island", "clock-btn"])
            .focusable(false)
            .build();
        container.set_tooltip_text(Some(clock_tooltip(lang)));

        let label_text = model::format_clock_label(&dt, detailed, show_seconds, lang);
        let label = Label::builder()
            .label(&label_text)
            .focusable(false)
            .build();
        container.append(&label);

        let click = GestureClick::builder().button(0).build();
        let weak_inner = Rc::downgrade(&self.inner);
        let target_monitor = monitor.clone();
        click.connect_released(move |gesture, _, _, _| {
            let Some(strong) = weak_inner.upgrade() else {
                return;
            };
            match gesture.current_button() {
                1 => toggle_calendar_popup(&strong, &target_monitor),
                2 => {
                    {
                        let mut st = strong.borrow_mut();
                        st.show_seconds = !st.show_seconds;
                    }
                    refresh_clock_widgets(&strong);
                    schedule_next_tick(&strong);
                }
                3 => {
                    {
                        let mut st = strong.borrow_mut();
                        st.detailed = !st.detailed;
                    }
                    refresh_clock_widgets(&strong);
                }
                _ => {}
            }
        });
        container.add_controller(click);

        center_box.append(&container);

        let mut st = self.inner.borrow_mut();
        st.widgets.retain(|w| w.label.upgrade().is_some());
        st.widgets.push(ClockWidgetSlot {
            container: container.downgrade(),
            label: label.downgrade(),
        });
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

    let mut st = inner.borrow_mut();
    let text = model::format_clock_label(&dt, st.detailed, st.show_seconds, lang);

    st.widgets.retain(|slot| {
        let Some(lbl) = slot.label.upgrade() else {
            return false;
        };
        lbl.set_label(&text);
        if let Some(cont) = slot.container.upgrade() {
            cont.set_tooltip_text(Some(tooltip));
        }
        true
    });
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
        p.window.close();
    }
}

fn toggle_calendar_popup(inner: &Rc<RefCell<ClockInner>>, target_monitor: &gdk4::Monitor) {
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
        .valign(Align::Start)
        .margin_top(BAR_HEIGHT + BAR_MARGIN_TOP + 6)
        .build();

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

    // Scroll wheel on calendar card shifts months
    let scroll = EventControllerScroll::new(
        EventControllerScrollFlags::VERTICAL | EventControllerScrollFlags::DISCRETE,
    );
    let weak_scroll = Rc::downgrade(inner);
    scroll.connect_scroll(move |_, _, dy| {
        if let Some(strong) = weak_scroll.upgrade() {
            if dy > 0.0 {
                strong.borrow_mut().month_offset += 1;
                refresh_calendar_popup(&strong);
            } else if dy < 0.0 {
                strong.borrow_mut().month_offset -= 1;
                refresh_calendar_popup(&strong);
            }
        }
        glib::Propagation::Stop
    });
    card.add_controller(scroll);

    root.append(&card);
    window.set_child(Some(&root));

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
        if let Some(strong) = weak_destroy.upgrade()
            && let Ok(mut st) = strong.try_borrow_mut()
            && st.calendar_popup.as_ref().is_some_and(|p| p.window == *win)
        {
            st.calendar_popup = None;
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
