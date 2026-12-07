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
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::thread;

static SINK_TX: OnceLock<Sender<u32>> = OnceLock::new();
static SOURCE_TX: OnceLock<Sender<u32>> = OnceLock::new();
static AUDIO_CMD_TX: OnceLock<Sender<AudioCmd>> = OnceLock::new();

enum AudioCmd {
    ToggleSinkMute,
    ToggleSourceMute,
    SetDefaultSink(u32),
    SetDefaultSource(u32),
}

fn spawn_volume_worker(target: &'static str) -> Sender<u32> {
    let (tx, rx) = channel::<u32>();
    thread::spawn(move || {
        while let Ok(mut pct) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                pct = newer;
            }
            let v = pct.clamp(0, 150) as f64 / 100.0;
            let _ = Command::new("timeout")
                .args(["2", "wpctl", "set-volume", target, &format!("{:.2}", v)])
                .env("LC_ALL", "C.UTF-8")
                .stdin(Stdio::null())
                .output();
        }
    });
    tx
}

fn spawn_cmd_worker() -> Sender<AudioCmd> {
    let (tx, rx) = channel::<AudioCmd>();
    thread::spawn(move || {
        while let Ok(cmd) = rx.recv() {
            match cmd {
                AudioCmd::ToggleSinkMute => toggle_volume_mute_sync(),
                AudioCmd::ToggleSourceMute => toggle_mic_mute_sync(),
                AudioCmd::SetDefaultSink(id) => set_default_sink_sync(id),
                AudioCmd::SetDefaultSource(id) => set_default_source_sync(id),
            }
        }
    });
    tx
}

#[derive(Clone, Debug)]
pub struct AudioDevice {
    pub id: u32,
    pub name: String,
    pub is_default: bool,
}

pub type AudioSink = AudioDevice;
pub type AudioSource = AudioDevice;

fn parse_wpctl_volume_output(output: &std::process::Output) -> Option<(u32, bool)> {
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&output.stdout);
    let muted = s.contains("MUTED");
    if let Some(part) = s.split_whitespace().nth(1)
        && let Ok(val) = part.parse::<f64>()
    {
        return Some(((val * 100.0).round() as u32, muted));
    }
    None
}

pub fn get_sink_volume_state() -> Option<(u32, bool)> {
    let output = Command::new("timeout")
        .args(["2", "wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    parse_wpctl_volume_output(&output)
}

#[allow(dead_code)]
pub fn get_volume() -> u32 {
    get_sink_volume_state().map(|v| v.0).unwrap_or(75)
}

#[allow(dead_code)]
pub fn is_volume_muted() -> bool {
    get_sink_volume_state().map(|v| v.1).unwrap_or(false)
}

pub fn set_volume(pct: u32) {
    let tx = SINK_TX.get_or_init(|| spawn_volume_worker("@DEFAULT_AUDIO_SINK@"));
    let _ = tx.send(pct.clamp(0, 150));
}

pub fn toggle_volume_mute_sync() {
    let ok = Command::new("timeout")
        .args(["2", "swayosd-client", "--output-volume", "mute-toggle"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        let _ = Command::new("timeout")
            .args(["2", "wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
            .env("LC_ALL", "C.UTF-8")
            .stdin(Stdio::null())
            .output();
    }
}

pub fn toggle_volume_mute() {
    let tx = AUDIO_CMD_TX.get_or_init(spawn_cmd_worker);
    let _ = tx.send(AudioCmd::ToggleSinkMute);
}

pub fn get_source_volume_state() -> Option<(u32, bool)> {
    let output = Command::new("timeout")
        .args(["2", "wpctl", "get-volume", "@DEFAULT_AUDIO_SOURCE@"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    parse_wpctl_volume_output(&output)
}

#[allow(dead_code)]
pub fn get_mic_volume() -> u32 {
    get_source_volume_state().map(|v| v.0).unwrap_or(100)
}

pub fn is_mic_muted() -> bool {
    get_source_volume_state().map(|v| v.1).unwrap_or(false)
}

pub fn set_mic_volume(pct: u32) {
    let tx = SOURCE_TX.get_or_init(|| spawn_volume_worker("@DEFAULT_AUDIO_SOURCE@"));
    let _ = tx.send(pct.clamp(0, 150));
}

pub fn toggle_mic_mute_sync() {
    let ok = Command::new("timeout")
        .args(["2", "swayosd-client", "--input-volume", "mute-toggle"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        let _ = Command::new("timeout")
            .args(["2", "wpctl", "set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])
            .env("LC_ALL", "C.UTF-8")
            .stdin(Stdio::null())
            .output();
    }
}

pub fn toggle_mic_mute() {
    let tx = AUDIO_CMD_TX.get_or_init(spawn_cmd_worker);
    let _ = tx.send(AudioCmd::ToggleSourceMute);
}

pub fn parse_wpctl_status(text: &str) -> (Vec<AudioSink>, Vec<AudioSource>) {
    let mut sinks = Vec::new();
    let mut sources = Vec::new();
    let mut in_audio = false;
    let mut in_sinks = false;
    let mut in_sources = false;

    for line in text.lines() {
        if line.starts_with("Audio") {
            in_audio = true;
            continue;
        } else if line.starts_with("Video") || line.starts_with("Settings") {
            in_audio = false;
            in_sinks = false;
            in_sources = false;
            continue;
        }
        if !in_audio {
            continue;
        }

        let clean_line = line.replace(['│', '├', '└', '─', '|', '+', '`'], "");
        let trimmed = clean_line.trim().trim_start_matches('-').trim();
        if trimmed.is_empty() {
            continue;
        }

        if trimmed == "Sinks:" {
            in_sinks = true;
            in_sources = false;
            continue;
        }
        if trimmed == "Sources:" {
            in_sources = true;
            in_sinks = false;
            continue;
        }
        if trimmed.ends_with(':') {
            in_sinks = false;
            in_sources = false;
            continue;
        }

        let is_default = trimmed.starts_with('*');
        let clean = trimmed.trim_start_matches('*').trim();
        let mut parts = clean.splitn(2, '.');
        if let (Some(id_str), Some(rest)) = (parts.next(), parts.next())
            && let Ok(id) = id_str.trim().parse::<u32>()
        {
            let raw_name = match rest.rsplit_once("[vol:") {
                Some((before, _)) => before,
                None => rest,
            };
            let name = raw_name.trim().to_string();
            if in_sinks {
                sinks.push(AudioSink {
                    id,
                    name,
                    is_default,
                });
            } else if in_sources {
                sources.push(AudioSource {
                    id,
                    name,
                    is_default,
                });
            }
        }
    }
    (sinks, sources)
}

pub fn list_audio_devices() -> (Vec<AudioSink>, Vec<AudioSource>) {
    if let Ok(output) = Command::new("timeout")
        .args(["2", "wpctl", "status"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        return parse_wpctl_status(&text);
    }
    (Vec::new(), Vec::new())
}

#[allow(dead_code)]
pub fn list_audio_sinks() -> Vec<AudioSink> {
    list_audio_devices().0
}

pub fn set_default_sink_sync(id: u32) {
    let _ = Command::new("timeout")
        .args(["2", "wpctl", "set-default", &id.to_string()])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output();
}

#[allow(dead_code)]
pub fn set_default_sink(id: u32) {
    let tx = AUDIO_CMD_TX.get_or_init(spawn_cmd_worker);
    let _ = tx.send(AudioCmd::SetDefaultSink(id));
}

#[allow(dead_code)]
pub fn list_audio_sources() -> Vec<AudioSource> {
    list_audio_devices().1
}

pub fn set_default_source_sync(id: u32) {
    let _ = Command::new("timeout")
        .args(["2", "wpctl", "set-default", &id.to_string()])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output();
}

#[allow(dead_code)]
pub fn set_default_source(id: u32) {
    let tx = AUDIO_CMD_TX.get_or_init(spawn_cmd_worker);
    let _ = tx.send(AudioCmd::SetDefaultSource(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_wpctl_status_with_video_device_name() {
        let sample = "\
Audio
 ├─ Devices:
 │      42. Built-in Audio [alsa]
 ├─ Sinks:
 │  *   45. USB Video Device Analog Stereo [vol: 0.80]
 │      46. Headphones [vol: 1.00]
 ├─ Sources:
 │  *   47. USB Video Device Analog Stereo [vol: 0.90]
 │      48. Mic [vol: 1.00]
 └─ Streams:
Video
 ├─ Devices:
Settings
";
        let (sinks, sources) = parse_wpctl_status(sample);
        assert_eq!(sinks.len(), 2);
        assert_eq!(sinks[0].name, "USB Video Device Analog Stereo");
        assert!(sinks[0].is_default);
        assert_eq!(sinks[1].name, "Headphones");
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].name, "USB Video Device Analog Stereo");
        assert!(sources[0].is_default);
        assert_eq!(sources[1].name, "Mic");
    }

    #[test]
    fn test_parse_wpctl_status_endpoints_brackets_and_ascii_tree() {
        let sample = "\
Audio
 |- Devices:
 |      42. Built-in Audio [alsa]
 |- Sinks:
 |  *   50. USB DAC [Pro Edition] [vol: 0.65]
 |      51. HDMI [Monitor] [vol: 1.00 MUTED]
 |- Sink endpoints:
 |      52. playback [vol: 1.00]
 |- Sources:
 |  *   60. Studio Mic [Cardioid] [vol: 0.90]
 |- Source endpoints:
 |      61. capture [vol: 1.00]
 `- Streams:
";
        let (sinks, sources) = parse_wpctl_status(sample);
        assert_eq!(sinks.len(), 2);
        assert_eq!(sinks[0].id, 50);
        assert_eq!(sinks[0].name, "USB DAC [Pro Edition]");
        assert!(sinks[0].is_default);
        assert_eq!(sinks[1].id, 51);
        assert_eq!(sinks[1].name, "HDMI [Monitor]");
        assert!(!sinks[1].is_default);

        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].id, 60);
        assert_eq!(sources[0].name, "Studio Mic [Cardioid]");
        assert!(sources[0].is_default);
    }
}
