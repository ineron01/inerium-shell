# Inerium Shell

<p align="center">
  <a href="https://github.com/ineron01/inerium-shell/actions/workflows/ci.yml"><img src="https://github.com/ineron01/inerium-shell/actions/workflows/ci.yml/badge.svg" alt="CI Quality Gate"></a>
  <a href="https://github.com/ineron01/inerium-shell/releases/latest"><img src="https://img.shields.io/github/v/release/ineron01/inerium-shell?color=blue&label=Release" alt="Latest Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-GPL--3.0--or--later-green.svg" alt="License: GPL-3.0"></a>
  <a href="https://archlinux.org"><img src="https://img.shields.io/badge/Arch%20Linux%20%2F%20CachyOS-Supported-1793d1?logo=archlinux" alt="Arch Linux / CachyOS"></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-2024%20Edition-dea584?logo=rust" alt="Rust 2024 Edition"></a>
</p>

[English](README.md) | [Русский](README.ru.md)

Universal CachyOS / Arch Linux desktop environment built around **Hyprland (Lua API)**, **Inerium Bar**, **Inerium Notify**, **Dolphin KIO**, and a native **Rust / GTK4** utility suite (Control Center, popups, native launcher `inerium-ctl launcher`, built-in OSD, and Settings) themed in the **Inerium Dragon** palette.

<p align="center">
  <img src="assets/preview/desktop.webp" alt="Inerium Desktop" width="100%" />
</p>

<p align="center">
  <img src="assets/preview/control_center.webp" alt="Control Center" width="32%" />
  <img src="assets/preview/appearance.webp" alt="Appearance & Themes" width="32%" />
  <img src="assets/preview/audio_menu.webp" alt="Audio Mixer" width="32%" />
</p>
<p align="center">
  <img src="assets/preview/network_menu.webp" alt="Network & Wi-Fi" width="32%" />
  <img src="assets/preview/power_menu.webp" alt="Power Menu" width="48%" />
  <img src="assets/preview/lockscreen.webp" alt="Lockscreen" width="16%" />
</p>

> [!NOTE]
> Showcase previews feature the developer's personal theme (**Ineron**). Inerium Desktop ships out-of-the-box with **Inerium Dragon** and provides popular bundled upstream palettes via `inerium-theme list`.

---

## Repository Structure

```
inerium-shell/
├── assets/                  # Default wallpapers, preview showcases, and greeter background
├── config/                  # Deployed desktop configurations symlinked/deployed via inerium init (~/.config/*)
├── crates/                  # Unified Rust workspace suite
│   ├── dolphin-converter/   # Fast document/media converter CLI with ONNX background removal
│   ├── inerium-bar/         # Native GTK4 Layer-Shell status bar, workspaces, calendar & tray
│   ├── inerium-greeter/     # Lightweight GTK4 login screen and session picker for greetd
│   ├── inerium-hw/          # Dynamic sysfs hardware discovery & battery/thermal telemetry
│   ├── inerium-i18n/        # Bilingual localization catalog (Russian / English)
│   ├── inerium-notifyd/     # Native GTK4 Layer-Shell notification daemon
│   ├── inerium-polkit/      # Native GTK4 Polkit authentication agent
│   ├── inerium-settings/    # Unified GTK4 settings center, theme/background studio & onboarding
│   ├── inerium-shell/       # Pure gtk4-rs Layer-Shell control center, popups & built-in OSD
│   ├── inerium-theme/       # Centralized theming engine, palette generator & token compiler
│   └── inerium-tools/       # Native CLI/IPC tools (`inerium-ctl`), telemetry providers & cooling regulator
├── docs/                    # Illustrated guides, keybindings, and module runbooks
├── local/                   # Helper scripts (`hypr-screenshot`, `inerium-browser`), Dolphin KIO servicemenus, desktop entry, and color schemes (packaged to `/usr/bin/` and `/usr/share/`)
├── packaging/               # Arch Linux `PKGBUILD` recipes
├── scripts/                 # Release tarball builder and CI helper scripts
├── system/                  # System-wide udev rules, greetd configs, and systemd units
├── themes/                  # Bundled color palettes (Kanagawa Dragon, Inerium Light, Tokyo Night, etc.)
└── bootstrap.sh             # One-command TTY bootstrap installer
```

---

## Installation & Quick Start

### 1. One-Line Bootstrap (Recommended for Arch / CachyOS)

Configures the `[inerium]` pacman repository, installs `inerium-shell-bin` (plus optional modules), and runs `inerium init`:

```bash
bash -c "$(curl -fsSL https://raw.githubusercontent.com/ineron01/inerium-shell/main/bootstrap.sh)"
```

- **Non-interactive:** append `-- -y` (installs `inerium-shell-bin`, plus `inerium-msi-cooling-bin` automatically on MSI hardware).
- **Dry-run:** append `-- --dry-run` to preview actions without modifying the system.

### 2. Manual `pacman` `[inerium]` Repository Setup

Add the `[inerium]` repository to `/etc/pacman.conf`:

```ini
[inerium]
SigLevel = Optional TrustAll
Server = https://ineron01.github.io/inerium-shell/$arch
```

Then install the base package and initialize user configs:

```bash
sudo pacman -Syu inerium-shell-bin
inerium init
```

Optional split packages:
- `inerium-greeter-bin`: Wayland `greetd` login greeter (enable with `sudo inerium greeter enable`)
- `inerium-converter-bin`: Fast Dolphin KIO media/document converter
- `inerium-novpn`: Network-namespace split-tunneling helper
- `inerium-msi-cooling-bin`: MSI laptop EC cooling and fan curve regulator (pair with `msi-ec-dkms-git` from AUR)

> **3-Zone Configuration Ownership & Management:**
> - **Zone A (System, `/usr/share/inerium-shell/` & `/usr/lib/systemd/user/`):** Package-owned immutable assets, defaults, and user units updated cleanly by `pacman`.
> - **Zone B (User-owned, `~/.config/`):** Hyprland, Inerium Bar (`bar.toml`/`bar.css`), Control Center (`control_center.toml`), Notifications (`notifications.toml`), Kitty, and themes are seeded once via `inerium init` (or `inerium sync`) and never overwritten on package upgrades.
> - **Zone C (Generated):** `~/.config/inerium/generated/` (`theme-vars.css`, `appearance.css`, `appearance.lua`, `colors.lua`) compiled automatically from your active theme and hardware.

### 3. Migration from legacy installation

1. Configure `[inerium]` (via `bootstrap.sh` or manually) and install the packages:
   ```bash
   sudo pacman -Syu inerium-shell-bin   # + any optional subpackages you used
   ```
2. Clean up legacy local shadows, verify/repair user services and configs, and re-enable the greeter if used:
   ```bash
   inerium check --fix
   sudo inerium greeter enable   # optional, if using inerium-greeter-bin
   ```

---

## Documentation & Guides

- **[Hotkeys, Gestures & Inerium Bar Tutorial](docs/keybindings.md)** ([Русская версия](docs/keybindings.ru.md)) — Complete guide for system navigation, window tiling, shortcuts, touchpad gestures, and Inerium Bar interactive features.
- **[Optional Modules & Add-ons Guide](docs/addons.md)** ([Русская версия](docs/addons.ru.md)) — Detailed documentation for MSI Cooling (`msi-ec` DKMS + fan regulator), and noVPN split-tunneling.
- **[Local Dev Mode Guide](docs/dev-mode.md)** — Switch between installed packages and freshly built workspace binaries/assets (`scripts/dev-mode.sh`, `idev`).

---

## Optional System Modules & `inerium` CLI

### Optional `[inerium]` Packages
- `inerium-greeter-bin`: **Inerium Greeter** — GTK4 Wayland login screen and session picker for `greetd`.
- `inerium-converter-bin`: **Dolphin Converter** — Context-menu audio, video, document, and PDF converter with optional AI background removal.
- `inerium-novpn`: **noVPN Split-Tunneling** — Run specific applications directly through physical network interfaces bypassing active VPNs.
- `inerium-msi-cooling-bin`: **MSI Cooling Regulator** — Thermal management daemon (`msi-fan-regulator`) applying custom fan curves on MSI laptops (requires `msi-ec-dkms-git` from AUR).

### `inerium` CLI Cheat Sheet
- `inerium init`: Seed initial user configs in `~/.config/` and enable user systemd units.
- `inerium update`: Update the system (`paru` / `yay` / `sudo pacman -Syu`) and run `inerium check`.
- `inerium check --fix`: Audit installation health, clean up legacy shadowing binaries, and repair user units.
- `inerium abi`: Check dynamic library (`ldd`) compatibility for installed Inerium binaries.
- `inerium status`: Show installation mode, version, Wayland session, active theme, and installed modules.
- `inerium greeter enable|status`: Configure `greetd` + `inerium-greeter` or inspect greeter status.
- `inerium distro [list|<name>|auto]`: View or select the distro icon shown in Inerium Bar.
- `inerium theme`: Manage active themes and regenerate tokens (see `inerium-theme` below).

---

## Settings Center & First-Login Onboarding (`inerium-settings`)

`inerium-settings` is the unified GTK4 configuration hub (also launched automatically on first login via `inerium-settings --autostart`) organized into 7 tabs:
1. **Displays:** Monitor resolution, refresh rate, scaling, positioning, and `monitors.lua` quick access.
2. **Appearance:** Theme gallery, **Theme Studio** (live token editor), **IneriumColorPicker**, **Background Studio** (wallpapers & procedural generator), **Cursors & Fonts**, and **Night Light** (`hyprsunset`).
3. **Panel:** **Inerium Bar** layout, module ordering, custom buttons (`bar.toml`/`bar.css`), **Notifications** (`notifications.toml`), and **Control Center** (`control_center.toml`) visibility/sliders.
4. **Input & Keybinds:** Keyboard layout, touchpad/mouse tuning, and interactive keybindings reference.
5. **Power & Hardware:** Power profiles, battery charge limits, and thermal/fan curve controls (on supported hardware).
6. **Modules:** Native **Optional Modules**, **noVPN**, **Cloud Storage** (`rclone` + `inerium-rclone@.service`), and **Quick Share** cards.
7. **System:** Health checks, `inerium` CLI diagnostics, and system defaults.

Re-run anytime from the application launcher or by running `inerium-settings`.


---

## Theme Engine & Custom Themes

Inerium Desktop includes a declarative, Single Source of Truth theme compiler and switcher (`inerium-theme`).

### Out-of-the-Box Themes
- **Inerium Light (`inerium-light`)**: Clean, modern neutral light theme with crisp contrast, white card surfaces (`#ffffff`), deep slate text (`#1e293b`), and standard 6500K daylight display temperature.
- **Kanagawa Dragon (`kanagawa-dragon`)**: Deep sumi-ink dark theme with warm dragon tones and subdued accents.

### Adaptive Control Center
- **Settings Button (`󰒓`) in Header**: Left-clicking opens **Inerium Settings** (`inerium-settings`). Right-clicking the icon instantly performs a quick dark ↔ light mode toggle.

### Adding Custom Themes
Save your custom theme as a TOML file in `~/.config/inerium/themes/<id>.toml`. You can generate a pristine commented template with:
```bash
inerium-theme new <id>
```
Or create it manually. The parser supports universal formats (`#hex`, `rgb(...)`, `rgba(...)`, `rgb(r g b / a)`) and automatically computes hover/active states, borders, and slider tones if omitted:

```toml
[theme]
id = "my-custom-theme"
name = "My Custom Theme"
author = "Your Name"
upstream = "https://github.com/your-username/my-theme"
variant = "dark" # "dark" or "light" (controls GTK/Portal system theme switch)
license = "MIT"
description = "A short description of your theme palette"

[typography]
font_ui = "Inter"                       # UI font family (GTK, Popups, Inerium Bar, Inerium Shell, Inerium Notify)
font_mono = "JetBrainsMono Nerd Font"   # Monospace font (Kitty, editors, terminals)
font_size = 11.0                        # Base UI font size (points)

[palette]
# Canvas and background layers (RGB or RGBA)
bg_canvas         = "rgba(24, 22, 22, 0.97)"
bg_surface        = "#221f1f"
# Optional surface states (automatically derived if omitted)
bg_surface_alt    = "#1c1a1a"
bg_surface_hover  = "#2d2a2a"
bg_surface_active = "#363434"

# Window borders and outlines
border_subtle     = "rgba(197, 201, 197, 0.10)"
border_active     = "#87a987"           # Primary active window border
border_active_secondary = "#8ba4b0"     # 45° Hyprland gradient second stop

# Typography colors
text_primary      = "#c5c9c5"
text_heading      = "#e6e2cc"
text_muted        = "#737c73"
text_subtle       = "#a6a69c"
text_inverted     = "#181616"

# Dedicated Control Center slider colors
slider_fill       = "#87a987"           # Volume & internal brightness scales
slider_fill_secondary = "#c4b28a"       # External DDC/CI monitor scale

# Accent colors
accent_primary    = "#87a987"
accent_green      = "#87a987"
accent_blue       = "#8ba4b0"
accent_amber      = "#c4b28a"
accent_red        = "#c4746e"
accent_aqua       = "#8ea4a2"
accent_purple     = "#8992a7"

shadow            = "rgba(0, 0, 0, 0.85)"
modal_backdrop    = "rgba(18, 16, 16, 0.48)"
slider_trough     = "rgba(197, 201, 197, 0.10)"
slider_thumb      = "#e6e2cc"

[display]
temperature = 6500 # Screen temperature in Kelvins (6500 for daylight, 5500 for warm paper)
```

### Bundled Themes (`themes/`)
In addition to the default dark and light themes (`kanagawa-dragon`, `inerium-light`), Inerium ships a collection of popular community palettes in `~/.config/inerium/themes/`:
- **Kanagawa Lotus (`kanagawa-lotus`)**: Warm unbleached aged-paper aesthetic (by rebelot) with automatic 5500K soft display temperature.
- **Kanagawa Wave (`kanagawa-wave`)**: Classic oceanic dark palette (by rebelot).
- **Tokyo Night (`tokyo-night`)**: Clean neon cyberpunk aesthetic (by folke).
- **Catppuccin Mocha (`catppuccin-mocha`)**: Soothing dark pastel palette.
- **Catppuccin Latte (`catppuccin-latte`)**: Warm light pastel palette.
- **Nord (`nord`)**: Arctic, north-bluish clean palette.
- **Gruvbox Dark (`gruvbox-dark`)**: Retro groove warm dark palette.
- **Dracula (`dracula`)**: Iconic gothic dark contrast palette.

A template for crafting your own theme is available at `~/.config/inerium/themes/template.toml.example`.

### CLI Commands
- `inerium-theme new <id>` — Scaffold a clean, fully-commented theme template in `~/.config/inerium/themes/<id>.toml`.
- `inerium-theme watch [id]` — Live monitor theme file changes for instant hot-reloading while editing in any text editor.
- `inerium-theme list [--json]` — List available themes in `~/.config/inerium/themes/` (`--json` for machine output).
- `inerium-theme set <id>` — Apply a theme by ID.
- `inerium-theme toggle` — Toggle between primary dark and light themes.
- `inerium-theme reload` — Reload and reapply active theme from current configuration.
- `inerium-theme current` — Print currently active theme ID.
- `inerium-theme status` — Output active theme metadata in JSON.

### User Hooks (`~/.config/inerium/hooks.d/`)
Any executable placed in `~/.config/inerium/hooks.d/` runs automatically after a theme switch, receiving the active theme variant (`dark` or `light`) and ID as arguments.

---

## License & Attribution

Inerium Shell is distributed under the [GNU General Public License v3.0 or later](LICENSE) (GPL-3.0-or-later).

- `crates/inerium-polkit` includes code derived from `soteria` (licensed under Apache-2.0, see `crates/inerium-polkit/LICENSE` and `NOTICE`).

