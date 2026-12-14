# inerium-polkit

Native Rust/GTK4 Polkit authentication agent with Inerium theme integration.

Based on [soteria](https://github.com/ImVaskel/soteria) by ImVaskel, licensed under the
Apache License 2.0 (see `LICENSE` and `NOTICE`). Modified for Inerium: pure `gtk4-rs` UI,
`~/.config/inerium/generated/theme-vars.css` live-reload theming (with legacy fallback), Hyprland integration and systemd user service.

## Architecture
- Service: `inerium-polkit.service` in `session.slice` (`systemd --user`).
- UI: Pure `gtk4-rs` (`ApplicationWindow`) reading `~/.config/inerium/generated/theme-vars.css` (with legacy fallback) and optional `~/.config/inerium-polkit/style.css` via `gio::FileMonitor`.
- D-Bus: Implements `org.freedesktop.PolicyKit1.AuthenticationAgent` via `zbus`.
- Secure memory: zeroizes password buffers with `zeroize`.
- Hyprland: Floating, centered, non-exclusive input grab.

## Build & Test
```bash
cargo build --release -p inerium-polkit -j 4
./target/release/inerium-polkit
```
