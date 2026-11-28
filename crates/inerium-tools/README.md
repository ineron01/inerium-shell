# inerium-tools

High-performance native Rust micro-utilities and telemetry data providers for Waybar and desktop automation.

## Binaries
- `msi-fan-regulator`: EC RAM cooling manager for MSI Bravo 15 C7VE.
- `inerium-battery`: Hardware-agnostic sysfs battery & AC adapter monitor & toggle (`--waybar`, `--toggle`, `--tooltip`).
- `inerium-clock`: Clock & interactive calendar (`--waybar`, `--toggle`, `--next-month`, `--prev-month`).
- `inerium-hwmon`: Dynamic hwmon CPU temperature & RAM monitor (`--plain`, `--waybar`).
- `inerium-layout`: Hyprland keyboard layout tracker & switcher (`--waybar`, `--switch`).
- `inerium-network`: Direct kernel `getifaddrs()` network status (`--waybar`).
- `inerium-bluetooth`: Bluetooth status & toggle (`--waybar`).
- `inerium-hotspot`: Wi-Fi AP controller (`status`, `status-plain`, `toggle`).
- `inerium-clipboard`: Native Cliphist manager with ImageMagick thumbs.
- `inerium-dnd`: Mako DND & WirePlumber mute controller (`--waybar`, `--toggle`).
- `inerium-updates`: Arch & AUR update checker.
- `inerium-popup`: IPC client for `inerium-shell` daemon.
- `inerium-theme`: Single Source of Truth theme compiler & switcher with author attribution, GTK Libadwaita variables, hyprsunset display temperature harmonization, and user hooks (`~/.config/inerium/hooks.d/`).
- `hypr-ipc-bridge`: Hyprland 0.56+ Lua workspace compatibility bridge.
- `inerium-osd-watcher`: SwayOSD layout & inotify webcam watcher.
- `inerium-wallpaper`: Dynamic wallpaper setter for hyprpaper (`<IMAGE_PATH> [MONITOR|all] [--no-notify]`).

## Build & Install
```bash
cargo build --release -p inerium-tools
install -Dm755 target/release/inerium-ctl ~/.local/bin/inerium-ctl

# Multicall symlinks to inerium-ctl
for tool in hypr-ipc-bridge inerium-battery inerium-bluetooth inerium-clipboard \
    inerium-clock inerium-dnd inerium-hotspot inerium-hwmon inerium-layout \
    inerium-network inerium-osd-watcher inerium-popup inerium-updates \
    inerium-wallpaper inerium-theme; do
    ln -sfn inerium-ctl ~/.local/bin/"$tool"
done
ln -sfn inerium-wallpaper ~/.local/bin/set-wallpaper

# Optional MSI EC fan regulator (requires --features msi-ec)
cargo build --release -p inerium-tools --features msi-ec --bin msi-fan-regulator
sudo install -Dm755 target/release/msi-fan-regulator /usr/local/bin/msi-fan-regulator
sudo systemctl restart msi-fan-regulator.service
```
