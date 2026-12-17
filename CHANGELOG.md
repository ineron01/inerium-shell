# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.5.0] - 2026-12-17

### Added
- **Notifications (`inerium-notifyd`, `inerium-settings`)**: Added a minimalist mako-style compact toast layout, 6 screen anchor positions, configurable `margin_x`/`margin_y` and `width` settings (fixing double panel offset), live config reload without daemon restart, and a test notification button.
- **Launcher & Clipboard (`inerium-shell`)**: Added in-window mode switching (`Apps | Windows | Clipboard | Images` tabs, `Ctrl+Tab`, `Alt+1..4`), built-in calculator (`=` prefix), command runner (`>` prefix with `$PATH` completion and `Shift+Enter` `novpn` launch), `[Desktop Action ...]` support, pinned clipboard entries (preserved across clear), "Clear all" action, long-text preview pane, and `~/.config/inerium/launcher.toml` configuration.
- **Status Bar (`inerium-bar`, `inerium-settings`, Docs)**: Added the active `window` module (`socket2`), `format` and `format-icons` support for built-in modules, `show_empty` and `persistent` options for `workspaces`, IPC visibility commands (`hide`/`show`/`toggle` globally and per-monitor) + `inerium-ctl bar`, unified `NotifyStateHub` background DND/notification polling, GUI editors for `[custom.*]` and `[outputs.*]`, and `docs/bar.md` + `docs/theming.md` guides.
- **Standalone Split Packages (`packaging/aur/`)**: Split `inerium-bar`, `inerium-notifyd`, and `inerium-polkit` (plus `-bin` counterparts) into standalone packages, aligned `inerium-novpn` / `inerium-novpn-bin` between AUR and the `[inerium]` repository, and added `scripts/dev-mode.sh` and `inerium-ctl --list-tools`.

### Changed
- **Displays & Workspaces (`config/hypr/`, `inerium-settings`)**: Replaced dynamic `workspaces_count` scripting with a clean declarative `config/hypr/config/workspaces.lua` supporting per-monitor rules in **Displays**, preserving custom user rules, and providing smooth migration from `workspaces_count`.
- **Notifications & Licensing**: Removed the clipped toast shadow frame and screenshot button emoji in `inerium-notifyd`, and added `Apache-2.0` attribution (`NOTICE`, `LICENSES/Apache-2.0.txt`) to `inerium-polkit` / `inerium-polkit-bin`.

### Fixed
- **Clock & Monitor Visibility (`inerium-bar`)**: Fixed `clock` settings (`show_seconds`, `detailed`, click/scroll actions) and per-output `toggle` after global `hide`.
- **Integrations & Quick Share (`inerium-settings`)**: Fixed `rquickshare-x-bin` (`/usr/bin/rquickshare-x`), `rquickshare-next`, and Flatpak detection, automatic Dolphin KIO `.desktop` sync, launch button/hint, and module installation fallback to `paru`/`yay` when `[inerium]` is not configured.
- **Diagnostics & Tech Debt**: Fixed `inerium check` to load `inerium/generated/appearance.lua` with fallback to `inerium/hypr/appearance.lua`, removed hardcoded `eDP-2 <-> eDP-1` wallpaper mirroring and dead `hw` facades, replaced `inerium-theme new` subprocess with direct `inerium-theme` API calls, and localized remaining `inerium-greeter` error messages.

### Upgrade & Migration Notes
- If you previously installed `inerium-novpn` from the `[inerium]` pacman repository, it is now provided as `inerium-novpn-bin` (`provides`/`conflicts` `inerium-novpn`); `pacman -Syu` will prompt to replace `inerium-novpn` with `inerium-novpn-bin` seamlessly.

## [0.4.5] - 2026-12-15

### Added
- **Inerium Bar Background Click (`inerium-bar`)**: Clicking an empty background area of `inerium-bar` now opens Control Center in both horizontal and vertical orientations without requiring a `spacer` module.
- **Notification Center Entry Points (`inerium-shell`, `inerium-bar`)**: Added a `›` details button and live unread/history subtitle on the Control Center DND tile, plus right-click on the `inerium-bar` `dnd` module to open the Notification Center.
- **Flexible Control Center Layout (`inerium-tools`, `inerium-shell`, `inerium-settings`)**: Added `1× / 2×` tile width spans (`tile_spans`), an opt-in catalog of built-in system tiles (`notifications`, `autolock`, `night_light`, `theme`, `quick_share`, `settings`, `lock`, `power`), and configurable header button ordering (`header_order`).

### Changed
- **Panel Editor View Mode (`inerium-settings`)**: Added an independent "Vertical / Horizontal" view toggle (defaulting to "Vertical") in the Panel module editor without changing the actual bar edge position.
- **Default Bar Layout (`inerium-tools`)**: Removed `spacer` from the default `bar.toml` layout while keeping it supported as an optional flexible spacer for backward compatibility.

### Fixed
- **Layout-Independent Keybind Capture (`inerium-settings`)**: Keybind recording now resolves the physical `keycode` to a canonical Latin keysym when a Cyrillic or other non-Latin layout is active, ignoring layout-switch keys.
- **Panel Editor Scrollbar (`inerium-settings`)**: Disabled `overlay_scrolling` in the Panel module editor so the scrollbar no longer overlaps module chips.
- **Vertical Bar Typography & Alignment (`inerium-bar`)**: Centered the clock and text/percentage modules in `Left`/`Right` vertical bars with compact vertical typography and symmetric padding.

## [0.4.4] - 2026-12-15

### Added
- **Native GTK4 Launcher & Askpass (`inerium-shell`)**: Replaced `rofi` with a built-in Layer-Shell launcher (`inerium-ctl launcher <drun|window|clipboard|clipboard-images>`) supporting XDG desktop indexing, layout-aware QWERTY/ЙЦУКЕН search, window switching, clipboard text/image history thumbnails, `novpn <app>` split-tunnel launching, and a standalone `inerium-askpass` password prompt using `zeroize`.
- **Native D-Bus Notification Daemon (`inerium-notifyd`)**: Replaced `mako` with a standalone GTK4 Layer-Shell notification daemon (`org.freedesktop.Notifications`, `/run/user/<uid>/inerium-notifyd.sock`), Control Center Notification Center view, critical-notification DND bypass, `notifications.toml` history settings, and an `inerium-bar` notifications module with unread counter and DND toggle.
- **Unified Design System & Color Studios**: Standardized Inter / JetBrainsMono typography, switches, scrollbars, and `appearance.css` across `inerium-bar`, `inerium-shell`, `inerium-settings`, `inerium-polkit`, `inerium-greeter`, and `inerium-notifyd`; added theme palette swatch previews, async `hyprpicker` eyedropper, HEX color Drag-and-Drop, Palette Studio (including secondary border color and active border gradient controls), and a multi-stop Background Studio with interactive canvas dragging and dithering.
- **Visual Drag-and-Drop Editors (`inerium-settings`)**: Added a visual 3-zone Drag-and-Drop Panel editor (supporting horizontal and vertical 4-edge bars) and a 2-column Control Center editor with custom quick action tiles (`[custom_tiles.<id>]`).
- **GUI Keybind Override & Custom Shortcut Editor (`inerium-settings`)**: Added visual keybind editing and custom shortcut management backed by Zone C `~/.config/hypr/config/keybinds_overrides.lua`.
- **Vertical Bar, Per-App Audio Mixer, Cursors & Fonts, Quick Share**: Added `Left`/`Right` vertical bar rendering and popup anchoring in `inerium-bar`/`inerium-shell`, per-application `sink-inputs` mixer in the Audio popup, Cursor & Font manager in Appearance, and Quick Share integration (`inerium-ctl quick-share`, header tile, and optional Dolphin KIO service menu).

### Changed
- **Shared Hardware Layer (`inerium-hw`)**: Extracted shared synchronous audio, network, rfkill, AC, and backlight helpers into `inerium-hw`, migrating `inerium-shell`, `inerium-bar`, and `inerium-tools` onto the common crate.
- **3-Zone Configs, Tools & Modules Tab**: Reorganized 3-zone config deployment (`inerium sync` / `inerium sync-assets`, read-only system themes + `~/.config/inerium/generated/`), replaced Python metadata helpers in `hypr-screenshot` with `inerium-ctl screenshot-meta`, migrated `inerium-polkit` from `relm4` to pure `gtk4-rs`, hardened `msi-fan-regulator` lid-closed thermal protection, and reorganized the Modules tab (`noVPN`, `Cloud Storage` via `rclone`, `MSI Cooling`, `Quick Share`) with unified `.pill` badges and `icon_button` layout.

### Fixed
- **Inerium Bar & Themes**: Fixed Hyprland named/special workspace handling and IPC error logging in `inerium-bar`, removed display temperature overrides, fixed `dracula` and `inerium-greeter` CSS, and restored live geometry evaluation (`hyprctl eval`) and per-theme accents.
- **IPC & Daemon Safety**: Rejected unknown or empty commands on `inerium-popups.sock` instead of opening Control Center, and preserved font/cursor/accent overrides during read-modify-write saves in `inerium-settings`.
- **Inerium Settings Polish**: Fixed `GtkScale` wheel-scroll guarding, wallpaper `overlay_scrolling`, card layouts, text wrapping, dropdown styling, and Cloud Storage empty-state hints.

### Removed
- **Obsolete Components & Dependencies**: Removed the `inerium-camera` crate/package and `gstreamer` dependencies, dead Waybar providers (`PidRegistry`, `SelfPipe`), `relm4`, the legacy `first-login.d` step runner (`10-github`, `20-gdrive`, `30-novpn`), `rofi`/`mako` dependencies, and the `vte4` dependency.

### Upgrade & Migration Notes
- Remove the obsolete `inerium-camera-bin` package if installed: `sudo pacman -Rns inerium-camera-bin`.
- Sync Zone 1 configs (`inerium sync-assets` or **Settings → System → Update Configs & Assets**) so `~/.config/hypr/hyprland.lua` loads `config.keybinds_overrides` and `generated/{colors,appearance}.lua`.
- Run `inerium check --fix` to clean up obsolete bundled `first-login.d` scripts (`10-github`, `20-gdrive`, `30-novpn`).

## [0.4.3] - 2026-12-09

### Added
- **Inerium Bar & Settings (`window_gap`)**: Added a signed inner gap control (`-32..=32`) in `bar.toml`, `inerium-bar` exclusive-zone geometry, and the `inerium-settings` Panel tab so tiled windows can be pulled closer to (or pushed away from) the panel.
- **Lock-Key OSD (`inerium-shell`)**: Added an event-driven `EV_LED` + `/dev/input` `inotify` watcher in `osd_watchers.rs` for `CapsLock`, `NumLock`, and `ScrollLock` OSD notifications across hotplugged keyboards.

### Fixed
- **Launcher Duplicate Icon Cleanup**: Automatically remove stale `/usr/local/share/applications/inerium-setup.desktop` during package `post_upgrade` and detect it in `inerium check`.

## [0.4.2] - 2026-12-09

### Fixed
- **Release Polish**: Included UI polish fixes in `inerium-settings`, `inerium-bar`, and Hyprland window rules.

## [0.4.1] - 2026-12-09

### Fixed
- **Inerium Settings**: Fixed sidebar width, VRR switch alignment, and Hyprland tiling window rules for `inerium-settings`.
- **Inerium Bar**: Fixed `exclusive_zone` handling and active margin slider behavior.

## [0.4.0] - 2026-12-09

### Added
- **Inerium Bar (`inerium-bar`)**: Replaced Waybar with a native GTK4 Layer-Shell panel (`GSK_RENDERER=cairo`) featuring multi-monitor hotplug, native Workspaces, Clock + Calendar popup, SNI System Tray, 16 built-in modules, `[custom.*]` static buttons and scripts, `bar.toml`/`bar.css` with live reload, and `CURRENT_STATE_VERSION = 5`.
- **Built-in OSD (`inerium-shell` + `inerium-ctl osd`)**: Replaced SwayOSD and `inerium-osd-watcher` with a native GTK4 Layer-Shell OSD featuring click-through input, step coalescing, auto-hide, and keyboard layout / webcam watchers.
- **Inerium Settings (`inerium-settings`)**: Renamed `inerium-setup` to `inerium-settings` with a 7-tab interface, custom Cairo `IneriumColorPicker`, `Theme Studio` (palette editor and theme cloning), `Background Studio`, Hyprland geometry sliders (`appearance.toml` -> `appearance.lua`), `Night Light`, panel editor and custom button builder with live preview/palette/templates, Control Center order/visibility editor, async tab initialization, and narrow tiling window adaptation.

### Changed
- **Architecture & Reliability**: Removed `relm4` from `inerium-shell` in favor of pure `gtk4-rs` + `async_channel`, eliminated panics/unwraps/unchecked indexing in critical modules, added enterprise Wi-Fi 802.1X support (`PEAP/MSCHAPv2`, `TTLS/PAP`, `TTLS/MSCHAPv2`, `anonymous-identity`, credential re-prompting, Captive Portal on `Limited`, `nmcli` error cleanup), and removed `waybar`, `swayosd`, `hypr-ipc-bridge`, `inerium-osd-watcher`, and legacy `install.sh`.

## [0.3.0] - 2026-12-01

### Added
- **AUR Split PKGBUILDs & Release Tarball Builder**: Added `packaging/aur/inerium-shell/` (source build) and `packaging/aur/inerium-shell-bin/` (prebuilt binaries) split packages (`inerium-shell`, `inerium-greeter`, `inerium-camera`, `inerium-converter`, `inerium-novpn`, `inerium-msi-cooling`), along with `scripts/build-release-tarball.sh`, `inerium-abi-check` pacman hook, and updated `.github/workflows/release.yml` for reproducible release artifacts.
- **Native Rust CLI Lifecycle Commands**: Added `inerium init`, `inerium check`, and `inerium greeter enable` in `inerium-tools` (`inerium-ctl` / `inerium`) to initialize user configs, validate system/runtime health, and configure `greetd` without relying on shell installer scripts.
- **Post-Migration Cleanup Tracker**: Added `AUR_POST_MIGRATION_CLEANUP.md` at the repository root as a release checklist for removing legacy installer scripts in `v0.3.1` once AUR registration reopens and users migrate to `paru -S inerium-shell-bin`.

### Changed
- **3-Zone Configuration Model**: Separated static read-only shell assets (`/usr/share/inerium/`), user-editable overrides (`~/.config/`), and generated state (`~/.local/share/inerium/`, `~/.config/inerium/`), moving Hyprland rules to `config/hypr/inerium/rules.lua` and unifying theme discovery across system and user directories.
- **Lazy `silueta.onnx` Download**: Updated `dolphin-converter` background removal (`bg_remove.rs`) to download `silueta.onnx` on demand into the user data directory instead of bundling the large model in packages.
- **License & Notice Alignment**: Added `LICENSES/Apache-2.0.txt` and `NOTICE` for dual-licensed packaging metadata (`GPL-3.0-or-later AND Apache-2.0`).

## [0.2.5] - 2026-12-01

### Added
- **Dry-Run Installer Matrix Verifier**: Added `scripts/verify-installer-dryrun.sh` and synced CI workflows to validate installer stages across profiles without mutating the host.
- **NoVPN Manual-Stop Lock & Repo Discovery**: Added manual-stop lock handling in `novpn` and improved repository root discovery across `inerium` CLI and `inerium-desktop-indexer`.

### Changed
- **Direct Library & Hyprland IPC Performance**: Replaced subprocess spawns in `inerium-theme`, `inerium-tools`, `inerium-shell`, and `inerium-setup` with direct library calls and Hyprland IPC; unified network/bluetooth toggles in `inerium-ctl` and deduplicated MSI udev rules.
- **Lightweight Polkit Dependencies**: Replaced `figment` and `gettext-rs` in `inerium-polkit` with `toml` and `inerium-i18n`, and aligned its crate license with workspace `GPL-3.0-or-later`.
- **Setup & Docs Updates**: Offloaded `inerium-setup` UI/system checks to async tasks with VTE process-group stop and monitor preservation; updated `AGENTS.md` with `environment.lua` and `workspaces.lua` defaults (`3`, range `1..10`).

### Fixed
- **Control Center, Appearance & Night Light**: Prevented day-temperature slider snap-back during smooth dragging via `dirty_day_temp` and cancelled stale `nl_day_debounce` timers on theme switch; synced `LAST_CLI_STATE` Wi-Fi cache in `ToggleWifi` worker; scoped `is_hyprsunset_running()` `pgrep` to the current UID; fixed network modal state, AP check caching, and `no_ca_cert` handling.
- **Tools, IPC & Layout Parsing**: Fixed `parse_active_layout_event` to split on the first comma so keymaps containing commas (e.g., `English (US, intl., with dead keys)`) parse accurately; enforced whitespace boundary after `dispatch` in `hypr-ipc-bridge`; fixed ARM `O_NOFOLLOW` handling and `novpn-exec` `--` env terminator.
- **Theme, Camera & Setup**: Escaped `hyprlock` hex colors in `inerium-theme`, fell back to built-in palette in `inerium-camera` when `theme-vars.css` is empty, and resolved editable theme files in `inerium-setup` via `get_available_theme_roots()` and `get_extra_theme_roots()`.
- **Installer & Systemd Drop-in Escaping**: Escaped `%` and `"` and quoted the config path in `hypridle.service.d/local.conf` generated by `scripts/install/50-configs.sh`, and hardened installer stages and atomic file permissions.

## [0.2.4] - 2026-11-28

### Added
- **Theme Display Temperature Sync**: Restored `[display] temperature` harmonization in `inerium-theme` (atomically updating `day_temperature` in `~/.config/inerium/night_light.json` and notifying `inerium-shell` via `night-light-sync`).
- **Base Package Completeness**: Added `xdg-utils` to `pkglist-base.txt`.

### Changed
- **Coalescing Background Workers & Non-Blocking UI**: Moved `wpctl` volume sliders, `brightnessctl` backlight sliders, and `hyprsunset` IPC calls to coalescing `mpsc` worker threads; cached `NightLightConfig` in memory to eliminate idle 5s disk I/O; added `AtomicBool` in-flight guards to `network` and `bluetooth` pollers; made `ToggleWifi` tile update optimistically with async refresh; replaced `pkill` in `set_bluetooth_enabled_sync` with `PidRegistry::notify_all`.
- **Setup Wizard Reliability**: Added `displays_dirty` tracking in `inerium-setup` to avoid unnecessary `monitors.lua` writes and `hyprctl reload`, surfaced save errors in `Finish Setup`, and added `.flat-btn` CSS styling.

### Fixed
- **Pre-Release Hardening & Threading**: Handled `BrokenPipe` cleanly across all 7 Waybar streaming providers (`inerium-tools`), added `atomic_write_nofollow` symlink/TOCTOU protection for `greeter-theme.css` (`inerium-theme`), moved `bluetoothctl show` off the GTK4 main thread (`inerium-shell`), synced `NetworkModel` `active_details` on connect/disconnect (`inerium-shell`), propagated battery threshold errors in `inerium-setup`, presented existing window on re-activation in `inerium-camera`, and capped `hypr-ipc-bridge` request size (`MAX_REQUEST_BYTES = 1 MiB`).
- **Locale-Invariant CLI Parsing (`LC_ALL=C`) & Wi-Fi Operstate**: Forced `LC_ALL=C` on parsed `nmcli`, `pactl`, `wpctl`, and `localectl` invocations (fixing Wi-Fi/DND status and toggles under non-English locales), and treated `operstate == "unknown"` with `carrier == "1"` as connected Wi-Fi in `inerium-network`.
- **Setup Input Overrides & Theme Hardening**: Added `inputs_dirty`/`bat_dirty` tracking and custom `kb_options` preservation in `inerium-setup`, sanitized multi-line metadata in `inerium-theme` emitters, enforced strict theme ID validation against path traversal, inserted missing `ColorScheme=` in `dolphinrc` `[UiSettings]`, and gated `hyprsunset` fallback on `WAYLAND_DISPLAY`.
- **Audio, Media & Race Conditions**: Anchored `wpctl status` section parsing to root headings with `wpctl set-mute` fallback when `swayosd-client` is unavailable, added `timeout 2` + `POLL_IN_FLIGHT` guard + async init to `MediaModel`, guarded `StatusPolled`/`ConnectFinished`/`BtMsg::ConnectFinished` when Wi-Fi/BT is disabled, fixed `modal_dialog_active` and password length checks, and ordered `inerium-popups.service` after `hypr-ipc-bridge.service`.
- **Waybar, Hyprland Bridge & Tools Polish**: Escaped Pango markup in `inerium-bluetooth` and `inerium-hotspot` JSON outputs, passed special/relative workspace targets without `name:` prefix in `hypr-ipc-bridge`, supported multi-language codes in `inerium-layout`, stripped control chars in `inerium-clipboard`, made `inerium-battery` cache writes atomic and idle-safe, cleaned stale PIDs on `PidRegistry::register`, re-read `hw` state in `power_cooling`, and cleaned `tmp_colloid` on clone failure.
- **Wallpaper Self-Copy & Async Import**: Moved `AddWallpapersDialog` file copies off the GTK thread in `inerium-shell`, ensured `dest_dir` creation, and skipped `std::fs::copy` when source and destination canonicalize to the same file in both `inerium-shell` and `inerium-setup`.
- **Night Light `hyprsunset` Race & Logging**: Prevented duplicate `hyprsunset` spawns when already running, added 150ms IPC settle waits, and logged both `stdout` and `stderr` on `hyprctl hyprsunset identity` failures.
- **DDC/CI Bus Recovery & GTK4 A11y**: Replaced `OnceLock` in `DDC_BUS` with `Mutex<Option<String>>` (without hardcoded `"3"` fallback) and invalidated cached bus on `ddcutil` errors; added `GTK_A11Y="none"` to `uwsm/env` and `environment.d/10-theme.conf`.
- **Control Center `wifi_sub` & Setup/Camera/Uninstall Fixes**: Guarded `CliStateLoaded` and `WifiSubUpdated` against stale Wi-Fi toggle races, disabled and pruned `.wants/` symlinks during `--uninstall`, unified `bootstrap.sh` repo updates across `--from-source`, reset `displays_dirty` on display refresh, stopped `inerium-camera` preview on window close, and synced `#custom-launcher` padding in `inerium distro`.
- **Daemon Single-Instance & Re-activation Guard**: Moved `inerium-popups.sock` existence check before `Application::builder()` and guarded `connect_activate` with `AtomicBool` in `inerium-shell`.
- **Bootstrap Worktree Protection**: Restricted `git reset --hard origin/main` fallback in `bootstrap.sh` strictly to clean managed XDG directories.
- **Layout & Network Detection Accuracy**: Parsed `activelayout>>` from the trailing layout segment in `inerium-layout`, and required `carrier == 1` + `operstate == up` (with IPv4 priority over active Wi-Fi) in `inerium-network`.
- **Installer & Atomic Temp File Hardening**: Used `create_new(true)` in `XDG_RUNTIME_DIR` for `validate_lua_syntax`, cleaned up temp files on `atomic_write` errors, and checked `tar`/`install` exit codes in `40-binaries.sh`.

## [0.2.3] - 2026-11-26

### Added
- **Night Light & Display Temperature**: Added Night Light controller with schedule window support, manual override tracking, and Appearance controls in `inerium-shell`.
- **Network Connectivity & Captive Portal**: Added connectivity checks, captive portal detection, and `novpn` NetworkManager dispatcher activation when default route is ready.

### Changed
- **Waybar & Installer Refinements**: Balanced Waybar launcher padding across distro icons, refined `inerium-camera` bridge/scrcpy/preview lifecycle, and preserved addons on `--update-ui`.

### Fixed
- **Installer & Network**: Fixed `RETURN` trap and `dl_tmp` unbound variable under `set -u` in `install.sh`, and made Wi-Fi details parsing deterministic while ignoring hotspot interfaces.

## [0.2.2] - 2026-11-22

### Added
- **Event-Driven Idle Architecture**: Switched `inerium-bluetooth` to `dbus-monitor` signal streaming, `inerium-layout` to blocking `poll(-1)` on Hyprland `socket2`, cached power supply / hwmon sensor paths in `inerium-battery` and `inerium-hwmon`, and moved `inerium-camera` bridge idle waits to `Condvar` + `v4l2loopback` `sustain_framerate=1` with a blocking GStreamer bus.
- **Modular Crate Architecture**: Split monolithic views and models into submodules across `inerium-shell` (`control_center/`, `network/`, `appearance/`), `inerium-setup` (`model/`, `ui/interface/`, `ui/integrations/`), `inerium-hw` (`backlight.rs`, `gpu.rs`), and `inerium-tools` (`desktop/`).
- **Opt-in GitHub CLI & Distro Selector**: Added `--with-github` documentation (`docs/addons*.md`), `inerium distro` Waybar icon switcher, bilingual `Title[ru]:` headers in `first-login.d/*`, live EN/RU switching with preserved status warnings in `inerium-setup`, and dynamic `@cc_*` theming in `inerium-camera`.
- **Theme Alignment & MSI CI Tests**: Added read-only default theme consistency test (`test_align_default_theme_kanagawa_dragon`) and CI test coverage for `inerium-tools --features msi-ec`.

### Changed
- **Responsive GTK4 / Relm4 UI**: Consolidated `wpctl` calls, coalesced `ddcutil` worker queue, and offloaded blocking `init()` probes (Wi-Fi/BT scans, wallpapers, `powerprofilesctl`, `envycontrol`) to background threads with loading placeholders in `inerium-shell`.
- **Default Theme Synchronization**: Aligned bundled `config/*` and Qt5ct/Qt6ct `Inerium-Current.conf` with `themes/kanagawa-dragon.toml` and removed legacy/personal theme and WirePlumber configs.
- **Installer Hardening**: Added `run_live_step` nesting guard, strict `pacman`/`paru` error propagation, and per-UID log isolation (`/tmp/inerium-install-${UID}.log`).

### Fixed
- **Memory & Borrow Safety in `inerium-shell`**: Eliminated Relm4 controller/runtime leaks and potential `RefCell already borrowed` panics via deferred `cleanup_displaced` and `WeakRef` cleanup.
- **`SelfPipe` & Event-Loop Reliability**: Added full drain loop, `EINTR` handling, atomic `compare_exchange` in `Drop`, and `TEST_LOCK` serialization in `SelfPipe` tests; eliminated EOF busy-loop risk in `inerium-bluetooth` and idle subprocess forks in `inerium-layout` and `inerium-bluetooth`.
- **Safe `inerium update` & `--uninstall`**: Protected `~/.config/locale.conf`, user-preserved themes (`RESTORE_ASSETS=0`), and user-generated `google-chrome-direct.desktop` shortcuts from manifest pruning; implemented safe `greetd` disabling/restoration without killing active sessions.
- **Setup & Appearance Fixes**: Fixed `inerium-setup` reset leaving `idle_dirty` set (recreating deleted `hypridle_local.conf` on `Save & Apply`), strict 6-digit HEX parsing in Background Studio, `saved_connections` sync in Network view, and unprivileged user `.desktop` retention in `inerium-desktop-indexer`.

### Security
- **Hyprland IPC Bridge**: Added Lua string escaping and strict command boundary matching in `hypr-ipc-bridge`.
- **Desktop Indexer Privilege Drop**: Executed per-user directory indexing via `run_as_owner` with `mkstemp` atomic writes and symlink protections in `inerium-desktop-indexer`.
- **Greeter Theme & Installer Isolation**: Added symlink checks and `create_new(true)` atomic writes in `inerium-theme`, plus per-UID installer log files.

## [0.2.0] - 2026-11-17

### Added
- **Native Inerium Theme Engine (`inerium-theme`)**: Declarative Single Source of Truth TOML theme schemas, live color compiler, palette harmonization, and dynamic post-switch hook execution in `~/.config/inerium/hooks.d/`.
- **Interactive Appearance View in Control Center**: Unified wallpaper picker with multi-monitor targeting (`all` or per-display), interactive Theme Gallery with author attribution, color swatches, active badges, and live folder openers.
- **Inerium Light (`inerium-light`)**: High-contrast, clean neutral light theme with white card surfaces, deep slate text, and 6500K daylight display harmonization.
- **Procedural Adaptive Greeter & Hyprlock Theming**: Replaced raster greeter wallpapers with dynamic procedural radial gradients derived directly from the theme palette (`/var/tmp/inerium/greeter-theme.css`); added synchronized `hyprlock` palette variables (`~/.config/hypr/hyprlock-colors.conf`).
- **Stateful Installation Manifest & Orphan Pruning (`scripts/install/05-manifest.sh`)**: State tracking in pure Bash TSV, clean `--uninstall` with root/path safety guardrails, and automated `--prune` for obsolete artifacts.
- **Upstream `msi-ec` AUR DKMS Driver Migration**: Upstream packaging support with PR #773; removed deprecated custom in-tree C driver code.
- **Workspace-Integrated Polkit Agent (`crates/inerium-polkit`)**: Native Rust/GTK4 polkit daemon integrated into the root Cargo workspace.
- **Declarative Hyprland Lua Clean Architecture**: Integer workspaces (1..10), single-line window rules, hardware-agnostic repository templates, and strict anonymization.
- **Open Source Standards**: Root `LICENSE` (`GPL-3.0-or-later`), `.editorconfig`, `.gitattributes`, `CONTRIBUTING.md`, and GitHub issue/PR templates.

### Changed
- Standardized CLI tool naming in `local/bin/` (dropping `.sh` extensions).
- Offloaded theme switching in GTK4/Relm4 UI to background worker threads to keep interface interactions responsive.
- Migrated desktop data directory to standard XDG data directory (`$XDG_DATA_HOME/inerium-shell`).
- Sorted display modes in `inerium-setup` numerically by pixel area descending (`w * h`).

### Removed
- Removed legacy fallback session overlays and redundant duplicate backup configurations.
- Removed deprecated Rofi scripts and in-tree `msi-ec` C driver sources.
- Eradicated hardcoded personal paths (`/home/<user>`) across all crates and public configuration surfaces.

### Fixed
- Fixed release packaging workflow `.github/workflows/release.yml` to package `inerium-theme`.
- Fixed potential `RefCell already borrowed` panic in `inerium-greeter` and added early CLI help/version intercept.
- Fixed `MonitorTarget.label` dead code compiler warning and connected monitor icon badges.
- Fixed subfolder and symlink theme discovery in `inerium-theme`.

## [0.1.2] - 2026-11-16

### Added
- Complete migration of all Layer-Shell popups to Relm4 simple components in `inerium-shell`.
- Crate-level documentation and README files across all workspace members.
- Automated CI quality gate `.github/workflows/ci.yml`.

### Changed
- Decoupled `dolphin-converter` and `gdrive` into optional add-on modules in `install.sh`.
- Standardized workspace dependencies in `Cargo.toml`.

## [0.1.1] - 2026-11-15

### Added
- Added prebuilt release packaging workflow `.github/workflows/release.yml` with SHA256 checksums.
- Smart installer fallback from prebuilt binary downloads to local source compilation.
- Inerium Setup onboarding wizard with GTK4 / VTE-4 terminal sign-ins.

## [0.1.0] - 2026-11-12

### Added
- Initial public release of unified Inerium Shell desktop distribution for Arch / CachyOS.
- Hyprland Lua modular configuration, Inerium Dragon Waybar panel, and native telemetry utilities (`inerium-tools`).
