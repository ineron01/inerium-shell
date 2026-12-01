#!/usr/bin/env bash
# ============================================================================
# inerium-shell/bootstrap.sh — Compact AUR bootstrap for Arch/CachyOS
# ============================================================================
set -euo pipefail

DRY_RUN=0
YES_MODE=0
AUR_HELPER=""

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

ensure_aur_helper_and_gum() {
    if command -v paru >/dev/null 2>&1; then
        AUR_HELPER="paru"
    elif command -v yay >/dev/null 2>&1; then
        AUR_HELPER="yay"
    else
        echo "[bootstrap] Installing paru-bin from AUR..."
        run_cmd sudo pacman -S --needed --noconfirm base-devel git
        if [[ "$DRY_RUN" -eq 1 ]]; then
            printf '[DRY-RUN] git clone https://aur.archlinux.org/paru-bin.git && makepkg -si --noconfirm\n'
        else
            local tmp_paru
            tmp_paru="$(mktemp -d /tmp/inerium-paru-XXXXXX)"
            git clone --depth 1 https://aur.archlinux.org/paru-bin.git "$tmp_paru/paru-bin"
            (cd "$tmp_paru/paru-bin" && makepkg -si --noconfirm)
            rm -rf "$tmp_paru"
        fi
        AUR_HELPER="paru"
    fi

    if ! command -v gum >/dev/null 2>&1; then
        run_cmd sudo pacman -S --needed --noconfirm gum
    fi
}

ensure_aur_helper_and_gum

declare -a ADDON_OPTIONS=(
    "inerium-greeter-bin"
    "inerium-camera-bin"
    "inerium-converter-bin"
    "inerium-novpn"
    "inerium-msi-cooling-bin"
)
declare -a SELECTED_ADDONS=()

if [[ "$YES_MODE" -eq 1 ]]; then
    if is_msi_hardware; then
        SELECTED_ADDONS+=("inerium-msi-cooling-bin")
    fi
elif command -v gum >/dev/null 2>&1 && [[ -t 0 && -t 1 ]]; then
    gum style --border rounded --border-foreground 212 --padding "0 2" --bold \
        "INERIUM SHELL" "Arch / CachyOS AUR Bootstrap"
    declare -a gum_args=(--no-limit --header "Select optional Inerium modules (Space to toggle, Enter to confirm):")
    if is_msi_hardware; then
        gum_args+=(--selected "inerium-msi-cooling-bin")
    fi
    mapfile -t SELECTED_ADDONS < <(gum choose "${gum_args[@]}" "${ADDON_OPTIONS[@]}" || true)
fi

declare -a PKGS=("inerium-shell-bin" "${SELECTED_ADDONS[@]}")
echo "[bootstrap] Installing packages via ${AUR_HELPER}: ${PKGS[*]}"
run_cmd "$AUR_HELPER" -S --needed "${PKGS[@]}"

echo "[bootstrap] Initializing user configuration..."
run_cmd inerium init

if printf '%s\n' "${SELECTED_ADDONS[@]}" | grep -qx "inerium-greeter-bin"; then
    if [[ "$YES_MODE" -eq 1 || "$DRY_RUN" -eq 1 ]]; then
        run_cmd sudo inerium greeter enable
    elif command -v gum >/dev/null 2>&1 && [[ -t 0 && -t 1 ]]; then
        if gum confirm "Enable greetd + inerium-greeter now? (sudo inerium greeter enable)"; then
            run_cmd sudo inerium greeter enable
        fi
    else
        echo "[bootstrap] To enable the login greeter later, run: sudo inerium greeter enable"
    fi
fi

echo "[bootstrap] Done! Reboot or start Hyprland to enter Inerium Shell."
