# inerium-tools

High-performance native Rust CLI utilities, IPC dispatchers, and telemetry providers for Inerium Shell and Inerium Bar.

## Binaries
- `inerium-ctl`: Multicall dispatcher (`launcher`, `osd`, `quick-share`, `screenshot-meta`, `dnd`, `toggle-rofi` compatibility alias) and applet host.
- `msi-fan-regulator`: EC RAM cooling manager for MSI laptops (requires `--features msi-ec`).

## Multicall Applets (symlinks to `inerium-ctl`)
- `inerium`: Core CLI (`init`, `sync`, `update`, `check`, `abi`, `status`, `greeter`, `distro`, `theme`).
- `inerium-hotspot`: Wi-Fi AP controller (`status`, `status-plain`, `toggle`).
- `inerium-updates`: Arch & AUR update checker.
- `inerium-clipboard`: Native `inerium-shell` launcher dispatcher + screenshot metadata registry.
- `inerium-popup`: IPC client for `inerium-shell` daemon.
- `inerium-theme`: Single Source of Truth theme compiler & switcher with author attribution, GTK Libadwaita variables, and user hooks (`~/.config/inerium/hooks.d/`).
- `inerium-wallpaper` (`set-wallpaper`): Dynamic wallpaper setter for hyprpaper (`<IMAGE_PATH> [MONITOR|all] [--no-notify]`).

Note: `inerium-dnd` (controlling `inerium-notifyd` DND & WirePlumber mute) is invoked via `inerium-ctl dnd` rather than a packaged `/usr/bin` symlink.

## Build & Check
```bash
cargo check -p inerium-tools -j 4
cargo build --release -p inerium-tools -j 4

# Optional MSI EC fan regulator (requires --features msi-ec)
cargo build --release -p inerium-tools --features msi-ec --bin msi-fan-regulator -j 4
```
