#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::thread;

use serde_json::Value;

static SINK_TX: OnceLock<Sender<u32>> = OnceLock::new();
static SOURCE_TX: OnceLock<Sender<u32>> = OnceLock::new();
static SINK_INPUT_VOL_TX: OnceLock<Sender<(u32, u32)>> = OnceLock::new();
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioAppStream {
    pub id: u32,
    pub name: String,
    pub media_name: Option<String>,
    pub volume: u32,
    pub muted: bool,
}

fn non_empty_prop<'a>(
    props: Option<&'a serde_json::Map<String, Value>>,
    key: &str,
) -> Option<&'a str> {
    props
        .and_then(|m| m.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub fn parse_pactl_sink_inputs_json(raw: &str) -> Vec<AudioAppStream> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };

    let mut streams = Vec::with_capacity(items.len());
    for item in items {
        let Some(id_u64) = item.get("index").and_then(Value::as_u64) else {
            continue;
        };
        let Ok(id) = u32::try_from(id_u64) else {
            continue;
        };

        let muted = item.get("mute").and_then(Value::as_bool).unwrap_or(false);
        let props = item.get("properties").and_then(Value::as_object);

        let name = non_empty_prop(props, "application.name")
            .or_else(|| non_empty_prop(props, "application.process.binary"))
            .or_else(|| non_empty_prop(props, "media.name"))
            .map(str::to_string)
            .unwrap_or_else(|| format!("App #{id}"));

        let media_name = non_empty_prop(props, "media.name")
            .filter(|m| {
                !m.eq_ignore_ascii_case(&name)
                    && !m.eq_ignore_ascii_case("Playback")
                    && !m.eq_ignore_ascii_case("AudioStream")
            })
            .map(str::to_string);

        let volume = item
            .get("volume")
            .and_then(Value::as_object)
            .and_then(|vol_map| {
                vol_map
                    .values()
                    .filter_map(|ch| {
                        ch.get("value_percent")
                            .and_then(Value::as_str)
                            .and_then(|s| s.trim().trim_end_matches('%').trim().parse::<u32>().ok())
                    })
                    .max()
            })
            .map(|v| v.clamp(0, 150))
            .unwrap_or(100);

        streams.push(AudioAppStream {
            id,
            name,
            media_name,
            volume,
            muted,
        });
    }

    streams.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    streams
}

pub fn list_sink_inputs() -> Vec<AudioAppStream> {
    let Ok(output) = Command::new("timeout")
        .args(["2", "pactl", "-f", "json", "list", "sink-inputs"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    parse_pactl_sink_inputs_json(&raw)
}

fn spawn_sink_input_volume_worker() -> Sender<(u32, u32)> {
    let (tx, rx) = channel::<(u32, u32)>();
    thread::spawn(move || {
        while let Ok((id, pct)) = rx.recv() {
            let mut latest = BTreeMap::new();
            latest.insert(id, pct.clamp(0, 150));
            while let Ok((next_id, next_pct)) = rx.try_recv() {
                latest.insert(next_id, next_pct.clamp(0, 150));
            }
            for (target_id, target_pct) in latest {
                let _ = Command::new("timeout")
                    .args([
                        "2",
                        "pactl",
                        "set-sink-input-volume",
                        &target_id.to_string(),
                        &format!("{target_pct}%"),
                    ])
                    .env("LC_ALL", "C.UTF-8")
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output();
            }
        }
    });
    tx
}

pub fn set_sink_input_volume(id: u32, pct: u32) {
    let tx = SINK_INPUT_VOL_TX.get_or_init(spawn_sink_input_volume_worker);
    let _ = tx.send((id, pct.clamp(0, 150)));
}

pub fn toggle_sink_input_mute_sync(id: u32) {
    let _ = Command::new("timeout")
        .args(["2", "pactl", "set-sink-input-mute", &id.to_string(), "toggle"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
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
    let _ = Command::new("timeout")
        .args(["2", "wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output();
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
    let _ = Command::new("timeout")
        .args(["2", "wpctl", "set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output();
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

    #[test]
    fn test_parse_pactl_sink_inputs_json_valid_fallbacks_and_sorting() {
        let sample = r#"[
            {
                "index": 42,
                "mute": false,
                "volume": {
                    "front-left": { "value_percent": " 65% " },
                    "front-right": { "value_percent": "80%" }
                },
                "properties": {
                    "application.name": "Firefox",
                    "media.name": "YouTube - Music"
                }
            },
            {
                "index": 12,
                "mute": true,
                "volume": {
                    "mono": { "value_percent": "175%" }
                },
                "properties": {
                    "application.name": "  ",
                    "application.process.binary": "mpv",
                    "media.name": "Playback"
                }
            },
            {
                "index": 7,
                "mute": false,
                "volume": {},
                "properties": {
                    "media.name": "Discord Voice"
                }
            },
            {
                "index": 99,
                "mute": false,
                "properties": {
                    "application.name": "AudioStream",
                    "media.name": "AudioStream"
                }
            },
            {
                "mute": false,
                "properties": {
                    "application.name": "MissingIndex"
                }
            }
        ]"#;

        let streams = parse_pactl_sink_inputs_json(sample);
        assert_eq!(
            streams,
            vec![
                AudioAppStream {
                    id: 99,
                    name: "AudioStream".to_string(),
                    media_name: None,
                    volume: 100,
                    muted: false,
                },
                AudioAppStream {
                    id: 7,
                    name: "Discord Voice".to_string(),
                    media_name: None,
                    volume: 100,
                    muted: false,
                },
                AudioAppStream {
                    id: 42,
                    name: "Firefox".to_string(),
                    media_name: Some("YouTube - Music".to_string()),
                    volume: 80,
                    muted: false,
                },
                AudioAppStream {
                    id: 12,
                    name: "mpv".to_string(),
                    media_name: None,
                    volume: 150,
                    muted: true,
                },
            ]
        );
    }

    #[test]
    fn test_parse_pactl_sink_inputs_json_fallback_app_id_and_invalid_inputs() {
        let no_props = r#"[{"index": 5, "mute": false, "volume": {"mono": {"value_percent": "125%"}}}]"#;
        assert_eq!(
            parse_pactl_sink_inputs_json(no_props),
            vec![AudioAppStream {
                id: 5,
                name: "App #5".to_string(),
                media_name: None,
                volume: 125,
                muted: false,
            }]
        );

        assert!(parse_pactl_sink_inputs_json("[]").is_empty());
        assert!(parse_pactl_sink_inputs_json("not json").is_empty());
        assert!(parse_pactl_sink_inputs_json("{}").is_empty());
    }
}
