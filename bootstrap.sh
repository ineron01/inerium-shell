#!/usr/bin/env bash
# ============================================================================
# inerium-shell/bootstrap.sh — Compact [inerium] pacman bootstrap for Arch/CachyOS
# ============================================================================
set -euo pipefail

DRY_RUN=0
YES_MODE=0

for arg in "$@"; do
    case "$arg" in
        --dry-run) DRY_RUN=1 ;;
        --yes|-y)  YES_MODE=1 ;;
        -h|--help)
            cat <<'EOF'
Usage: bootstrap.sh [--dry-run] [--yes]
  --dry-run   Print actions without modifying the system
  --yes, -y   Non-interactive mode (installs inerium-shell-bin + MSI addon on MSI hardware)
EOF
            exit 0
            ;;
        *)
            echo "ERROR: Unknown argument: $arg" >&2
            exit 2
            ;;
    esac
done

if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
    echo "ERROR: Do not run bootstrap.sh as root. Run as your regular user (with sudo)." >&2
    exit 1
fi

if ! command -v pacman >/dev/null 2>&1; then
    echo "ERROR: pacman not found. This installer targets Arch Linux / CachyOS." >&2
    exit 1
fi

run_cmd() {
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[DRY-RUN] %s\n' "$*"
    else
        "$@"
    fi
}

is_msi_hardware() {
    local vendor=""
    [[ -r /sys/devices/virtual/dmi/id/sys_vendor ]] && vendor="$(< /sys/devices/virtual/dmi/id/sys_vendor)"
    [[ "$vendor" =~ [Mm][Ss][Ii]|Micro-Star ]]
}

configure_inerium_repo() {
    if [[ -r /etc/pacman.conf ]] && grep -Eq '^[[:space:]]*\[inerium\][[:space:]]*$' /etc/pacman.conf; then
        echo "[bootstrap] [inerium] repository is already configured in /etc/pacman.conf."
        return 0
    fi

    if [[ "$DRY_RUN" -eq 1 ]]; then
        echo "[DRY-RUN] Append [inerium] repository to /etc/pacman.conf"
        return 0
    fi

    echo "[bootstrap] Adding [inerium] repository to /etc/pacman.conf..."
    sudo tee -a /etc/pacman.conf >/dev/null <<'EOF'

[inerium]
SigLevel = Optional TrustAll
Server = https://ineron01.github.io/inerium-shell/$arch
EOF
    echo "[bootstrap] Note: [inerium] uses SigLevel = Optional TrustAll (unsigned repo served over HTTPS)."
}

configure_inerium_repo

declare -a ADDON_OPTIONS=(
    "inerium-greeter-bin"
    "inerium-converter-bin"
    "inerium-novpn"
    "inerium-msi-cooling-bin"
)
declare -a SELECTED_ADDONS=()

if [[ "$YES_MODE" -eq 1 ]]; then
    if is_msi_hardware; then
        SELECTED_ADDONS+=("inerium-msi-cooling-bin")
    fi
elif [[ -t 0 && -t 1 ]]; then
    if command -v gum >/dev/null 2>&1; then
        gum style --border rounded --border-foreground 212 --padding "0 2" --bold \
            "INERIUM SHELL" "Arch / CachyOS [inerium] Bootstrap"
        declare -a gum_args=(--no-limit --header "Select optional Inerium modules (Space to toggle, Enter to confirm):")
        if is_msi_hardware; then
            gum_args+=(--selected "inerium-msi-cooling-bin")
        fi
        mapfile -t SELECTED_ADDONS < <(gum choose "${gum_args[@]}" "${ADDON_OPTIONS[@]}" || true)
    else
        echo "[bootstrap] Optional Inerium modules:"
        for i in "${!ADDON_OPTIONS[@]}"; do
            idx=$((i + 1))
            opt="${ADDON_OPTIONS[$i]}"
            if [[ "$opt" == "inerium-msi-cooling-bin" ]] && is_msi_hardware; then
                printf '  %d) %s (recommended for MSI hardware)\n' "$idx" "$opt"
            else
                printf '  %d) %s\n' "$idx" "$opt"
            fi
        done
        read -rp "Enter numbers separated by spaces (or press Enter for none): " addon_input
        declare -A seen_idx=()
        declare -a addon_tokens=()
        read -ra addon_tokens <<< "$addon_input"
        for token in "${addon_tokens[@]+"${addon_tokens[@]}"}"; do
            if [[ "$token" =~ ^[1-9][0-9]*$ ]] && (( token >= 1 && token <= ${#ADDON_OPTIONS[@]} )) && [[ -z "${seen_idx[$token]:-}" ]]; then
                seen_idx[$token]=1
                SELECTED_ADDONS+=("${ADDON_OPTIONS[$((token - 1))]}")
            fi
        done
    fi
fi

declare -a PKGS=("inerium-shell-bin")
if (( ${#SELECTED_ADDONS[@]} > 0 )); then
    PKGS+=("${SELECTED_ADDONS[@]}")
fi

declare -a PACMAN_ARGS=(-Syu --needed)
if [[ "$YES_MODE" -eq 1 ]]; then
    PACMAN_ARGS+=(--noconfirm)
fi

echo "[bootstrap] Installing packages via pacman: ${PKGS[*]}"
run_cmd sudo pacman "${PACMAN_ARGS[@]}" "${PKGS[@]}"

echo "[bootstrap] Initializing user configuration..."
run_cmd inerium init

has_addon() {
    local target="$1"
    local item
    if (( ${#SELECTED_ADDONS[@]} == 0 )); then
        return 1
    fi
    for item in "${SELECTED_ADDONS[@]}"; do
        [[ "$item" == "$target" ]] && return 0
    done
    return 1
}

if has_addon "inerium-greeter-bin"; then
    if [[ "$YES_MODE" -eq 1 || "$DRY_RUN" -eq 1 ]]; then
        run_cmd sudo inerium greeter enable
    elif [[ -t 0 && -t 1 ]]; then
        if command -v gum >/dev/null 2>&1; then
            if gum confirm "Enable greetd + inerium-greeter now? (sudo inerium greeter enable)"; then
                run_cmd sudo inerium greeter enable
            else
                echo "[bootstrap] To enable the login greeter later, run: sudo inerium greeter enable"
            fi
        else
            read -rp "Enable greetd + inerium-greeter now? (sudo inerium greeter enable) [y/N]: " greeter_ans
            if [[ "$greeter_ans" =~ ^[Yy]$ ]]; then
                run_cmd sudo inerium greeter enable
            else
                echo "[bootstrap] To enable the login greeter later, run: sudo inerium greeter enable"
            fi
        fi
    else
        echo "[bootstrap] To enable the login greeter later, run: sudo inerium greeter enable"
    fi
fi

if has_addon "inerium-msi-cooling-bin"; then
    echo "[bootstrap] Note: MSI EC control requires msi-ec-dkms-git from AUR (e.g. paru -S msi-ec-dkms-git)."
fi

echo "[bootstrap] Done! Reboot or start Hyprland to enter Inerium Shell."
