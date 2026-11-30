#!/usr/bin/env bash
# ============================================================================
# scripts/verify-installer-dryrun.sh — Isolated --dry-run matrix verifier
# ============================================================================
set -euo pipefail

VERBOSE=0
case "${1:-}" in
    "") ;;
    --verbose) VERBOSE=1 ;;
    *)
        echo "Usage: $0 [--verbose]" >&2
        exit 2
        ;;
esac
if [[ $# -gt 1 ]]; then
    echo "Usage: $0 [--verbose]" >&2
    exit 2
fi

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALLER="$REPO_DIR/install.sh"

if [[ ! -f "$INSTALLER" ]]; then
    echo "ERROR: install.sh not found at $INSTALLER" >&2
    exit 1
fi

CURRENT_TMP_HOME=""
CURRENT_LOG_FILE=""
cleanup() {
    if [[ -n "$CURRENT_TMP_HOME" && -d "$CURRENT_TMP_HOME" ]]; then
        rm -rf "$CURRENT_TMP_HOME"
    fi
    if [[ -n "$CURRENT_LOG_FILE" && -f "$CURRENT_LOG_FILE" ]]; then
        rm -f "$CURRENT_LOG_FILE"
    fi
}
trap cleanup EXIT INT TERM

MODES=(
    ""
    "--rolling"
    "--from-source"
    "--all-addons --with-greeter"
    "--update"
    "--update-ui"
    "--update --update-configs=all"
    "--uninstall"
)

run_mode() {
    local mode="$1"
    local label="${mode:-<default>}"
    local -a mode_args=()
    if [[ -n "$mode" ]]; then
        read -ra mode_args <<< "$mode"
    fi

    CURRENT_TMP_HOME="$(mktemp -d /tmp/inerium-dryrun-XXXXXX)"
    CURRENT_LOG_FILE="$(mktemp /tmp/inerium-dryrun-log-XXXXXX)"

    local rc=0
    env \
        HOME="$CURRENT_TMP_HOME" \
        XDG_CONFIG_HOME="$CURRENT_TMP_HOME/.config" \
        XDG_DATA_HOME="$CURRENT_TMP_HOME/.local/share" \
        XDG_STATE_HOME="$CURRENT_TMP_HOME/.local/state" \
        XDG_CACHE_HOME="$CURRENT_TMP_HOME/.cache" \
        bash "$INSTALLER" "${mode_args[@]}" --dry-run --non-interactive \
        > "$CURRENT_LOG_FILE" 2>&1 || rc=$?

    if [[ "$VERBOSE" -eq 1 || "$rc" -ne 0 ]]; then
        echo "=== [$label] (exit=$rc) ==="
        cat "$CURRENT_LOG_FILE"
    fi

    if [[ "$rc" -ne 0 ]]; then
        echo "FAIL [$label]: installer exited with $rc" >&2
        return 1
    fi

    local leftover
    leftover="$(find "$CURRENT_TMP_HOME" -mindepth 1)"
    if [[ -n "$leftover" ]]; then
        echo "FAIL [$label]: tmp_home is not empty:" >&2
        printf '%s\n' "$leftover" >&2
        return 1
    fi

    if [[ "$mode" == "--all-addons --with-greeter" ]]; then
        local -a markers=(20-gdrive 30-novpn 10-github dolphin-convert inerium-camera inerium-greeter)
        local sys_vendor=""
        [[ -r /sys/class/dmi/id/sys_vendor ]] && sys_vendor="$(cat /sys/class/dmi/id/sys_vendor 2>/dev/null || true)"
        if [[ "$sys_vendor" =~ [Mm][Ss][Ii] ]] || [[ "$sys_vendor" =~ Micro-Star ]]; then
            markers+=(inerium-msi)
        fi

        local marker
        for marker in "${markers[@]}"; do
            if ! grep -Fq "$marker" "$CURRENT_LOG_FILE"; then
                echo "FAIL [$label]: missing expected dry-run output for '$marker'" >&2
                cat "$CURRENT_LOG_FILE" >&2
                return 1
            fi
        done
    fi

    rm -rf "$CURRENT_TMP_HOME"
    rm -f "$CURRENT_LOG_FILE"
    CURRENT_TMP_HOME=""
    CURRENT_LOG_FILE=""
    printf '[PASS] %s (exit=0, clean_tmp_home=yes)\n' "$label"
}

for m in "${MODES[@]}"; do
    run_mode "$m"
done

echo "All ${#MODES[@]} dry-run modes passed with clean isolated HOME."
