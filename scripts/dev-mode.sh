#!/usr/bin/env bash
set -euo pipefail

# Universal switcher between Inerium Shell package mode (/usr/bin) and isolated dev mode
# using freshly built binaries from Cargo target_directory and assets from REPO_DIR.

SCRIPT_PATH="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
DEFAULT_REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO_DIR="${INERIUM_DEV_REPO:-$DEFAULT_REPO_DIR}"

DEV_ROOT="${XDG_DATA_HOME:-$HOME/.local/share}/inerium-dev"
DEV_BIN="$DEV_ROOT/bin"
PROFILE_FILE="$DEV_ROOT/profile"
REPO_FILE="$DEV_ROOT/repo"
ENV_CONF="${XDG_CONFIG_HOME:-$HOME/.config}/environment.d/99-inerium-dev.conf"
FISH_CONF="${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/inerium-dev.fish"
INERIUM_DEV_JOBS="${INERIUM_DEV_JOBS:-4}"

# Long-running user daemons managed by dev-mode.
# Note: inerium-updates.service (oneshot triggered by inerium-updates.timer) and
# inerium-rclone@.service (external /usr/bin/rclone) are intentionally excluded.
SERVICES=(
    inerium-bar.service
    inerium-popups.service
    inerium-notify.service
    inerium-polkit.service
)

DAEMON_BINS=(
    inerium-bar
    inerium-shell
    inerium-notifyd
    inerium-polkit
)

# System/root/greeter binaries that stay on /usr/bin packages
SKIP_BINS=(
    inerium-greeter
    msi-fan-regulator
)

TARGET_DIR=""
RUST_BINS=()

usage() {
    cat <<'EOF'
Usage: dev-mode.sh <command> [options]

Commands:
  enable  [--profile release|debug] [--no-sync]
                                      Build workspace, link dev bin, enable dev env, restart services & sync
  reload  [crates...] [-p <crate>] [--profile release|debug] [--force] [--no-sync]
                                      Incremental build, atomic link update, smart daemon restart & sync
  sync                                Refresh local/bin links (if active) and run inerium sync without cargo
  disable [--no-sync]                 Remove dev env & symlinks, revert to /usr/bin package services
  status                              Show active mode, env vars, resolved binaries, and daemon status
  logs    [bar|popups|notify|polkit|all]
                                      Follow user journal logs for Inerium daemons
  install-fish                        Install/update ~/.config/fish/conf.d/inerium-dev.fish
  --complete <subcommands|crates|logs>
                                      Print completion candidates for shell integration
EOF
}

run_cargo() {
    local -a prefix=(nice -n 10)
    if command -v ionice >/dev/null 2>&1; then
        prefix+=(ionice -c 2 -n 7)
    fi
    "${prefix[@]}" cargo "$@"
}

load_cargo_metadata() {
    local meta_out
    meta_out="$(cargo metadata --manifest-path "$REPO_DIR/Cargo.toml" --no-deps --format-version 1 \
        | python3 -c '
import json, sys
d = json.load(sys.stdin)
skip = set(sys.argv[1:])
print(d.get("target_directory", ""))
bins = sorted({
    t["name"]
    for p in d.get("packages", [])
    for t in p.get("targets", [])
    if "bin" in t.get("kind", []) and t["name"] not in skip
})
print(" ".join(bins))
' "${SKIP_BINS[@]}")"

    TARGET_DIR="$(printf '%s\n' "$meta_out" | sed -n '1p')"
    local bins_line
    bins_line="$(printf '%s\n' "$meta_out" | sed -n '2p')"
    read -ra RUST_BINS <<< "$bins_line"
}

resolve_active_profile() {
    if [[ -f "$PROFILE_FILE" ]]; then
        local p
        p="$(<"$PROFILE_FILE")"
        if [[ "$p" == "debug" || "$p" == "release" ]]; then
            printf '%s\n' "$p"
            return 0
        fi
    fi
    printf 'release\n'
}

resolve_crate_name() {
    case "$1" in
        bar)               printf 'inerium-bar\n' ;;
        shell|popups)      printf 'inerium-shell\n' ;;
        notify|notifyd)    printf 'inerium-notifyd\n' ;;
        polkit)            printf 'inerium-polkit\n' ;;
        settings)          printf 'inerium-settings\n' ;;
        tools|ctl)         printf 'inerium-tools\n' ;;
        converter|dolphin) printf 'dolphin-convert\n' ;;
        *)                 printf '%s\n' "$1" ;;
    esac
}

stat_fingerprint() {
    stat -c '%i:%Y:%s' "$1" 2>/dev/null || printf 'missing\n'
}

atomic_symlink() {
    local src="$1"
    local dst="$2"
    local tmp
    tmp="$(dirname "$dst")/.tmp.$$.$(basename "$dst")"
    ln -s "$src" "$tmp"
    mv -Tf "$tmp" "$dst"
}

check_profile_binaries_complete() {
    local target_bin_dir="$1"
    local -a missing=()
    for req in inerium-ctl "${DAEMON_BINS[@]}"; do
        if [[ ! -x "$target_bin_dir/$req" ]]; then
            missing+=("$req")
        fi
    done
    if [[ ${#missing[@]} -gt 0 ]]; then
        echo "[dev-mode] Error: cannot switch profile with partial build; missing binaries in $target_bin_dir: ${missing[*]}" >&2
        echo "[dev-mode] Run '$SCRIPT_PATH reload --profile $(basename "$target_bin_dir")' (or 'enable') first to build the full workspace." >&2
        return 1
    fi
    return 0
}

sync_dev_bin_links() {
    local mode="$1" # full | partial
    local profile="$2"
    local target_bin_dir="$TARGET_DIR/$profile"
    mkdir -p "$DEV_BIN"

    declare -A desired=()

    for bin in "${RUST_BINS[@]}"; do
        if [[ -x "$target_bin_dir/$bin" ]]; then
            atomic_symlink "$target_bin_dir/$bin" "$DEV_BIN/$bin"
            desired["$bin"]=1
        elif [[ "$mode" == "full" ]]; then
            echo "[dev-mode] Warning: binary not found at $target_bin_dir/$bin" >&2
        fi
    done

    local ctl_bin="$target_bin_dir/inerium-ctl"
    if [[ -x "$ctl_bin" ]]; then
        local tools_out
        if tools_out="$("$ctl_bin" --list-tools)"; then
            while IFS= read -r link; do
                [[ -z "$link" ]] && continue
                atomic_symlink "inerium-ctl" "$DEV_BIN/$link"
                desired["$link"]=1
            done <<< "$tools_out"
        else
            echo "[dev-mode] Warning: $ctl_bin --list-tools failed; multicall symlinks may be incomplete" >&2
        fi
    fi

    if [[ -d "$REPO_DIR/local/bin" ]]; then
        for script in "$REPO_DIR/local/bin/"*; do
            [[ -f "$script" && -x "$script" ]] || continue
            local sname
            sname="$(basename "$script")"
            atomic_symlink "$script" "$DEV_BIN/$sname"
            desired["$sname"]=1
        done
    fi

    if [[ "$mode" == "full" ]]; then
        local entry ename
        for entry in "$DEV_BIN/"*; do
            [[ -e "$entry" || -L "$entry" ]] || continue
            ename="$(basename "$entry")"
            [[ "$ename" == .tmp.* ]] && continue
            if [[ -z "${desired[$ename]:-}" ]]; then
                rm -f "$entry"
            fi
        done
    fi

    printf '%s\n' "$profile" > "$PROFILE_FILE"
    printf '%s\n' "$REPO_DIR" > "$REPO_FILE"
}

build_binaries() {
    local profile="$1"
    shift
    local -a crates=("$@")
    local -a cmd=(build --manifest-path "$REPO_DIR/Cargo.toml" --target-dir "$TARGET_DIR" -j "$INERIUM_DEV_JOBS")

    if [[ ${#crates[@]} -gt 0 ]]; then
        for c in "${crates[@]}"; do
            cmd+=(-p "$c")
        done
    else
        cmd+=(--workspace)
    fi

    if [[ "$profile" == "release" ]]; then
        cmd+=(--release)
    fi

    echo "[dev-mode] Building ($profile${crates[*]:+, crates: ${crates[*]}})..."
    run_cargo "${cmd[@]}"
}

strip_dev_from_path() {
    local p="$1"
    local out=""
    local IFS=':'
    read -ra parts <<< "$p"
    for part in "${parts[@]}"; do
        [[ -z "$part" || "$part" == "$DEV_BIN" ]] && continue
        if [[ -z "$out" ]]; then
            out="$part"
        else
            out="$out:$part"
        fi
    done
    printf '%s\n' "$out"
}

apply_env() {
    local askpass_bin
    if [[ -x "$DEV_BIN/inerium-askpass" ]]; then
        askpass_bin="$DEV_BIN/inerium-askpass"
    else
        askpass_bin="/usr/bin/inerium-askpass"
    fi

    mkdir -p "$(dirname "$ENV_CONF")"
    cat > "$ENV_CONF" <<EOF
INERIUM_SHELL_DIR=$REPO_DIR
INERIUM_DEV=1
PATH=$DEV_BIN:\${PATH}
SUDO_ASKPASS=$askpass_bin
SSH_ASKPASS=$askpass_bin
EOF

    local cur_path clean_path new_path
    cur_path="$(systemctl --user show-environment | sed -n 's/^PATH=//p' || true)"
    [[ -z "$cur_path" ]] && cur_path="$PATH"
    clean_path="$(strip_dev_from_path "$cur_path")"
    new_path="$DEV_BIN:$clean_path"

    systemctl --user daemon-reload
    systemctl --user set-environment \
        "INERIUM_SHELL_DIR=$REPO_DIR" \
        "INERIUM_DEV=1" \
        "PATH=$new_path" \
        "SUDO_ASKPASS=$askpass_bin" \
        "SSH_ASKPASS=$askpass_bin"

    if [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] && command -v hyprctl >/dev/null 2>&1; then
        hyprctl keyword env "INERIUM_SHELL_DIR,$REPO_DIR" >/dev/null 2>&1 || true
        hyprctl keyword env "INERIUM_DEV,1" >/dev/null 2>&1 || true
        hyprctl keyword env "PATH,$new_path" >/dev/null 2>&1 || true
    fi
}

clear_env() {
    rm -f "$ENV_CONF" "$PROFILE_FILE" "$REPO_FILE"
    rm -rf "$DEV_BIN"

    systemctl --user daemon-reload
    local cur_path clean_path
    cur_path="$(systemctl --user show-environment | sed -n 's/^PATH=//p' || true)"
    if [[ -n "$cur_path" ]]; then
        clean_path="$(strip_dev_from_path "$cur_path")"
        systemctl --user set-environment "PATH=$clean_path"
    fi
    systemctl --user unset-environment INERIUM_SHELL_DIR INERIUM_DEV || true
    systemctl --user set-environment \
        "SUDO_ASKPASS=/usr/bin/inerium-askpass" \
        "SSH_ASKPASS=/usr/bin/inerium-askpass"

    if [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] && command -v hyprctl >/dev/null 2>&1; then
        hyprctl keyword env "INERIUM_SHELL_DIR," >/dev/null 2>&1 || true
        hyprctl keyword env "INERIUM_DEV," >/dev/null 2>&1 || true
        if [[ -n "${clean_path:-}" ]]; then
            hyprctl keyword env "PATH,$clean_path" >/dev/null 2>&1 || true
        fi
    fi
}

restart_services_list() {
    local -a to_restart=("$@")
    if [[ ${#to_restart[@]} -eq 0 ]]; then
        echo "[dev-mode] No daemon restarts needed."
        return 0
    fi
    echo "[dev-mode] Restarting: ${to_restart[*]}..."
    systemctl --user restart "${to_restart[@]}"
}

sync_and_reload() {
    local inerium_bin=""
    if [[ -f "$ENV_CONF" && -x "$DEV_BIN/inerium" ]]; then
        inerium_bin="$DEV_BIN/inerium"
        echo "[dev-mode] Running inerium sync (dev)..."
        INERIUM_SHELL_DIR="$REPO_DIR" "$inerium_bin" sync
    elif [[ -x "/usr/bin/inerium" ]]; then
        echo "[dev-mode] Running /usr/bin/inerium sync..."
        /usr/bin/inerium sync
    fi

    if [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] && command -v hyprctl >/dev/null 2>&1; then
        echo "[dev-mode] Reloading Hyprland..."
        hyprctl reload >/dev/null
    fi
}

show_status() {
    local mode="PACKAGE (/usr/bin)"
    local profile="n/a"
    if [[ -f "$ENV_CONF" && -d "$DEV_BIN" ]]; then
        mode="DEV ($DEV_BIN)"
        profile="$(resolve_active_profile)"
    fi

    echo "Mode:               $mode"
    echo "Profile:            $profile"
    echo "Repo:               $REPO_DIR"
    echo "Target dir:         $TARGET_DIR"
    echo "Systemd env:"
    (systemctl --user show-environment | grep -E '^(INERIUM_SHELL_DIR|INERIUM_DEV|SUDO_ASKPASS|PATH)=' || true) | sed 's/^/  /'

    echo "Resolved commands (using systemd PATH):"
    local sysd_path
    sysd_path="$(systemctl --user show-environment | sed -n 's/^PATH=//p' || true)"
    for cmd in inerium-bar inerium-shell inerium-notifyd inerium-polkit inerium-ctl inerium inerium-popup inerium-theme inerium-settings hypr-screenshot; do
        local resolved
        resolved="$(PATH="$sysd_path" command -v "$cmd" 2>/dev/null || echo 'not found')"
        printf '  %-18s -> %s\n' "$cmd" "$resolved"
    done

    echo "Running daemons:"
    for unit in "${SERVICES[@]}"; do
        local active sub pid exe
        mapfile -t props < <(systemctl --user show -p ActiveState,SubState,MainPID --value "$unit" 2>/dev/null || printf 'unknown\nunknown\n0\n')
        active="${props[0]:-unknown}"
        sub="${props[1]:-unknown}"
        pid="${props[2]:-0}"
        if [[ "$pid" =~ ^[0-9]+$ && "$pid" -gt 0 ]]; then
            exe="$(readlink -f "/proc/$pid/exe" 2>/dev/null || echo 'unreadable')"
            printf '  %-24s %s (%s) pid=%-7s exe=%s\n' "$unit" "$active" "$sub" "$pid" "$exe"
        else
            printf '  %-24s %s (%s)\n' "$unit" "$active" "$sub"
        fi
    done

    if [[ -d "$DEV_BIN" ]]; then
        local -a broken_links=()
        while IFS= read -r l; do
            [[ -n "$l" ]] && broken_links+=("$l")
        done < <(find "$DEV_BIN" -xtype l 2>/dev/null || true)
        if [[ ${#broken_links[@]} -gt 0 ]]; then
            echo "Warning: broken symlinks in $DEV_BIN: ${broken_links[*]}"
        fi
    fi

    if [[ -d "$REPO_DIR/config/systemd/user" ]]; then
        local -a unit_diffs=()
        local -a unit_new=()
        for u in "$REPO_DIR/config/systemd/user/"inerium-*.{service,timer,socket}; do
            [[ -f "$u" ]] || continue
            local name sys_u
            name="$(basename "$u")"
            sys_u="/usr/lib/systemd/user/$name"
            if [[ ! -f "$sys_u" ]]; then
                unit_new+=("$name")
            elif ! cmp -s "$u" "$sys_u"; then
                unit_diffs+=("$name")
            fi
        done
        if [[ ${#unit_diffs[@]} -gt 0 ]]; then
            echo "Warning: repo systemd units differ from /usr/lib/systemd/user/: ${unit_diffs[*]}"
        fi
        if [[ ${#unit_new[@]} -gt 0 ]]; then
            echo "Warning: new repo systemd units not in /usr/lib/systemd/user/: ${unit_new[*]}"
        fi
    fi
}

show_logs() {
    local target="${1:-all}"
    case "$target" in
        -h|--help)
            usage
            exit 0
            ;;
    esac

    local -a units=()
    case "$target" in
        bar)            units=(inerium-bar.service) ;;
        shell|popups)   units=(inerium-popups.service) ;;
        notify|notifyd) units=(inerium-notify.service) ;;
        polkit)         units=(inerium-polkit.service) ;;
        all)            units=("${SERVICES[@]}") ;;
        *)
            echo "Unknown service for logs: $target (expected bar|popups|notify|polkit|all)" >&2
            exit 2
            ;;
    esac

    local -a jargs=(--user -n 50 -f)
    for u in "${units[@]}"; do
        jargs+=(-u "$u")
    done
    exec journalctl "${jargs[@]}"
}

install_fish() {
    mkdir -p "$(dirname "$FISH_CONF")"
    cat > "$FISH_CONF" <<EOF
# Inerium Shell local dev-mode integration & \`idev\` command
# Generated by: $SCRIPT_PATH install-fish

set -gx INERIUM_DEV_SCRIPT "$SCRIPT_PATH"

function _idev_sync_shell_env --description 'Sync current fish session PATH/env with Inerium dev mode state'
    set -l dev_root "\$HOME/.local/share/inerium-dev"
    if set -q XDG_DATA_HOME; and test -n "\$XDG_DATA_HOME"
        set dev_root "\$XDG_DATA_HOME/inerium-dev"
    end
    set -l dev_bin "\$dev_root/bin"

    # Clean legacy universal/global fish_user_paths entries if any
    if set -q fish_user_paths
        while set -l uidx (contains -i -- "\$dev_bin" \$fish_user_paths)
            set -e fish_user_paths[\$uidx]
        end
    end

    if test -d "\$dev_bin"
        fish_add_path --path -g --prepend "\$dev_bin"
        if test -f "\$dev_root/repo"
            set -gx INERIUM_SHELL_DIR (string trim < "\$dev_root/repo")
        else
            set -gx INERIUM_SHELL_DIR "$REPO_DIR"
        end
        set -gx INERIUM_DEV 1
    else
        while set -l idx (contains -i -- "\$dev_bin" \$PATH)
            set -e PATH[\$idx]
        end
        if set -q INERIUM_DEV
            set -l managed_repo "$REPO_DIR"
            if test -f "\$dev_root/repo"
                set managed_repo (string trim < "\$dev_root/repo")
            end
            if test "\$INERIUM_SHELL_DIR" = "\$managed_repo"
                set -e INERIUM_SHELL_DIR
            end
            set -e INERIUM_DEV
        end
    end
end

_idev_sync_shell_env

function idev --description 'Manage Inerium Shell local dev mode'
    if not test -x "\$INERIUM_DEV_SCRIPT"
        echo "Missing \$INERIUM_DEV_SCRIPT" >&2
        return 1
    end

    if test (count \$argv) -eq 0
        "\$INERIUM_DEV_SCRIPT" status
        return \$status
    end

    set -l sub "\$argv[1]"
    set -l rest \$argv[2..-1]

    switch "\$sub"
        case on enable
            "\$INERIUM_DEV_SCRIPT" enable \$rest
            set -l rc \$status
            _idev_sync_shell_env
            return \$rc
        case off disable
            "\$INERIUM_DEV_SCRIPT" disable \$rest
            set -l rc \$status
            _idev_sync_shell_env
            return \$rc
        case r reload
            "\$INERIUM_DEV_SCRIPT" reload \$rest
            set -l rc \$status
            _idev_sync_shell_env
            return \$rc
        case sync
            "\$INERIUM_DEV_SCRIPT" sync \$rest
        case debug
            "\$INERIUM_DEV_SCRIPT" reload --profile debug \$rest
            set -l rc \$status
            _idev_sync_shell_env
            return \$rc
        case release
            "\$INERIUM_DEV_SCRIPT" reload --profile release \$rest
            set -l rc \$status
            _idev_sync_shell_env
            return \$rc
        case s status
            "\$INERIUM_DEV_SCRIPT" status \$rest
        case l logs
            "\$INERIUM_DEV_SCRIPT" logs \$rest
        case '*'
            "\$INERIUM_DEV_SCRIPT" \$argv
    end
end

complete -c idev -f
complete -c idev -n '__fish_use_subcommand' -a 'on' -d 'Enable dev mode'
complete -c idev -n '__fish_use_subcommand' -a 'off' -d 'Disable dev mode'
complete -c idev -n '__fish_use_subcommand' -a 'r' -d 'Rebuild and reload'
complete -c idev -n '__fish_use_subcommand' -a 'sync' -d 'Run inerium sync without cargo'
complete -c idev -n '__fish_use_subcommand' -a 's' -d 'Show status'
complete -c idev -n '__fish_use_subcommand' -a 'l' -d 'Follow daemon logs'
complete -c idev -n '__fish_use_subcommand' -a 'debug' -d 'Switch to debug profile'
complete -c idev -n '__fish_use_subcommand' -a 'release' -d 'Switch to release profile'
complete -c idev -n '__fish_seen_subcommand_from r reload' -a '("--profile" "debug" "release" "--force" "--no-sync" ; "\$INERIUM_DEV_SCRIPT" --complete crates | string split " ")'
complete -c idev -n '__fish_seen_subcommand_from l logs' -a '("\$INERIUM_DEV_SCRIPT" --complete logs | string split " ")'
EOF
    echo "[dev-mode] Installed fish integration at $FISH_CONF"
}

print_complete() {
    local ctx="${1:-subcommands}"
    case "$ctx" in
        subcommands) echo "enable reload sync disable status logs install-fish" ;;
        crates)      echo "bar shell popups notify polkit settings tools converter" ;;
        logs)        echo "bar popups notify polkit all" ;;
        *)           exit 2 ;;
    esac
}

cmd="${1:-}"
shift || true

case "$cmd" in
    --complete)
        print_complete "${1:-subcommands}"
        exit 0
        ;;
    logs)
        show_logs "${1:-all}"
        exit 0
        ;;
    install-fish)
        install_fish
        exit 0
        ;;
    -h|--help|"")
        usage
        [[ -n "$cmd" ]] && exit 0 || exit 2
        ;;
esac

profile=""
do_sync=1
force_restart=0
crates=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --profile)
            profile="${2:-}"
            if [[ "$profile" != "release" && "$profile" != "debug" ]]; then
                echo "Invalid profile: $profile (expected release or debug)" >&2
                exit 2
            fi
            shift 2
            ;;
        -p|--package)
            if [[ -z "${2:-}" ]]; then
                echo "Missing crate name after $1" >&2
                exit 2
            fi
            crates+=("$(resolve_crate_name "$2")")
            shift 2
            ;;
        --no-sync)
            do_sync=0
            shift
            ;;
        --force)
            force_restart=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        -*)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
        *)
            crates+=("$(resolve_crate_name "$1")")
            shift
            ;;
    esac
done

load_cargo_metadata

case "$cmd" in
    enable)
        [[ -z "$profile" ]] && profile="release"
        build_binaries "$profile"
        sync_dev_bin_links full "$profile"
        apply_env
        restart_services_list "${SERVICES[@]}"
        if [[ "$do_sync" -eq 1 ]]; then
            sync_and_reload
        fi
        show_status
        ;;
    reload)
        prev_profile="$(resolve_active_profile)"
        [[ -z "$profile" ]] && profile="$prev_profile"
        target_bin_dir="$TARGET_DIR/$profile"

        if [[ ${#crates[@]} -gt 0 && "$profile" != "$prev_profile" ]]; then
            check_profile_binaries_complete "$target_bin_dir"
        fi

        declare -A before_fp=()
        for b in "${DAEMON_BINS[@]}"; do
            before_fp["$b"]="$(stat_fingerprint "$target_bin_dir/$b")"
        done

        build_binaries "$profile" "${crates[@]}"

        if [[ ${#crates[@]} -gt 0 && "$profile" == "$prev_profile" && -d "$DEV_BIN" ]]; then
            sync_dev_bin_links partial "$profile"
        else
            sync_dev_bin_links full "$profile"
        fi
        apply_env

        declare -A need_restart=()
        for i in "${!DAEMON_BINS[@]}"; do
            b="${DAEMON_BINS[$i]}"
            u="${SERVICES[$i]}"
            after_fp="$(stat_fingerprint "$target_bin_dir/$b")"
            expected_exe="$(readlink -f "$DEV_BIN/$b" 2>/dev/null || true)"

            mapfile -t props < <(systemctl --user show -p ActiveState,MainPID --value "$u" 2>/dev/null || printf 'unknown\n0\n')
            active="${props[0]:-unknown}"
            pid="${props[1]:-0}"
            raw_exe=""
            if [[ "$pid" =~ ^[0-9]+$ && "$pid" -gt 0 ]]; then
                raw_exe="$(readlink "/proc/$pid/exe" 2>/dev/null || true)"
            fi

            if [[ "$force_restart" -eq 1 || "$profile" != "$prev_profile" ]] \
                || [[ "$active" != "active" || ! "$pid" =~ ^[0-9]+$ || "$pid" -eq 0 ]] \
                || [[ "$raw_exe" == *" (deleted)" ]] \
                || [[ -n "$expected_exe" && "$raw_exe" != "$expected_exe" ]] \
                || [[ "${before_fp[$b]}" != "$after_fp" ]]; then
                need_restart["$u"]=1
            fi
        done

        if [[ ${#crates[@]} -gt 0 ]]; then
            for c in "${crates[@]}"; do
                case "$c" in
                    inerium-bar)     need_restart[inerium-bar.service]=1 ;;
                    inerium-shell)   need_restart[inerium-popups.service]=1 ;;
                    inerium-notifyd) need_restart[inerium-notify.service]=1 ;;
                    inerium-polkit)  need_restart[inerium-polkit.service]=1 ;;
                    inerium-settings|dolphin-convert|inerium-greeter) ;;
                    *)
                        for u in "${SERVICES[@]}"; do
                            need_restart["$u"]=1
                        done
                        ;;
                esac
            done
        fi

        declare -a to_restart=()
        for u in "${SERVICES[@]}"; do
            if [[ -n "${need_restart[$u]:-}" ]]; then
                to_restart+=("$u")
            fi
        done

        restart_services_list "${to_restart[@]}"
        if [[ "$do_sync" -eq 1 && ${#crates[@]} -eq 0 ]]; then
            sync_and_reload
        fi
        show_status
        ;;
    sync)
        if [[ -f "$ENV_CONF" && -d "$DEV_BIN" && -d "$REPO_DIR/local/bin" ]]; then
            for script in "$REPO_DIR/local/bin/"*; do
                [[ -f "$script" && -x "$script" ]] || continue
                atomic_symlink "$script" "$DEV_BIN/$(basename "$script")"
            done
        fi
        sync_and_reload
        ;;
    disable)
        clear_env
        restart_services_list "${SERVICES[@]}"
        if [[ "$do_sync" -eq 1 ]]; then
            sync_and_reload
        fi
        show_status
        ;;
    status)
        show_status
        ;;
    *)
        usage >&2
        exit 2
        ;;
esac
