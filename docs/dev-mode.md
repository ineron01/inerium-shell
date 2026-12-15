# Inerium Shell — Local Dev Mode (`scripts/dev-mode.sh`)

`scripts/dev-mode.sh` switches a workstation between installed `[inerium]` packages (`/usr/bin`, `/usr/share/inerium-shell`) and an isolated local dev mode that runs freshly built binaries and repo assets directly, while keeping `~/.config/hypr/` and `~/.config/inerium/` as regular user-owned files via `inerium sync`.

## Quick Start

```bash
./scripts/dev-mode.sh enable        # Build workspace, link dev binaries, restart daemons & sync
./scripts/dev-mode.sh install-fish  # Optional: install `idev` wrapper & completions for fish
```

**For `bash` / `zsh` users:** run `./scripts/dev-mode.sh <command>` directly (or add `alias idev="$HOME/Repos/inerium-shell/scripts/dev-mode.sh"` and `export PATH="$HOME/.local/share/inerium-dev/bin:$PATH"` when dev mode is active).

## Commands (`dev-mode.sh` / `idev`)

| `dev-mode.sh` | `idev` (fish) | Description |
| :--- | :--- | :--- |
| `enable [--profile release\|debug] [--no-sync]` | `idev on` | Full workspace build, atomic symlink swap, env setup, daemon restart, `inerium sync` |
| `reload [crates...] [--profile ...] [--force] [--no-sync]` | `idev r [crates...]` | Incremental build, atomic link update, restarts only changed daemons (or all with `--force`) |
| `sync` | `idev sync` | Refresh `local/bin/*` links (if active) and run `inerium sync` + `hyprctl reload` without `cargo` |
| `disable [--no-sync]` | `idev off` | Remove dev env & symlinks, revert to `/usr/bin` packages, restart daemons & sync |
| `status` | `idev s` | Show active mode, profile, `systemd --user` env, resolved commands, and daemon PIDs |
| `logs [bar\|popups\|notify\|polkit\|all]` | `idev l [target]` | Follow `journalctl --user` logs for Inerium daemons |
| `install-fish` | — | Install/update `~/.config/fish/conf.d/inerium-dev.fish` |

Short crate aliases for `reload`: `bar`, `shell`/`popups`, `notify`/`notifyd`, `polkit`, `settings`, `tools`/`ctl`, `converter`/`dolphin`.

## Environment Variables

- `INERIUM_DEV_JOBS`: Parallel `cargo` jobs (default: `4`). `cargo` runs under `nice -n 10` (and `ionice -c 2 -n 7` when available).
- `CARGO_TARGET_DIR`: Honored via `cargo metadata --no-deps` (and passed explicitly to `cargo build --target-dir`).
- `INERIUM_DEV_REPO`: Optional override for the repository root (defaults to parent of `scripts/dev-mode.sh`).
- `INERIUM_SHELL_DIR` / `INERIUM_DEV`: Set automatically in `~/.config/environment.d/99-inerium-dev.conf` and `systemd --user` while dev mode is active.

## Reverting to Package Mode

```bash
./scripts/dev-mode.sh disable
# or in fish:
idev off
```

This removes `~/.config/environment.d/99-inerium-dev.conf` and `~/.local/share/inerium-dev/bin`, clears `INERIUM_SHELL_DIR`/`INERIUM_DEV` from `systemd --user`, and restarts the user daemons from `/usr/bin`.
