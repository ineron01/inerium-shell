use std::cell::RefCell;
use std::fs;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, GestureClick, Label, Orientation};
use inerium_i18n::Lang;
use inerium_tools::bar::{BuiltinModuleConfig, FormatIcons, render_module_template};

use crate::ipc;
use crate::monitors::BarWindowContext;

const POLL_INTERVAL: Duration = Duration::from_millis(2500);

const ICON_TEMP_COOL: &str = "";
const ICON_TEMP_WARM: &str = "";
const ICON_TEMP_HOT: &str = "";
const ICON_TEMP_CRIT: &str = "";

/// Severity level for hardware monitor thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwmonSeverity {
    Normal,
    Warning,
    Critical,
}

/// Snapshot of CPU temperature, CPU load, and RAM usage.
#[derive(Debug, Clone, PartialEq)]
pub struct HwmonState {
    pub temp_c: Option<i32>,
    pub cpu_pct: u32,
    pub mem_pct: u32,
    pub mem_used_gib: f64,
    pub mem_total_gib: f64,
}

impl Default for HwmonState {
    fn default() -> Self {
        Self {
            temp_c: None,
            cpu_pct: 0,
            mem_pct: 0,
            mem_used_gib: 0.0,
            mem_total_gib: 0.0,
        }
    }
}

impl HwmonState {
    fn visible_key(&self) -> (Option<i32>, u32, u32, u64, u64) {
        (
            self.temp_c,
            self.cpu_pct,
            self.mem_pct,
            (self.mem_used_gib * 10.0).round() as u64,
            (self.mem_total_gib * 10.0).round() as u64,
        )
    }
}

/// Parses the first `cpu ...` line from `/proc/stat` into `(total_ticks, idle_plus_iowait)`.
pub fn parse_proc_stat_line(content: &str) -> Option<(u64, u64)> {
    let first_line = content.lines().next()?;
    let mut tokens = first_line.split_whitespace();
    let label = tokens.next()?;
    if !label.starts_with("cpu") {
        return None;
    }

    let mut total = 0u64;
    let mut idle = 0u64;
    let mut count = 0usize;

    for (idx, tok) in tokens.take(10).enumerate() {
        let val = tok.parse::<u64>().ok()?;
        total = total.saturating_add(val);
        if idx == 3 || idx == 4 {
            idle = idle.saturating_add(val);
        }
        count += 1;
    }

    if count == 0 {
        None
    } else {
        Some((total, idle))
    }
}

/// Computes CPU utilization percentage in `0..=100` from consecutive `/proc/stat` samples.
pub fn compute_cpu_percent(prev: Option<(u64, u64)>, curr: (u64, u64)) -> u32 {
    let Some((p_total, p_idle)) = prev else {
        return 0;
    };
    let d_total = curr.0.saturating_sub(p_total);
    let d_idle = curr.1.saturating_sub(p_idle);
    d_total
        .saturating_sub(d_idle)
        .saturating_mul(100)
        .checked_div(d_total)
        .map(|v| (v as u32).min(100))
        .unwrap_or(0)
}

/// Parses `/proc/meminfo` into `(used_percent, used_gib, total_gib)`.
pub fn parse_proc_meminfo(content: &str) -> (u32, f64, f64) {
    let mut total_kb = 0u64;
    let mut avail_kb = 0u64;

    for line in content.lines() {
        if line.starts_with("MemTotal:") {
            total_kb = line
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        } else if line.starts_with("MemAvailable:") {
            avail_kb = line
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        }
        if total_kb > 0 && avail_kb > 0 {
            break;
        }
    }

    if total_kb == 0 {
        return (0, 0.0, 0.0);
    }

    let used_kb = total_kb.saturating_sub(avail_kb);
    let pct = ((used_kb.saturating_mul(100)) / total_kb).min(100) as u32;
    let used_gib = used_kb as f64 / 1_048_576.0;
    let total_gib = total_kb as f64 / 1_048_576.0;
    (pct, used_gib, total_gib)
}

/// Returns the Nerd Font thermometer icon for a given CPU temperature in Celsius.
pub fn temp_icon(temp_c: Option<i32>) -> &'static str {
    match temp_c {
        Some(v) if v < 45 => ICON_TEMP_COOL,
        Some(v) if v < 60 => ICON_TEMP_WARM,
        Some(v) if v < 75 => ICON_TEMP_HOT,
        Some(_) => ICON_TEMP_CRIT,
        None => ICON_TEMP_COOL,
    }
}

/// Classifies hardware monitor severity from temperature, CPU load, and memory usage.
pub fn classify_severity(state: &HwmonState) -> HwmonSeverity {
    let temp = state.temp_c.unwrap_or(0);
    if temp >= 85 || state.cpu_pct >= 90 || state.mem_pct >= 90 {
        HwmonSeverity::Critical
    } else if temp >= 70 || state.cpu_pct >= 70 || state.mem_pct >= 75 {
        HwmonSeverity::Warning
    } else {
        HwmonSeverity::Normal
    }
}

/// Formats the plain-text localized tooltip for `state`.
pub fn format_hwmon_tooltip(state: &HwmonState, detailed: bool, lang: Lang) -> String {
    let (lbl_temp, lbl_cpu, lbl_ram, unit_gib, hint) = match lang {
        Lang::En => (
            "CPU Temperature",
            "CPU Usage",
            "RAM",
            "GiB",
            if detailed {
                "LMB: Collapse · RMB: btop"
            } else {
                "LMB: Details (CPU, RAM) · RMB: btop"
            },
        ),
        Lang::Ru => (
            "Температура CPU",
            "Загрузка CPU",
            "ОЗУ",
            "ГиБ",
            if detailed {
                "ЛКМ: Свернуть · ПКМ: btop"
            } else {
                "ЛКМ: Подробнее (CPU, ОЗУ) · ПКМ: btop"
            },
        ),
    };

    let temp_str = state
        .temp_c
        .map(|v| format!("{v}"))
        .unwrap_or_else(|| "--".to_string());

    format!(
        "{lbl_temp}: {temp_str}°C\n{lbl_cpu}: {}%\n{lbl_ram}: {:.1} / {:.1} {unit_gib} ({}%)\n\n{hint}",
        state.cpu_pct, state.mem_used_gib, state.mem_total_gib, state.mem_pct
    )
}

fn sample_hwmon(prev_cpu: &mut Option<(u64, u64)>) -> HwmonState {
    let temp_c = inerium_hw::cooling::read_cpu_temp();

    let cpu_sample = fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|s| parse_proc_stat_line(&s));
    let cpu_pct = match cpu_sample {
        Some(curr) => {
            let pct = compute_cpu_percent(*prev_cpu, curr);
            *prev_cpu = Some(curr);
            pct
        }
        None => 0,
    };

    let (mem_pct, mem_used_gib, mem_total_gib) = fs::read_to_string("/proc/meminfo")
        .ok()
        .map(|s| parse_proc_meminfo(&s))
        .unwrap_or((0, 0.0, 0.0));

    HwmonState {
        temp_c,
        cpu_pct,
        mem_pct,
        mem_used_gib,
        mem_total_gib,
    }
}

fn spawn_btop_in_terminal() {
    std::thread::spawn(|| {
        let Some(term) = inerium_tools::desktop::resolve_terminal() else {
            return;
        };
        let term_args = inerium_tools::desktop::build_terminal_args(&term, Some("btop"), &["btop"]);

        let mut uwsm_cmd = Command::new("uwsm");
        uwsm_cmd
            .args(["app", "--", &term])
            .args(&term_args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        if let Ok(mut child) = uwsm_cmd.spawn() {
            let _ = child.wait();
            return;
        }

        if let Ok(mut child) = Command::new(&term)
            .args(&term_args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = child.wait();
        }
    });
}

enum WorkerMsg {
    Refresh,
    Shutdown,
}

fn run_hwmon_worker(rx: mpsc::Receiver<WorkerMsg>, ui_tx: async_channel::Sender<HwmonState>) {
    let mut prev_cpu = None;

    let initial = sample_hwmon(&mut prev_cpu);
    let mut last_key = Some(initial.visible_key());
    if ui_tx.send_blocking(initial).is_err() {
        return;
    }

    while matches!(
        rx.recv_timeout(POLL_INTERVAL),
        Ok(WorkerMsg::Refresh) | Err(mpsc::RecvTimeoutError::Timeout)
    ) {
        let state = sample_hwmon(&mut prev_cpu);
        let key = state.visible_key();
        if last_key != Some(key) {
            last_key = Some(key);
            if ui_tx.send_blocking(state).is_err() {
                break;
            }
        }
    }
}

/// Formats the hwmon temperature label for horizontal or vertical bar layouts.
pub fn format_hwmon_temp_label(temp_c: Option<i32>, vertical: bool) -> String {
    let icon = temp_icon(temp_c);
    let sep = if vertical { '\n' } else { ' ' };
    match temp_c {
        Some(v) => format!("{icon}{sep}{v}°"),
        None => format!("{ICON_TEMP_COOL}{sep}--"),
    }
}

/// Formats the hwmon label respecting `[modules.hwmon]` `format` and `format_icons`.
pub fn format_hwmon_with_config(
    state: &HwmonState,
    vertical: bool,
    cfg: Option<&BuiltinModuleConfig>,
) -> String {
    let default_text = format_hwmon_temp_label(state.temp_c, vertical);
    let Some(cfg) = cfg else {
        return default_text;
    };
    if cfg.format.is_none() && cfg.format_icons.is_none() {
        return default_text;
    }

    let sev_key = match classify_severity(state) {
        HwmonSeverity::Normal => "normal",
        HwmonSeverity::Warning => "warning",
        HwmonSeverity::Critical => "critical",
    };
    let default_icon = temp_icon(state.temp_c);
    let icon = cfg
        .format_icons
        .as_ref()
        .and_then(|fi| match fi {
            FormatIcons::Scale(_) => {
                let pct = state
                    .temp_c
                    .map(|t| (((t.clamp(30, 100) - 30) * 100) / 70) as u32)
                    .unwrap_or(0);
                fi.pick_by_percent(pct)
            }
            FormatIcons::Map(_) => fi.pick_by_key(sev_key),
        })
        .unwrap_or(default_icon);

    if let Some(tpl) = cfg
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let temp_str = state
            .temp_c
            .map(|v| v.to_string())
            .unwrap_or_else(|| "--".to_string());
        let pct_str = state.cpu_pct.to_string();
        return render_module_template(
            tpl,
            &[
                ("icon", icon),
                ("temp", &temp_str),
                ("percent", &pct_str),
                ("text", &default_text),
            ],
        );
    }

    let sep = if vertical { '\n' } else { ' ' };
    match state.temp_c {
        Some(v) => format!("{icon}{sep}{v}°"),
        None => format!("{icon}{sep}--"),
    }
}

struct HwmonSlot {
    button: glib::WeakRef<Button>,
    temp_lbl: glib::WeakRef<Label>,
    details_box: glib::WeakRef<GtkBox>,
    cpu_val: glib::WeakRef<Label>,
    ram_val: glib::WeakRef<Label>,
    vertical: bool,
}

impl HwmonSlot {
    fn upgrade(&self) -> Option<LiveHwmonSlot> {
        Some(LiveHwmonSlot {
            button: self.button.upgrade()?,
            temp_lbl: self.temp_lbl.upgrade()?,
            details_box: self.details_box.upgrade()?,
            cpu_val: self.cpu_val.upgrade()?,
            ram_val: self.ram_val.upgrade()?,
            vertical: self.vertical,
        })
    }
}

struct LiveHwmonSlot {
    button: Button,
    temp_lbl: Label,
    details_box: GtkBox,
    cpu_val: Label,
    ram_val: Label,
    vertical: bool,
}

struct HwmonInner {
    state: HwmonState,
    detailed: bool,
    user_toggled: bool,
    mod_cfg: Option<BuiltinModuleConfig>,
    slots: Vec<HwmonSlot>,
    worker_tx: Option<mpsc::Sender<WorkerMsg>>,
    worker_handle: Option<JoinHandle<()>>,
}

/// Shared hardware monitor controller across all bar monitor windows.
pub struct HwmonController {
    inner: Rc<RefCell<HwmonInner>>,
}

impl Drop for HwmonController {
    fn drop(&mut self) {
        let (tx, handle) = {
            let mut st = self.inner.borrow_mut();
            st.slots.clear();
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

impl HwmonController {
    /// Creates the shared hardware monitor controller and spawns its background polling thread.
    pub fn new() -> Rc<Self> {
        let (worker_tx, worker_rx) = mpsc::channel::<WorkerMsg>();
        let (ui_tx, ui_rx) = async_channel::unbounded::<HwmonState>();

        let worker_handle = std::thread::Builder::new()
            .name("inerium-bar-hwmon".to_string())
            .spawn(move || run_hwmon_worker(worker_rx, ui_tx))
            .ok();

        let inner = Rc::new(RefCell::new(HwmonInner {
            state: HwmonState::default(),
            detailed: false,
            user_toggled: false,
            mod_cfg: None,
            slots: Vec::new(),
            worker_tx: Some(worker_tx),
            worker_handle,
        }));

        let weak_inner = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(state) = ui_rx.recv().await {
                if let Some(strong) = weak_inner.upgrade() {
                    apply_hwmon_state(&strong, state);
                } else {
                    break;
                }
            }
        });

        Rc::new(Self { inner })
    }

    /// Updates `[modules.hwmon]` configuration across live widgets.
    pub fn sync_config(&self, cfg: Option<BuiltinModuleConfig>) {
        let (state, detailed, live_slots) = {
            let mut st = self.inner.borrow_mut();
            if !st.user_toggled {
                st.detailed = cfg.as_ref().and_then(|c| c.detailed).unwrap_or(false);
            }
            st.mod_cfg = cfg.clone();
            st.slots.retain(|s| s.upgrade().is_some());
            let live: Vec<LiveHwmonSlot> = st.slots.iter().filter_map(HwmonSlot::upgrade).collect();
            (st.state.clone(), st.detailed, live)
        };
        let lang = Lang::get();
        for slot in live_slots {
            update_hwmon_slot(&slot, &state, detailed, lang, cfg.as_ref());
        }
    }

    /// Attaches a hardware monitor button to `container` for a monitor bar window.
    pub fn attach(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let mod_cfg = ctx.config.modules.get("hwmon").cloned();
        self.inner.borrow_mut().mod_cfg = mod_cfg.clone();

        let btn = Button::builder()
            .focusable(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "hwmon-btn",
            ])
            .build();

        let vertical = ctx.resolved.position.is_vertical();
        let (box_orientation, box_spacing) = if vertical {
            (Orientation::Vertical, 2)
        } else {
            (Orientation::Horizontal, 6)
        };

        let root_box = GtkBox::new(box_orientation, box_spacing);
        let temp_lbl = Label::new(None);
        root_box.append(&temp_lbl);

        let details_box = GtkBox::new(box_orientation, box_spacing);
        let cpu_prefix = Label::new(Some("CPU"));
        cpu_prefix.add_css_class("hwmon-muted");
        let cpu_val = Label::new(None);

        let ram_prefix = Label::new(Some("RAM"));
        ram_prefix.add_css_class("hwmon-muted");
        let ram_val = Label::new(None);

        if vertical {
            root_box.set_halign(gtk4::Align::Center);
            details_box.set_halign(gtk4::Align::Center);
            for lbl in [&temp_lbl, &cpu_prefix, &cpu_val, &ram_prefix, &ram_val] {
                lbl.set_halign(gtk4::Align::Center);
                lbl.set_xalign(0.5);
                lbl.set_justify(gtk4::Justification::Center);
            }
        }

        details_box.append(&cpu_prefix);
        details_box.append(&cpu_val);
        details_box.append(&ram_prefix);
        details_box.append(&ram_val);
        root_box.append(&details_box);

        btn.set_child(Some(&root_box));

        let (state, detailed) = {
            let mut st = self.inner.borrow_mut();
            if !st.user_toggled
                && let Some(cfg_detailed) = mod_cfg.as_ref().and_then(|c| c.detailed)
            {
                st.detailed = cfg_detailed;
            }
            st.slots.retain(|s| s.upgrade().is_some());
            st.slots.push(HwmonSlot {
                button: btn.downgrade(),
                temp_lbl: temp_lbl.downgrade(),
                details_box: details_box.downgrade(),
                cpu_val: cpu_val.downgrade(),
                ram_val: ram_val.downgrade(),
                vertical,
            });
            (st.state.clone(), st.detailed)
        };

        let live = LiveHwmonSlot {
            button: btn.clone(),
            temp_lbl,
            details_box,
            cpu_val,
            ram_val,
            vertical,
        };
        update_hwmon_slot(&live, &state, detailed, Lang::get(), mod_cfg.as_ref());

        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        let weak_for_lmb = Rc::downgrade(&self.inner);
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
            } else if let Some(strong) = weak_for_lmb.upgrade() {
                toggle_detailed_all(&strong);
            }
        });

        let rmb_cmd = mod_cfg.and_then(|c| c.on_click_right);
        let rmb = GestureClick::builder().button(3).build();
        rmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            if let Some(ref cmd) = rmb_cmd {
                ipc::spawn_shell_action(cmd);
            } else {
                spawn_btop_in_terminal();
            }
        });
        btn.add_controller(rmb);

        container.append(&btn);
    }

    /// Triggers an immediate background sample of hardware sensors.
    pub fn trigger_refresh(&self) {
        let tx = self.inner.borrow().worker_tx.clone();
        if let Some(tx) = tx {
            let _ = tx.send(WorkerMsg::Refresh);
        }
    }

    /// Updates localized tooltips on all live hardware monitor widgets.
    pub fn refresh_locale(&self) {
        let (state, detailed, mod_cfg, live_slots) = {
            let mut st = self.inner.borrow_mut();
            st.slots.retain(|s| s.upgrade().is_some());
            let live: Vec<LiveHwmonSlot> = st.slots.iter().filter_map(HwmonSlot::upgrade).collect();
            (st.state.clone(), st.detailed, st.mod_cfg.clone(), live)
        };

        let lang = Lang::get();
        for slot in live_slots {
            update_hwmon_slot(&slot, &state, detailed, lang, mod_cfg.as_ref());
        }
    }
}

fn apply_hwmon_state(inner: &Rc<RefCell<HwmonInner>>, state: HwmonState) {
    let (detailed, mod_cfg, live_slots) = {
        let mut st = inner.borrow_mut();
        st.state = state.clone();
        st.slots.retain(|s| s.upgrade().is_some());
        let live: Vec<LiveHwmonSlot> = st.slots.iter().filter_map(HwmonSlot::upgrade).collect();
        (st.detailed, st.mod_cfg.clone(), live)
    };

    let lang = Lang::get();
    for slot in live_slots {
        update_hwmon_slot(&slot, &state, detailed, lang, mod_cfg.as_ref());
    }
}

fn toggle_detailed_all(inner: &Rc<RefCell<HwmonInner>>) {
    let (state, detailed, mod_cfg, live_slots) = {
        let mut st = inner.borrow_mut();
        st.detailed = !st.detailed;
        st.user_toggled = true;
        st.slots.retain(|s| s.upgrade().is_some());
        let live: Vec<LiveHwmonSlot> = st.slots.iter().filter_map(HwmonSlot::upgrade).collect();
        (st.state.clone(), st.detailed, st.mod_cfg.clone(), live)
    };

    let lang = Lang::get();
    for slot in live_slots {
        update_hwmon_slot(&slot, &state, detailed, lang, mod_cfg.as_ref());
    }
}

fn update_hwmon_slot(
    slot: &LiveHwmonSlot,
    state: &HwmonState,
    detailed: bool,
    lang: Lang,
    cfg: Option<&BuiltinModuleConfig>,
) {
    let temp_text = format_hwmon_with_config(state, slot.vertical, cfg);
    slot.temp_lbl.set_text(&temp_text);

    slot.cpu_val.set_text(&format!("{}%", state.cpu_pct));
    slot.ram_val.set_text(&format!("{}%", state.mem_pct));
    slot.details_box.set_visible(detailed);

    if detailed {
        slot.button.add_css_class("detailed");
    } else {
        slot.button.remove_css_class("detailed");
    }

    match classify_severity(state) {
        HwmonSeverity::Normal => {
            slot.button.remove_css_class("warning");
            slot.button.remove_css_class("critical");
        }
        HwmonSeverity::Warning => {
            slot.button.add_css_class("warning");
            slot.button.remove_css_class("critical");
        }
        HwmonSeverity::Critical => {
            slot.button.remove_css_class("warning");
            slot.button.add_css_class("critical");
        }
    }

    let tooltip = format_hwmon_tooltip(state, detailed, lang);
    slot.button.set_tooltip_text(Some(&tooltip));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_proc_stat_line_extracts_total_and_idle_plus_iowait() {
        let stat = "cpu  100 20 30 400 50 10 5 0 0 0\ncpu0 50 10 15 200 25 5 2 0 0 0\n";
        assert_eq!(parse_proc_stat_line(stat), Some((615, 450)));
        assert_eq!(parse_proc_stat_line(""), None);
        assert_eq!(parse_proc_stat_line("intr 123 456"), None);
    }

    #[test]
    fn compute_cpu_percent_handles_deltas_and_clamping() {
        assert_eq!(compute_cpu_percent(None, (1000, 800)), 0);
        assert_eq!(compute_cpu_percent(Some((1000, 800)), (1000, 800)), 0);
        assert_eq!(compute_cpu_percent(Some((1000, 800)), (1100, 850)), 50);
        assert_eq!(compute_cpu_percent(Some((1000, 800)), (1100, 800)), 100);
        assert_eq!(compute_cpu_percent(Some((1200, 800)), (1000, 800)), 0);
    }

    #[test]
    fn parse_proc_meminfo_computes_usage_and_gib() {
        let meminfo = "\
MemTotal:       16777216 kB
MemFree:         2097152 kB
MemAvailable:    8388608 kB
";
        let (pct, used, total) = parse_proc_meminfo(meminfo);
        assert_eq!(pct, 50);
        assert!((used - 8.0).abs() < 1e-6);
        assert!((total - 16.0).abs() < 1e-6);
        assert_eq!(parse_proc_meminfo(""), (0, 0.0, 0.0));
    }

    #[test]
    fn classify_severity_matches_thresholds() {
        let normal = HwmonState {
            temp_c: Some(55),
            cpu_pct: 20,
            mem_pct: 40,
            mem_used_gib: 6.4,
            mem_total_gib: 16.0,
        };
        assert_eq!(classify_severity(&normal), HwmonSeverity::Normal);

        let warn_temp = HwmonState {
            temp_c: Some(70),
            ..normal.clone()
        };
        assert_eq!(classify_severity(&warn_temp), HwmonSeverity::Warning);

        let warn_mem = HwmonState {
            mem_pct: 75,
            ..normal.clone()
        };
        assert_eq!(classify_severity(&warn_mem), HwmonSeverity::Warning);

        let crit_cpu = HwmonState {
            cpu_pct: 90,
            ..normal.clone()
        };
        assert_eq!(classify_severity(&crit_cpu), HwmonSeverity::Critical);

        let crit_temp = HwmonState {
            temp_c: Some(85),
            ..normal
        };
        assert_eq!(classify_severity(&crit_temp), HwmonSeverity::Critical);
    }

    #[test]
    fn temp_icon_selects_expected_glyphs() {
        assert_eq!(temp_icon(None), ICON_TEMP_COOL);
        assert_eq!(temp_icon(Some(35)), ICON_TEMP_COOL);
        assert_eq!(temp_icon(Some(45)), ICON_TEMP_WARM);
        assert_eq!(temp_icon(Some(60)), ICON_TEMP_HOT);
        assert_eq!(temp_icon(Some(75)), ICON_TEMP_CRIT);
    }

    #[test]
    fn format_hwmon_tooltip_localizes_en_and_ru() {
        let st = HwmonState {
            temp_c: Some(52),
            cpu_pct: 14,
            mem_pct: 42,
            mem_used_gib: 6.7,
            mem_total_gib: 16.0,
        };

        let en = format_hwmon_tooltip(&st, false, Lang::En);
        assert!(en.contains("CPU Temperature: 52°C"));
        assert!(en.contains("CPU Usage: 14%"));
        assert!(en.contains("RAM: 6.7 / 16.0 GiB (42%)"));
        assert!(en.contains("LMB: Details (CPU, RAM) · RMB: btop"));

        let ru = format_hwmon_tooltip(&st, true, Lang::Ru);
        assert!(ru.contains("Температура CPU: 52°C"));
        assert!(ru.contains("Загрузка CPU: 14%"));
        assert!(ru.contains("ОЗУ: 6.7 / 16.0 ГиБ (42%)"));
        assert!(ru.contains("ЛКМ: Свернуть · ПКМ: btop"));
    }

    #[test]
    fn format_hwmon_temp_label_horizontal_and_vertical() {
        let warm = temp_icon(Some(52));
        assert_eq!(format_hwmon_temp_label(Some(52), false), format!("{warm} 52°"));
        assert_eq!(format_hwmon_temp_label(Some(52), true), format!("{warm}\n52°"));
        assert_eq!(format_hwmon_temp_label(None, false), format!("{ICON_TEMP_COOL} --"));
        assert_eq!(format_hwmon_temp_label(None, true), format!("{ICON_TEMP_COOL}\n--"));
    }
}
