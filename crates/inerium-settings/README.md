# inerium-settings

GTK4 + VTE-4 onboarding and desktop customization wizard for Inerium Shell.

## Overview

`inerium-settings` is launched automatically upon first login (`inerium-settings --autostart`) or manually from the application launcher.

## Features

- **Displays & Layout:** Graphical monitor resolution, refresh rate, and positioning adjustments with direct «📝 Open config» editor button for `monitors.lua`.
- **Keybindings Quick-Access:** Direct «📝 Keybinds» editor shortcut for `keybinds.lua`.
- **Visual Theming:** Wallpaper selector and dynamic Theme Gallery with FlowBox preview cards for themes in `~/.config/inerium/themes/`.
- **Embedded Sign-in Terminals:** Integrates account sign-in steps (GitHub CLI, Google Drive rclone) directly inside embedded GTK4 terminal widgets (`vte4`) without spawning loose terminal windows.
