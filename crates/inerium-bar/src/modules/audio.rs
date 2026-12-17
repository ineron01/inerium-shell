use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, EventControllerScroll, EventControllerScrollFlags, GestureClick, Label,
};
use inerium_i18n::Lang;
use inerium_tools::bar::{BuiltinModuleConfig, render_module_template};

use crate::ipc;
use crate::monitors::BarWindowContext;

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(50);
const RECONNECT_SLEEP_STEP: Duration = Duration::from_millis(100);
const RECONNECT_SLEEP_STEPS: usize = 10;

const ICON_MUTED: &str = "󰝟";
const ICON_BLUETOOTH: &str = "󰂰";
const ICON_HEADPHONE: &str = "󰋋";
const ICON_SPEAKER_LOW: &str = "󰕿";
const ICON_SPEAKER_MED: &str = "󰖀";
const ICON_SPEAKER_HIGH: &str = "󰕾";

/// Output device category for the default PipeWire audio sink.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SinkKind {
    Speaker,
    Headphone,
    Bluetooth,
}

/// Snapshot of the default audio sink state displayed in the bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioState {
    pub volume: u32,
    pub muted: bool,
    pub description: String,
    pub kind: SinkKind,
    pub available: bool,
}

impl Default for AudioState {
    fn default() -> Self {
        Self {
            volume: 0,
            muted: false,
            description: "Audio".to_string(),
            kind: SinkKind::Speaker,
            available: false,
        }
    }
}

/// Returns `true` if a `pactl subscribe` line refers to a sink, source, or server event.
pub fn is_relevant_pactl_event(line: &str) -> bool {
    let trimmed = line.trim_end();
    [" on sink", " on source", " on server"]
        .iter()
        .any(|prefix| {
            trimmed.split_once(prefix).is_some_and(|(_, rest)| {
                rest.is_empty() || rest.starts_with(' ') || rest.starts_with('#')
            })
        })
}

fn strip_outer_quotes(s: &str) -> &str {
    let trimmed = s.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(trimmed)
}

/// Parses `wpctl inspect @DEFAULT_AUDIO_SINK@` output into `(description, sink_kind)`.
pub fn parse_wpctl_inspect(raw: &str) -> (String, SinkKind) {
    let mut node_description: Option<String> = None;
    let mut node_nick: Option<String> = None;
    let mut node_name = String::new();
    let mut device_api = String::new();
    let mut device_icon_name = String::new();
    let mut device_form_factor = String::new();

    for line in raw.lines() {
        let cleaned = line.trim().trim_start_matches('*').trim();
        let Some((k, v)) = cleaned.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = strip_outer_quotes(v);
        match key {
            "node.description" if !val.is_empty() => {
                node_description = Some(val.to_string());
            }
            "node.nick" if !val.is_empty() => {
                node_nick = Some(val.to_string());
            }
            "node.name" => {
                node_name = val.to_ascii_lowercase();
            }
            "device.api" => {
                device_api = val.to_ascii_lowercase();
            }
            "device.icon_name" => {
                device_icon_name = val.to_ascii_lowercase();
            }
            "device.form_factor" => {
                device_form_factor = val.to_ascii_lowercase();
            }
            _ => {}
        }
    }

    let description = node_description
        .or(node_nick)
        .unwrap_or_else(|| "Audio".to_string());

    let kind = if node_name.contains("bluez") || device_api.contains("bluez") {
        SinkKind::Bluetooth
    } else {
        let desc_lower = description.to_ascii_lowercase();
        let headphone_keywords = ["headphone", "headset", "hands-free", "buds", "pods"];
        let is_headphone = headphone_keywords.iter().any(|kw| {
            desc_lower.contains(kw)
                || device_icon_name.contains(kw)
                || device_form_factor.contains(kw)
        });
        if is_headphone {
            SinkKind::Headphone
        } else {
            SinkKind::Speaker
        }
    };

    (description, kind)
}

/// Formats the bar button label for `state` in horizontal or vertical mode.
pub fn format_audio_label_oriented(state: &AudioState, vertical: bool) -> String {
    let sep = if vertical { '\n' } else { ' ' };
    if !state.available {
        return format!("{ICON_MUTED}{sep}--");
    }

    let icon = if state.muted {
        ICON_MUTED
    } else {
        match state.kind {
            SinkKind::Bluetooth => ICON_BLUETOOTH,
            SinkKind::Headphone => ICON_HEADPHONE,
            SinkKind::Speaker => {
                if state.volume < 34 {
                    ICON_SPEAKER_LOW
                } else if state.volume < 67 {
                    ICON_SPEAKER_MED
                } else {
                    ICON_SPEAKER_HIGH
                }
            }
        }
    };

    format!("{icon}{sep}{}%", state.volume)
}

/// Formats the audio bar label respecting `[modules.audio]` `format` and `format_icons`.
pub fn format_audio_with_config(
    state: &AudioState,
    vertical: bool,
    cfg: Option<&BuiltinModuleConfig>,
) -> String {
    let default_text = format_audio_label_oriented(state, vertical);
    let Some(cfg) = cfg else {
        return default_text;
    };
    if cfg.format.is_none() && cfg.format_icons.is_none() {
        return default_text;
    }

    let default_icon = if !state.available || state.muted {
        ICON_MUTED
    } else {
        match state.kind {
            SinkKind::Bluetooth => ICON_BLUETOOTH,
            SinkKind::Headphone => ICON_HEADPHONE,
            SinkKind::Speaker => {
                if state.volume < 34 {
                    ICON_SPEAKER_LOW
                } else if state.volume < 67 {
                    ICON_SPEAKER_MED
                } else {
                    ICON_SPEAKER_HIGH
                }
            }
        }
    };

    let icon = cfg
        .format_icons
        .as_ref()
        .and_then(|fi| {
            if !state.available || state.muted {
                fi.pick_by_key("muted")
            } else {
                match fi {
                    inerium_tools::bar::FormatIcons::Scale(_) => fi.pick_by_percent(state.volume),
                    inerium_tools::bar::FormatIcons::Map(_) => match state.kind {
                        SinkKind::Bluetooth => fi.pick_by_key("bluetooth"),
                        SinkKind::Headphone => fi.pick_by_key("headphone"),
                        SinkKind::Speaker => fi.pick_by_key("speaker"),
                    },
                }
            }
        })
        .unwrap_or(default_icon);

    if let Some(tpl) = cfg
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pct_str = if state.available {
            state.volume.to_string()
        } else {
            "--".to_string()
        };
        return render_module_template(
            tpl,
            &[
                ("icon", icon),
                ("percent", &pct_str),
                ("text", &default_text),
            ],
        );
    }

    let sep = if vertical { '\n' } else { ' ' };
    if !state.available {
        format!("{icon}{sep}--")
    } else {
        format!("{icon}{sep}{}%", state.volume)
    }
}

/// Formats the bar button label for `state`.
#[allow(dead_code)]
pub fn format_audio_label(state: &AudioState) -> String {
    format_audio_label_oriented(state, false)
}

/// Formats the localized Waybar-parity tooltip for `state`.
pub fn format_audio_tooltip(state: &AudioState, lang: Lang) -> String {
    match lang {
        Lang::En => {
            let muted_suffix = if state.muted { " (muted)" } else { "" };
            format!(
                "{}: {}%{muted_suffix}\n\nLMB: Audio · RMB: Mute · MMB: pavucontrol",
                state.description, state.volume
            )
        }
        Lang::Ru => {
            let muted_suffix = if state.muted { " (без звука)" } else { "" };
            format!(
                "{}: {}%{muted_suffix}\n\nЛКМ: Звук · ПКМ: Без звука · СКМ: pavucontrol",
                state.description, state.volume
            )
        }
    }
}

fn query_audio_state() -> AudioState {
    let Some((volume, muted)) = inerium_hw::audio::get_volume_state("@DEFAULT_AUDIO_SINK@") else {
        return AudioState::default();
    };

    let inspect_out = Command::new("timeout")
        .args(["2", "wpctl", "inspect", "@DEFAULT_AUDIO_SINK@"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();

    let (description, kind) = match inspect_out {
        Ok(out) if out.status.success() => {
            let raw = String::from_utf8_lossy(&out.stdout);
            parse_wpctl_inspect(&raw)
        }
        _ => ("Audio".to_string(), SinkKind::Speaker),
    };

    AudioState {
        volume,
        muted,
        description,
        kind,
        available: true,
    }
}

fn spawn_pactl_subscribe() -> std::io::Result<Child> {
    let mut cmd = Command::new("pactl");
    cmd.arg("subscribe")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    // SAFETY: `prctl(PR_SET_PDEATHSIG, SIGTERM)` is async-signal-safe and ensures
    // the child `pactl subscribe` process terminates if the parent bar process exits.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }

    cmd.spawn()
}

fn sleep_with_stop(stop: &AtomicBool) {
    for _ in 0..RECONNECT_SLEEP_STEPS {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(RECONNECT_SLEEP_STEP);
    }
}

fn run_subscriber_loop(
    stop: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Child>>>,
    trigger_tx: mpsc::Sender<()>,
) {
    while !stop.load(Ordering::SeqCst) {
        let mut child = match spawn_pactl_subscribe() {
            Ok(c) => c,
            Err(_) => {
                sleep_with_stop(&stop);
                continue;
            }
        };

        let stdout = child.stdout.take();
        {
            let mut slot = child_slot.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(child);
        }

        if let Some(stdout) = stdout {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if is_relevant_pactl_event(&line) && trigger_tx.send(()).is_err() {
                            break;
                        }
                    }
                }
            }
        }

        if let Some(mut child) = child_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.kill();
            let _ = child.wait();
        }

        if !stop.load(Ordering::SeqCst) {
            sleep_with_stop(&stop);
        }
    }
}

fn run_query_loop(
    stop: Arc<AtomicBool>,
    trigger_rx: mpsc::Receiver<()>,
    ui_tx: async_channel::Sender<AudioState>,
) {
    let initial = query_audio_state();
    let mut last_state = Some(initial.clone());
    if ui_tx.send_blocking(initial).is_err() {
        return;
    }

    while trigger_rx.recv().is_ok() {
        if stop.load(Ordering::SeqCst) {
            break;
        }

        let deadline = Instant::now() + DEBOUNCE_WINDOW;
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            if rem.is_zero() {
                break;
            }
            match trigger_rx.recv_timeout(rem) {
                Ok(()) => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }

        if stop.load(Ordering::SeqCst) {
            break;
        }

        let state = query_audio_state();
        if last_state.as_ref() != Some(&state) {
            last_state = Some(state.clone());
            if ui_tx.send_blocking(state).is_err() {
                break;
            }
        }
    }
}

struct AudioInner {
    state: AudioState,
    mod_cfg: Option<BuiltinModuleConfig>,
    buttons: Vec<(glib::WeakRef<Button>, glib::WeakRef<Label>, bool)>,
    trigger_tx: Option<mpsc::Sender<()>>,
    stop: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Child>>>,
    sub_handle: Option<JoinHandle<()>>,
    query_handle: Option<JoinHandle<()>>,
}

/// Event-driven PipeWire audio controller shared across all bar monitor windows.
pub struct AudioController {
    inner: Rc<RefCell<AudioInner>>,
}

impl Drop for AudioController {
    fn drop(&mut self) {
        let (stop, child_slot, sub_handle, query_handle) = {
            let mut st = self.inner.borrow_mut();
            st.stop.store(true, Ordering::SeqCst);
            st.trigger_tx = None;
            st.buttons.clear();
            (
                Arc::clone(&st.stop),
                Arc::clone(&st.child_slot),
                st.sub_handle.take(),
                st.query_handle.take(),
            )
        };

        stop.store(true, Ordering::SeqCst);
        if let Some(mut child) = child_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.kill();
            let _ = child.wait();
        }

        if let Some(handle) = sub_handle {
            let _ = handle.join();
        }
        if let Some(handle) = query_handle {
            let _ = handle.join();
        }
    }
}

impl AudioController {
    /// Creates the shared audio controller and starts the `pactl subscribe` + debounced `wpctl` workers.
    pub fn new() -> Rc<Self> {
        let (trigger_tx, trigger_rx) = mpsc::channel::<()>();
        let (ui_tx, ui_rx) = async_channel::unbounded::<AudioState>();
        let stop = Arc::new(AtomicBool::new(false));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let sub_stop = Arc::clone(&stop);
        let sub_child_slot = Arc::clone(&child_slot);
        let sub_tx = trigger_tx.clone();
        let sub_handle = std::thread::spawn(move || {
            run_subscriber_loop(sub_stop, sub_child_slot, sub_tx);
        });

        let query_stop = Arc::clone(&stop);
        let query_handle = std::thread::spawn(move || {
            run_query_loop(query_stop, trigger_rx, ui_tx);
        });

        let inner = Rc::new(RefCell::new(AudioInner {
            state: AudioState::default(),
            mod_cfg: None,
            buttons: Vec::new(),
            trigger_tx: Some(trigger_tx),
            stop,
            child_slot,
            sub_handle: Some(sub_handle),
            query_handle: Some(query_handle),
        }));

        let weak_inner = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(state) = ui_rx.recv().await {
                if let Some(strong) = weak_inner.upgrade() {
                    apply_audio_state(&strong, state);
                } else {
                    break;
                }
            }
        });

        Rc::new(Self { inner })
    }

    /// Updates `[modules.audio]` configuration across live widgets.
    pub fn sync_config(&self, cfg: Option<BuiltinModuleConfig>) {
        let state = {
            let mut st = self.inner.borrow_mut();
            st.mod_cfg = cfg;
            st.state.clone()
        };
        apply_audio_state(&self.inner, state);
    }

    /// Creates and attaches an audio button to `container` for a monitor bar window.
    pub fn attach(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let mod_cfg = ctx.config.modules.get("audio").cloned();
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
                "audio-btn",
            ])
            .build();
        btn.set_child(Some(&lbl));

        self.register_button(&btn, &lbl, vertical);

        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        let win_lmb = ctx.window.downgrade();
        let btn_lmb = btn.downgrade();
        let conn_lmb = ctx.connector.clone();
        let resolved_lmb = ctx.resolved.clone();
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
                return;
            }
            let anchor = win_lmb
                .upgrade()
                .zip(btn_lmb.upgrade())
                .and_then(|(w, b)| super::widget_popup_anchor(&w, &b, &resolved_lmb));
            ipc::send_popup_command_anchored_async(
                "audio",
                anchor,
                Some(&conn_lmb),
                resolved_lmb.position,
            );
        });

        let rmb_cmd = mod_cfg
            .as_ref()
            .and_then(|c| c.on_click_right.clone())
            .unwrap_or_else(|| "inerium-ctl osd volume-mute".to_string());
        let rmb = GestureClick::builder().button(3).build();
        rmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            ipc::spawn_shell_action(&rmb_cmd);
        });
        btn.add_controller(rmb);

        let mmb_cmd = mod_cfg
            .as_ref()
            .and_then(|c| c.on_click_middle.clone())
            .unwrap_or_else(|| "uwsm app -- pavucontrol".to_string());
        let mmb = GestureClick::builder().button(2).build();
        mmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            ipc::spawn_shell_action(&mmb_cmd);
        });
        btn.add_controller(mmb);

        let scroll_up_cmd = mod_cfg
            .as_ref()
            .and_then(|c| c.on_scroll_up.clone())
            .unwrap_or_else(|| "inerium-ctl osd volume-up 2".to_string());
        let scroll_down_cmd = mod_cfg
            .and_then(|c| c.on_scroll_down)
            .unwrap_or_else(|| "inerium-ctl osd volume-down 2".to_string());
        let scroll = EventControllerScroll::new(
            EventControllerScrollFlags::VERTICAL | EventControllerScrollFlags::DISCRETE,
        );
        scroll.connect_scroll(move |_, _dx, dy| {
            if dy < 0.0 {
                ipc::spawn_shell_action(&scroll_up_cmd);
                glib::Propagation::Stop
            } else if dy > 0.0 {
                ipc::spawn_shell_action(&scroll_down_cmd);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        btn.add_controller(scroll);

        container.append(&btn);
    }

    /// Triggers an asynchronous audio state re-query.
    pub fn trigger_refresh(&self) {
        let tx = self.inner.borrow().trigger_tx.clone();
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
    }

    /// Updates localized tooltips on all live audio buttons.
    pub fn refresh_locale(&self) {
        let (state, buttons) = {
            let mut st = self.inner.borrow_mut();
            st.buttons
                .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
            let buttons: Vec<Button> = st.buttons.iter().filter_map(|(b, _, _)| b.upgrade()).collect();
            (st.state.clone(), buttons)
        };
        let tooltip = format_audio_tooltip(&state, Lang::get());
        for btn in buttons {
            btn.set_tooltip_text(Some(&tooltip));
        }
    }

    fn register_button(&self, btn: &Button, lbl: &Label, vertical: bool) {
        let (state, mod_cfg) = {
            let mut st = self.inner.borrow_mut();
            st.buttons
                .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
            st.buttons
                .push((btn.downgrade(), lbl.downgrade(), vertical));
            (st.state.clone(), st.mod_cfg.clone())
        };
        update_audio_button(btn, lbl, &state, Lang::get(), vertical, mod_cfg.as_ref());
    }
}

fn apply_audio_state(inner: &Rc<RefCell<AudioInner>>, state: AudioState) {
    let (mod_cfg, buttons) = {
        let mut st = inner.borrow_mut();
        st.state = state.clone();
        st.buttons
            .retain(|(b, l, _)| b.upgrade().is_some() && l.upgrade().is_some());
        let buttons: Vec<(Button, Label, bool)> = st
            .buttons
            .iter()
            .filter_map(|(b, l, v)| Some((b.upgrade()?, l.upgrade()?, *v)))
            .collect();
        (st.mod_cfg.clone(), buttons)
    };

    let lang = Lang::get();
    for (btn, lbl, vertical) in buttons {
        update_audio_button(&btn, &lbl, &state, lang, vertical, mod_cfg.as_ref());
    }
}

fn update_audio_button(
    btn: &Button,
    lbl: &Label,
    state: &AudioState,
    lang: Lang,
    vertical: bool,
    cfg: Option<&BuiltinModuleConfig>,
) {
    lbl.set_label(&format_audio_with_config(state, vertical, cfg));
    if state.muted || !state.available {
        btn.add_css_class("muted");
    } else {
        btn.remove_css_class("muted");
    }
    btn.set_tooltip_text(Some(&format_audio_tooltip(state, lang)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pactl_event_filter_matches_only_sink_source_and_server() {
        assert!(is_relevant_pactl_event("Event 'change' on sink #52\n"));
        assert!(is_relevant_pactl_event("Event 'new' on source #48"));
        assert!(is_relevant_pactl_event("Event 'change' on server #0"));
        assert!(is_relevant_pactl_event("Event 'remove' on sink"));
        assert!(is_relevant_pactl_event("Event 'change' on source#12"));

        assert!(!is_relevant_pactl_event("Event 'new' on sink-input #19"));
        assert!(!is_relevant_pactl_event(
            "Event 'remove' on source-output #7"
        ));
        assert!(!is_relevant_pactl_event("Event 'change' on client #4"));
        assert!(!is_relevant_pactl_event("Event 'change' on card #1"));
        assert!(!is_relevant_pactl_event("Event 'new' on module #8"));
        assert!(!is_relevant_pactl_event(""));
    }

    #[test]
    fn parse_wpctl_inspect_detects_sink_kind_and_description_fallbacks() {
        let bt_raw = r#"
id 84, type PipeWire:Interface:Node
    device.api = "bluez5"
  * node.description = "VXE V1"
  * node.name = "bluez_output.50_C0_F0_86_35_E2.1"
"#;
        assert_eq!(
            parse_wpctl_inspect(bt_raw),
            ("VXE V1".to_string(), SinkKind::Bluetooth)
        );

        let hp_raw = r#"
    device.icon_name = "audio-headphones"
  * node.nick = "HyperX Cloud"
"#;
        assert_eq!(
            parse_wpctl_inspect(hp_raw),
            ("HyperX Cloud".to_string(), SinkKind::Headphone)
        );

        let buds_raw = r#"
  * node.description = "Galaxy Buds2 Pro"
"#;
        assert_eq!(
            parse_wpctl_inspect(buds_raw),
            ("Galaxy Buds2 Pro".to_string(), SinkKind::Headphone)
        );

        let speaker_raw = r#"
    device.form_factor = "internal"
  * node.description = "Built-in Audio Analog Stereo"
  * node.name = "alsa_output.pci-0000_00_1f.3.analog-stereo"
"#;
        assert_eq!(
            parse_wpctl_inspect(speaker_raw),
            (
                "Built-in Audio Analog Stereo".to_string(),
                SinkKind::Speaker
            )
        );

        assert_eq!(
            parse_wpctl_inspect(""),
            ("Audio".to_string(), SinkKind::Speaker)
        );
    }

    #[test]
    fn format_audio_label_covers_all_states() {
        let mut st = AudioState {
            volume: 20,
            muted: false,
            description: "Speakers".to_string(),
            kind: SinkKind::Speaker,
            available: false,
        };
        assert_eq!(format_audio_label(&st), "󰝟 --");

        st.available = true;
        assert_eq!(format_audio_label(&st), "󰕿 20%");

        st.volume = 50;
        assert_eq!(format_audio_label(&st), "󰖀 50%");

        st.volume = 85;
        assert_eq!(format_audio_label(&st), "󰕾 85%");

        st.kind = SinkKind::Headphone;
        assert_eq!(format_audio_label(&st), "󰋋 85%");

        st.kind = SinkKind::Bluetooth;
        assert_eq!(format_audio_label(&st), "󰂰 85%");

        st.muted = true;
        assert_eq!(format_audio_label(&st), "󰝟 85%");
    }

    #[test]
    fn format_audio_label_oriented_vertical() {
        let mut st = AudioState::default();
        assert_eq!(format_audio_label_oriented(&st, true), "󰝟\n--");

        st.available = true;
        st.muted = false;
        st.volume = 65;
        st.kind = SinkKind::Speaker;
        assert_eq!(format_audio_label_oriented(&st, true), "󰖀\n65%");
        assert_eq!(format_audio_label_oriented(&st, false), "󰖀 65%");
    }

    #[test]
    fn format_audio_tooltip_en_and_ru_with_muted() {
        let mut st = AudioState {
            volume: 64,
            muted: false,
            description: "VXE V1".to_string(),
            kind: SinkKind::Bluetooth,
            available: true,
        };
        assert_eq!(
            format_audio_tooltip(&st, Lang::En),
            "VXE V1: 64%\n\nLMB: Audio · RMB: Mute · MMB: pavucontrol"
        );
        assert_eq!(
            format_audio_tooltip(&st, Lang::Ru),
            "VXE V1: 64%\n\nЛКМ: Звук · ПКМ: Без звука · СКМ: pavucontrol"
        );

        st.muted = true;
        assert_eq!(
            format_audio_tooltip(&st, Lang::En),
            "VXE V1: 64% (muted)\n\nLMB: Audio · RMB: Mute · MMB: pavucontrol"
        );
        assert_eq!(
            format_audio_tooltip(&st, Lang::Ru),
            "VXE V1: 64% (без звука)\n\nЛКМ: Звук · ПКМ: Без звука · СКМ: pavucontrol"
        );
    }
}
