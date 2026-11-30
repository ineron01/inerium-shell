#!/usr/bin/env bash
# ============================================================================
# scripts/install/00-helpers.sh — Logging, execution & file helpers
# ============================================================================

log()  { printf '[inerium-shell] %s\n' "$*"; }
warn() { printf '[inerium-shell] WARNING: %s\n' "$*" >&2; }

# Manifest recording fallbacks (overridden when 05-manifest.sh is loaded)
manifest_record_binary() { :; }
manifest_record_symlink() { :; }
manifest_record_template() { :; }
manifest_record_config() { :; }
manifest_record_system_file() { :; }
manifest_record_user_unit() { :; }
manifest_record_system_unit() { :; }
manifest_record_addon() { :; }

has_gum() {
    command -v gum >/dev/null 2>&1 && [[ -t 0 && -t 1 ]]
}

use_tui() {
    [[ "$DRY_RUN" -eq 0 && "$NON_INTERACTIVE" -eq 0 ]] && has_gum
}

check_not_root() {
    if [[ "$EUID" -eq 0 ]]; then
        if [[ "${DRY_RUN:-0}" -eq 1 ]]; then
            return 0
        fi
        echo "Run install.sh as your regular user (not root/sudo); it calls sudo itself." >&2
        exit 1
    fi
}

restore_terminal() {
    [[ -t 1 ]] || return 0
    tput cnorm 2>/dev/null || printf '\033[?25h'
    stty echo 2>/dev/null || true
}

init_log_file() {
    if [[ "$DRY_RUN" -eq 0 ]]; then
        mkdir -p "$(dirname "$LOG_FILE")"
        : > "$LOG_FILE"
    fi
}

init_sudo_keepalive() {
    if [[ "$DRY_RUN" -eq 0 && -z "${INERIUM_SUDO_KEEPALIVE:-}" ]]; then
        if ! sudo -n true 2>/dev/null; then
            sudo -v
        fi
        ( while kill -0 "$$" 2>/dev/null; do sudo -n -v 2>/dev/null; sleep 50; done ) &
        export INERIUM_SUDO_KEEPALIVE=$!
    fi
}

run() {
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[DRY-RUN] %s\n' "$*"
    else
        # shellcheck disable=SC2294
        eval "$@"
    fi
}

download_file() {
    local url="$1"
    local output="$2"
    local max_time="${3:-300}"
    local part="${output}.part"

    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[DRY-RUN] download_file %s -> %s (max %ss)\n' "$url" "$output" "$max_time"
        return 0
    fi

    mkdir -p "$(dirname "$output")"

    if curl -fSL \
        --show-error \
        --connect-timeout 20 \
        --speed-limit 10240 \
        --speed-time 30 \
        --max-time "$max_time" \
        --retry 3 \
        --retry-delay 2 \
        --retry-connrefused \
        -C - \
        "$url" -o "$part"; then
        mv -f "$part" "$output"
        return 0
    else
        local rc=$?
        rm -f "$part"
        return $rc
    fi
}

run_step() {
    local title="$1"
    shift
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[DRY-RUN] %s: %s\n' "$title" "$*"
        return 0
    fi
    # Proactively validate and refresh sudo in foreground to prevent background prompt deadlock under gum spin
    if [[ "$DRY_RUN" -eq 0 && "${NON_INTERACTIVE:-0}" -eq 0 && -t 0 ]]; then
        if ! sudo -n true 2>/dev/null; then
            sudo -v
        else
            sudo -n -v 2>/dev/null || sudo -v
        fi
    fi
    if use_tui; then
        printf '\n=== %s (%s) ===\n' "$title" "$(date '+%H:%M:%S')" >> "$LOG_FILE"
        local had_monitor=0
        [[ $- == *m* ]] && had_monitor=1
        set -m
        "$@" < /dev/null >> "$LOG_FILE" 2>&1 &
        local step_pid=$!
        (( had_monitor == 0 )) && set +m
        if ! gum spin --spinner dot --title "$title" -- tail --pid="$step_pid" -f /dev/null; then
            kill -TERM -"$step_pid" 2>/dev/null || true
            sleep 0.2
            kill -KILL -"$step_pid" 2>/dev/null || true
            wait "$step_pid" 2>/dev/null || true
            restore_terminal
            return 1
        fi
        if ! wait "$step_pid"; then
            restore_terminal
            printf '\n[inerium-shell] ERROR during: %s\n' "$title" >&2
            printf '[inerium-shell] Last 25 lines of %s:\n' "$LOG_FILE" >&2
            tail -n 25 "$LOG_FILE" >&2 || true
            return 1
        fi
        printf '[inerium-shell] [✓] %s\n' "$title"
    else
        log "$title"
        "$@" < /dev/null
        printf '[inerium-shell] [✓] %s\n' "$title"
    fi
}

run_live_step() {
    local title="$1"
    shift
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[DRY-RUN] %s: %s\n' "$title" "$*"
        return 0
    fi
    if [[ "$DRY_RUN" -eq 0 && "${NON_INTERACTIVE:-0}" -eq 0 && -t 0 ]]; then
        if ! sudo -n true 2>/dev/null; then
            sudo -v
        else
            sudo -n -v 2>/dev/null || sudo -v
        fi
    fi
    printf '\n=== %s (%s) ===\n' "$title" "$(date '+%H:%M:%S')" >> "$LOG_FILE"
    log "$title"

    local status=0
    if [[ "${INERIUM_IN_LIVE_STEP:-0}" -eq 1 ]]; then
        "$@" || status=$?
        if [[ $status -ne 0 ]]; then
            printf '\n[inerium-shell] ERROR during: %s (exit code %d)\n' "$title" "$status" >&2
            return $status
        fi
        printf '[inerium-shell] [✓] %s\n' "$title"
        return 0
    fi

    if [[ -w "$LOG_FILE" || -d "$(dirname "$LOG_FILE")" ]]; then
        exec 3>&1 4>&2
        exec > >(tee -a "$LOG_FILE") 2> >(tee -a "$LOG_FILE" >&2)
        INERIUM_IN_LIVE_STEP=1
        "$@" || status=$?
        INERIUM_IN_LIVE_STEP=0
        exec 1>&3 2>&4 3>&- 4>&-
        sleep 0.05
    else
        INERIUM_IN_LIVE_STEP=1
        "$@" || status=$?
        INERIUM_IN_LIVE_STEP=0
    fi

    if [[ $status -ne 0 ]]; then
        printf '\n[inerium-shell] ERROR during: %s (exit code %d)\n' "$title" "$status" >&2
        return $status
    fi
    printf '[inerium-shell] [✓] %s\n' "$title"
}

run_live_dryrun_aware_step() {
    local title="$1"
    shift
    if [[ "$DRY_RUN" -eq 1 ]]; then
        log "[DRY-RUN] $title"
        "$@"
        return $?
    fi
    run_live_step "$title" "$@"
}

link_item() {
    local src="$1"
    local dst="$2"
    manifest_record_symlink "$dst" "$src"
    if [[ "$DRY_RUN" -eq 1 ]]; then
        if [[ -e "$dst" && ! -L "$dst" ]]; then
            printf '[DRY-RUN] mv %s -> %s.bak.%s\n' "$dst" "$dst" "$BACKUP_STAMP"
        fi
        printf '[DRY-RUN] ln -sfn %s -> %s\n' "$src" "$dst"
        return 0
    fi
    mkdir -p "$(dirname "$dst")"
    if [[ -L "$dst" ]]; then
        if [[ "$(readlink -f "$dst" 2>/dev/null || true)" == "$(readlink -f "$src" 2>/dev/null || true)" ]]; then
            return 0
        fi
    elif [[ -e "$dst" ]]; then
        local bak="${dst}.bak.${BACKUP_STAMP}"
        log "Backing up existing target: $dst -> $bak"
        mv "$dst" "$bak"
    fi
    ln -sfn "$src" "$dst"
}

deploy_config_file() {
    local src="$1"
    local dst="$2"
    local mode="${3:-644}"
    local category="${4:-ui}"
    manifest_record_config "$dst"

    local should_update=0
    case "${UPDATE_CONFIGS_MODE:-}" in
        all)
            should_update=1
            ;;
        ui)
            [[ "$category" == "ui" ]] && should_update=1
            ;;
        none|"")
            if [[ "${UPDATE_CONFIGS:-0}" -eq 1 ]]; then
                [[ "$category" == "ui" ]] && should_update=1
            fi
            ;;
    esac

    if [[ "$DRY_RUN" -eq 1 ]]; then
        if [[ -L "$dst" ]]; then
            local link_target src_canon
            link_target="$(readlink -f "$dst" 2>/dev/null || true)"
            src_canon="$(readlink -f "$src" 2>/dev/null || true)"
            if [[ -n "$link_target" && ( "$link_target" == "$src_canon" || ( -n "${REPO_DIR:-}" && "$link_target" == "$REPO_DIR"/* ) ) ]]; then
                printf '[DRY-RUN] preserve repo symlink %s\n' "$dst"
                return 0
            fi
        fi
        if [[ ! -e "$dst" && ! -L "$dst" ]]; then
            printf '[DRY-RUN] install -m %s %s -> %s\n' "$mode" "$src" "$dst"
        elif [[ "$should_update" -eq 1 ]]; then
            if ! cmp -s "$src" "$dst" 2>/dev/null; then
                printf '[DRY-RUN] mv %s -> %s.bak.%s && install -m %s %s -> %s\n' "$dst" "$dst" "$BACKUP_STAMP" "$mode" "$src" "$dst"
            fi
        else
            printf '[DRY-RUN] [skip] %s (user config preserved)\n' "$dst"
        fi
        return 0
    fi

    mkdir -p "$(dirname "$dst")"

    # If target already exists (file or symlink)
    if [[ -e "$dst" || -L "$dst" ]]; then
        # If it's a symlink pointing to the repository, preserve it unless updating
        if [[ -L "$dst" ]]; then
            local link_target src_canon
            link_target="$(readlink -f "$dst" 2>/dev/null || true)"
            src_canon="$(readlink -f "$src" 2>/dev/null || true)"
            if [[ -n "$link_target" && ( "$link_target" == "$src_canon" || ( -n "${REPO_DIR:-}" && "$link_target" == "$REPO_DIR"/* ) ) ]]; then
                [[ "$should_update" -ne 1 ]] && log "[skip] $dst (user config preserved)"
                return 0
            fi
        fi

        if [[ "$should_update" -ne 1 ]]; then
            log "[skip] $dst (user config preserved)"
            return 0
        fi

        # should_update=1: only backup & overwrite if content differs
        if cmp -s "$src" "$dst" 2>/dev/null; then
            return 0
        fi

        local bak="${dst}.bak.${BACKUP_STAMP}"
        log "Backing up user config: $dst -> $bak"
        mv "$dst" "$bak"
    fi

    install -m "$mode" "$src" "$dst"
}

render_template() {
    local tpl="$1"
    local dst="$2"
    local only_if_missing="${3:-0}"
    manifest_record_template "$dst"
    if [[ "$only_if_missing" -eq 1 && -e "$dst" ]]; then
        log "Keeping existing mutable file: $dst"
        return 0
    fi
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[DRY-RUN] render %s -> %s\n' "$tpl" "$dst"
        return 0
    fi
    mkdir -p "$(dirname "$dst")"
    sed -e "s|__HOME__|$HOME|g" -e "s|__USER__|$USER|g" "$tpl" > "${dst}.tmp"
    mv -f "${dst}.tmp" "$dst"
}

install_root_if_changed() {
    local mode="$1"
    local src="$2"
    local dst="$3"
    manifest_record_system_file "$dst"
    if [[ "$DRY_RUN" -eq 1 ]]; then
        if ! cmp -s "$src" "$dst" 2>/dev/null; then
            printf '[DRY-RUN] sudo install -m %s %s -> %s\n' "$mode" "$src" "$dst"
        fi
        return 0
    fi
    if ! cmp -s "$src" "$dst" 2>/dev/null; then
        sudo install -d -m 755 "$(dirname "$dst")"
        sudo install -m "$mode" "$src" "$dst"
    fi
}

install_sudoers_template() {
    local tpl="$1"
    local dst="$2"
    manifest_record_system_file "$dst"
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[DRY-RUN] render sudoers %s -> %s (visudo -cf)\n' "$tpl" "$dst"
        return 0
    fi
    local tmp
    tmp="$(mktemp)"
    sed -e "s|__HOME__|$HOME|g" -e "s|__USER__|$USER|g" "$tpl" > "$tmp"
    if sudo cmp -s "$tmp" "$dst" 2>/dev/null; then
        rm -f "$tmp"
        return 0
    fi
    if sudo visudo -cf "$tmp" >/dev/null 2>&1; then
        sudo install -m 0440 "$tmp" "$dst"
    else
        warn "Invalid sudoers syntax in $tpl; skipped $dst"
    fi
    rm -f "$tmp"
}

user_unit_path() {
    local d
    for d in "$HOME/.config/systemd/user" /etc/systemd/user /usr/lib/systemd/user; do
        if [[ -e "$d/$1" ]]; then
            printf '%s\n' "$d/$1"
            return 0
        fi
    done
    return 1
}
