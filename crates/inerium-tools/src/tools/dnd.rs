//! Inerium Dragon — Native Rust DND (Do Not Disturb) Controller
//! - Controls Mako notification daemon modes (dnd & do-not-disturb)
//! - WirePlumber / PipeWire mute for notification audio & Telegram Desktop

use std::process::Command;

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

    println!("{}", if is_dnd_active() { "on" } else { "off" });
}
