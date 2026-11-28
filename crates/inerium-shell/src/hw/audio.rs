use std::process::Command;
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::thread;

static SINK_TX: OnceLock<Sender<u32>> = OnceLock::new();
static SOURCE_TX: OnceLock<Sender<u32>> = OnceLock::new();

fn spawn_volume_worker(target: &'static str) -> Sender<u32> {
    let (tx, rx) = channel::<u32>();
    thread::spawn(move || {
        while let Ok(mut pct) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                pct = newer;
            }
            let v = pct.clamp(0, 150) as f64 / 100.0;
            let _ = Command::new("wpctl")
                .args(["set-volume", target, &format!("{:.2}", v)])
                .output();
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

pub fn get_sink_volume_state() -> (u32, bool) {
    if let Ok(output) = Command::new("wpctl").env("LC_ALL", "C").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]).output() {
        let s = String::from_utf8_lossy(&output.stdout);
        let muted = s.contains("MUTED");
        let parts: Vec<&str> = s.split_whitespace().collect();
        if parts.len() >= 2
            && let Ok(val) = parts[1].parse::<f64>()
        {
            return ((val * 100.0).round() as u32, muted);
        }
        return (75, muted);
    }
    (75, false)
}

#[allow(dead_code)]
pub fn get_volume() -> u32 {
    get_sink_volume_state().0
}

#[allow(dead_code)]
pub fn is_volume_muted() -> bool {
    get_sink_volume_state().1
}

pub fn set_volume(pct: u32) {
    let tx = SINK_TX.get_or_init(|| spawn_volume_worker("@DEFAULT_AUDIO_SINK@"));
    let _ = tx.send(pct.clamp(0, 150));
}

pub fn toggle_volume_mute() {
    thread::spawn(|| {
        let ok = Command::new("swayosd-client")
            .args(["--output-volume", "mute-toggle"])
            .output()
            .is_ok_and(|o| o.status.success());
        if !ok {
            let _ = Command::new("wpctl")
                .args(["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
                .output();
        }
    });
}

pub fn get_source_volume_state() -> (u32, bool) {
    if let Ok(output) = Command::new("wpctl").env("LC_ALL", "C").args(["get-volume", "@DEFAULT_AUDIO_SOURCE@"]).output() {
        let s = String::from_utf8_lossy(&output.stdout);
        let muted = s.contains("MUTED");
        let parts: Vec<&str> = s.split_whitespace().collect();
        if parts.len() >= 2
            && let Ok(val) = parts[1].parse::<f64>()
        {
            return ((val * 100.0).round() as u32, muted);
        }
        return (100, muted);
    }
    (100, false)
}

#[allow(dead_code)]
pub fn get_mic_volume() -> u32 {
    get_source_volume_state().0
}

pub fn is_mic_muted() -> bool {
    get_source_volume_state().1
}

pub fn set_mic_volume(pct: u32) {
    let tx = SOURCE_TX.get_or_init(|| spawn_volume_worker("@DEFAULT_AUDIO_SOURCE@"));
    let _ = tx.send(pct.clamp(0, 150));
}

pub fn toggle_mic_mute() {
    thread::spawn(|| {
        let ok = Command::new("swayosd-client")
            .args(["--input-volume", "mute-toggle"])
            .output()
            .is_ok_and(|o| o.status.success());
        if !ok {
            let _ = Command::new("wpctl")
                .args(["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])
                .output();
        }
    });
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

        let clean_line = line.replace(['│', '├', '└', '─'], "");
        let trimmed = clean_line.trim();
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
        if trimmed == "Filters:" || trimmed == "Streams:" {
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
            let name = rest.split('[').next().unwrap_or(rest).trim().to_string();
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
    if let Ok(output) = Command::new("wpctl").env("LC_ALL", "C").arg("status").output() {
        let text = String::from_utf8_lossy(&output.stdout);
        return parse_wpctl_status(&text);
    }
    (Vec::new(), Vec::new())
}

#[allow(dead_code)]
pub fn list_audio_sinks() -> Vec<AudioSink> {
    list_audio_devices().0
}

pub fn set_default_sink(id: u32) {
    thread::spawn(move || {
        let _ = Command::new("wpctl").args(["set-default", &id.to_string()]).output();
    });
}

#[allow(dead_code)]
pub fn list_audio_sources() -> Vec<AudioSource> {
    list_audio_devices().1
}

pub fn set_default_source(id: u32) {
    thread::spawn(move || {
        let _ = Command::new("wpctl").args(["set-default", &id.to_string()]).output();
    });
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
}
