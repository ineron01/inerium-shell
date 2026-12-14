# inerium-hw

Universal hardware discovery, sysfs abstractions, and power telemetry primitives for Inerium Shell.

## Capabilities

- **Strictly Synchronous & Minimal:** `inerium-hw` depends only on `inerium-i18n` — no GTK, GLib, Tokio, or `zbus`.
- **Modules:** `sysfs`, `battery`, `cooling`, `power`, `backlight`, `gpu`, `audio`, `network`, `rfkill`.
- **Battery & AC Detection:** Discovers `/sys/class/power_supply/` nodes dynamically without hardcoded IDs (`BAT0`, `BAT1`, `ADP1`). Supports dual-battery setups, Type-C Power Delivery, and vendor charge thresholds (`charge_control_end_threshold`, `charge_stop_threshold`).
- **Cooling & Thermal Telemetry:** Abstracted temperature sensor readers prioritizing CPU package dies over peripheral NVMe/GPU sensors.
- **Audio, Network & Rfkill:** Synchronous `wpctl`, `nmcli`/`iw`, `/sys/class/net`, and `/sys/class/rfkill` primitives.
- **Graceful Desktop Fallback:** Dynamically detects missing battery/backlight controllers and returns graceful fallback states instead of failing.
