# inerium-shell

Pure `gtk4-rs` Layer-Shell popup daemon, Control Center, and built-in OSD for Hyprland.

## Architecture
- **Daemon:** `inerium-shell --daemon`
- **Askpass:** `inerium-askpass` standalone one-shot Layer-Shell password prompt
- **Socket:** `/run/user/<uid>/inerium-popups.sock`
- **Service:** `inerium-popups.service` (`systemd --user`)
- **Config:** `~/.config/inerium/control_center.toml`
- **Key Modules:**
  - `hw/`: `audio.rs`, `backlight.rs`, `network.rs`, `system.rs` (low-level `wpctl`, `nmcli`/`iw`, `rfkill`, `backlight`, and `battery` primitives provided by `inerium-hw`).
  - `views/`: `control_center/`, `launcher/`, `notifications.rs` (Notification Center), `audio.rs`, `network/`, `bluetooth.rs`, `media.rs`, `power.rs`, `osd.rs`, `osd_watchers.rs`.
  - `theme.rs`: Token-driven GTK4 CSS styling and live reload.
  - Cursor SafeZone tracking and batch Hyprland IPC geometry queries.

## Build & Check
```bash
cargo check -p inerium-shell -j 4
cargo build --release -p inerium-shell -j 4
```
