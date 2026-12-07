#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::OnceLock;
use std::thread;

use gdk4::prelude::*;
use gtk4::prelude::*;
use gtk4::{Align, Application, ApplicationWindow, Image, Label, Orientation, ProgressBar};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use inerium_i18n::tr;
use inerium_tools::tools::osd::{clamp_brightness, OsdCommand};
use serde_json::Value;

use crate::hw;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OsdIcon {
    Glyph(String),
    Named(String),
}

pub fn classify_icon(raw: &str) -> OsdIcon {
    if raw.is_ascii()
        && raw.len() > 2
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        OsdIcon::Named(raw.to_string())
    } else {
        OsdIcon::Glyph(raw.to_string())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OsdPayload {
    pub icon: OsdIcon,
    pub label: Option<String>,
    pub progress: Option<f64>,
    pub value_text: Option<String>,
    pub muted: bool,
    pub overdrive: bool,
    pub monitor_name: Option<String>,
    pub monitor_height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoalescedOp {
    VolumeDelta(i32),
    VolumeMute,
    MicMute,
    BrightnessDelta(i32),
    Custom { icon: String, message: String },
}

pub fn coalesce_commands(first: OsdCommand, queued: Vec<OsdCommand>) -> Vec<CoalescedOp> {
    let mut ops: Vec<CoalescedOp> = Vec::new();
    for cmd in std::iter::once(first).chain(queued) {
        match cmd {
            OsdCommand::VolumeUp(step) => {
                let delta = i32::from(step);
                if let Some(CoalescedOp::VolumeDelta(acc)) = ops.last_mut() {
                    *acc += delta;
                } else {
                    ops.push(CoalescedOp::VolumeDelta(delta));
                }
            }
            OsdCommand::VolumeDown(step) => {
                let delta = -i32::from(step);
                if let Some(CoalescedOp::VolumeDelta(acc)) = ops.last_mut() {
                    *acc += delta;
                } else {
                    ops.push(CoalescedOp::VolumeDelta(delta));
                }
            }
            OsdCommand::VolumeMute => ops.push(CoalescedOp::VolumeMute),
            OsdCommand::MicMute => ops.push(CoalescedOp::MicMute),
            OsdCommand::BrightnessUp(step) => {
                let delta = i32::from(step);
                if let Some(CoalescedOp::BrightnessDelta(acc)) = ops.last_mut() {
                    *acc += delta;
                } else {
                    ops.push(CoalescedOp::BrightnessDelta(delta));
                }
            }
            OsdCommand::BrightnessDown(step) => {
                let delta = -i32::from(step);
                if let Some(CoalescedOp::BrightnessDelta(acc)) = ops.last_mut() {
                    *acc += delta;
                } else {
                    ops.push(CoalescedOp::BrightnessDelta(delta));
                }
            }
            OsdCommand::Custom { icon, message } => {
                if let Some(last @ CoalescedOp::Custom { .. }) = ops.last_mut() {
                    *last = CoalescedOp::Custom { icon, message };
                } else {
                    ops.push(CoalescedOp::Custom { icon, message });
                }
            }
        }
    }
    ops
}

pub fn volume_payload(
    vol: u32,
    muted: bool,
    monitor_name: Option<String>,
    monitor_height: i32,
) -> OsdPayload {
    let glyph = if muted {
        "󰝟"
    } else if vol < 34 {
        "󰕿"
    } else if vol < 67 {
        "󰖀"
    } else {
        "󰕾"
    };

    OsdPayload {
        icon: OsdIcon::Glyph(glyph.to_string()),
        label: None,
        progress: Some((vol.min(100) as f64) / 100.0),
        value_text: Some(format!("{vol}%")),
        muted,
        overdrive: !muted && vol > 100,
        monitor_name,
        monitor_height,
    }
}

pub fn brightness_payload(
    pct: u32,
    monitor_name: Option<String>,
    monitor_height: i32,
) -> OsdPayload {
    let glyph = if pct < 35 {
        "󰃞"
    } else if pct < 70 {
        "󰃟"
    } else {
        "󰃠"
    };

    OsdPayload {
        icon: OsdIcon::Glyph(glyph.to_string()),
        label: None,
        progress: Some((pct.clamp(0, 100) as f64) / 100.0),
        value_text: Some(format!("{pct}%")),
        muted: false,
        overdrive: false,
        monitor_name,
        monitor_height,
    }
}

pub fn mic_mute_payload(
    muted: bool,
    monitor_name: Option<String>,
    monitor_height: i32,
) -> OsdPayload {
    let glyph = if muted { "󰍭" } else { "󰍬" };
    let text = if muted {
        tr("Microphone muted", "Микрофон выключен")
    } else {
        tr("Microphone active", "Микрофон включён")
    };

    OsdPayload {
        icon: OsdIcon::Glyph(glyph.to_string()),
        label: Some(text.to_string()),
        progress: None,
        value_text: None,
        muted,
        overdrive: false,
        monitor_name,
        monitor_height,
    }
}

static OSD_TX: OnceLock<Sender<OsdCommand>> = OnceLock::new();

fn query_focused_monitor() -> (Option<String>, i32) {
    let Ok(monitors) = inerium_tools::ipc::hyprland::query_json::<Vec<Value>>("monitors") else {
        return (None, 1080);
    };

    let target = monitors
        .iter()
        .find(|m| m.get("focused").and_then(|v| v.as_bool()) == Some(true))
        .or_else(|| monitors.first());

    let Some(mon) = target else {
        return (None, 1080);
    };

    let name = mon
        .get("name")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let raw_w = mon.get("width").and_then(|v| v.as_f64()).unwrap_or(1920.0);
    let raw_h = mon.get("height").and_then(|v| v.as_f64()).unwrap_or(1080.0);
    let scale = mon
        .get("scale")
        .and_then(|v| v.as_f64())
        .filter(|s| *s > 0.0)
        .unwrap_or(1.0);
    let transform = mon.get("transform").and_then(|v| v.as_i64()).unwrap_or(0);

    let effective_h = if transform % 2 != 0 { raw_w } else { raw_h };
    let logical_h = (effective_h / scale).round() as i32;
    let logical_h = if logical_h > 0 { logical_h } else { 1080 };

    (name, logical_h)
}

fn execute_op(op: CoalescedOp, ui_tx: &async_channel::Sender<OsdPayload>) {
    let (monitor_name, monitor_height) = query_focused_monitor();

    match op {
        CoalescedOp::VolumeDelta(delta) => {
            if delta != 0 {
                let abs = delta.unsigned_abs();
                let sign = if delta > 0 { "+" } else { "-" };
                let arg = format!("{abs}%{sign}");
                let _ = Command::new("timeout")
                    .args(["2", "wpctl", "set-volume", "-l", "1.5", "@DEFAULT_AUDIO_SINK@", &arg])
                    .env("LC_ALL", "C")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            if let Some((vol, muted)) = hw::get_sink_volume_state() {
                let _ = ui_tx.send_blocking(volume_payload(vol, muted, monitor_name, monitor_height));
            }
        }
        CoalescedOp::VolumeMute => {
            hw::toggle_volume_mute_sync();
            if let Some((vol, muted)) = hw::get_sink_volume_state() {
                let _ = ui_tx.send_blocking(volume_payload(vol, muted, monitor_name, monitor_height));
            }
        }
        CoalescedOp::MicMute => {
            hw::toggle_mic_mute_sync();
            if let Some((_vol, muted)) = hw::get_source_volume_state() {
                let _ = ui_tx.send_blocking(mic_mute_payload(muted, monitor_name, monitor_height));
            }
        }
        CoalescedOp::BrightnessDelta(delta) => {
            if !hw::has_backlight() {
                return;
            }
            let cur = hw::get_laptop_brightness() as i32;
            let target = clamp_brightness(cur + delta);
            let mut cmd = Command::new("timeout");
            cmd.args(["2", "brightnessctl"]);
            if let Some(ref dev) = hw::ctx().backlight.dev_name {
                cmd.args(["-d", dev]);
            }
            let _ = cmd
                .args(["-q", "s", &format!("{target}%")])
                .env("LC_ALL", "C")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();

            let _ = ui_tx.send_blocking(brightness_payload(target, monitor_name, monitor_height));
        }
        CoalescedOp::Custom { icon, message } => {
            let _ = ui_tx.send_blocking(OsdPayload {
                icon: classify_icon(&icon),
                label: Some(message),
                progress: None,
                value_text: None,
                muted: false,
                overdrive: false,
                monitor_name,
                monitor_height,
            });
        }
    }
}

pub fn init_osd_worker() -> async_channel::Receiver<OsdPayload> {
    let (ui_tx, ui_rx) = async_channel::unbounded::<OsdPayload>();
    let (cmd_tx, cmd_rx) = mpsc::channel::<OsdCommand>();

    let _ = OSD_TX.set(cmd_tx);

    thread::spawn(move || {
        while let Ok(first) = cmd_rx.recv() {
            let mut queued = Vec::new();
            while let Ok(next) = cmd_rx.try_recv() {
                queued.push(next);
            }
            for op in coalesce_commands(first, queued) {
                execute_op(op, &ui_tx);
            }
        }
    });

    ui_rx
}

pub fn dispatch_command(cmd: OsdCommand) {
    if let Some(tx) = OSD_TX.get() {
        let _ = tx.send(cmd);
    }
}

pub fn dispatch_custom(icon: String, message: String) {
    dispatch_command(OsdCommand::Custom { icon, message });
}

pub fn should_reuse_osd_window(
    current_has_progress: bool,
    current_monitor: Option<&str>,
    payload: &OsdPayload,
) -> bool {
    current_has_progress
        && payload.progress.is_some()
        && current_monitor == payload.monitor_name.as_deref()
}

pub struct OsdSlot {
    window: ApplicationWindow,
    monitor_name: Option<String>,
    has_progress: bool,
    container: gtk4::Box,
    icon_glyph: Label,
    icon_image: Image,
    label: Label,
    progress: ProgressBar,
    value_label: Label,
}

impl OsdSlot {
    pub fn create(app: &Application, payload: &OsdPayload) -> Self {
        let win = ApplicationWindow::builder().application(app).build();
        win.add_css_class("osd-window");
        win.init_layer_shell();
        win.set_namespace(Some("inerium-osd"));
        win.set_layer(Layer::Overlay);
        win.set_keyboard_mode(KeyboardMode::None);
        win.set_exclusive_zone(0);
        win.set_anchor(Edge::Bottom, true);
        win.set_anchor(Edge::Top, false);
        win.set_anchor(Edge::Left, false);
        win.set_anchor(Edge::Right, false);
        win.set_margin(Edge::Bottom, (payload.monitor_height * 18 / 100).clamp(80, 220));
        win.set_resizable(false);
        win.set_can_target(false);

        if let Some(ref target_name) = payload.monitor_name
            && let Some(display) = gdk4::Display::default()
        {
            let monitors = display.monitors();
            for i in 0..monitors.n_items() {
                if let Some(m) = monitors.item(i).and_downcast::<gdk4::Monitor>()
                    && m.connector().as_deref() == Some(target_name.as_str())
                {
                    win.set_monitor(Some(&m));
                    break;
                }
            }
        }

        win.connect_realize(|w| {
            if let Some(surface) = w.surface() {
                surface.set_input_region(Some(&gtk4::cairo::Region::create()));
                surface.connect_layout(|surf, _, _| {
                    surf.set_input_region(Some(&gtk4::cairo::Region::create()));
                });
            }
        });

        let container = gtk4::Box::new(Orientation::Horizontal, 12);
        container.add_css_class("osd-container");
        container.set_valign(Align::Center);
        container.set_can_target(false);

        let icon_glyph = Label::new(None);
        icon_glyph.add_css_class("osd-icon");
        icon_glyph.set_valign(Align::Center);
        icon_glyph.set_can_target(false);

        let icon_image = Image::new();
        icon_image.add_css_class("osd-icon");
        icon_image.set_pixel_size(20);
        icon_image.set_valign(Align::Center);
        icon_image.set_can_target(false);

        let label = Label::new(None);
        label.add_css_class("osd-label");
        label.set_valign(Align::Center);
        label.set_can_target(false);

        let progress = ProgressBar::new();
        progress.add_css_class("osd-progress");
        progress.set_valign(Align::Center);
        progress.set_hexpand(true);
        progress.set_can_target(false);

        let value_label = Label::new(None);
        value_label.add_css_class("osd-value");
        value_label.set_xalign(1.0);
        value_label.set_valign(Align::Center);
        value_label.set_can_target(false);

        container.append(&icon_glyph);
        container.append(&icon_image);
        container.append(&label);
        container.append(&progress);
        container.append(&value_label);

        win.set_child(Some(&container));

        let slot = Self {
            window: win,
            monitor_name: payload.monitor_name.clone(),
            has_progress: payload.progress.is_some(),
            container,
            icon_glyph,
            icon_image,
            label,
            progress,
            value_label,
        };
        slot.update(payload);
        slot.window.present();
        slot
    }

    pub fn update(&self, payload: &OsdPayload) {
        self.window
            .set_margin(Edge::Bottom, (payload.monitor_height * 18 / 100).clamp(80, 220));

        match &payload.icon {
            OsdIcon::Glyph(glyph) => {
                self.icon_glyph.set_text(glyph);
                self.icon_glyph.set_visible(true);
                self.icon_image.set_visible(false);
            }
            OsdIcon::Named(name) => {
                self.icon_image.set_icon_name(Some(name));
                self.icon_image.set_visible(true);
                self.icon_glyph.set_visible(false);
            }
        }

        match &payload.label {
            Some(text) => {
                self.label.set_text(text);
                self.label.set_visible(true);
            }
            None => {
                self.label.set_visible(false);
            }
        }

        match payload.progress {
            Some(frac) => {
                self.container.add_css_class("osd-bar");
                self.progress.set_fraction(frac.clamp(0.0, 1.0));
                self.progress.set_visible(true);
            }
            None => {
                self.container.remove_css_class("osd-bar");
                self.progress.set_visible(false);
            }
        }

        match &payload.value_text {
            Some(val) => {
                self.value_label.set_text(val);
                self.value_label.set_visible(true);
            }
            None => {
                self.value_label.set_visible(false);
            }
        }

        if payload.overdrive {
            self.container.add_css_class("osd-overdrive");
        } else {
            self.container.remove_css_class("osd-overdrive");
        }

        if payload.muted {
            self.container.add_css_class("osd-muted");
        } else {
            self.container.remove_css_class("osd-muted");
        }
    }

    pub fn can_update_in_place(&self, payload: &OsdPayload) -> bool {
        should_reuse_osd_window(self.has_progress, self.monitor_name.as_deref(), payload)
    }

    pub fn into_window(self) -> ApplicationWindow {
        self.window
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_reuse_osd_window() {
        let mut bar_payload = OsdPayload {
            icon: OsdIcon::Glyph("󰕾".to_string()),
            label: None,
            progress: Some(0.5),
            value_text: Some("50%".to_string()),
            overdrive: false,
            muted: false,
            monitor_name: Some("DP-1".to_string()),
            monitor_height: 1080,
        };
        assert!(should_reuse_osd_window(true, Some("DP-1"), &bar_payload));
        assert!(!should_reuse_osd_window(true, Some("HDMI-1"), &bar_payload));
        assert!(!should_reuse_osd_window(false, Some("DP-1"), &bar_payload));

        bar_payload.progress = None;
        bar_payload.value_text = None;
        bar_payload.label = Some("Muted".to_string());
        assert!(!should_reuse_osd_window(true, Some("DP-1"), &bar_payload));
        assert!(!should_reuse_osd_window(false, Some("DP-1"), &bar_payload));
    }

    #[test]
    fn test_coalesce_volume_series_and_mixed_directions() {
        let ops = coalesce_commands(
            OsdCommand::VolumeUp(5),
            vec![OsdCommand::VolumeUp(5), OsdCommand::VolumeDown(2)],
        );
        assert_eq!(ops, vec![CoalescedOp::VolumeDelta(8)]);
    }

    #[test]
    fn test_coalesce_volume_mute_barrier() {
        let ops = coalesce_commands(
            OsdCommand::VolumeUp(5),
            vec![
                OsdCommand::VolumeUp(5),
                OsdCommand::VolumeMute,
                OsdCommand::VolumeDown(3),
            ],
        );
        assert_eq!(
            ops,
            vec![
                CoalescedOp::VolumeDelta(10),
                CoalescedOp::VolumeMute,
                CoalescedOp::VolumeDelta(-3),
            ]
        );
    }

    #[test]
    fn test_coalesce_brightness_and_custom() {
        let ops = coalesce_commands(
            OsdCommand::BrightnessUp(10),
            vec![
                OsdCommand::BrightnessDown(4),
                OsdCommand::Custom {
                    icon: "notifications-symbolic".to_string(),
                    message: "First".to_string(),
                },
                OsdCommand::Custom {
                    icon: "󰂚".to_string(),
                    message: "Latest".to_string(),
                },
            ],
        );
        assert_eq!(
            ops,
            vec![
                CoalescedOp::BrightnessDelta(6),
                CoalescedOp::Custom {
                    icon: "󰂚".to_string(),
                    message: "Latest".to_string(),
                },
            ]
        );
    }

    #[test]
    fn test_classify_icon_named_vs_glyph() {
        assert_eq!(
            classify_icon("audio-volume-high-symbolic"),
            OsdIcon::Named("audio-volume-high-symbolic".to_string())
        );
        assert_eq!(
            classify_icon("kbd_backlight"),
            OsdIcon::Named("kbd_backlight".to_string())
        );
        assert_eq!(classify_icon("󰕾"), OsdIcon::Glyph("󰕾".to_string()));
        assert_eq!(classify_icon("ab"), OsdIcon::Glyph("ab".to_string()));
        assert_eq!(classify_icon("🔊"), OsdIcon::Glyph("🔊".to_string()));
    }

    #[test]
    fn test_volume_payload_variants() {
        let zero = volume_payload(0, false, Some("eDP-1".to_string()), 1080);
        assert_eq!(zero.icon, OsdIcon::Glyph("󰕿".to_string()));
        assert_eq!(zero.progress, Some(0.0));
        assert_eq!(zero.value_text.as_deref(), Some("0%"));
        assert!(!zero.overdrive);
        assert!(!zero.muted);

        let low = volume_payload(25, false, None, 1080);
        assert_eq!(low.icon, OsdIcon::Glyph("󰕿".to_string()));
        assert_eq!(low.progress, Some(0.25));

        let mid = volume_payload(50, false, None, 1080);
        assert_eq!(mid.icon, OsdIcon::Glyph("󰖀".to_string()));
        assert_eq!(mid.progress, Some(0.5));
        assert_eq!(mid.value_text.as_deref(), Some("50%"));
        assert!(!mid.overdrive);

        let high = volume_payload(80, false, None, 1080);
        assert_eq!(high.icon, OsdIcon::Glyph("󰕾".to_string()));
        assert_eq!(high.progress, Some(0.8));

        let full = volume_payload(100, false, None, 1080);
        assert_eq!(full.icon, OsdIcon::Glyph("󰕾".to_string()));
        assert_eq!(full.progress, Some(1.0));
        assert!(!full.overdrive);

        let over = volume_payload(125, false, None, 1080);
        assert_eq!(over.icon, OsdIcon::Glyph("󰕾".to_string()));
        assert_eq!(over.progress, Some(1.0));
        assert_eq!(over.value_text.as_deref(), Some("125%"));
        assert!(over.overdrive);
        assert!(!over.muted);

        let muted = volume_payload(125, true, None, 1080);
        assert_eq!(muted.icon, OsdIcon::Glyph("󰝟".to_string()));
        assert!(muted.muted);
        assert!(!muted.overdrive);
    }

    #[test]
    fn test_brightness_payload_variants() {
        let low = brightness_payload(20, Some("eDP-1".to_string()), 1200);
        assert_eq!(low.icon, OsdIcon::Glyph("󰃞".to_string()));
        assert_eq!(low.progress, Some(0.2));
        assert_eq!(low.value_text.as_deref(), Some("20%"));

        let med = brightness_payload(50, None, 1080);
        assert_eq!(med.icon, OsdIcon::Glyph("󰃟".to_string()));
        assert_eq!(med.progress, Some(0.5));

        let high = brightness_payload(90, None, 1080);
        assert_eq!(high.icon, OsdIcon::Glyph("󰃠".to_string()));
        assert_eq!(high.progress, Some(0.9));
    }

    #[test]
    fn test_mic_mute_payload_variants() {
        let muted = mic_mute_payload(true, None, 1080);
        assert_eq!(muted.icon, OsdIcon::Glyph("󰍭".to_string()));
        assert!(muted.label.is_some());
        assert_eq!(muted.progress, None);
        assert!(muted.muted);

        let active = mic_mute_payload(false, None, 1080);
        assert_eq!(active.icon, OsdIcon::Glyph("󰍬".to_string()));
        assert!(active.label.is_some());
        assert_eq!(active.progress, None);
        assert!(!active.muted);
    }
}
