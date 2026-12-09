# inerium-tools

High-performance native Rust CLI utilities, IPC dispatchers, and telemetry providers for Inerium Shell and Inerium Bar.

## Binaries
- `inerium-ctl`: Multicall dispatcher (`notify`, `toggle-rofi`, `osd`) and applet host.
- `msi-fan-regulator`: EC RAM cooling manager for MSI laptops (requires `--features msi-ec`).

## Multicall Applets (symlinks to `inerium-ctl`)
- `inerium`: Core CLI (`init`, `update`, `check`, `abi`, `status`, `greeter`, `distro`, `theme`).
- `inerium-battery`: Hardware-agnostic sysfs battery & AC adapter monitor & toggle.
- `inerium-bluetooth`: Bluetooth status & toggle.
- `inerium-clock`: Clock & date formatter.
- `inerium-dnd`: Mako DND & WirePlumber mute controller.
- `inerium-hotspot`: Wi-Fi AP controller (`status`, `status-plain`, `toggle`).
- `inerium-hwmon`: Dynamic hwmon CPU temperature & RAM monitor.
- `inerium-layout`: Hyprland keyboard layout tracker & switcher.
- `inerium-network`: Direct kernel `getifaddrs()` network status.
- `inerium-updates`: Arch & AUR update checker.
- `inerium-clipboard`: Native Cliphist manager with ImageMagick thumbs.
- `inerium-popup`: IPC client for `inerium-shell` daemon.
- `inerium-theme`: Single Source of Truth theme compiler & switcher with author attribution, GTK Libadwaita variables, hyprsunset display temperature harmonization, and user hooks (`~/.config/inerium/hooks.d/`).
- `inerium-wallpaper` (`set-wallpaper`): Dynamic wallpaper setter for hyprpaper (`<IMAGE_PATH> [MONITOR|all] [--no-notify]`).

## Build & Check
```bash
cargo check -p inerium-tools -j 4
cargo build --release -p inerium-tools -j 4

# Optional MSI EC fan regulator (requires --features msi-ec)
cargo build --release -p inerium-tools --features msi-ec --bin msi-fan-regulator -j 4
```
