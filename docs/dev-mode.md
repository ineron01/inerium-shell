# Inerium Shell — Local Dev Mode (`scripts/dev-mode.sh`)

`scripts/dev-mode.sh` switches a workstation between installed `[inerium]` packages (`/usr/bin`, `/usr/share/inerium-shell`) and an isolated local dev mode that runs freshly built binaries and repo assets directly, while keeping `~/.config/hypr/` and `~/.config/inerium/` as regular user-owned files via `inerium sync`.

## Quick Start

```bash
./scripts/dev-mode.sh enable        # Build workspace, link dev binaries, restart daemons & sync
./scripts/dev-mode.sh install-fish  # Optional: install `idev` wrapper, prompt hook & completions for fish
```

**For `bash` / `zsh` users:** run `./scripts/dev-mode.sh <command>` directly (or add `alias idev="$HOME/Repos/inerium-shell/scripts/dev-mode.sh"` and `export PATH="$HOME/.local/share/inerium-dev/bin:$PATH"` when dev mode is active).

## Commands (`dev-mode.sh` / `idev`)

| `dev-mode.sh` | `idev` (fish) | Description |
| :--- | :--- | :--- |
| `enable [--profile release\|debug] [--no-sync]` | `idev on` | Full workspace build, atomic symlink swap, env setup, daemon restart, `inerium sync` |
| `reload [crates...] [--only] [--profile ...] [--force] [--sync\|--no-sync]` | `idev r [crates...]` | Incremental build, atomic link update, automatic `lib` reverse-dep expansion (unless `--only`), smart daemon restart |
| `sync` | `idev sync` | Refresh `local/bin/*` links (if active), prune stale links, and run `inerium sync` + `hyprctl reload` without `cargo` |
| `disable [--no-sync]` | `idev off` | Remove dev env & symlinks, revert to `/usr/bin` packages, restart daemons & sync |
| `status` | `idev s` | Show active mode, profile, git branch/commit, last build time, `systemd --user` env (`[ENV DRIFT]`), resolved commands, and daemon PIDs/exe markers (`[STALE: deleted]`, `[MISMATCH: ...]`) |
| `logs [<service>...\|all]` | `idev l [targets...]` | Follow `journalctl --user` logs for one or more discovered Inerium daemons |
| `install-fish` | — | Install/update `~/.config/fish/conf.d/inerium-dev.fish` |

Short crate aliases for `reload`: `bar`, `shell`/`popups`, `notify`/`notifyd`, `polkit`, `settings`, `tools`/`ctl`, `converter`/`dolphin`, `hw`, `theme`, `i18n`.

## Behavior Notes

- **Service discovery & workspace graph:** Daemons are discovered dynamically from `config/systemd/user/inerium-*.service` (excluding `*@.service`, `Type=oneshot`, and non-`/usr/bin/env` units). Full workspace builds automatically `--exclude` system-only packages (such as `inerium-greeter`). `reload` expands `lib`/`rlib`/`proc-macro` crates to dependent workspace `bin` crates automatically unless `--only` is passed (using `--only` on a library-only crate is rejected).
- **Partial reload safety:** Partial `reload <crates...>` requires dev mode to be active (otherwise run `enable` or a full `reload`/`debug`/`release` first), verifies that all required binaries exist in the target profile directory, and blocks profile switching (`release` <-> `debug`) without `--force`.
- **Uninstalled / masked units:** Units with `LoadState=not-found` or `masked` are skipped with a warning rather than failing `systemctl --user restart`.
- **Concurrency:** Mutating commands (`enable`, `reload`, `disable`, `sync`) acquire a non-blocking `flock` on `~/.local/share/inerium-dev/lock`.
- **Failure diagnostics:** If `systemctl --user restart` fails, `dev-mode.sh` prints the last 20 `journalctl --user` lines for each non-active restarted unit.
- **Fish auto-sync:** `inerium-dev.fish` syncs `PATH`, `INERIUM_SHELL_DIR`, `INERIUM_DEV`, `SUDO_ASKPASS`, and `SSH_ASKPASS` automatically on `fish_prompt` when dev-mode state changes externally (no forks or file reads when state is unchanged).

## Environment Variables

- `INERIUM_DEV_JOBS`: Parallel `cargo` jobs (default: `4`). `cargo` runs under `nice -n 10` (and `ionice -c 2 -n 7` when available).
- `CARGO_TARGET_DIR`: Honored via `cargo metadata --no-deps` (and passed explicitly to `cargo build --target-dir`).
- `INERIUM_DEV_REPO`: Optional override for the repository root (defaults to active `~/.local/share/inerium-dev/repo` when dev mode is active, or parent of `scripts/dev-mode.sh`).
- `INERIUM_SHELL_DIR` / `INERIUM_DEV`: Set automatically in `~/.config/environment.d/99-inerium-dev.conf` and `systemd --user` while dev mode is active.

## Reverting to Package Mode

```bash
./scripts/dev-mode.sh disable
# or in fish:
idev off
```

This removes `~/.config/environment.d/99-inerium-dev.conf` and `~/.local/share/inerium-dev/bin`, clears `INERIUM_SHELL_DIR`/`INERIUM_DEV` from `systemd --user`, and restarts the user daemons from `/usr/bin`.
