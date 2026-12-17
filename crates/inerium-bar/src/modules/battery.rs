use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, GestureClick, Label};
use inerium_hw::battery::{BatteryBackend, discover_ac_supplies, discover_power_supplies};
use inerium_hw::sysfs::{read_sysfs_i64, read_sysfs_i64_opt, read_sysfs_str};
use inerium_i18n::Lang;
use inerium_tools::bar::{BuiltinModuleConfig, FormatIcons, render_module_template};

use crate::ipc;
use crate::monitors::BarWindowContext;

const POLL_INTERVAL: Duration = Duration::from_millis(2000);
const RESCAN_INTERVAL: Duration = Duration::from_secs(30);

const BATTERY_ICONS: [&str; 10] = ["󰁺", "󰁻", "󰁼", "󰁽", "󰁾", "󰁿", "󰂀", "󰂁", "󰂂", "󰁹"];
const ICON_CHARGING: &str = "󰂄";
const ICON_PLUGGED: &str = "󰚥";

/// Snapshot of battery and AC adapter state.
#[derive(Debug, Clone, PartialEq)]
pub struct BatteryState {
    pub present: bool,
    pub capacity: u8,
    pub status: String,
    pub ac_online: bool,
    pub power_w: f64,
    pub health_pct: f64,
    pub threshold: u8,
    pub total_now: i64,
    pub total_full: i64,
    pub smoothed_rate: f64,
    pub icon: &'static str,
}

impl Default for BatteryState {
    fn default() -> Self {
        Self {
            present: false,
            capacity: 0,
            status: String::new(),
            ac_online: true,
            power_w: 0.0,
            health_pct: 100.0,
            threshold: 100,
            total_now: 0,
            total_full: 0,
            smoothed_rate: 0.0,
            icon: ICON_PLUGGED,
        }
    }
}

impl BatteryState {
    fn visible_key(&self) -> (bool, u8, String, bool, u8, &'static str, i64, i64, String) {
        let time_en = compute_time_str(
            &self.status,
            self.ac_online,
            self.total_now,
            self.total_full,
            self.smoothed_rate,
            self.threshold,
            Lang::En,
        );
        (
            self.present,
            self.capacity,
            self.status.clone(),
            self.ac_online,
            self.threshold,
            self.icon,
            (self.power_w * 10.0).round() as i64,
            (self.health_pct * 10.0).round() as i64,
            time_en,
        )
    }
}

/// Exponential moving average filter for battery charge/discharge rate and power.
#[derive(Debug, Clone, Default)]
pub struct EmaFilter {
    rate: Option<f64>,
    power: Option<f64>,
    last_status: String,
    last_ac: bool,
}

impl EmaFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, raw_rate: f64, raw_power: f64, status: &str, ac: bool) -> (f64, f64) {
        if self.last_status != status || self.last_ac != ac {
            self.rate = None;
            self.power = None;
            self.last_status = status.to_string();
            self.last_ac = ac;
        }

        const ALPHA: f64 = 0.12;

        let smoothed_rate = match self.rate {
            Some(prev) if raw_rate > 0.0 => ALPHA * raw_rate + (1.0 - ALPHA) * prev,
            _ => raw_rate,
        };

        let smoothed_power = match self.power {
            Some(prev) if raw_power > 0.0 => ALPHA * raw_power + (1.0 - ALPHA) * prev,
            _ => raw_power,
        };

        self.rate = Some(smoothed_rate);
        self.power = Some(smoothed_power);

        (smoothed_rate, smoothed_power)
    }
}

/// Selects the Nerd Font battery glyph for `capacity`, `status`, and `ac_online`.
pub fn battery_icon(capacity: u8, status: &str, ac_online: bool) -> &'static str {
    if ac_online {
        if status == "Charging" {
            ICON_CHARGING
        } else {
            ICON_PLUGGED
        }
    } else {
        let idx = ((capacity / 10).min(9)) as usize;
        BATTERY_ICONS.get(idx).copied().unwrap_or(ICON_PLUGGED)
    }
}

/// Computes localized remaining / charging time string.
pub fn compute_time_str(
    status: &str,
    ac_online: bool,
    total_now: i64,
    total_full: i64,
    rate: f64,
    threshold: u8,
    lang: Lang,
) -> String {
    if rate <= 0.0 {
        return String::new();
    }

    let (unit_h, unit_m, until) = match lang {
        Lang::En => ("h", "m", "until"),
        Lang::Ru => ("ч", "м", "до"),
    };

    if status == "Discharging" || (!ac_online && total_now > 0) {
        let hrs = total_now as f64 / rate;
        let h = hrs as i64;
        let m = ((hrs - h as f64) * 60.0) as i64;
        format!("{h}{unit_h} {m:02}{unit_m}")
    } else if status == "Charging" {
        let target = if threshold < 100 {
            ((total_full as f64) * (threshold as f64 / 100.0)).round() as i64
        } else {
            total_full
        };
        if target > total_now {
            let rem = target - total_now;
            let hrs = rem as f64 / rate;
            let h = hrs as i64;
            let m = ((hrs - h as f64) * 60.0) as i64;
            format!("{h}{unit_h} {m:02}{unit_m} {until} {threshold}%")
        } else {
            String::new()
        }
    } else {
        String::new()
    }
}

/// Formats the bar button label for `state` in horizontal or vertical mode.
pub fn format_battery_label_oriented(
    state: &BatteryState,
    detailed: bool,
    lang: Lang,
    vertical: bool,
) -> String {
    if !state.present {
        return String::new();
    }
    if !vertical {
        if detailed {
            let time_str = compute_time_str(
                &state.status,
                state.ac_online,
                state.total_now,
                state.total_full,
                state.smoothed_rate,
                state.threshold,
                lang,
            );
            if !time_str.is_empty() {
                return format!("{} {}% · {time_str}", state.icon, state.capacity);
            }
        }
        return format!("{} {}%", state.icon, state.capacity);
    }

    if detailed && state.smoothed_rate > 0.0 {
        let hours = if state.status == "Charging" {
            let target = state.total_full * i64::from(state.threshold) / 100;
            let rem = target.saturating_sub(state.total_now);
            rem as f64 / state.smoothed_rate
        } else if state.status == "Discharging" {
            state.total_now as f64 / state.smoothed_rate
        } else {
            0.0
        };
        let total_mins = (hours * 60.0).round() as u64;
        if total_mins > 0 {
            let h = total_mins / 60;
            let m = total_mins % 60;
            return format!("{}\n{}%\n{h}:{m:02}", state.icon, state.capacity);
        }
    }
    format!("{}\n{}%", state.icon, state.capacity)
}

/// Formats the bar button label for `state`.
#[allow(dead_code)]
pub fn format_battery_label(state: &BatteryState, detailed: bool, lang: Lang) -> String {
    format_battery_label_oriented(state, detailed, lang, false)
}

/// Formats the plain-text localized tooltip for `state`.
pub fn format_battery_tooltip(state: &BatteryState, lang: Lang) -> String {
    if !state.present {
        return match lang {
            Lang::En => "No battery detected (AC power)".to_string(),
            Lang::Ru => "Батарея не обнаружена (питание от сети)".to_string(),
        };
    }

    let status_str = match (state.status.as_str(), lang) {
        ("Charging", Lang::En) => "Charging",
        ("Charging", Lang::Ru) => "Заряжается",
        ("Discharging", Lang::En) => "Discharging",
        ("Discharging", Lang::Ru) => "Разряжается",
        ("Full", Lang::En) => "Full",
        ("Full", Lang::Ru) => "Полный заряд",
        ("Not charging", Lang::En) => "Not charging (limit)",
        ("Not charging", Lang::Ru) => "Не заряжается (лимит)",
        (other, _) => other,
    };

    let ac_str = match (state.ac_online, lang) {
        (true, Lang::En) => "Connected",
        (true, Lang::Ru) => "Подключен",
        (false, Lang::En) => "Disconnected",
        (false, Lang::Ru) => "Отключен",
    };

    let mut lines = Vec::new();
    match lang {
        Lang::En => lines.push(format!("Battery: {}%", state.capacity)),
        Lang::Ru => lines.push(format!("Батарея: {}%", state.capacity)),
    }

    match lang {
        Lang::En => {
            lines.push(format!("Status: {status_str}"));
            lines.push(format!("Power supply: {ac_str}"));
        }
        Lang::Ru => {
            lines.push(format!("Статус: {status_str}"));
            lines.push(format!("Блок питания: {ac_str}"));
        }
    }

    if state.threshold < 100 {
        match lang {
            Lang::En => lines.push(format!("Charge limit: {}%", state.threshold)),
            Lang::Ru => lines.push(format!("Лимит заряда: {}%", state.threshold)),
        }
    }

    let time_str = compute_time_str(
        &state.status,
        state.ac_online,
        state.total_now,
        state.total_full,
        state.smoothed_rate,
        state.threshold,
        lang,
    );
    if !time_str.is_empty() {
        let label = match (state.status.as_str(), state.threshold < 100, lang) {
            ("Charging", true, Lang::En) => "Until limit:",
            ("Charging", true, Lang::Ru) => "До лимита:",
            ("Charging", false, Lang::En) => "Until full:",
            ("Charging", false, Lang::Ru) => "До полной:",
            (_, _, Lang::En) => "Remaining:",
            (_, _, Lang::Ru) => "Осталось:",
        };
        lines.push(format!("{label} {time_str}"));
    }

    if state.power_w > 0.05 {
        match lang {
            Lang::En => lines.push(format!("Power: {:.1} W", state.power_w)),
            Lang::Ru => lines.push(format!("Мощность: {:.1} Вт", state.power_w)),
        }
    }

    match lang {
        Lang::En => {
            lines.push(format!("Battery health: {:.1}%", state.health_pct));
            lines.push(String::new());
            lines.push("LMB: Toggle time / percentage".to_string());
        }
        Lang::Ru => {
            lines.push(format!("Здоровье АКБ: {:.1}%", state.health_pct));
            lines.push(String::new());
            lines.push("ЛКМ: Переключить время / процент".to_string());
        }
    }

    lines.join("\n")
}

fn read_battery_threshold(bat_dir: &Path, backend: &BatteryBackend) -> u8 {
    if backend.has_threshold() {
        backend.get_threshold().clamp(1, 100) as u8
    } else {
        read_sysfs_i64_opt(&bat_dir.join("charge_control_end_threshold"))
            .or_else(|| read_sysfs_i64_opt(&bat_dir.join("charge_stop_threshold")))
            .filter(|&v| (1..=100).contains(&v))
            .unwrap_or(100) as u8
    }
}

fn query_battery_from_paths(
    bats: &[PathBuf],
    acs: &[PathBuf],
    initial_ac_online: bool,
    backend: &BatteryBackend,
    ema: &mut EmaFilter,
) -> Option<BatteryState> {
    if bats.is_empty() {
        return Some(BatteryState::default());
    }

    let mut ac_online = if acs.is_empty() {
        initial_ac_online
    } else {
        acs.iter().any(|ac| read_sysfs_i64(&ac.join("online")) == 1)
    };

    let mut total_now = 0i64;
    let mut total_full = 0i64;
    let mut total_design = 0i64;
    let mut total_power_w = 0.0f64;
    let mut total_rate = 0i64;
    let mut min_threshold = 100u8;
    let mut has_charging = false;
    let mut has_discharging = false;
    let mut is_full = true;
    let mut cap_sum = 0i64;

    for bat_dir in bats {
        if !bat_dir.exists() {
            return None;
        }
        let cap = read_sysfs_i64(&bat_dir.join("capacity")).clamp(0, 100);
        cap_sum += cap;
        let st = read_sysfs_str(&bat_dir.join("status"));
        if st == "Charging" {
            has_charging = true;
            is_full = false;
        } else if st == "Discharging" {
            has_discharging = true;
            is_full = false;
        } else if st != "Full" && !st.is_empty() {
            is_full = false;
        }

        let (now, full, design, pw, rate) = if bat_dir.join("charge_now").exists() {
            let now = read_sysfs_i64(&bat_dir.join("charge_now"));
            let full = read_sysfs_i64(&bat_dir.join("charge_full"));
            let design = read_sysfs_i64(&bat_dir.join("charge_full_design")).max(1);
            let curr = read_sysfs_i64(&bat_dir.join("current_now")).abs();
            let volt = read_sysfs_i64(&bat_dir.join("voltage_now")).abs();
            let pw = (volt as f64 * curr as f64) / 1e12;
            (now, full, design, pw, curr)
        } else {
            let now = read_sysfs_i64(&bat_dir.join("energy_now"));
            let full = read_sysfs_i64(&bat_dir.join("energy_full"));
            let design = read_sysfs_i64(&bat_dir.join("energy_full_design")).max(1);
            let pnow = read_sysfs_i64(&bat_dir.join("power_now")).abs();
            let pw = pnow as f64 / 1e6;
            (now, full, design, pw, pnow)
        };

        total_now += now;
        total_full += full;
        total_design += design;
        total_power_w += pw;
        total_rate += rate;

        let th = read_battery_threshold(bat_dir, backend);
        if th < min_threshold {
            min_threshold = th;
        }
    }

    if has_charging {
        ac_online = true;
    }

    let overall_status = if has_charging {
        "Charging".to_string()
    } else if has_discharging {
        "Discharging".to_string()
    } else if is_full {
        "Full".to_string()
    } else if ac_online {
        "Not charging".to_string()
    } else {
        "Discharging".to_string()
    };

    let capacity = if total_full > 0 {
        ((total_now as f64 / total_full as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8
    } else {
        (cap_sum / bats.len() as i64).clamp(0, 100) as u8
    };

    let health_pct = if total_full > 0 && total_design > 0 {
        ((total_full as f64 / total_design as f64) * 100.0).clamp(0.0, 100.0)
    } else {
        100.0
    };

    let (smoothed_rate, smoothed_power) = ema.update(
        total_rate as f64,
        total_power_w,
        &overall_status,
        ac_online,
    );
    let icon = battery_icon(capacity, &overall_status, ac_online);

    Some(BatteryState {
        present: true,
        capacity,
        status: overall_status,
        ac_online,
        power_w: smoothed_power,
        health_pct,
        threshold: min_threshold,
        total_now,
        total_full,
        smoothed_rate,
        icon,
    })
}

enum WorkerMsg {
    Refresh,
    Shutdown,
}

fn run_battery_worker(rx: mpsc::Receiver<WorkerMsg>, ui_tx: async_channel::Sender<BatteryState>) {
    let mut ema = EmaFilter::new();
    let (mut bats, mut ac_online_hint) = discover_power_supplies();
    let mut acs = discover_ac_supplies();
    let mut backend = BatteryBackend::probe();
    let mut last_scan = Instant::now();

    let initial = query_battery_from_paths(&bats, &acs, ac_online_hint, &backend, &mut ema)
        .unwrap_or_default();
    let mut last_key = Some(initial.visible_key());
    if ui_tx.send_blocking(initial).is_err() {
        return;
    }

    while matches!(
        rx.recv_timeout(POLL_INTERVAL),
        Ok(WorkerMsg::Refresh) | Err(mpsc::RecvTimeoutError::Timeout)
    ) {
        if last_scan.elapsed() >= RESCAN_INTERVAL {
            let (new_bats, new_ac) = discover_power_supplies();
            bats = new_bats;
            ac_online_hint = new_ac;
            acs = discover_ac_supplies();
            backend = BatteryBackend::probe();
            last_scan = Instant::now();
        }

        let state = match query_battery_from_paths(&bats, &acs, ac_online_hint, &backend, &mut ema)
        {
            Some(s) => s,
            None => {
                let (new_bats, new_ac) = discover_power_supplies();
                bats = new_bats;
                ac_online_hint = new_ac;
                acs = discover_ac_supplies();
                backend = BatteryBackend::probe();
                last_scan = Instant::now();
                query_battery_from_paths(&bats, &acs, ac_online_hint, &backend, &mut ema)
                    .unwrap_or_default()
            }
        };

        let key = state.visible_key();
        if last_key.as_ref() != Some(&key) {
            last_key = Some(key);
            if ui_tx.send_blocking(state).is_err() {
                break;
            }
        }
    }
}

/// Formats the battery label respecting `[modules.battery]` `format` and `format_icons`.
pub fn format_battery_with_config(
    state: &BatteryState,
    detailed: bool,
    lang: Lang,
    vertical: bool,
    cfg: Option<&BuiltinModuleConfig>,
) -> String {
    let default_text = format_battery_label_oriented(state, detailed, lang, vertical);
    if !state.present {
        return String::new();
    }
    let Some(cfg) = cfg else {
        return default_text;
    };
    if cfg.format.is_none() && cfg.format_icons.is_none() {
        return default_text;
    }

    let icon = cfg
        .format_icons
        .as_ref()
        .and_then(|fi| match fi {
            FormatIcons::Scale(_) => {
                if state.ac_online && state.status == "Charging" {
                    None
                } else {
                    fi.pick_by_percent(u32::from(state.capacity))
                }
            }
            FormatIcons::Map(_) => {
                if state.ac_online {
                    if state.status == "Charging" {
                        fi.pick_by_key("charging")
                    } else {
                        fi.pick_by_key("plugged")
                    }
                } else {
                    fi.pick_by_key("discharging")
                }
            }
        })
        .unwrap_or(state.icon);

    if let Some(tpl) = cfg
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pct_str = state.capacity.to_string();
        return render_module_template(
            tpl,
            &[
                ("icon", icon),
                ("percent", &pct_str),
                ("text", &default_text),
            ],
        );
    }

    if icon == state.icon {
        return default_text;
    }
    if vertical {
        format!("{icon}\n{}%", state.capacity)
    } else {
        format!("{icon} {}%", state.capacity)
    }
}

struct BatteryInner {
    state: BatteryState,
    detailed: bool,
    user_toggled: bool,
    mod_cfg: Option<BuiltinModuleConfig>,
    buttons: Vec<(glib::WeakRef<Button>, glib::WeakRef<Label>, bool)>,
    worker_tx: Option<mpsc::Sender<WorkerMsg>>,
    worker_handle: Option<JoinHandle<()>>,
}

/// Shared battery controller across all bar monitor windows.
pub struct BatteryController {
    inner: Rc<RefCell<BatteryInner>>,
}

impl Drop for BatteryController {
    fn drop(&mut self) {
        let (tx, handle) = {
            let mut st = self.inner.borrow_mut();
            st.buttons.clear();
            (st.worker_tx.take(), st.worker_handle.take())
        };

        if let Some(tx) = tx {
            let _ = tx.send(WorkerMsg::Shutdown);
        }
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }
}

impl BatteryController {
    /// Creates the shared battery controller and spawns its background polling thread.
    pub fn new() -> Rc<Self> {
        let (worker_tx, worker_rx) = mpsc::channel::<WorkerMsg>();
        let (ui_tx, ui_rx) = async_channel::unbounded::<BatteryState>();

        let worker_handle = std::thread::Builder::new()
            .name("inerium-bar-battery".to_string())
            .spawn(move || run_battery_worker(worker_rx, ui_tx))
            .ok();

        let inner = Rc::new(RefCell::new(BatteryInner {
            state: BatteryState::default(),
            detailed: false,
            user_toggled: false,
            mod_cfg: None,
            buttons: Vec::new(),
            worker_tx: Some(worker_tx),
            worker_handle,
        }));

        let weak_inner = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(state) = ui_rx.recv().await {
                if let Some(strong) = weak_inner.upgrade() {
                    apply_battery_state(&strong, state);
                } else {
                    break;
                }
            }
        });

        Rc::new(Self { inner })
    }

    /// Updates `[modules.battery]` configuration across live widgets.
    pub fn sync_config(&self, cfg: Option<BuiltinModuleConfig>) {
        let (state, detailed, buttons) = {
            let mut st = self.inner.borrow_mut();
            if !st.user_toggled {
                st.detailed = cfg.as_ref().and_then(|c| c.detailed).unwrap_or(false);
            }
            st.mod_cfg = cfg.clone();
            st.buttons
                .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
            let buttons: Vec<(Button, Label, bool)> = st
                .buttons
                .iter()
                .filter_map(|(b, l, v)| Some((b.upgrade()?, l.upgrade()?, *v)))
                .collect();
            (st.state.clone(), st.detailed, buttons)
        };
        let lang = Lang::get();
        for (btn, lbl, vertical) in buttons {
            update_battery_button(&btn, &lbl, &state, detailed, lang, vertical, cfg.as_ref());
        }
    }

    /// Attaches a battery button to `container` for a monitor bar window.
    pub fn attach(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let mod_cfg = ctx.config.modules.get("battery").cloned();
        self.inner.borrow_mut().mod_cfg = mod_cfg.clone();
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
                "battery-btn",
            ])
            .build();
        btn.set_child(Some(&lbl));

        let (state, detailed) = {
            let mut st = self.inner.borrow_mut();
            if !st.user_toggled
                && let Some(cfg_detailed) = mod_cfg.as_ref().and_then(|c| c.detailed)
            {
                st.detailed = cfg_detailed;
            }
            st.buttons
                .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
            st.buttons
                .push((btn.downgrade(), lbl.downgrade(), vertical));
            (st.state.clone(), st.detailed)
        };
        update_battery_button(
            &btn,
            &lbl,
            &state,
            detailed,
            Lang::get(),
            vertical,
            mod_cfg.as_ref(),
        );

        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        let weak_for_lmb = Rc::downgrade(&self.inner);
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
            } else if let Some(strong) = weak_for_lmb.upgrade() {
                toggle_detailed_all(&strong);
            }
        });

        if let Some(rmb_cmd) = mod_cfg.and_then(|c| c.on_click_right) {
            let rmb = GestureClick::builder().button(3).build();
            rmb.connect_released(move |gesture, _, _, _| {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                ipc::spawn_shell_action(&rmb_cmd);
            });
            btn.add_controller(rmb);
        }

        container.append(&btn);
    }

    /// Triggers an immediate background refresh of battery state.
    pub fn trigger_refresh(&self) {
        let tx = self.inner.borrow().worker_tx.clone();
        if let Some(tx) = tx {
            let _ = tx.send(WorkerMsg::Refresh);
        }
    }

    /// Updates localized labels and tooltips on all live battery buttons.
    pub fn refresh_locale(&self) {
        let (state, detailed, mod_cfg, buttons) = {
            let mut st = self.inner.borrow_mut();
            st.buttons
                .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
            let buttons: Vec<(Button, Label, bool)> = st
                .buttons
                .iter()
                .filter_map(|(b, l, v)| Some((b.upgrade()?, l.upgrade()?, *v)))
                .collect();
            (st.state.clone(), st.detailed, st.mod_cfg.clone(), buttons)
        };

        let lang = Lang::get();
        for (btn, lbl, vertical) in buttons {
            update_battery_button(&btn, &lbl, &state, detailed, lang, vertical, mod_cfg.as_ref());
        }
    }
}

fn apply_battery_state(inner: &Rc<RefCell<BatteryInner>>, state: BatteryState) {
    let (detailed, mod_cfg, buttons) = {
        let mut st = inner.borrow_mut();
        st.state = state.clone();
        st.buttons
            .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
        let buttons: Vec<(Button, Label, bool)> = st
            .buttons
            .iter()
            .filter_map(|(b, l, v)| Some((b.upgrade()?, l.upgrade()?, *v)))
            .collect();
        (st.detailed, st.mod_cfg.clone(), buttons)
    };

    let lang = Lang::get();
    for (btn, lbl, vertical) in buttons {
        update_battery_button(&btn, &lbl, &state, detailed, lang, vertical, mod_cfg.as_ref());
    }
}

fn toggle_detailed_all(inner: &Rc<RefCell<BatteryInner>>) {
    let (state, detailed, mod_cfg, buttons) = {
        let mut st = inner.borrow_mut();
        st.detailed = !st.detailed;
        st.user_toggled = true;
        st.buttons
            .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
        let buttons: Vec<(Button, Label, bool)> = st
            .buttons
            .iter()
            .filter_map(|(b, l, v)| Some((b.upgrade()?, l.upgrade()?, *v)))
            .collect();
        (st.state.clone(), st.detailed, st.mod_cfg.clone(), buttons)
    };

    let lang = Lang::get();
    for (btn, lbl, vertical) in buttons {
        update_battery_button(&btn, &lbl, &state, detailed, lang, vertical, mod_cfg.as_ref());
    }
}

fn update_battery_button(
    btn: &Button,
    lbl: &Label,
    state: &BatteryState,
    detailed: bool,
    lang: Lang,
    vertical: bool,
    cfg: Option<&BuiltinModuleConfig>,
) {
    if !state.present {
        btn.set_visible(false);
        return;
    }

    btn.set_visible(true);
    lbl.set_label(&format_battery_with_config(state, detailed, lang, vertical, cfg));
    btn.set_tooltip_text(Some(&format_battery_tooltip(state, lang)));

    btn.remove_css_class("charging");
    btn.remove_css_class("plugged");
    btn.remove_css_class("warning");
    btn.remove_css_class("critical");

    if state.ac_online {
        if state.status == "Charging" {
            btn.add_css_class("charging");
        } else {
            btn.add_css_class("plugged");
        }
    } else if state.capacity <= 15 {
        btn.add_css_class("critical");
    } else if state.capacity <= 30 {
        btn.add_css_class("warning");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ema_filter_initializes_smooths_and_resets_on_status_change() {
        let mut ema = EmaFilter::new();
        let (r1, p1) = ema.update(1000.0, 10.0, "Discharging", false);
        assert!((r1 - 1000.0).abs() < 1e-6);
        assert!((p1 - 10.0).abs() < 1e-6);

        let (r2, p2) = ema.update(2000.0, 20.0, "Discharging", false);
        assert!((r2 - 1120.0).abs() < 1e-6);
        assert!((p2 - 11.2).abs() < 1e-6);

        // Status change resets the filter immediately to the new raw sample.
        let (r3, p3) = ema.update(500.0, 5.0, "Charging", true);
        assert!((r3 - 500.0).abs() < 1e-6);
        assert!((p3 - 5.0).abs() < 1e-6);
    }

    #[test]
    fn compute_time_str_handles_discharge_and_charge_limits() {
        assert_eq!(
            compute_time_str("Discharging", false, 1500, 3000, 1000.0, 100, Lang::En),
            "1h 30m"
        );
        assert_eq!(
            compute_time_str("Discharging", false, 1500, 3000, 1000.0, 100, Lang::Ru),
            "1ч 30м"
        );

        // Charge to 80% threshold: target = 2400, remaining = 900 -> 0.9h = 0h 54m
        assert_eq!(
            compute_time_str("Charging", true, 1500, 3000, 1000.0, 80, Lang::En),
            "0h 54m until 80%"
        );
        assert_eq!(
            compute_time_str("Charging", true, 1500, 3000, 1000.0, 80, Lang::Ru),
            "0ч 54м до 80%"
        );

        // Charge to 100%
        assert_eq!(
            compute_time_str("Charging", true, 1500, 3000, 1000.0, 100, Lang::En),
            "1h 30m until 100%"
        );
        assert_eq!(
            compute_time_str("Charging", true, 2500, 3000, 1000.0, 80, Lang::En),
            ""
        );
    }

    #[test]
    fn battery_icon_covers_all_states_without_panicking() {
        assert_eq!(battery_icon(50, "Charging", true), ICON_CHARGING);
        assert_eq!(battery_icon(80, "Not charging", true), ICON_PLUGGED);
        assert_eq!(battery_icon(0, "Discharging", false), BATTERY_ICONS[0]);
        assert_eq!(battery_icon(100, "Discharging", false), BATTERY_ICONS[9]);
        assert_eq!(battery_icon(255, "Discharging", false), BATTERY_ICONS[9]);
    }

    #[test]
    fn format_battery_label_compact_and_detailed() {
        let st = BatteryState {
            present: true,
            capacity: 75,
            status: "Discharging".to_string(),
            ac_online: false,
            power_w: 12.4,
            health_pct: 94.5,
            threshold: 100,
            total_now: 1500,
            total_full: 2000,
            smoothed_rate: 1000.0,
            icon: "󰂁",
        };
        assert_eq!(format_battery_label(&st, false, Lang::En), "󰂁 75%");
        assert_eq!(
            format_battery_label(&st, true, Lang::En),
            "󰂁 75% · 1h 30m"
        );
        assert_eq!(
            format_battery_label(&st, true, Lang::Ru),
            "󰂁 75% · 1ч 30м"
        );
        assert_eq!(
            format_battery_label_oriented(&st, false, Lang::En, true),
            "󰂁\n75%"
        );
        assert_eq!(
            format_battery_label_oriented(&st, true, Lang::En, true),
            "󰂁\n75%\n1:30"
        );
    }

    #[test]
    fn format_battery_tooltip_handles_threshold_and_missing_battery() {
        let absent = BatteryState::default();
        assert_eq!(
            format_battery_tooltip(&absent, Lang::En),
            "No battery detected (AC power)"
        );
        assert_eq!(
            format_battery_tooltip(&absent, Lang::Ru),
            "Батарея не обнаружена (питание от сети)"
        );

        let st = BatteryState {
            present: true,
            capacity: 60,
            status: "Charging".to_string(),
            ac_online: true,
            power_w: 24.5,
            health_pct: 96.0,
            threshold: 80,
            total_now: 1800,
            total_full: 3000,
            smoothed_rate: 1200.0,
            icon: ICON_CHARGING,
        };

        let en = format_battery_tooltip(&st, Lang::En);
        assert!(en.contains("Battery: 60%"));
        assert!(en.contains("Status: Charging"));
        assert!(en.contains("Power supply: Connected"));
        assert!(en.contains("Charge limit: 80%"));
        assert!(en.contains("Until limit: 0h 30m until 80%"));
        assert!(en.contains("Power: 24.5 W"));
        assert!(en.contains("Battery health: 96.0%"));
        assert!(en.contains("LMB: Toggle time / percentage"));

        let ru = format_battery_tooltip(&st, Lang::Ru);
        assert!(ru.contains("Батарея: 60%"));
        assert!(ru.contains("Статус: Заряжается"));
        assert!(ru.contains("Блок питания: Подключен"));
        assert!(ru.contains("Лимит заряда: 80%"));
        assert!(ru.contains("До лимита: 0ч 30м до 80%"));
        assert!(ru.contains("Мощность: 24.5 Вт"));
        assert!(ru.contains("Здоровье АКБ: 96.0%"));
        assert!(ru.contains("ЛКМ: Переключить время / процент"));
    }
}
