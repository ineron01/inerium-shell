//! Inerium Dragon — Native Rust DND (Do Not Disturb) Watcher & Controller for Waybar
//! - Instant state sync via PidRegistry & SelfPipe (SIGUSR1)
//! - Controls Mako notification daemon modes (dnd & do-not-disturb)
//! - WirePlumber / PipeWire mute for notification audio & Telegram Desktop
//! - Waybar streaming JSON format

use std::io::{self, Write};
use std::process::Command;

use inerium_i18n::tr;
use inerium_tools::format::escape_json;
use inerium_tools::ipc::{PidRegistry, SelfPipe};

fn dnd_registry() -> PidRegistry {
    PidRegistry::new("dnd")
}

pub fn is_dnd_active() -> bool {
    if let Ok(output) = Command::new("makoctl").arg("mode").output() {
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let l = line.trim();
            if l == "dnd" || l == "do-not-disturb" {
                return true;
            }
        }
    }
    false
}

fn set_dnd_audio_mute(mute: bool) {
    let mute_str = if mute { "true" } else { "false" };

    // 1. Configure WirePlumber route-settings metadata for media.role:Notification
    let notif_json = format!(
        "{{\"mute\":{}, \"volume\":1.000000, \"channelMap\":[\"UNK\", \"UNK\"], \"channelVolumes\":[1.000000, 1.000000]}}",
        mute_str
    );
    let _ = Command::new("pw-metadata")
        .args([
            "-n",
            "route-settings",
            "0",
            "restore.stream.Output/Audio.media.role:Notification",
            &notif_json,
            "Spa:String:JSON",
        ])
        .output();

    // 2. Mute/unmute active notification sink-inputs via pactl if any stream with media.role:Notification is currently playing
    if let Ok(out) = Command::new("pactl").env("LC_ALL", "C").args(["list", "sink-inputs"]).output() {
        let text = String::from_utf8_lossy(&out.stdout);
        let mut cur_id: Option<String> = None;
        let mute_flag = if mute { "1" } else { "0" };

        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("Sink Input #") {
                cur_id = trimmed.strip_prefix("Sink Input #").map(|s| s.to_string());
            } else if trimmed.contains("media.role = \"Notification\"")
                && let Some(ref id) = cur_id
            {
                let _ = Command::new("pactl")
                    .args(["set-sink-input-mute", id, mute_flag])
                    .output();
            }
        }
    }
}

fn set_gsettings_dnd(dnd_active: bool) {
    let show_banners = if dnd_active { "false" } else { "true" };
    let _ = Command::new("gsettings")
        .args(["set", "org.gnome.desktop.notifications", "show-banners", show_banners])
        .output();
}

pub fn toggle_dnd() {
    let currently_active = is_dnd_active();
    let next_active = !currently_active;

    if next_active {
        match Command::new("makoctl")
            .args(["mode", "-a", "dnd", "-a", "do-not-disturb"])
            .output()
        {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                eprintln!(
                    "inerium-dnd: makoctl failed ({}): {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr).trim()
                );
                return;
            }
            Err(e) => {
                eprintln!("inerium-dnd: failed to execute makoctl: {}", e);
                return;
            }
        }
        set_dnd_audio_mute(true);
        set_gsettings_dnd(true);
    } else {
        match Command::new("makoctl")
            .args(["mode", "-r", "dnd", "-r", "do-not-disturb"])
            .output()
        {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                eprintln!(
                    "inerium-dnd: makoctl failed ({}): {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr).trim()
                );
                return;
            }
            Err(e) => {
                eprintln!("inerium-dnd: failed to execute makoctl: {}", e);
                return;
            }
        }
        set_dnd_audio_mute(false);
        set_gsettings_dnd(false);
    }

    let _ = inerium_tools::bar::send_bar_command("refresh dnd");
}

pub fn notify_dnd() {
    let _ = inerium_tools::bar::send_bar_command("refresh dnd");
}

fn format_output(dnd: bool) -> String {
    let (icon, class, tooltip) = if dnd {
        (
            "󰂛",
            "on",
            tr(
                "Notifications: Disabled (Do Not Disturb)\nLMB / RMB: Enable notifications",
                "Уведомления: выключены (Не беспокоить)\nЛКМ / ПКМ: Включить уведомления",
            ),
        )
    } else {
        (
            "󰂚",
            "off",
            tr(
                "Notifications: Enabled\nLMB / RMB: Disable notifications (Do Not Disturb)",
                "Уведомления: включены\nЛКМ / ПКМ: Выключить уведомления (Не беспокоить)",
            ),
        )
    };

    format!(
        "{{\"text\":\"{}\",\"tooltip\":\"{}\",\"class\":\"{}\"}}",
        escape_json(icon),
        escape_json(tooltip),
        class
    )
}

pub fn run(args: &[String]) {
    if args.iter().any(|a| a == "--toggle" || a == "toggle") {
        toggle_dnd();
        let cur = is_dnd_active();
        println!("{}", if cur { "on" } else { "off" });
        return;
    }

    if args.iter().any(|a| a == "--notify" || a == "notify") {
        notify_dnd();
        return;
    }

    if args.iter().any(|a| a == "--status" || a == "status") {
        println!("{}", if is_dnd_active() { "on" } else { "off" });
        return;
    }

    // Streaming mode for Waybar
    let reg = dnd_registry();
    let _guard = reg.register();

    let self_pipe = match SelfPipe::new() {
        Ok(sp) => sp,
        Err(e) => {
            eprintln!("Failed to initialize self pipe: {e}");
            return;
        }
    };

    let stdout = io::stdout();
    let mut handle = stdout.lock();

    let current_state = is_dnd_active();
    let initial = format_output(current_state);
    if writeln!(handle, "{}", initial).is_err() || handle.flush().is_err() {
        return;
    }
    let mut last_output = initial;

    loop {
        // Wait for SIGUSR1 notification or fallback poll every 15 seconds
        if self_pipe.wait_event(15000) {
            inerium_i18n::Lang::reinit();
        }

        let new_state = is_dnd_active();
        let current = format_output(new_state);
        if current != last_output {
            if writeln!(handle, "{}", current).is_err() || handle.flush().is_err() {
                break;
            }
            last_output = current;
        }
    }
}
