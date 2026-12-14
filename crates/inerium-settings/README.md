# inerium-settings

Unified GTK4 + VTE-4 settings center and first-login onboarding wizard for Inerium Shell.

## Overview

`inerium-settings` is launched automatically upon first login (`inerium-settings --autostart`) or manually from the application launcher / Control Center (`inerium-settings [--tab <name>]`).

## Tabs

- **Displays (`displays`):** Graphical monitor resolution, refresh rate, scaling, and positioning with quick access to `monitors.lua`.
- **Appearance (`appearance`):** Theme gallery, **Theme Studio**, **IneriumColorPicker**, **Background Studio** (wallpapers & procedural generator), **Cursors & Fonts**, active border gradient, and **Night Light** (`hyprsunset`).
- **Panel (`panel`):** **Inerium Bar** module layout, custom buttons (`bar.toml` / `bar.css`), **Notifications** (`notifications.toml`), and **Control Center** (`control_center.toml`) settings.
- **Input & Keybinds (`input`):** Keyboard layout, touchpad/mouse tuning, and interactive keybindings reference (`keybinds.lua`).
- **Power & Hardware (`power`):** Power profiles, battery charge limits, and thermal/fan controls.
- **Modules (`modules`):** Native **Optional Modules**, **noVPN**, **Cloud Storage** (`rclone` + `inerium-rclone@.service`), and **Quick Share** cards.
- **System (`system`):** Installation health checks, diagnostics, and system defaults.
