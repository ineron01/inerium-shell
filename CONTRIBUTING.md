# Contributing to Inerium Shell

Thank you for your interest in contributing to Inerium Shell! We welcome issues, bug reports, and pull requests.

## 1. Development Prerequisites

Inerium Shell runs on Arch Linux / CachyOS. Ensure you have the core build toolchain and GTK4 / Layer-Shell runtime libraries installed:

```bash
sudo pacman -Syu --needed \
    base-devel git rust pkgconf clang mold \
    gtk4 gtk4-layer-shell vte4 \
    pango cairo gdk-pixbuf2 glib2 lua python
```

## 2. Repository Architecture

- `crates/`: Unified Rust workspace containing system daemons, IPC bridges, and GTK4 layer-shell surfaces.
- `config/`: Desktop user configurations (`~/.config/` targets: Hyprland, systemd user units, UWSM, Kitty, Fish, GTK 3/4, Qt5/Qt6, KDE, btop, rclone).
- `local/`: Helper scripts (`local/bin/hypr-screenshot`, `local/bin/inerium-browser`), Dolphin KIO servicemenus, desktop entry, and color schemes (binaries and scripts are packaged in `/usr/bin/`).
- `system/`: System-level units, udev rules, sudoers templates, and modular add-ons (`msi-cooling`, `novpn`).
- `packaging/` & `scripts/`: Arch `PKGBUILD` recipes and release tarball builder (`scripts/build-release-tarball.sh`).
- `bootstrap.sh`: One-command TTY bootstrap installer.

## 3. Local Verification Protocol

Before submitting a Pull Request, run the full validation suite locally:

```bash
# 1. Rust workspace check, clippy lint, and tests
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 2. Shell and Lua syntax validation
bash -n bootstrap.sh scripts/*.sh local/bin/* system/novpn/bin/* system/novpn/dispatcher.d/*
shellcheck -S warning -e SC2034 bootstrap.sh scripts/*.sh local/bin/* system/novpn/bin/* system/novpn/dispatcher.d/*
luac -p config/hypr/*.lua config/hypr/config/*.lua config/hypr/inerium/*.lua

# 3. Dry-run bootstrap validation
./bootstrap.sh --dry-run --yes
```

## 4. Commit Conventions

We follow the [Conventional Commits](https://www.conventionalcommits.org/) specification:

- `feat(scope): ...` for new features or capabilities.
- `fix(scope): ...` for bug fixes.
- `refactor(scope): ...` for code reorganization without behavior changes.
- `chore(scope): ...` for dependencies, workflows, or metadata updates.
- `docs(scope): ...` for documentation updates.

Scopes should reflect the modified component (e.g., `shell`, `bar`, `notifyd`, `tools`, `polkit`, `hypr`).

## 5. Security & Privacy Guardrails

- Never commit personal credentials, access tokens, API keys, or private configs (`rclone.conf`, `*.token`, `amnezia*.conf`).
- Ensure all scripts and system utilities remain strictly user-agnostic: avoid hardcoding user names or home directory paths.
