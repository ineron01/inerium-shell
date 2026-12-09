# inerium-settings

Unified GTK4 + VTE-4 settings center and first-login onboarding wizard for Inerium Shell.

## Overview

`inerium-settings` is launched automatically upon first login (`inerium-settings --autostart`) or manually from the application launcher / Control Center (`inerium-settings [--tab <name>]`).

## Tabs

- **Displays (`displays`):** Graphical monitor resolution, refresh rate, scaling, and positioning with quick access to `monitors.lua`.
- **Appearance (`appearance`):** Theme gallery, **Theme Studio**, **IneriumColorPicker**, **Background Studio** (wallpapers & procedural generator), and **Night Light** (`hyprsunset`).
- **Panel (`panel`):** **Inerium Bar** module layout, custom buttons (`bar.toml` / `bar.css`), and **Control Center** (`control_center.toml`) settings.
- **Input & Keybinds (`input`):** Keyboard layout, touchpad/mouse tuning, and interactive keybindings reference (`keybinds.lua`).
- **Power & Hardware (`power`):** Power profiles, battery charge limits, and thermal/fan controls.
- **Modules (`modules`):** Optional add-on status and embedded VTE-4 sign-in terminals (GitHub CLI, Google Drive `rclone`, No-VPN routing).
- **System (`system`):** Installation health checks, diagnostics, and system defaults.
