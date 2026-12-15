#!/usr/bin/env bash
set -euo pipefail

# Universal switcher between Inerium Shell package mode (/usr/bin) and isolated dev mode
# using freshly built binaries from Cargo target_directory and assets from REPO_DIR.

SCRIPT_PATH="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
DEFAULT_REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

DEV_ROOT="${XDG_DATA_HOME:-$HOME/.local/share}/inerium-dev"
DEV_BIN="$DEV_ROOT/bin"
PROFILE_FILE="$DEV_ROOT/profile"
REPO_FILE="$DEV_ROOT/repo"
LOCK_FILE="$DEV_ROOT/lock"
ENV_CONF="${XDG_CONFIG_HOME:-$HOME/.config}/environment.d/99-inerium-dev.conf"
FISH_CONF="${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/inerium-dev.fish"
INERIUM_DEV_JOBS="${INERIUM_DEV_JOBS:-4}"

if [[ -n "${INERIUM_DEV_REPO:-}" ]]; then
    REPO_DIR="$INERIUM_DEV_REPO"
elif [[ -f "$ENV_CONF" && -f "$REPO_FILE" ]]; then
    IFS= read -r _active_repo < "$REPO_FILE" || _active_repo=""
    _active_repo="${_active_repo%$'\r'}"
    if [[ -n "$_active_repo" && -d "$_active_repo" ]]; then
        REPO_DIR="$_active_repo"
    else
        REPO_DIR="$DEFAULT_REPO_DIR"
    fi
else
    REPO_DIR="$DEFAULT_REPO_DIR"
fi

if [[ -d "$REPO_DIR" ]]; then
    REPO_DIR="$(cd "$REPO_DIR" && pwd)"
fi

# System/root/greeter binaries that stay on /usr/bin packages
SKIP_BINS=(
    inerium-greeter
    msi-fan-regulator
)

SERVICES=()
DAEMON_BINS=()
LOG_ALIASES=()
declare -A UNIT_BY_ALIAS=()
declare -A BIN_BY_UNIT=()

TARGET_DIR=""
RUST_BINS=()
WORKSPACE_PKGS=()
SKIP_PKGS=()
LIB_ONLY_PKGS=()
declare -A SKIP_PKG_SET=()
declare -A LIB_ONLY_PKG_SET=()
declare -A LIB_REV_DEPS=()

usage() {
    cat <<'EOF'
Usage: dev-mode.sh <command> [options]

Commands:
  enable  [--profile release|debug] [--no-sync]
                                      Build workspace, link dev bin, enable dev env, restart services & sync
  reload  [crates...] [-p <crate>] [--only] [--profile release|debug] [--force] [--sync|--no-sync]
                                      Incremental build, atomic link update, smart daemon restart & sync
  sync                                Refresh local/bin links (if active) and run inerium sync without cargo
  disable [--no-sync]                 Remove dev env & symlinks, revert to /usr/bin package services
  status                              Show active mode, env vars, resolved binaries, and daemon status
  logs    [<service>...|all]          Follow user journal logs for one or more Inerium daemons
  install-fish                        Install/update ~/.config/fish/conf.d/inerium-dev.fish
  --complete <subcommands|crates|logs>
                                      Print newline-delimited completion candidates for shell integration
EOF
}

acquire_lock() {
    mkdir -p "$DEV_ROOT"
    exec 9>"$LOCK_FILE"
    if ! flock -n 9; then
        echo "[dev-mode] Error: another dev-mode operation is in progress (lock held: $LOCK_FILE)." >&2
        exit 1
    fi
}

discover_services() {
    SERVICES=()
    DAEMON_BINS=()
    LOG_ALIASES=()
    UNIT_BY_ALIAS=()
    BIN_BY_UNIT=()

    local unit_dir="$REPO_DIR/config/systemd/user"
    [[ -d "$unit_dir" ]] || return 0

    local f base line unit_type exec_start rest bin alias_short bin_short
    for f in "$unit_dir"/inerium-*.service; do
        [[ -f "$f" ]] || continue
        base="$(basename "$f")"
        [[ "$base" == *@.service ]] && continue

        unit_type=""
        exec_start=""
        while IFS= read -r line || [[ -n "$line" ]]; do
            line="${line%$'\r'}"
            case "$line" in
                Type=*)
                    unit_type="${line#Type=}"
                    unit_type="${unit_type#"${unit_type%%[![:space:]]*}"}"
                    unit_type="${unit_type%"${unit_type##*[![:space:]]}"}"
                    ;;
                ExecStart=*)
                    exec_start="${line#ExecStart=}"
                    exec_start="${exec_start#"${exec_start%%[![:space:]]*}"}"
                    ;;
            esac
        done < "$f"

        [[ "$unit_type" == "oneshot" ]] && continue
        while [[ "$exec_start" == [-@+!:]* ]]; do
            exec_start="${exec_start#?}"
        done
        exec_start="${exec_start#"${exec_start%%[![:space:]]*}"}"
        [[ "$exec_start" == "/usr/bin/env "* ]] || continue

        rest="${exec_start#/usr/bin/env }"
        rest="${rest#"${rest%%[![:space:]]*}"}"
        bin="${rest%%[[:space:]]*}"
        [[ -n "$bin" ]] || continue

        SERVICES+=("$base")
        DAEMON_BINS+=("$bin")
        BIN_BY_UNIT["$base"]="$bin"

        alias_short="${base#inerium-}"
        alias_short="${alias_short%.service}"
        LOG_ALIASES+=("$alias_short")

        UNIT_BY_ALIAS["$alias_short"]="$base"
        UNIT_BY_ALIAS["$base"]="$base"
        UNIT_BY_ALIAS["$bin"]="$base"

        bin_short="${bin#inerium-}"
        if [[ -n "$bin_short" && -z "${UNIT_BY_ALIAS[$bin_short]:-}" ]]; then
            UNIT_BY_ALIAS["$bin_short"]="$base"
        fi
    done

    LOG_ALIASES+=("all")
}

run_cargo() {
    local -a prefix=(nice -n 10)
    if command -v ionice >/dev/null 2>&1; then
        prefix+=(ionice -c 2 -n 7)
    fi
    "${prefix[@]}" cargo "$@"
}

load_cargo_metadata() {
    local best_effort="${1:-0}"
    TARGET_DIR=""
    RUST_BINS=()
    WORKSPACE_PKGS=()
    SKIP_PKGS=()
    LIB_ONLY_PKGS=()
    SKIP_PKG_SET=()
    LIB_ONLY_PKG_SET=()
    LIB_REV_DEPS=()

    local meta_json
    if [[ "$best_effort" -eq 1 ]]; then
        meta_json="$(cargo metadata --manifest-path "$REPO_DIR/Cargo.toml" --no-deps --format-version 1 2>/dev/null)" || return 1
    else
        meta_json="$(cargo metadata --manifest-path "$REPO_DIR/Cargo.toml" --no-deps --format-version 1)" || return 1
    fi

    local meta_out
    meta_out="$(python3 -c '
import collections
import json
import sys

d = json.load(sys.stdin)
skip = set(sys.argv[1:])

print("TARGET\t" + d.get("target_directory", ""))

pkgs = {p["name"]: p for p in d.get("packages", [])}
pkg_names = set(pkgs.keys())

bins = sorted({
    t["name"]
    for p in pkgs.values()
    for t in p.get("targets", [])
    if "bin" in t.get("kind", []) and t["name"] not in skip
})
print("BINS\t" + " ".join(bins))
has_lib = {
    name: any(
        k in ("lib", "rlib", "proc-macro")
        for t in p.get("targets", [])
        for k in t.get("kind", [])
    )
    for name, p in pkgs.items()
}
has_bin = {
    name: any(
        "bin" in t.get("kind", []) and t["name"] not in skip
        for t in p.get("targets", [])
    )
    for name, p in pkgs.items()
}

completable_pkgs = sorted(
    name for name in pkg_names if has_lib[name] or has_bin[name]
)
skip_pkgs = sorted(
    name for name in pkg_names if not has_lib[name] and not has_bin[name]
)
lib_only_pkgs = sorted(
    name for name in pkg_names if has_lib[name] and not has_bin[name]
)
print("PKGS\t" + " ".join(completable_pkgs))
print("SKIP_PKGS\t" + " ".join(skip_pkgs))
print("LIB_ONLY\t" + " ".join(lib_only_pkgs))

rev = collections.defaultdict(set)
for name, p in pkgs.items():
    for dep in p.get("dependencies", []):
        dep_name = dep.get("name")
        if dep_name in pkg_names and dep.get("kind") in (None, "build"):
            rev[dep_name].add(name)

for name in sorted(pkg_names):
    if not has_lib[name]:
        continue
    visited = {name}
    queue = collections.deque([name])
    dependents = []
    while queue:
        cur = queue.popleft()
        for nxt in rev.get(cur, ()):
            if nxt not in visited:
                visited.add(nxt)
                queue.append(nxt)
                if has_bin[nxt]:
                    dependents.append(nxt)
    if dependents:
        expanded = ([name] if has_bin[name] else []) + sorted(dependents)
        print(f"REV\t{name}\t" + " ".join(expanded))
' "${SKIP_BINS[@]}" <<< "$meta_json")" || return 1

    local tag key val
    while IFS=$'\t' read -r tag key val; do
        case "$tag" in
            TARGET)
                TARGET_DIR="$key"
                ;;
            BINS)
                if [[ -n "$key" ]]; then
                    read -ra RUST_BINS <<< "$key"
                fi
                ;;
            PKGS)
                if [[ -n "$key" ]]; then
                    read -ra WORKSPACE_PKGS <<< "$key"
                fi
                ;;
            SKIP_PKGS)
                if [[ -n "$key" ]]; then
                    read -ra SKIP_PKGS <<< "$key"
                    local sp
                    for sp in "${SKIP_PKGS[@]}"; do
                        SKIP_PKG_SET["$sp"]=1
                    done
                fi
                ;;
            LIB_ONLY)
                if [[ -n "$key" ]]; then
                    read -ra LIB_ONLY_PKGS <<< "$key"
                    local lp
                    for lp in "${LIB_ONLY_PKGS[@]}"; do
                        LIB_ONLY_PKG_SET["$lp"]=1
                    done
                fi
                ;;
            REV)
                if [[ -n "$key" && -n "$val" ]]; then
                    LIB_REV_DEPS["$key"]="$val"
                fi
                ;;
        esac
    done <<< "$meta_out"

    [[ -n "$TARGET_DIR" ]] || return 1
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
        hw)                printf 'inerium-hw\n' ;;
        theme)             printf 'inerium-theme\n' ;;
        i18n)              printf 'inerium-i18n\n' ;;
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

sync_local_bin_links() {
    mkdir -p "$DEV_BIN"
    rm -f "$DEV_BIN"/.tmp.*
    declare -A desired_local=()

    if [[ -d "$REPO_DIR/local/bin" ]]; then
        local script sname
        for script in "$REPO_DIR/local/bin/"*; do
            [[ -f "$script" && -x "$script" ]] || continue
            sname="$(basename "$script")"
            atomic_symlink "$script" "$DEV_BIN/$sname"
            desired_local["$sname"]=1
        done
    fi

    local entry ename link_target
    for entry in "$DEV_BIN/"*; do
        [[ -L "$entry" ]] || continue
        ename="$(basename "$entry")"
        link_target="$(readlink "$entry" 2>/dev/null || true)"
        if [[ "$link_target" == "$REPO_DIR/local/bin/"* && -z "${desired_local[$ename]:-}" ]]; then
            rm -f "$entry"
        fi
    done
}

check_profile_binaries_complete() {
    local target_bin_dir="$1"
    local profile_name
    profile_name="$(basename "$target_bin_dir")"
    local -a required=(inerium-ctl)
    local b
    for b in "${DAEMON_BINS[@]}"; do
        [[ "$b" == "inerium-ctl" ]] && continue
        required+=("$b")
    done

    local -a missing=()
    local req
    for req in "${required[@]}"; do
        if [[ ! -x "$target_bin_dir/$req" ]]; then
            missing+=("$req")
        fi
    done
    if [[ ${#missing[@]} -gt 0 ]]; then
        echo "[dev-mode] Error: cannot run partial build; missing binaries in $target_bin_dir: ${missing[*]}" >&2
        echo "[dev-mode] Run '$SCRIPT_PATH reload --profile $profile_name' (or 'enable') first to build the full workspace." >&2
        return 1
    fi
    return 0
}

sync_dev_bin_links() {
    local mode="$1" # full | partial
    local profile="$2"
    local ctl_updated="${3:-0}"
    local target_bin_dir="$TARGET_DIR/$profile"
    mkdir -p "$DEV_BIN"
    rm -f "$DEV_BIN"/.tmp.*

    declare -A desired=()

    local bin
    for bin in "${RUST_BINS[@]}"; do
        if [[ -x "$target_bin_dir/$bin" ]]; then
            atomic_symlink "$target_bin_dir/$bin" "$DEV_BIN/$bin"
            desired["$bin"]=1
        elif [[ "$mode" == "full" ]]; then
            echo "[dev-mode] Warning: binary not found at $target_bin_dir/$bin" >&2
        fi
    done

    local ctl_bin="$target_bin_dir/inerium-ctl"
    local ctl_tools_ok=0
    if [[ -x "$ctl_bin" ]]; then
        local tools_out link
        if tools_out="$("$ctl_bin" --list-tools)"; then
            ctl_tools_ok=1
            while IFS= read -r link; do
                [[ -z "$link" || "$link" == "inerium-ctl" || "$link" == */* ]] && continue
                atomic_symlink "inerium-ctl" "$DEV_BIN/$link"
                desired["$link"]=1
            done <<< "$tools_out"
        else
            echo "[dev-mode] Warning: $ctl_bin --list-tools failed; multicall symlinks may be incomplete" >&2
        fi
    fi

    if [[ -d "$REPO_DIR/local/bin" ]]; then
        local script sname
        for script in "$REPO_DIR/local/bin/"*; do
            [[ -f "$script" && -x "$script" ]] || continue
            sname="$(basename "$script")"
            atomic_symlink "$script" "$DEV_BIN/$sname"
            desired["$sname"]=1
        done
    fi

    local entry ename link_target
    if [[ "$mode" == "full" ]]; then
        for entry in "$DEV_BIN/"*; do
            [[ -e "$entry" || -L "$entry" ]] || continue
            ename="$(basename "$entry")"
            if [[ -z "${desired[$ename]:-}" ]]; then
                rm -f "$entry"
            fi
        done
    else
        for entry in "$DEV_BIN/"*; do
            [[ -L "$entry" ]] || continue
            ename="$(basename "$entry")"
            [[ -n "${desired[$ename]:-}" ]] && continue
            link_target="$(readlink "$entry" 2>/dev/null || true)"
            if [[ "$link_target" == "$REPO_DIR/local/bin/"* ]]; then
                rm -f "$entry"
            elif [[ "$ctl_updated" -eq 1 && "$ctl_tools_ok" -eq 1 && "$ename" != "inerium-ctl" ]] \
                && [[ "$link_target" == "inerium-ctl" || "$link_target" == */inerium-ctl ]]; then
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
    local -a cargo_cmd=(build --manifest-path "$REPO_DIR/Cargo.toml" --target-dir "$TARGET_DIR" -j "$INERIUM_DEV_JOBS")

    if [[ ${#crates[@]} -gt 0 ]]; then
        local c
        for c in "${crates[@]}"; do
            cargo_cmd+=(-p "$c")
        done
    else
        cargo_cmd+=(--workspace)
        local sp
        for sp in "${SKIP_PKGS[@]}"; do
            cargo_cmd+=(--exclude "$sp")
        done
    fi

    if [[ "$profile" == "release" ]]; then
        cargo_cmd+=(--release)
    fi

    echo "[dev-mode] Building ($profile${crates[*]:+, crates: ${crates[*]}})..."
    run_cargo "${cargo_cmd[@]}"
}

strip_dev_from_path() {
    local p="$1"
    local out=""
    local IFS=':'
    local -a parts=()
    read -ra parts <<< "$p"
    local part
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

sync_hyprland_env() {
    local mode="$1" # dev | package
    [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] && command -v hyprctl >/dev/null 2>&1 || return 0

    local cur_path clean_path
    cur_path="$(systemctl --user show-environment 2>/dev/null | sed -n 's/^PATH=//p' || true)"
    [[ -z "$cur_path" ]] && cur_path="$PATH"
    clean_path="$(strip_dev_from_path "$cur_path")"

    if [[ "$mode" == "dev" ]]; then
        local askpass_bin="/usr/bin/inerium-askpass"
        if [[ -x "$DEV_BIN/inerium-askpass" ]]; then
            askpass_bin="$DEV_BIN/inerium-askpass"
        fi
        local new_path="$DEV_BIN${clean_path:+:$clean_path}"
        hyprctl keyword env "INERIUM_SHELL_DIR,$REPO_DIR" >/dev/null 2>&1 || true
        hyprctl keyword env "INERIUM_DEV,1" >/dev/null 2>&1 || true
        hyprctl keyword env "PATH,$new_path" >/dev/null 2>&1 || true
        hyprctl keyword env "SUDO_ASKPASS,$askpass_bin" >/dev/null 2>&1 || true
        hyprctl keyword env "SSH_ASKPASS,$askpass_bin" >/dev/null 2>&1 || true
    else
        hyprctl keyword env "INERIUM_SHELL_DIR," >/dev/null 2>&1 || true
        hyprctl keyword env "INERIUM_DEV," >/dev/null 2>&1 || true
        if [[ -n "$clean_path" ]]; then
            hyprctl keyword env "PATH,$clean_path" >/dev/null 2>&1 || true
        fi
        hyprctl keyword env "SUDO_ASKPASS,/usr/bin/inerium-askpass" >/dev/null 2>&1 || true
        hyprctl keyword env "SSH_ASKPASS,/usr/bin/inerium-askpass" >/dev/null 2>&1 || true
    fi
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
PATH=$DEV_BIN\${PATH:+:\$PATH}
SUDO_ASKPASS=$askpass_bin
SSH_ASKPASS=$askpass_bin
EOF

    local cur_path clean_path new_path
    cur_path="$(systemctl --user show-environment | sed -n 's/^PATH=//p' || true)"
    [[ -z "$cur_path" ]] && cur_path="$PATH"
    clean_path="$(strip_dev_from_path "$cur_path")"
    new_path="$DEV_BIN${clean_path:+:$clean_path}"

    systemctl --user daemon-reload
    systemctl --user set-environment \
        "INERIUM_SHELL_DIR=$REPO_DIR" \
        "INERIUM_DEV=1" \
        "PATH=$new_path" \
        "SUDO_ASKPASS=$askpass_bin" \
        "SSH_ASKPASS=$askpass_bin"

    sync_hyprland_env dev
}

clear_env() {
    rm -f "$ENV_CONF" "$PROFILE_FILE" "$REPO_FILE"
    rm -rf "$DEV_BIN"

    systemctl --user daemon-reload
    local cur_path clean_path
    cur_path="$(systemctl --user show-environment | sed -n 's/^PATH=//p' || true)"
    if [[ -n "$cur_path" ]]; then
        clean_path="$(strip_dev_from_path "$cur_path")"
        if [[ -n "$clean_path" ]]; then
            systemctl --user set-environment "PATH=$clean_path"
        fi
    fi
    systemctl --user unset-environment INERIUM_SHELL_DIR INERIUM_DEV || true
    systemctl --user set-environment \
        "SUDO_ASKPASS=/usr/bin/inerium-askpass" \
        "SSH_ASKPASS=/usr/bin/inerium-askpass"

    sync_hyprland_env package
}

restart_services_list() {
    local -a to_restart=("$@")
    if [[ ${#to_restart[@]} -eq 0 ]]; then
        echo "[dev-mode] No daemon restarts needed."
        return 0
    fi
    local -a runnable=()
    local u load_state
    for u in "${to_restart[@]}"; do
        load_state="$(systemctl --user show -p LoadState --value "$u" 2>/dev/null || echo 'not-found')"
        if [[ "$load_state" == "not-found" || "$load_state" == "masked" ]]; then
            echo "[dev-mode] Warning: skipping $u (LoadState=$load_state)" >&2
            continue
        fi
        runnable+=("$u")
    done
    if [[ ${#runnable[@]} -eq 0 ]]; then
        echo "[dev-mode] No runnable daemon restarts needed."
        return 0
    fi
    echo "[dev-mode] Restarting: ${runnable[*]}..."
    local rc=0
    systemctl --user restart "${runnable[@]}" 9>&- || rc=$?
    if [[ "$rc" -ne 0 ]]; then
        echo "[dev-mode] Error: systemctl --user restart failed (exit $rc)." >&2
        local state
        for u in "${runnable[@]}"; do
            state="$(systemctl --user show -p ActiveState --value "$u" 2>/dev/null || echo 'unknown')"
            if [[ "$state" != "active" ]]; then
                echo "[dev-mode] Last 20 log lines for $u ($state):" >&2
                journalctl --user -u "$u" --no-pager -n 20 >&2 || true
            fi
        done
        return "$rc"
    fi
}

sync_and_reload() {
    local hypr_mode="package"
    if [[ -f "$ENV_CONF" && -d "$DEV_BIN" ]]; then
        hypr_mode="dev"
    fi

    if [[ "$hypr_mode" == "dev" && -x "$DEV_BIN/inerium" ]]; then
        echo "[dev-mode] Running inerium sync (dev)..."
        PATH="$DEV_BIN:$PATH" INERIUM_SHELL_DIR="$REPO_DIR" INERIUM_DEV=1 "$DEV_BIN/inerium" sync 9>&-
    elif [[ -x "/usr/bin/inerium" ]]; then
        echo "[dev-mode] Running /usr/bin/inerium sync..."
        PATH="$(strip_dev_from_path "$PATH")" env -u INERIUM_SHELL_DIR -u INERIUM_DEV /usr/bin/inerium sync 9>&-
    fi

    if [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] && command -v hyprctl >/dev/null 2>&1; then
        echo "[dev-mode] Reloading Hyprland..."
        hyprctl reload 9>&- >/dev/null
        sync_hyprland_env "$hypr_mode"
    fi
}

show_status() {
    local is_dev=0
    local mode="PACKAGE (/usr/bin)"
    local profile="n/a"
    local profile_display="n/a"
    if [[ -f "$ENV_CONF" && -d "$DEV_BIN" ]]; then
        is_dev=1
        mode="DEV ($DEV_BIN)"
        profile="$(resolve_active_profile)"
        if [[ "$profile" == "debug" ]]; then
            profile_display="debug (unoptimized)"
        else
            profile_display="$profile"
        fi
    fi

    local git_info="n/a"
    if command -v git >/dev/null 2>&1 && git -C "$REPO_DIR" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
        local branch sha
        branch="$(git -C "$REPO_DIR" rev-parse --abbrev-ref HEAD 2>/dev/null || echo '?')"
        sha="$(git -C "$REPO_DIR" rev-parse --short HEAD 2>/dev/null || echo '?')"
        git_info="$branch @ $sha"
    fi

    local last_build="n/a"
    local max_mtime=0
    local mt=0
    if [[ -n "$TARGET_DIR" ]]; then
        local check_prof="$profile"
        [[ "$check_prof" == "n/a" ]] && check_prof="release"
        local -a build_bins=()
        if [[ ${#RUST_BINS[@]} -gt 0 ]]; then
            build_bins=("${RUST_BINS[@]}")
        else
            build_bins=("${DAEMON_BINS[@]}" inerium-ctl)
        fi
        local b
        for b in "${build_bins[@]}"; do
            if [[ -e "$TARGET_DIR/$check_prof/$b" ]]; then
                mt="$(stat -c '%Y' "$TARGET_DIR/$check_prof/$b" 2>/dev/null || echo 0)"
                [[ "$mt" -gt "$max_mtime" ]] && max_mtime="$mt"
            fi
        done
    fi
    if [[ "$max_mtime" -eq 0 && "$is_dev" -eq 1 && -f "$PROFILE_FILE" ]]; then
        max_mtime="$(stat -c '%Y' "$PROFILE_FILE" 2>/dev/null || echo 0)"
    fi
    if [[ "$max_mtime" -gt 0 ]]; then
        last_build="$(date -d "@$max_mtime" '+%Y-%m-%d %H:%M:%S' 2>/dev/null || echo 'n/a')"
    fi

    local sysd_env_all sysd_path env_drift=""
    sysd_env_all="$(systemctl --user show-environment 2>/dev/null || true)"
    sysd_path="$(sed -n 's/^PATH=//p' <<< "$sysd_env_all")"
    if [[ "$is_dev" -eq 1 ]]; then
        if ! grep -qx 'INERIUM_DEV=1' <<< "$sysd_env_all" \
            || ! grep -Fqx "INERIUM_SHELL_DIR=$REPO_DIR" <<< "$sysd_env_all" \
            || [[ "$sysd_path" != "$DEV_BIN" && "$sysd_path" != "$DEV_BIN:"* ]]; then
            env_drift=" [ENV DRIFT]"
        fi
    else
        if grep -q '^INERIUM_DEV=' <<< "$sysd_env_all" \
            || grep -q '^INERIUM_SHELL_DIR=' <<< "$sysd_env_all" \
            || [[ ":$sysd_path:" == *":$DEV_BIN:"* ]]; then
            env_drift=" [ENV DRIFT]"
        fi
    fi

    echo "Mode:               $mode"
    echo "Profile:            $profile_display"
    echo "Git:                $git_info"
    echo "Last build:         $last_build"
    echo "Repo:               $REPO_DIR"
    echo "Target dir:         ${TARGET_DIR:-unavailable (cargo metadata failed)}"
    echo "Systemd env:${env_drift}"
    (grep -E '^(INERIUM_SHELL_DIR|INERIUM_DEV|SUDO_ASKPASS|SSH_ASKPASS|PATH)=' <<< "$sysd_env_all" || true) | sed 's/^/  /'

    if [[ -f "$ENV_CONF" && ! -d "$DEV_BIN" ]]; then
        echo "Warning: partial dev state ($ENV_CONF exists without $DEV_BIN); run 'enable' or 'disable'."
    elif [[ ! -f "$ENV_CONF" && -d "$DEV_BIN" ]]; then
        echo "Warning: partial dev state ($DEV_BIN exists without $ENV_CONF); run 'enable' or 'disable'."
    fi

    echo "Resolved commands (using systemd PATH):"
    local -a check_cmds=("${DAEMON_BINS[@]}" inerium-ctl inerium inerium-popup inerium-theme inerium-settings)
    if [[ -d "$REPO_DIR/local/bin" ]]; then
        local script
        for script in "$REPO_DIR/local/bin/"*; do
            [[ -f "$script" && -x "$script" ]] || continue
            check_cmds+=("$(basename "$script")")
        done
    fi
    local cmd_item resolved
    for cmd_item in "${check_cmds[@]}"; do
        resolved="$(PATH="$sysd_path" command -v "$cmd_item" 2>/dev/null || echo 'not found')"
        printf '  %-18s -> %s\n' "$cmd_item" "$resolved"
    done

    echo "Running daemons:"
    local unit load_state active sub pid exe bin_name marker expected_dev_exe expected_pkg_exe
    local -a props=()
    for unit in "${SERVICES[@]}"; do
        bin_name="${BIN_BY_UNIT[$unit]}"
        mapfile -t props < <(systemctl --user show -p LoadState,ActiveState,SubState,MainPID --value "$unit" 2>/dev/null || printf 'not-found\nunknown\nunknown\n0\n')
        load_state="${props[0]:-not-found}"
        active="${props[1]:-unknown}"
        sub="${props[2]:-unknown}"
        pid="${props[3]:-0}"
        if [[ "$load_state" == "not-found" || "$load_state" == "masked" ]]; then
            printf '  %-24s %s (%s) [LoadState=%s]\n' "$unit" "$active" "$sub" "$load_state"
            continue
        fi
        if [[ "$pid" =~ ^[0-9]+$ && "$pid" -gt 0 ]]; then
            exe="$(readlink "/proc/$pid/exe" 2>/dev/null || echo 'unreadable')"
            marker=""
            if [[ "$exe" == *" (deleted)" ]]; then
                marker=" [STALE: deleted]"
            elif [[ "$is_dev" -eq 1 && "$exe" != "unreadable" ]]; then
                expected_dev_exe="$(readlink -f "$DEV_BIN/$bin_name" 2>/dev/null || true)"
                if [[ -z "$expected_dev_exe" || "$exe" != "$expected_dev_exe" ]]; then
                    marker=" [MISMATCH: expected ${expected_dev_exe:-$DEV_BIN/$bin_name}]"
                fi
            elif [[ "$is_dev" -eq 0 && "$exe" != "unreadable" ]]; then
                expected_pkg_exe="$(readlink -f "/usr/bin/$bin_name" 2>/dev/null || echo "/usr/bin/$bin_name")"
                if [[ "$exe" != "$expected_pkg_exe" ]]; then
                    marker=" [MISMATCH: expected $expected_pkg_exe]"
                fi
            fi
            printf '  %-24s %s (%s) pid=%-7s exe=%s%s\n' "$unit" "$active" "$sub" "$pid" "$exe" "$marker"
        else
            printf '  %-24s %s (%s)\n' "$unit" "$active" "$sub"
        fi
    done

    if [[ -d "$DEV_BIN" ]]; then
        local -a broken_links=()
        local l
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
        local u name sys_u
        for u in "$REPO_DIR/config/systemd/user/"inerium-*.{service,timer,socket}; do
            [[ -f "$u" ]] || continue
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
    local -a targets=("$@")
    if [[ ${#targets[@]} -eq 0 ]]; then
        targets=("all")
    fi

    local t
    for t in "${targets[@]}"; do
        case "$t" in
            -h|--help)
                usage
                exit 0
                ;;
        esac
    done

    local -a units=()
    declare -A seen_units=()
    local u resolved_u
    for t in "${targets[@]}"; do
        if [[ "$t" == "all" ]]; then
            for u in "${SERVICES[@]}"; do
                if [[ -z "${seen_units[$u]:-}" ]]; then
                    seen_units["$u"]=1
                    units+=("$u")
                fi
            done
        elif [[ -n "${UNIT_BY_ALIAS[$t]:-}" ]]; then
            resolved_u="${UNIT_BY_ALIAS[$t]}"
            if [[ -z "${seen_units[$resolved_u]:-}" ]]; then
                seen_units["$resolved_u"]=1
                units+=("$resolved_u")
            fi
        else
            local expected
            expected="$(IFS='|'; echo "${LOG_ALIASES[*]}")"
            echo "Unknown service for logs: $t (expected ${expected:-all})" >&2
            exit 2
        fi
    done

    if [[ ${#units[@]} -eq 0 ]]; then
        echo "[dev-mode] No services discovered under $REPO_DIR/config/systemd/user" >&2
        exit 1
    fi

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
    set -l managed_repo_arg ""
    if test (count \$argv) -ge 1
        set managed_repo_arg "\$argv[1]"
    end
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
        fish_add_path --path -g --prepend --move "\$dev_bin"
        if test -f "\$dev_root/repo"
            set -gx INERIUM_SHELL_DIR (string trim < "\$dev_root/repo")
        else
            set -gx INERIUM_SHELL_DIR "$DEFAULT_REPO_DIR"
        end
        set -gx INERIUM_DEV 1
        set -g _idev_managed_repo "\$INERIUM_SHELL_DIR"
        set -l askpass_bin "/usr/bin/inerium-askpass"
        if test -x "\$dev_bin/inerium-askpass"
            set askpass_bin "\$dev_bin/inerium-askpass"
        end
        set -gx SUDO_ASKPASS "\$askpass_bin"
        set -gx SSH_ASKPASS "\$askpass_bin"
    else
        while set -l idx (contains -i -- "\$dev_bin" \$PATH)
            set -e PATH[\$idx]
        end
        set -l managed_repo "\$managed_repo_arg"
        if test -z "\$managed_repo"; and set -q _idev_managed_repo
            set managed_repo "\$_idev_managed_repo"
        end
        if test -z "\$managed_repo"
            if test -f "\$dev_root/repo"
                set managed_repo (string trim < "\$dev_root/repo")
            else
                set managed_repo "$DEFAULT_REPO_DIR"
            end
        end
        if set -q INERIUM_SHELL_DIR
            if test -z "\$INERIUM_SHELL_DIR"; or test "\$INERIUM_SHELL_DIR" = "\$managed_repo"
                set -e INERIUM_SHELL_DIR
            end
        end
        if set -q _idev_managed_repo
            set -e _idev_managed_repo
        end
        if set -q INERIUM_DEV
            set -e INERIUM_DEV
        end
        if set -q SUDO_ASKPASS; and string match -q -- "\$dev_bin/*" "\$SUDO_ASKPASS"
            set -gx SUDO_ASKPASS "/usr/bin/inerium-askpass"
        end
        if set -q SSH_ASKPASS; and string match -q -- "\$dev_bin/*" "\$SSH_ASKPASS"
            set -gx SSH_ASKPASS "/usr/bin/inerium-askpass"
        end
    end
end

_idev_sync_shell_env

function _idev_auto_sync --on-event fish_prompt --description 'Auto-sync fish env if Inerium dev-mode state changed externally'
    set -l dev_bin "\$HOME/.local/share/inerium-dev/bin"
    if set -q XDG_DATA_HOME; and test -n "\$XDG_DATA_HOME"
        set dev_bin "\$XDG_DATA_HOME/inerium-dev/bin"
    end
    if test -d "\$dev_bin"
        if not set -q INERIUM_DEV; or test "\$INERIUM_DEV" != "1"
            _idev_sync_shell_env
        end
    else
        if set -q INERIUM_DEV
            _idev_sync_shell_env
        end
    end
end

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
            set -l dev_root "\$HOME/.local/share/inerium-dev"
            if set -q XDG_DATA_HOME; and test -n "\$XDG_DATA_HOME"
                set dev_root "\$XDG_DATA_HOME/inerium-dev"
            end
            set -l managed_repo ""
            if test -f "\$dev_root/repo"
                set managed_repo (string trim < "\$dev_root/repo")
            end
            "\$INERIUM_DEV_SCRIPT" disable \$rest
            set -l rc \$status
            _idev_sync_shell_env "\$managed_repo"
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

function _idev_cmd_is
    set -l tokens (commandline -opc)
    test (count \$tokens) -ge 2; and contains -- \$tokens[2] \$argv
end

complete -c idev -f
complete -c idev -n '__fish_use_subcommand' -a 'on' -d 'Enable dev mode'
complete -c idev -n '__fish_use_subcommand' -a 'enable' -d 'Enable dev mode'
complete -c idev -n '__fish_use_subcommand' -a 'off' -d 'Disable dev mode'
complete -c idev -n '__fish_use_subcommand' -a 'disable' -d 'Disable dev mode'
complete -c idev -n '__fish_use_subcommand' -a 'r' -d 'Rebuild and reload'
complete -c idev -n '__fish_use_subcommand' -a 'reload' -d 'Rebuild and reload'
complete -c idev -n '__fish_use_subcommand' -a 'sync' -d 'Run inerium sync without cargo'
complete -c idev -n '__fish_use_subcommand' -a 's' -d 'Show status'
complete -c idev -n '__fish_use_subcommand' -a 'status' -d 'Show status'
complete -c idev -n '__fish_use_subcommand' -a 'l' -d 'Follow daemon logs'
complete -c idev -n '__fish_use_subcommand' -a 'logs' -d 'Follow daemon logs'
complete -c idev -n '__fish_use_subcommand' -a 'debug' -d 'Switch to debug profile'
complete -c idev -n '__fish_use_subcommand' -a 'release' -d 'Switch to release profile'
complete -c idev -n '__fish_use_subcommand' -a 'install-fish' -d 'Install fish integration'

complete -c idev -n '_idev_cmd_is on enable' -l profile -r -f -a 'debug release' -d 'Build profile'
complete -c idev -n '_idev_cmd_is on enable' -l no-sync -d 'Skip inerium sync'

complete -c idev -n '_idev_cmd_is off disable' -l no-sync -d 'Skip inerium sync'

complete -c idev -n '_idev_cmd_is r reload' -l profile -r -f -a 'debug release' -d 'Build profile'
complete -c idev -n '_idev_cmd_is r reload debug release' -l only -d 'Do not expand lib reverse dependencies'
complete -c idev -n '_idev_cmd_is r reload debug release' -l force -d 'Force restart daemons / profile switch'
complete -c idev -n '_idev_cmd_is r reload debug release' -l sync -d 'Force inerium sync even on partial reload'
complete -c idev -n '_idev_cmd_is r reload debug release' -l no-sync -d 'Skip inerium sync'
complete -c idev -n '_idev_cmd_is r reload debug release; and not __fish_prev_arg_in --profile' -a '("\$INERIUM_DEV_SCRIPT" --complete crates)'
complete -c idev -n '_idev_cmd_is l logs' -a '("\$INERIUM_DEV_SCRIPT" --complete logs)'
EOF
    echo "[dev-mode] Installed fish integration at $FISH_CONF"
}

print_complete() {
    local ctx="${1:-subcommands}"
    case "$ctx" in
        subcommands)
            printf '%s\n' enable reload sync disable status logs install-fish
            ;;
        crates)
            if load_cargo_metadata 1 && [[ ${#WORKSPACE_PKGS[@]} -gt 0 ]]; then
                printf '%s\n' "${WORKSPACE_PKGS[@]}"
            else
                printf '%s\n' bar shell popups notify polkit settings tools converter
            fi
            ;;
        logs)
            discover_services
            printf '%s\n' "${LOG_ALIASES[@]}"
            ;;
        *)
            exit 2
            ;;
    esac
}

cmd="${1:-}"
shift || true

case "$cmd" in
    --complete)
        print_complete "${1:-subcommands}"
        exit 0
        ;;
    -h|--help|"")
        usage
        [[ -n "$cmd" ]] && exit 0 || exit 2
        ;;
esac

if [[ ! -d "$REPO_DIR" ]]; then
    echo "[dev-mode] Error: repository directory does not exist: $REPO_DIR" >&2
    exit 2
fi

case "$cmd" in
    logs)
        discover_services
        show_logs "$@"
        exit 0
        ;;
    install-fish)
        if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
            usage
            exit 0
        elif [[ $# -gt 0 ]]; then
            echo "[dev-mode] Error: 'install-fish' does not accept arguments: $*" >&2
            exit 2
        fi
        install_fish
        exit 0
        ;;
esac

profile=""
has_sync=0
has_no_sync=0
force_restart=0
only_crates=0
used_package_flag=0
crates=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --profile)
            if [[ -n "$profile" ]]; then
                echo "[dev-mode] Error: --profile cannot be specified more than once." >&2
                exit 2
            fi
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
            used_package_flag=1
            crates+=("$(resolve_crate_name "$2")")
            shift 2
            ;;
        --only)
            only_crates=1
            shift
            ;;
        --sync)
            has_sync=1
            shift
            ;;
        --no-sync)
            has_no_sync=1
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

if [[ "$has_sync" -eq 1 && "$has_no_sync" -eq 1 ]]; then
    echo "[dev-mode] Error: --sync and --no-sync cannot be used together." >&2
    exit 2
fi

case "$cmd" in
    enable)
        if [[ "$only_crates" -eq 1 || "$force_restart" -eq 1 || "$has_sync" -eq 1 || "$used_package_flag" -eq 1 ]]; then
            echo "[dev-mode] Error: 'enable' only supports --profile and --no-sync." >&2
            exit 2
        fi
        if [[ ${#crates[@]} -gt 0 ]]; then
            echo "[dev-mode] Error: 'enable' does not accept crate arguments: ${crates[*]}" >&2
            exit 2
        fi
        ;;
    disable)
        if [[ -n "$profile" || "$only_crates" -eq 1 || "$force_restart" -eq 1 || "$has_sync" -eq 1 || "$used_package_flag" -eq 1 ]]; then
            echo "[dev-mode] Error: 'disable' only supports --no-sync." >&2
            exit 2
        fi
        if [[ ${#crates[@]} -gt 0 ]]; then
            echo "[dev-mode] Error: 'disable' does not accept positional arguments: ${crates[*]}" >&2
            exit 2
        fi
        ;;
    sync|status)
        if [[ -n "$profile" || "$only_crates" -eq 1 || "$force_restart" -eq 1 || "$has_sync" -eq 1 || "$has_no_sync" -eq 1 || "$used_package_flag" -eq 1 || ${#crates[@]} -gt 0 ]]; then
            echo "[dev-mode] Error: '$cmd' does not accept additional flags or arguments." >&2
            exit 2
        fi
        ;;
    reload)
        ;;
    *)
        echo "[dev-mode] Error: unknown command '$cmd'." >&2
        usage >&2
        exit 2
        ;;
esac

discover_services

case "$cmd" in
    enable|reload|disable|sync)
        acquire_lock
        ;;
esac

case "$cmd" in
    enable)
        load_cargo_metadata 0
        [[ -z "$profile" ]] && profile="release"
        build_binaries "$profile"
        sync_dev_bin_links full "$profile" 1
        apply_env
        restart_services_list "${SERVICES[@]}"
        if [[ "$has_no_sync" -eq 0 ]]; then
            sync_and_reload
        fi
        show_status
        ;;
    reload)
        load_cargo_metadata 0
        prev_profile="$(resolve_active_profile)"
        [[ -z "$profile" ]] && profile="$prev_profile"
        target_bin_dir="$TARGET_DIR/$profile"

        if [[ ${#crates[@]} -gt 0 ]]; then
            for c in "${crates[@]}"; do
                if [[ -n "${SKIP_PKG_SET[$c]:-}" ]]; then
                    echo "[dev-mode] Error: '$c' is a system package managed via /usr/bin and cannot be reloaded in dev mode." >&2
                    exit 2
                fi
                if [[ "$only_crates" -eq 1 && -n "${LIB_ONLY_PKG_SET[$c]:-}" ]]; then
                    echo "[dev-mode] Error: '$c' is a library-only crate; '--only' would not update any binary. Omit '--only' to rebuild dependent binaries." >&2
                    exit 2
                fi
            done
            if [[ ! -f "$ENV_CONF" || ! -d "$DEV_BIN" ]]; then
                echo "[dev-mode] Error: dev mode is not active; partial reload of crates (${crates[*]}) is not allowed." >&2
                echo "[dev-mode] Run '$SCRIPT_PATH enable' (or full 'reload' / 'debug' / 'release' without crate names) first." >&2
                exit 1
            fi
            if [[ "$profile" != "$prev_profile" && "$force_restart" -ne 1 ]]; then
                echo "[dev-mode] Error: cannot switch profile ($prev_profile -> $profile) on a partial reload without --force." >&2
                echo "[dev-mode] Run '$SCRIPT_PATH reload --profile $profile' to rebuild the full workspace, or pass --force." >&2
                exit 1
            fi
            check_profile_binaries_complete "$target_bin_dir"
        fi

        if [[ ${#crates[@]} -gt 0 && "$only_crates" -eq 0 ]]; then
            declare -a expanded_crates=()
            declare -A seen_crates=()
            for c in "${crates[@]}"; do
                if [[ -n "${LIB_REV_DEPS[$c]:-}" ]]; then
                    echo "[dev-mode] Expanding lib crate $c -> ${LIB_REV_DEPS[$c]}"
                    read -ra rev_list <<< "${LIB_REV_DEPS[$c]}"
                    for rc in "${rev_list[@]}"; do
                        if [[ -z "${seen_crates[$rc]:-}" ]]; then
                            seen_crates["$rc"]=1
                            expanded_crates+=("$rc")
                        fi
                    done
                else
                    if [[ -z "${seen_crates[$c]:-}" ]]; then
                        seen_crates["$c"]=1
                        expanded_crates+=("$c")
                    fi
                fi
            done
            crates=("${expanded_crates[@]}")
        fi

        declare -A before_fp=()
        for b in "${DAEMON_BINS[@]}"; do
            before_fp["$b"]="$(stat_fingerprint "$target_bin_dir/$b")"
        done
        before_ctl_fp="$(stat_fingerprint "$target_bin_dir/inerium-ctl")"

        build_binaries "$profile" "${crates[@]}"

        after_ctl_fp="$(stat_fingerprint "$target_bin_dir/inerium-ctl")"
        ctl_updated=0
        if [[ "$before_ctl_fp" != "$after_ctl_fp" ]]; then
            ctl_updated=1
        else
            for c in "${crates[@]}"; do
                if [[ "$c" == "inerium-tools" ]]; then
                    ctl_updated=1
                    break
                fi
            done
        fi

        if [[ ${#crates[@]} -gt 0 && "$profile" == "$prev_profile" && -d "$DEV_BIN" ]]; then
            sync_dev_bin_links partial "$profile" "$ctl_updated"
        else
            sync_dev_bin_links full "$profile" 1
        fi
        apply_env

        declare -A need_restart=()
        for u in "${SERVICES[@]}"; do
            b="${BIN_BY_UNIT[$u]}"
            after_fp="$(stat_fingerprint "$target_bin_dir/$b")"
            expected_exe="$(readlink -f "$DEV_BIN/$b" 2>/dev/null || true)"

            mapfile -t props < <(systemctl --user show -p LoadState,ActiveState,MainPID --value "$u" 2>/dev/null || printf 'not-found\nunknown\n0\n')
            load_state="${props[0]:-not-found}"
            active="${props[1]:-unknown}"
            pid="${props[2]:-0}"
            if [[ "$load_state" == "not-found" || "$load_state" == "masked" ]]; then
                echo "[dev-mode] Warning: skipping $u (LoadState=$load_state)" >&2
                continue
            fi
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

        declare -a to_restart=()
        for u in "${SERVICES[@]}"; do
            if [[ -n "${need_restart[$u]:-}" ]]; then
                to_restart+=("$u")
            fi
        done

        restart_services_list "${to_restart[@]}"
        if [[ "$has_no_sync" -eq 0 ]] && [[ "$has_sync" -eq 1 || ${#crates[@]} -eq 0 ]]; then
            sync_and_reload
        fi
        show_status
        ;;
    sync)
        if [[ -f "$ENV_CONF" && -d "$DEV_BIN" ]]; then
            sync_local_bin_links
        fi
        sync_and_reload
        ;;
    disable)
        clear_env
        restart_services_list "${SERVICES[@]}"
        if [[ "$has_no_sync" -eq 0 ]]; then
            sync_and_reload
        fi
        show_status
        ;;
    status)
        load_cargo_metadata 1 || true
        show_status
        ;;
    *)
        usage >&2
        exit 2
        ;;
esac
