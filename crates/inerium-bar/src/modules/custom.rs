use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, EventControllerScroll, EventControllerScrollFlags, GestureClick,
};
use inerium_tools::bar::{CustomModuleConfig, CustomReturnType, parse_custom_json};

use crate::ipc;
use crate::monitors::BarWindowContext;

const INTERVAL_CMD_TIMEOUT_SECS: &str = "15";
const STREAM_RESTART_STEPS: usize = 20;
const STREAM_RESTART_STEP: Duration = Duration::from_millis(100);

/// Rendered UI state for a `[custom.<id>]` bar module.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CustomRenderedState {
    pub text: String,
    pub tooltip: Option<String>,
    pub classes: Vec<String>,
}

/// Applies a Waybar-compatible format template (`{}`, `{text}`, `{alt}`, `{percentage}`).
/// Returns an empty string when `text` is empty so empty modules hide automatically.
pub fn apply_format_template(
    template: Option<&str>,
    text: &str,
    alt: Option<&str>,
    percentage: Option<u8>,
) -> String {
    if text.is_empty() {
        return String::new();
    }

    let Some(tpl) = template.filter(|t| !t.is_empty()) else {
        return text.to_string();
    };

    let pct_str = percentage.map_or_else(String::new, |p| p.to_string());
    tpl.replace("{}", text)
        .replace("{text}", text)
        .replace("{alt}", alt.unwrap_or(""))
        .replace("{percentage}", &pct_str)
}

/// Filters CSS class tokens to non-empty `[A-Za-z0-9_-]` identifiers without duplicates
/// or structural bar classes (`bar-island`, `bar-item`, `custom-btn`, `custom-<id>`).
pub fn sanitize_css_classes(raw: &[String], module_id: Option<&str>) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len());
    let custom_id_class = module_id.map(|id| format!("custom-{id}"));
    for item in raw {
        let valid = !item.is_empty()
            && item
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        let reserved = matches!(item.as_str(), "bar-island" | "bar-item" | "custom-btn")
            || custom_id_class.as_deref() == Some(item.as_str());
        if valid && !reserved && !out.iter().any(|existing| existing == item) {
            out.push(item.clone());
        }
    }
    out
}

/// Renders a raw stdout line from a custom script according to `cfg.return_type`.
pub fn render_custom_output(
    raw_line: &str,
    cfg: &CustomModuleConfig,
    module_id: Option<&str>,
) -> Option<CustomRenderedState> {
    match cfg.return_type {
        CustomReturnType::Text => {
            let trimmed = raw_line.trim();
            let text = apply_format_template(cfg.format.as_deref(), trimmed, None, None);
            Some(CustomRenderedState {
                text,
                tooltip: cfg.tooltip.clone(),
                classes: Vec::new(),
            })
        }
        CustomReturnType::Json => {
            let parsed = parse_custom_json(raw_line).ok()?;
            let text = apply_format_template(
                cfg.format.as_deref(),
                &parsed.text,
                parsed.alt.as_deref(),
                parsed.percentage,
            );
            let tooltip = parsed
                .tooltip
                .filter(|s| !s.is_empty())
                .or_else(|| cfg.tooltip.clone());
            let classes = sanitize_css_classes(&parsed.classes, module_id);
            Some(CustomRenderedState {
                text,
                tooltip,
                classes,
            })
        }
    }
}

/// Returns the trimmed static button label when `exec` is empty and `format` is non-empty.
pub fn static_button_label(cfg: &CustomModuleConfig) -> Option<&str> {
    if !cfg.exec.trim().is_empty() {
        return None;
    }
    cfg.format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Returns `true` if any worker- or render-relevant field changed between `old` and `new`.
pub fn runner_config_changed(old: &CustomModuleConfig, new: &CustomModuleConfig) -> bool {
    old.exec != new.exec
        || old.interval != new.interval
        || old.return_type != new.return_type
        || old.format != new.format
        || old.tooltip != new.tooltip
}

#[derive(Debug, Clone, Copy)]
enum WorkerMsg {
    Trigger,
    Shutdown,
}

struct CustomWorkerHandle {
    tx: Option<mpsc::Sender<WorkerMsg>>,
    stop: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Child>>>,
    handle: Option<JoinHandle<()>>,
}

impl CustomWorkerHandle {
    fn trigger(&self, is_streaming: bool) {
        if let Some(ref tx) = self.tx {
            let _ = tx.send(WorkerMsg::Trigger);
        }
        if is_streaming {
            signal_kill_active_child(&self.child_slot);
        }
    }
}

impl Drop for CustomWorkerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(WorkerMsg::Shutdown);
        }
        signal_kill_active_child(&self.child_slot);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn signal_kill_active_child(child_slot: &Arc<Mutex<Option<Child>>>) {
    let guard = child_slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref child) = *guard {
        let pid = child.id() as libc::pid_t;
        if pid > 0 {
            // SAFETY: `pid` is a live child process group leader created via `setpgid(0, 0)`
            // and not yet reaped because `child` remains in `child_slot`.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
}

fn spawn_shell_command(exec: &str, with_timeout: bool) -> std::io::Result<Child> {
    let mut cmd = if with_timeout {
        let mut c = Command::new("timeout");
        c.args([INTERVAL_CMD_TIMEOUT_SECS, "sh", "-c", exec]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", exec]);
        c
    };

    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    // SAFETY: `setpgid(0, 0)` and `prctl(PR_SET_PDEATHSIG, SIGTERM)` are async-signal-safe
    // and ensure custom script process groups can be killed cleanly and terminate on parent exit.
    unsafe {
        cmd.pre_exec(|| {
            libc::setpgid(0, 0);
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }

    cmd.spawn()
}

fn spawn_custom_worker(
    id: String,
    generation: u64,
    cfg: CustomModuleConfig,
    ui_tx: async_channel::Sender<(String, u64, CustomRenderedState)>,
) -> CustomWorkerHandle {
    let (tx, rx) = mpsc::channel::<WorkerMsg>();
    let stop = Arc::new(AtomicBool::new(false));
    let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

    let stop_clone = Arc::clone(&stop);
    let child_clone = Arc::clone(&child_slot);
    let thread_name = format!("inerium-bar-custom-{id}");
    let handle = std::thread::Builder::new()
        .name(thread_name)
        .spawn(move || {
            if let Some(secs) = cfg.interval.filter(|&s| s > 0) {
                run_interval_worker(id, generation, cfg, secs, ui_tx, rx, stop_clone, child_clone);
            } else {
                run_streaming_worker(id, generation, cfg, ui_tx, rx, stop_clone, child_clone);
            }
        })
        .ok();

    CustomWorkerHandle {
        tx: Some(tx),
        stop,
        child_slot,
        handle,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_interval_worker(
    id: String,
    generation: u64,
    cfg: CustomModuleConfig,
    interval_secs: u64,
    ui_tx: async_channel::Sender<(String, u64, CustomRenderedState)>,
    rx: mpsc::Receiver<WorkerMsg>,
    stop: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Child>>>,
) {
    let mut last_sent: Option<CustomRenderedState> = None;
    let wait_dur = Duration::from_secs(interval_secs.max(1));

    while !stop.load(Ordering::SeqCst) {
        let raw_line = match spawn_shell_command(&cfg.exec, true) {
            Ok(mut child) => {
                let stdout = child.stdout.take();
                {
                    let mut guard = child_slot.lock().unwrap_or_else(|e| e.into_inner());
                    *guard = Some(child);
                }

                let mut last_non_empty = String::new();
                if let Some(out) = stdout {
                    let reader = BufReader::new(out);
                    for line in reader.lines().map_while(Result::ok) {
                        if !line.trim().is_empty() {
                            last_non_empty = line;
                        }
                    }
                }

                let popped = child_slot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                if let Some(mut child) = popped {
                    let _ = child.wait();
                }
                last_non_empty
            }
            Err(_) => String::new(),
        };

        if stop.load(Ordering::SeqCst) {
            break;
        }

        if let Some(rendered) = render_custom_output(&raw_line, &cfg, Some(&id))
            && last_sent.as_ref() != Some(&rendered)
        {
            if ui_tx
                .send_blocking((id.clone(), generation, rendered.clone()))
                .is_err()
            {
                break;
            }
            last_sent = Some(rendered);
        }

        match rx.recv_timeout(wait_dur) {
            Ok(WorkerMsg::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(WorkerMsg::Trigger) => {
                // Drain any coalesced triggers before running the next iteration.
                while let Ok(msg) = rx.try_recv() {
                    if matches!(msg, WorkerMsg::Shutdown) {
                        return;
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

fn run_streaming_worker(
    id: String,
    generation: u64,
    cfg: CustomModuleConfig,
    ui_tx: async_channel::Sender<(String, u64, CustomRenderedState)>,
    rx: mpsc::Receiver<WorkerMsg>,
    stop: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Child>>>,
) {
    let mut last_sent: Option<CustomRenderedState> = None;

    while !stop.load(Ordering::SeqCst) {
        let mut triggered_restart = false;

        if let Ok(mut child) = spawn_shell_command(&cfg.exec, false) {
            let stdout = child.stdout.take();
            {
                let mut guard = child_slot.lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some(child);
            }

            if let Some(out) = stdout {
                let mut reader = BufReader::new(out);
                let mut line = String::new();
                loop {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if let Some(rendered) = render_custom_output(&line, &cfg, Some(&id))
                                && last_sent.as_ref() != Some(&rendered)
                            {
                                if ui_tx
                                    .send_blocking((id.clone(), generation, rendered.clone()))
                                    .is_err()
                                {
                                    stop.store(true, Ordering::SeqCst);
                                    break;
                                }
                                last_sent = Some(rendered);
                            }
                        }
                    }
                }
            }

            let popped = child_slot
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(mut child) = popped {
                let _ = child.wait();
            }
        }

        if stop.load(Ordering::SeqCst) {
            break;
        }

        loop {
            match rx.try_recv() {
                Ok(WorkerMsg::Shutdown) | Err(mpsc::TryRecvError::Disconnected) => return,
                Ok(WorkerMsg::Trigger) => triggered_restart = true,
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }

        if triggered_restart {
            continue;
        }

        for _ in 0..STREAM_RESTART_STEPS {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            match rx.recv_timeout(STREAM_RESTART_STEP) {
                Ok(WorkerMsg::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Ok(WorkerMsg::Trigger) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

#[derive(Clone)]
struct CustomSlot {
    button: glib::WeakRef<Button>,
    applied_classes: Vec<String>,
}

struct CustomRunnerEntry {
    cfg: CustomModuleConfig,
    generation: u64,
    last_state: Option<CustomRenderedState>,
    slots: Vec<CustomSlot>,
    worker: CustomWorkerHandle,
}

struct CustomInner {
    runners: HashMap<String, CustomRunnerEntry>,
    next_gen: u64,
    ui_tx: async_channel::Sender<(String, u64, CustomRenderedState)>,
}

/// Shared controller managing all `[custom.<id>]` script runners and GTK buttons.
pub struct CustomModulesController {
    inner: Rc<RefCell<CustomInner>>,
}

impl Drop for CustomModulesController {
    fn drop(&mut self) {
        let drained: Vec<CustomRunnerEntry> = {
            let mut st = self.inner.borrow_mut();
            st.runners.drain().map(|(_, entry)| entry).collect()
        };
        drop(drained);
    }
}

impl CustomModulesController {
    /// Creates the shared custom modules controller and starts its UI update loop.
    pub fn new() -> Rc<Self> {
        let (ui_tx, ui_rx) = async_channel::unbounded::<(String, u64, CustomRenderedState)>();

        let inner = Rc::new(RefCell::new(CustomInner {
            runners: HashMap::new(),
            next_gen: 1,
            ui_tx,
        }));

        let weak_inner = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok((id, msg_gen, state)) = ui_rx.recv().await {
                if let Some(strong) = weak_inner.upgrade() {
                    apply_custom_state(&strong, &id, msg_gen, state);
                } else {
                    break;
                }
            }
        });

        Rc::new(Self { inner })
    }

    /// Reconciles active workers with `custom_cfgs`, stopping removed/changed runners
    /// and starting new ones.
    pub fn sync_config(&self, custom_cfgs: &BTreeMap<String, CustomModuleConfig>) {
        let mut stopped_workers: Vec<CustomWorkerHandle> = Vec::new();

        {
            let mut st = self.inner.borrow_mut();
            let ui_tx = st.ui_tx.clone();

            let keys_to_remove: Vec<String> = st
                .runners
                .iter()
                .filter_map(|(id, entry)| match custom_cfgs.get(id) {
                    Some(new_cfg)
                        if !new_cfg.exec.trim().is_empty()
                            && !runner_config_changed(&entry.cfg, new_cfg) =>
                    {
                        None
                    }
                    _ => Some(id.clone()),
                })
                .collect();

            for key in keys_to_remove {
                if let Some(entry) = st.runners.remove(&key) {
                    stopped_workers.push(entry.worker);
                }
            }

            for (id, cfg) in custom_cfgs {
                if cfg.exec.trim().is_empty() {
                    continue;
                }
                if let Some(existing) = st.runners.get_mut(id) {
                    existing.cfg = cfg.clone();
                } else {
                    let generation = st.next_gen;
                    st.next_gen = st.next_gen.wrapping_add(1);
                    let worker =
                        spawn_custom_worker(id.clone(), generation, cfg.clone(), ui_tx.clone());
                    st.runners.insert(
                        id.clone(),
                        CustomRunnerEntry {
                            cfg: cfg.clone(),
                            generation,
                            last_state: None,
                            slots: Vec::new(),
                            worker,
                        },
                    );
                }
            }
        }

        if !stopped_workers.is_empty() {
            std::thread::spawn(move || drop(stopped_workers));
        }
    }

    /// Attaches a `[custom.<id>]` button to `container` for a monitor bar window.
    pub fn attach(
        &self,
        id: &str,
        ctx: &BarWindowContext,
        container: &GtkBox,
        in_group: bool,
    ) -> bool {
        let Some(cfg) = ctx.config.custom.get(id).cloned() else {
            return false;
        };

        if cfg.exec.trim().is_empty() {
            let Some(label) = static_button_label(&cfg) else {
                return false;
            };
            let btn = Button::builder()
                .label(label)
                .focusable(false)
                .visible(true)
                .css_classes([
                    if in_group { "bar-item" } else { "bar-island" },
                    "custom-btn",
                    &format!("custom-{id}"),
                ])
                .build();
            let tooltip = cfg
                .tooltip
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            btn.set_tooltip_text(tooltip);
            attach_custom_interactions(&btn, &cfg);
            container.append(&btn);
            return true;
        }

        let btn = Button::builder()
            .focusable(false)
            .visible(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "custom-btn",
                &format!("custom-{id}"),
            ])
            .build();

        attach_custom_interactions(&btn, &cfg);

        container.append(&btn);

        let initial_state = {
            let mut st = self.inner.borrow_mut();
            if let Some(entry) = st.runners.get_mut(id) {
                entry.slots.retain(|s| s.button.upgrade().is_some());
                let initial_classes = entry
                    .last_state
                    .as_ref()
                    .map(|s| s.classes.clone())
                    .unwrap_or_default();
                entry.slots.push(CustomSlot {
                    button: btn.downgrade(),
                    applied_classes: initial_classes,
                });
                entry.last_state.clone()
            } else {
                None
            }
        };

        if let Some(state) = initial_state {
            update_custom_button(&btn, &[], &state);
        }

        true
    }

    /// Wakes all custom module workers whose `signal` or `id` matches `sig`.
    pub fn handle_signal(&self, sig: &str) {
        let st = self.inner.borrow();
        for (id, entry) in &st.runners {
            if entry.cfg.signal.as_deref() == Some(sig) || id == sig {
                let is_streaming = entry.cfg.interval.is_none_or(|s| s == 0);
                entry.worker.trigger(is_streaming);
            }
        }
    }

    /// Wakes the worker for a specific custom module `id`.
    pub fn trigger_refresh(&self, id: &str) {
        let st = self.inner.borrow();
        if let Some(entry) = st.runners.get(id) {
            let is_streaming = entry.cfg.interval.is_none_or(|s| s == 0);
            entry.worker.trigger(is_streaming);
        }
    }
}

fn attach_custom_interactions(btn: &Button, cfg: &CustomModuleConfig) {
    if let Some(ref cmd) = cfg.on_click {
        let cmd = cmd.clone();
        btn.connect_clicked(move |_| {
            ipc::spawn_shell_action(&cmd);
        });
    }

    if let Some(ref cmd) = cfg.on_click_right {
        let cmd = cmd.clone();
        let rmb = GestureClick::builder().button(3).build();
        rmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            ipc::spawn_shell_action(&cmd);
        });
        btn.add_controller(rmb);
    }

    if let Some(ref cmd) = cfg.on_click_middle {
        let cmd = cmd.clone();
        let mmb = GestureClick::builder().button(2).build();
        mmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            ipc::spawn_shell_action(&cmd);
        });
        btn.add_controller(mmb);
    }

    if cfg.on_scroll_up.is_some() || cfg.on_scroll_down.is_some() {
        let scroll_up = cfg.on_scroll_up.clone();
        let scroll_down = cfg.on_scroll_down.clone();
        let scroll = EventControllerScroll::new(
            EventControllerScrollFlags::VERTICAL | EventControllerScrollFlags::DISCRETE,
        );
        scroll.connect_scroll(move |_, _dx, dy| {
            if dy < 0.0 {
                if let Some(ref cmd) = scroll_up {
                    ipc::spawn_shell_action(cmd);
                }
                glib::Propagation::Stop
            } else if dy > 0.0 {
                if let Some(ref cmd) = scroll_down {
                    ipc::spawn_shell_action(cmd);
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        btn.add_controller(scroll);
    }
}

fn apply_custom_state(
    inner: &Rc<RefCell<CustomInner>>,
    id: &str,
    msg_gen: u64,
    state: CustomRenderedState,
) {
    let updates: Vec<(Button, Vec<String>)> = {
        let mut st = inner.borrow_mut();
        let Some(entry) = st.runners.get_mut(id) else {
            return;
        };
        if entry.generation != msg_gen {
            return;
        }
        entry.last_state = Some(state.clone());
        entry.slots.retain(|s| s.button.upgrade().is_some());

        let mut list = Vec::with_capacity(entry.slots.len());
        for slot in &mut entry.slots {
            if let Some(btn) = slot.button.upgrade() {
                let old_classes = std::mem::replace(&mut slot.applied_classes, state.classes.clone());
                list.push((btn, old_classes));
            }
        }
        list
    };

    for (btn, old_classes) in updates {
        update_custom_button(&btn, &old_classes, &state);
    }
}

fn update_custom_button(btn: &Button, old_classes: &[String], state: &CustomRenderedState) {
    for cls in old_classes {
        btn.remove_css_class(cls);
    }
    for cls in &state.classes {
        btn.add_css_class(cls);
    }

    if state.text.is_empty() {
        btn.set_visible(false);
        btn.set_label("");
        btn.set_tooltip_text(None);
    } else {
        btn.set_visible(true);
        btn.set_label(&state.text);
        btn.set_tooltip_text(state.tooltip.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_cfg(exec: &str, return_type: CustomReturnType) -> CustomModuleConfig {
        CustomModuleConfig {
            exec: exec.to_string(),
            interval: Some(5),
            return_type,
            ..Default::default()
        }
    }

    #[test]
    fn apply_format_template_handles_placeholders_and_empty_text() {
        assert_eq!(apply_format_template(None, "42%", None, None), "42%");
        assert_eq!(apply_format_template(Some(""), "42%", None, None), "42%");
        assert_eq!(
            apply_format_template(Some("󰍛 {}"), "42%", None, None),
            "󰍛 42%"
        );
        assert_eq!(
            apply_format_template(
                Some("{text} ({alt}) {percentage}%"),
                "GPU",
                Some("NVIDIA"),
                Some(78)
            ),
            "GPU (NVIDIA) 78%"
        );
        assert_eq!(
            apply_format_template(Some("󰍛 {}"), "", Some("alt"), Some(10)),
            ""
        );
    }

    #[test]
    fn sanitize_css_classes_filters_invalid_reserved_and_deduplicates() {
        let raw = vec![
            "".to_string(),
            "active".to_string(),
            "bad class".to_string(),
            "bar-island".to_string(),
            "bar-item".to_string(),
            "custom-btn".to_string(),
            "custom-gpu".to_string(),
            "gpu_hot-1".to_string(),
            "active".to_string(),
            "bad!cls".to_string(),
        ];
        assert_eq!(
            sanitize_css_classes(&raw, Some("gpu")),
            vec!["active".to_string(), "gpu_hot-1".to_string()]
        );
    }

    #[test]
    fn render_custom_output_covers_text_and_json_modes() {
        let mut text_cfg = mk_cfg("echo hi", CustomReturnType::Text);
        text_cfg.format = Some("[{}]".to_string());
        text_cfg.tooltip = Some("Static tip".to_string());

        let text_res = render_custom_output("  hello \n", &text_cfg, None).expect("text render");
        assert_eq!(
            text_res,
            CustomRenderedState {
                text: "[hello]".to_string(),
                tooltip: Some("Static tip".to_string()),
                classes: vec![],
            }
        );

        let mut json_cfg = mk_cfg("echo json", CustomReturnType::Json);
        json_cfg.tooltip = Some("Fallback tip".to_string());

        let json_res = render_custom_output(
            r#"{"text":"72°C","class":["warning","bad!cls","warning"],"percentage":72}"#,
            &json_cfg,
            Some("gpu"),
        )
        .expect("json render");
        assert_eq!(
            json_res,
            CustomRenderedState {
                text: "72°C".to_string(),
                tooltip: Some("Fallback tip".to_string()),
                classes: vec!["warning".to_string()],
            }
        );

        let json_empty =
            render_custom_output(r#"{"text":"","tooltip":"Hidden"}"#, &json_cfg, Some("gpu"))
                .expect("empty json render");
        assert_eq!(json_empty.text, "");

        assert!(render_custom_output("not-json", &json_cfg, None).is_none());
    }

    #[test]
    fn runner_config_changed_detects_relevant_fields_only() {
        let base = mk_cfg("echo 1", CustomReturnType::Text);
        let mut same_runner = base.clone();
        same_runner.on_click = Some("notify-send hi".to_string());
        same_runner.signal = Some("8".to_string());
        assert!(!runner_config_changed(&base, &same_runner));

        let mut diff_exec = base.clone();
        diff_exec.exec = "echo 2".to_string();
        assert!(runner_config_changed(&base, &diff_exec));

        let mut diff_interval = base.clone();
        diff_interval.interval = Some(10);
        assert!(runner_config_changed(&base, &diff_interval));

        let mut diff_type = base.clone();
        diff_type.return_type = CustomReturnType::Json;
        assert!(runner_config_changed(&base, &diff_type));
    }

    #[test]
    fn static_button_label_requires_empty_exec_and_nonempty_format() {
        let mut static_cfg = mk_cfg("   ", CustomReturnType::Text);
        static_cfg.format = Some("  󰄀 Shot  ".to_string());
        assert_eq!(static_button_label(&static_cfg), Some("󰄀 Shot"));

        let mut empty_fmt = mk_cfg("", CustomReturnType::Text);
        empty_fmt.format = Some("   ".to_string());
        assert_eq!(static_button_label(&empty_fmt), None);

        let mut no_fmt = mk_cfg("", CustomReturnType::Text);
        no_fmt.format = None;
        assert_eq!(static_button_label(&no_fmt), None);

        let mut dynamic_cfg = mk_cfg("echo hi", CustomReturnType::Text);
        dynamic_cfg.format = Some("󰄀".to_string());
        assert_eq!(static_button_label(&dynamic_cfg), None);
    }
}
