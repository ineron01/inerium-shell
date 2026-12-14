# Inerium Shell Development Guidelines

Guidelines and architectural principles for working on the Inerium Shell desktop environment and Rust workspace.

---

## 0. Workspace Invariants
- **Hardware Universality:** Public crates and configs must use vendor-agnostic sysfs/kernel ABIs, dynamic node discovery, and graceful fallbacks; vendor-specific quirks (`msi-ec`) belong strictly behind `--features msi-ec`.
- **UI Stack:** Use pure `gtk4-rs` for UI crates (no `relm4`); never perform blocking I/O on the GTK main thread.
- **Error Handling:** Enforce strict error handling in production code (`Result`/`Option`; no `unwrap`, `expect`, or `panic`).
- **Config Migrations & Layering:**
  - Read-only system base: `/usr/share/inerium-shell/` (`themes`, `rules.lua`).
  - Generated GUI/theme files: `~/.config/inerium/generated/` (`theme-vars.css`, `appearance.css`, `appearance.lua`, `colors.lua`).
  - User overrides: `~/.config/hypr/config/user.lua` and `~/.config/inerium/bar.css` (must check `!path.is_symlink()` and never overwrite user files).
  - `inerium sync` restores missing seed configs and regenerates active theme files without overwriting user overrides.
- **Shared Non-UI Crates:** `inerium-hw` (shared sync primitives: `audio`, `network`, `rfkill`, `battery`, `cooling`, `power`, `backlight`, `gpu`, `sysfs`), `libinerium_tools`, `inerium-theme`, and `inerium-i18n` must not depend on GTK, GLib, or Tokio.

---

## 1. Hyprland Lua Configuration Guidelines

### Architecture & Layout
- Entry point: `config/hypr/hyprland.lua`
- Core Modules: `config/variables.lua`, `config/environment.lua`, `config/autostart.lua`, `config/input.lua`, `config/keybinds.lua`, `config/monitors.lua`, `config/workspaces.lua`, `config/windowrules.lua`, `config/decorations.lua`, `config/animations.lua`, `config/misc.lua`
- Theme: `config/colors.lua` (Inerium Dragon palette)

### Architecture & Design Principles
1. **Public Repo Anonymization (Universal Defaults):**
   - Files in `inerium-shell` MUST remain completely hardware-agnostic and anonymized.
   - `monitors.lua` uses universal wildcard output: `hl.monitor({ output = "", mode = "preferred", position = "auto", scale = 1.0 })`.
   - `workspaces.lua` defines generic persistent workspaces (3 by default; reads `workspaces_count`, clamped to `1..10`).
   - Host-specific monitor models, refresh rates (e.g. `eDP-2` 144Hz), offsets, and multi-monitor layouts belong strictly in the local workstation config (`~/.config/hypr/config/`), never committed into the universal public repository.

2. **Formatting & Line Layout Standards:**
   - **Multi-line layout:** Used in `monitors.lua` and `input.lua` (vertical alignment of properties for rapid inspection and editing).
   - **Single-line compact layout:** Used in `windowrules.lua` (dense listing for fast visual scanning).
   - **Dynamic Workspaces:** `workspaces.lua` reads the configured workspace count from `~/.config/hypr/config/workspaces_count` and generates persistent rules in a concise loop (`for i = 1, count do ... end`).

3. **Clean Module Separation & Safe User Overrides:**
   - Never query `/sys/class/drm/` or run blocking shell commands (`io.popen`, `os.execute`) inside Lua configs.
   - User custom overrides belong strictly in `~/.config/hypr/config/user.lua` (loaded safely at the end of `hyprland.lua` via `pcall(require, "config.user")`), which is preserved across installer updates. Legacy fragmented `*_local.lua` overlay files are eliminated in favor of direct declarative configs and `user.lua`.

4. **Mandatory Engineering Rules:**
   - **Pre-flight Syntax Validation:** Always run `luac -p <file>` before reloading.
   - **Reload Command:** Reload using `hyprctl reload`.
   - **Application Launcher Prefix:** Prefix all graphical app bindings with `uwsm app --` for proper systemd session cgroups.

---

## 2. Inerium Shell Daemon (`crates/inerium-shell`)

### Architecture
- Pure `gtk4-rs` Layer-Shell daemon (without Relm4) managing popups (Control Center, Audio with per-app mixer in `views/audio.rs`, Network, BT, Media, Power, and Notification Center `views/notifications.rs`), built-in **OSD** (`views/osd.rs` + `views/osd_watchers.rs` for keyboard layout, lock-keys `Caps`/`Num`/`Scroll` evdev, & webcam inotify), and the native **Launcher** (`views/launcher/`, `inerium-ctl launcher <drun|window|clipboard|clipboard-images>` with `novpn ` prefix / `Shift+Enter` split-tunnel launch, built-in QWERTY <-> ЙЦУКЕН search + aliases, and PNG/JPEG/WebP thumbnails via the `image` crate).
- **Askpass Binary:** `inerium-askpass` (`src/bin/inerium-askpass.rs`) is a standalone one-shot `gtk4-rs` Layer-Shell password prompt (`NON_UNIQUE`, `KeyboardMode::Exclusive`) using `zeroize::Zeroizing` without storing secrets in the background daemon.
- Control Center configuration: `~/.config/inerium/control_center.toml`.
- IPC Client: `inerium-popup` / `inerium-ctl` (`launcher`, `osd`) communicates via Unix domain socket (`/run/user/<uid>/inerium-popups.sock`).
- Service: Managed via `inerium-popups.service` (`systemctl --user`).

### Engineering Guidelines
1. **SafeZone & Dismissal:** Retain pointer motion SafeZone tracking to ensure smooth dismissal without flickering.
2. **Dimension Constraints:** Popups must enforce maximum heights with `GtkScrolledWindow` to prevent stretching outside display bounds on high device counts.
3. **Quality & Validation:**
   ```bash
   cargo check --workspace --all-targets
   cargo clippy --workspace --all-targets -- -D warnings
   ```
4. **Reload Procedure:** Restart via `systemctl --user restart inerium-popups` after packaging/installation.

---

## 3. Inerium Bar (`crates/inerium-bar`)

### Architecture
- Native GTK4 Layer-Shell status bar (`org.inerium.bar`) with per-monitor windows, horizontal/vertical bar orientation (`top|bottom|left|right`), workspaces, interactive clock + calendar popover, built-in status modules (including Launcher defaulting to `inerium-ctl launcher drun` / `inerium-ctl launcher clipboard`, and event-driven `notifications` with unread badge & DND toggle), custom buttons, and SNI system tray.
- Runs with `GSK_RENDERER=cairo` by default to keep PSS/RSS low.
- Async D-Bus / SNI runtime (`tokio`, `zbus`, `system-tray`) is isolated inside `inerium-bar`.
- Configuration & Styling: `~/.config/inerium/bar.toml` and `~/.config/inerium/bar.css`.
- IPC Socket: `/run/user/<uid>/inerium-bar.sock`.

---

## 4. Inerium Tools (`crates/inerium-tools`)

### Architecture & Codebase
- Crate Type: Cargo workspace targeting lightweight native CLI/telemetry utilities and multicall dispatcher.
- Core Library: `libinerium_tools` (shared telemetry, IPC, formatters, hardware abstractions).
- **Multicall Dispatcher:** `inerium-ctl` — Single optimized binary handling commands via `argv[0]` symlink or explicit CLI subcommands (`launcher`, `osd`, `quick-share`, `screenshot-meta`, `dnd`, plus `toggle-rofi` compatibility alias; replacing `python3` in `hypr-screenshot`).
- Multicall Symlinks (7 packaged symlinks + `set-wallpaper`): `inerium`, `inerium-hotspot`, `inerium-updates`, `inerium-clipboard`, `inerium-popup`, `inerium-theme`, `inerium-wallpaper` (plus `set-wallpaper`; `inerium-dnd` is an `inerium-ctl` subcommand, not a packaged symlink).
- Hardware Regulator: `msi-fan-regulator` — Hardware-specific thermal curve regulator daemon built conditionally under `--features msi-ec`.

### Engineering & Output Protocol
1. **Non-blocking Execution:** Never perform unbounded I/O, heavy polling, or sleeping on the main execution thread. Use async tasks or event sockets.
2. **Quality & Lint Gate:** Always ensure clean compilation before packaging:
   ```bash
   cargo check --workspace --all-targets
   cargo clippy --workspace --all-targets -- -D warnings
   ```
3. **Packaging:** Distributed via `[inerium]` Arch packages (`inerium-shell-bin` / `inerium-msi-cooling-bin`); do not shadow system binaries in `~/.local/bin/` on packaged dev hosts.

---

## 5. Inerium Settings (`crates/inerium-settings`)
- **Permanent Sections:** Includes dedicated **noVPN**, **Cloud Storage** (`rclone` + `inerium-rclone@.service` mounts), **Quick Share**, **Cursors & Fonts**, **Notifications** (`notifications.toml`), and Hyprland border gradient controls.
- **Hardware-Conditional UI:** **MSI Cooling** section is hidden on non-MSI hosts.
- **Removed Legacy Onboarding:** `10-github` and `first-login.d/` have been removed from the repository.

---

## 6. Inerium Notification Daemon (`crates/inerium-notifyd`)
- Standalone GTK4 Layer-Shell notification daemon (`inerium-notify.service`, replacing `mako`), running with `GSK_RENDERER=cairo` by default.
- Exposes D-Bus `org.freedesktop.Notifications`, Unix IPC socket `/run/user/<uid>/inerium-notifyd.sock` (`status`, `list`, `set_dnd`, `toggle_dnd`, `dismiss`, `clear_all`, `mark_all_read`, `invoke_action`, `reload-theme`, `reload-appearance`, `reload-config`), and caches PNG thumbnails in `$XDG_RUNTIME_DIR/inerium-notifyd-icons`.
- Configuration: `~/.config/inerium/notifications.toml` (`history_enabled`, `max_history`), managed via the **Notifications** card in `inerium-settings` (`Panel` tab).
