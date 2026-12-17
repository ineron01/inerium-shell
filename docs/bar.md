# Inerium Bar (`inerium-bar`)

`inerium-bar` is a native GTK4 Layer-Shell status bar (`org.inerium.bar`) designed for Hyprland. It runs with `GSK_RENDERER=cairo` by default to keep memory usage low, supports per-monitor windows and hotplug, horizontal (`top`/`bottom`) and vertical (`left`/`right`) orientations, live CSS/TOML reloading, Waybar-style format templates, and custom script modules.

---

## Running Standalone on Hyprland

`inerium-bar` works as a standalone Wayland panel on any Hyprland setup without `waybar`:

- **Via systemd user unit** (when installed via Inerium Shell):
  ```bash
  systemctl --user enable --now inerium-bar.service
  ```
- **Directly from Hyprland** (`hyprland.conf` / `autostart.lua`):
  ```ini
  exec-once = uwsm app -- inerium-bar
  ```
  Or directly in a terminal for testing:
  ```bash
  inerium-bar
  ```

Requires `xdg-desktop-portal` / Hyprland `HYPRLAND_INSTANCE_SIGNATURE` in the user session environment for `workspaces`, `window`, and `layout`.

---

## Configuration (`~/.config/inerium/bar.toml`)

All fields are optional (`#[serde(default)]`). Missing keys use built-in defaults, and numeric geometry values are clamped to safe bounds.

### Global Geometry (`[bar]`) and Zones

```toml
[bar]
position = "top"        # "top" | "bottom" | "left" | "right"
height = 32             # thickness in px (24..=64; width when left/right)
margin_top = 4          # 0..=32
margin_bottom = 4       # 0..=32
window_gap = 4          # signed offset between bar and tiled windows (-32..=32)
margin_x = 4            # horizontal / edge margin (0..=64)
spacing = 4             # gap between islands/modules (0..=24)
distro_icon = "auto"    # "auto" or preset id: cachyos, arch, arch-classic, endeavouros, manjaro, garuda, artix, archcraft, arcolinux, blackarch, tux

left   = ["launcher", "workspaces", "hwmon", "mpris"]
center = ["clock"]
right  = ["tray", "group/status", "group/session"]
```

---

## Built-in Modules (18)

| Module ID | Description |
|---|---|
| `launcher` | Distro glyph button (default LMB: `inerium-ctl launcher drun`, RMB: `inerium-ctl launcher clipboard`) |
| `workspaces` | Hyprland per-monitor workspaces + special scratchpad toggle + scroll switching |
| `window` | Active Hyprland window title & class via `socket2` (hides automatically when empty) |
| `hwmon` | CPU temperature, CPU load, and RAM usage (LMB toggles details, RMB opens `btop`) |
| `mpris` | Event-driven MPRIS2 media player status and playback controls |
| `clock` | Local time/date + Layer-Shell calendar popup (LMB: calendar, MMB: seconds, RMB: detailed date) |
| `tray` | Native StatusNotifierItem (SNI) system tray |
| `layout` | Active keyboard layout code + click-to-switch (`switchxkblayout`) |
| `audio` | PipeWire default sink volume/mute + scroll volume control |
| `network` | Ethernet / Wi-Fi link status and IP tooltip |
| `hotspot` | Wi-Fi hotspot state & toggle |
| `bluetooth` | BlueZ adapter & connected devices indicator |
| `battery` | Sysfs battery percentage, AC status, and smoothed ETA |
| `notifications` | Notification Center button with unread badge & RMB DND toggle |
| `dnd` | Dedicated Do-Not-Disturb toggle button |
| `control` | Control Center popup launcher |
| `power` | Power menu popup launcher |
| `spacer` | Flexible expanding gap (can appear multiple times across zones) |

---

## Per-Module Options (`[modules.<name>]`)

Every built-in module supports custom pointer/scroll actions and template formatting:

```toml
[modules.window]
title_max_len = 48
format = "{icon} {title}"
[modules.window.format_icons]
firefox = "󰈹"
kitty = "󰆍"
default = ""

[modules.clock]
show_seconds = true
detailed = false
format = "{icon} {time} · {date}"
on_click = "uwsm app -- gnome-calendar" # overrides default calendar popup if set

[modules.workspaces]
show_empty = false
persistent = [1, 2, 3, 4]
format = "{icon}"
[modules.workspaces.format_icons]
"1" = "一"
"2" = "二"
active = "●"
default = "○"

[modules.battery]
detailed = true
format = "{icon} {percent}%"
format-icons = ["󰁺", "󰁻", "󰁼", "󰁽", "󰁾", "󰁿", "󰂀", "󰂁", "󰂂", "󰁹"]

[modules.mpris]
title_max_len = 36
ignored_players = ["firefox"]
format = "{icon} {artist} — {title}"
```

### Supported Fields in `[modules.<name>]`

- `format`: Template string. When omitted, each module renders its built-in default layout.
- `format_icons` (alias `format-icons`): Either an ordered array of glyphs (mapped linearly `0..=100%` for `audio`, `battery`, `hwmon`) or a key-value table mapping states/names/classes/IDs to glyphs (`"default"` acts as fallback).
- `title_max_len`: Maximum character count for `mpris` (default `32`, `8..=120`) and `window` (default `48`, `8..=200`).
- `ignored_players`: Player short names or bus suffixes hidden by `mpris` (`playerctld` is always ignored).
- `show_seconds` / `detailed`: Initial display flags for `clock`, `hwmon`, and `battery`.
- `show_empty`: (`workspaces`, default `true`) Hide empty non-active workspaces when `false`.
- `persistent`: (`workspaces`) List of workspace IDs to keep visible even when empty.
- `on_click`, `on_click_right`, `on_click_middle`, `on_scroll_up`, `on_scroll_down`: Shell commands run via `sh -c`.

### Placeholders Reference

| Placeholder | Used by |
|---|---|
| `{icon}` | `clock`, `audio`, `battery`, `network`, `bluetooth`, `mpris`, `hwmon`, `window`, `workspaces` |
| `{text}` | Default formatted text fallback in all formatted modules |
| `{percent}` | `audio` (volume), `battery` (charge), `hwmon` (CPU load %) |
| `{title}` | `window`, `mpris` |
| `{artist}` | `mpris` |
| `{class}` | `window` |
| `{temp}` | `hwmon` (CPU temperature °C) |
| `{time}`, `{date}` | `clock` |
| `{id}`, `{name}`, `{count}` | `workspaces` (`{id}`, `{name}`, window `{count}`), `network` (`{name}` = interface), `bluetooth` (`{name}` = device, `{count}` = connected count) |

---

## Groups (`[groups.<name>]`)

Groups render multiple modules inside a single shared island container (`.group-island.group-<name>`):

```toml
[groups.status]
modules = ["layout", "audio", "network", "hotspot", "bluetooth", "battery"]

[groups.session]
modules = ["notifications", "control", "power"]
```

Reference a group in `left`, `center`, or `right` as `"group/<name>"`. Nested `group/...` tokens inside a group are ignored to prevent cycles.

---

## Custom Modules (`[custom.<id>]`)

Reference custom modules in zones as `"custom/<id>"`. They support static buttons, interval scripts, streaming scripts, and Waybar-compatible JSON output:

```toml
# 1. Static launcher button (empty exec)
[custom.screenshot]
format = "󰄀"
tooltip = "Area screenshot"
on_click = "uwsm app -- hypr-screenshot area"

# 2. Polled Waybar-compatible JSON module with signal refresh
[custom.weather]
exec = "my-weather-json"
interval = 600
return_type = "json"   # "text" (default) | "json"
signal = "weather"     # triggered via `signal weather` over bar IPC
format = "{text}"
on_click = "xdg-open https://wttr.in"
```

When `return_type = "json"`, each stdout line parses `{"text": "...", "tooltip": "...", "class": "..." | ["..."], "alt": "...", "percentage": 0..100}` and supports `{}` / `{text}` / `{alt}` / `{percentage}` in `format`. When `interval` is omitted or `0`, `exec` runs in streaming mode, updating on every line printed to stdout.

---

## Per-Monitor Overrides (`[outputs."<connector>"]`)

Override bar visibility, edge position, geometry, or zone layouts on individual Wayland outputs:

```toml
[outputs."HDMI-A-1"]
position = "bottom"
height = 36
center = ["clock", "window"]

[outputs."DP-2"]
enabled = false   # hides the panel on DP-2
```

These overrides can also be edited in **Inerium Settings → Panel → Per-monitor overrides (`[outputs.*]`)**.

---

## Styling (`~/.config/inerium/bar.css`)

`inerium-bar` loads base theme styles plus user overrides from `~/.config/inerium/bar.css` (watched live and reloaded automatically on save). Theme color variables from `~/.config/inerium/generated/theme-vars.css` (`@cc_bg`, `@cc_surface`, `@cc_surface_hover`, `@cc_fg`, `@cc_fg_bright`, `@cc_fg_muted`, `@cc_primary`, `@cc_line`, `@cc_red`, `@cc_amber`, `@cc_green`, etc.) are available directly in `bar.css`.

Common selectors:

- `window.bar-window`, `.bar-root`, `.bar-left`, `.bar-center`, `.bar-right`
- `.bar-island`, `.bar-item`, `.group-island`, `.group-status`, `.group-session`
- Module buttons: `.launcher-btn`, `.workspaces-island`, `.ws-btn` (`.active`, `.urgent`, `.empty`, `.special`), `.window-btn`, `.hwmon-btn` (`.warning`, `.critical`), `.mpris-btn` (`.playing`, `.paused`), `.clock-btn`, `.tray-box`, `.layout-btn`, `.audio-btn` (`.muted`), `.network-btn` (`.ethernet`, `.wifi`, `.connecting`, `.disconnected`), `.hotspot-btn` (`.active`), `.bluetooth-btn` (`.off`, `.connected`), `.battery-btn` (`.charging`, `.plugged`, `.warning`, `.critical`), `.notifications-btn` (`.has-unread`, `.on`), `.dnd-btn` (`.on`), `.control-btn`, `.power-btn`, `.custom-btn`, `.custom-<id>`

---

## IPC & CLI Control (`inerium-ctl bar`)

Control a running `inerium-bar` instance via `inerium-ctl bar` (or `inerium bar`):

```bash
inerium-ctl bar hide              # hide bar on all monitors (releases exclusive zone)
inerium-ctl bar show              # show bar on all monitors
inerium-ctl bar toggle            # toggle bar visibility on all monitors
inerium-ctl bar hide DP-1         # hide bar only on DP-1
inerium-ctl bar show DP-1         # show bar only on DP-1
inerium-ctl bar toggle DP-1       # toggle bar only on DP-1
inerium-ctl bar reload            # reload bar.toml
inerium-ctl bar reload-theme      # reload active theme & bar.css
```

The Unix domain socket at `$XDG_RUNTIME_DIR/inerium-bar.sock` also accepts single-line commands directly:
`hide`, `show`, `toggle`, `hide:<output>`, `show:<output>`, `toggle:<output>`, `reload-bar`, `reload-theme`, `reload-appearance`, `reload-locale`, `signal <name>`, and `refresh <module>`.
