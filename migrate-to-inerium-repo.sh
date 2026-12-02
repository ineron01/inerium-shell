#!/usr/bin/env bash
# Standalone migration script: legacy Inerium Shell (install.sh / /usr/local/bin) -> GitHub Pages pacman repo
# Preserves user configs (~/.config/*), themes, and wallpapers.

set -euo pipefail

REPO_NAME="inerium"
REPO_URL='https://ineron01.github.io/inerium-shell/$arch'

DRY_RUN=0
ASSUME_YES=0
INSTALL_ALL=0

for arg in "$@"; do
    case "$arg" in
        --dry-run) DRY_RUN=1 ;;
        -y|--yes)  ASSUME_YES=1 ;;
        --all)     INSTALL_ALL=1 ;;
        -h|--help)
            cat <<'EOF'
Usage: migrate-to-inerium-repo.sh [OPTIONS]

Migrates an existing Inerium Shell installation (install.sh / older versions)
to the Inerium pacman repository on GitHub Pages without touching user configs
or wallpapers.

Options:
  --all       Install all optional packages (greeter, camera, converter, novpn, msi-cooling)
  -y, --yes   Non-interactive mode (auto-confirm)
  --dry-run   Print planned actions without modifying the system
  -h, --help  Show this help
EOF
            exit 0
            ;;
        *)
            echo "Unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
    echo "Please run this script as your regular user (not root). It will use sudo when needed." >&2
    exit 1
fi

log()  { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m[WARN]\033[0m %s\n' "$*"; }
err()  { printf '\033[1;31m[ERR]\033[0m %s\n' "$*" >&2; }

run_cmd() {
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[DRY-RUN] %s\n' "$*"
    else
        "$@"
    fi
}

rm_untracked_root() {
    local target="$1"
    [[ -e "$target" || -L "$target" ]] || return 0
    if pacman -Qo "$target" >/dev/null 2>&1; then
        return 0
    fi
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[DRY-RUN] sudo rm -f %s\n' "$target"
    else
        sudo rm -f "$target"
    fi
}

# 1. Detect which optional packages were previously used
PKGS=("inerium-shell-bin")

has_greeter=0
has_camera=0
has_converter=0
has_novpn=0
has_msi=0

if [[ "$INSTALL_ALL" -eq 1 ]]; then
    has_greeter=1; has_camera=1; has_converter=1; has_novpn=1; has_msi=1
else
    if [[ -f /etc/greetd/inerium-greeter.json ]] \
        || { [[ -f /etc/greetd/config.toml ]] && grep -q "inerium-greeter" /etc/greetd/config.toml 2>/dev/null; } \
        || [[ -e /usr/local/bin/inerium-greeter || -e /usr/bin/inerium-greeter ]]; then
        has_greeter=1
    fi
    if [[ -e /usr/local/bin/inerium-camera || -e /usr/bin/inerium-camera || -e "$HOME/.local/bin/inerium-camera" ]] \
        || [[ -e /usr/local/bin/phone-webcam || -e /usr/bin/phone-webcam || -e "$HOME/.local/bin/phone-webcam" ]] \
        || [[ -e "$HOME/.config/systemd/user/inerium-camera-bridge.service" ]]; then
        has_camera=1
    fi
    if [[ -e /usr/local/bin/dolphin-convert || -e /usr/bin/dolphin-convert || -e "$HOME/.local/bin/dolphin-convert" ]]; then
        has_converter=1
    fi
    if [[ -e /usr/local/bin/novpn || -e /usr/bin/novpn ]] \
        || [[ -e /etc/systemd/system/novpn.service || -e /usr/lib/systemd/system/novpn.service ]]; then
        has_novpn=1
    fi
    if [[ -e /usr/local/bin/msi-fan-regulator || -e /usr/bin/msi-fan-regulator ]] \
        || [[ -e /etc/systemd/system/msi-fan-regulator.service || -e /usr/lib/systemd/system/msi-fan-regulator.service ]] \
        || [[ -d /sys/devices/platform/msi-ec ]]; then
        has_msi=1
    fi
fi

[[ "$has_greeter" -eq 1 ]]   && PKGS+=("inerium-greeter-bin")
[[ "$has_camera" -eq 1 ]]    && PKGS+=("inerium-camera-bin")
[[ "$has_converter" -eq 1 ]] && PKGS+=("inerium-converter-bin")
[[ "$has_novpn" -eq 1 ]]     && PKGS+=("inerium-novpn")
[[ "$has_msi" -eq 1 ]]       && PKGS+=("inerium-msi-cooling-bin")

log "Migration plan:"
echo "  1. Remove legacy Inerium binaries & unit shadows (preserving ~/.config/* and wallpapers)"
echo "  2. Configure [${REPO_NAME}] pacman repository in /etc/pacman.conf"
echo "  3. Install packages: ${PKGS[*]}"

if [[ "$ASSUME_YES" -eq 0 && "$DRY_RUN" -eq 0 ]]; then
    read -r -p "Proceed? [Y/n] " reply
    case "${reply:-Y}" in
        [Yy]*) ;;
        *) echo "Aborted."; exit 0 ;;
    esac
fi

# Refresh sudo credentials upfront
if [[ "$DRY_RUN" -eq 0 ]]; then
    sudo -v
fi

# Remember which system services were enabled before cleanup
novpn_was_enabled=0
msi_was_enabled=0
systemctl is-enabled novpn.service >/dev/null 2>&1 && novpn_was_enabled=1 || true
systemctl is-enabled msi-fan-regulator.service >/dev/null 2>&1 && msi_was_enabled=1 || true

# 2. Clean user-local legacy binaries (~/.local/bin)
log "Cleaning legacy binaries in ~/.local/bin..."
for bin in \
    inerium inerium-ctl inerium-shell inerium-setup inerium-camera \
    inerium-battery inerium-bluetooth inerium-clipboard inerium-clock \
    inerium-dnd inerium-hotspot inerium-hwmon inerium-layout inerium-network \
    inerium-osd-watcher inerium-popup inerium-updates inerium-wallpaper inerium-theme \
    inerium-toggle-bluetooth inerium-toggle-network inerium-askpass inerium-browser \
    inerium-polkit dolphin-convert hypr-ipc-bridge hypr-screenshot \
    phone-webcam phone-webcam-gui set-wallpaper; do
    if [[ -e "$HOME/.local/bin/$bin" || -L "$HOME/.local/bin/$bin" ]]; then
        run_cmd rm -f "$HOME/.local/bin/$bin"
    fi
done

# 3. Clean user systemd unit shadows (~/.config/systemd/user) so /usr/lib/systemd/user takes over
USER_SYS_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
prev_enabled_user_units=()
if [[ -d "$USER_SYS_DIR" ]]; then
    log "Cleaning legacy user systemd unit shadows in ${USER_SYS_DIR}..."
    shopt -s nullglob
    for unit_path in \
        "$USER_SYS_DIR"/inerium-*.service \
        "$USER_SYS_DIR"/inerium-*.timer \
        "$USER_SYS_DIR"/inerium-*.path \
        "$USER_SYS_DIR"/inerium-*.target \
        "$USER_SYS_DIR"/hypr-ipc-bridge*.service; do
        unit_name="$(basename "$unit_path")"
        if systemctl --user is-enabled "$unit_name" >/dev/null 2>&1; then
            prev_enabled_user_units+=("$unit_name")
        fi
        if [[ "$DRY_RUN" -eq 0 ]]; then
            systemctl --user disable --now "$unit_name" 2>/dev/null || true
            rm -f "$unit_path" "$USER_SYS_DIR"/*.wants/"$unit_name" 2>/dev/null || true
        else
            printf '[DRY-RUN] disable & remove %s\n' "$unit_path"
        fi
    done
    shopt -u nullglob

    if [[ -e "$USER_SYS_DIR/waybar.service.d/bridge.conf" || -L "$USER_SYS_DIR/waybar.service.d/bridge.conf" ]]; then
        run_cmd rm -f "$USER_SYS_DIR/waybar.service.d/bridge.conf"
        [[ "$DRY_RUN" -eq 0 ]] && rmdir "$USER_SYS_DIR/waybar.service.d" 2>/dev/null || true
    fi
fi

# 4. Clean legacy /usr/local/bin binaries & /etc/systemd/system unit shadows
log "Cleaning legacy /usr/local/bin files and /etc/systemd/system shadows..."
shopt -s nullglob
for f in \
    /usr/local/bin/inerium* \
    /usr/local/bin/msi-fan-regulator \
    /usr/local/bin/novpn* \
    /usr/local/bin/dolphin-convert \
    /usr/local/bin/hypr-ipc-bridge \
    /usr/local/bin/hypr-screenshot \
    /usr/local/bin/phone-webcam* \
    /usr/local/bin/set-wallpaper; do
    rm_untracked_root "$f"
done

for sys_unit in \
    /etc/systemd/system/novpn.service \
    /etc/systemd/system/msi-fan-regulator.service \
    /etc/systemd/system/inerium-*.service; do
    if [[ -e "$sys_unit" || -L "$sys_unit" ]] && ! pacman -Qo "$sys_unit" >/dev/null 2>&1; then
        u_name="$(basename "$sys_unit")"
        if [[ "$DRY_RUN" -eq 0 ]]; then
            sudo systemctl stop "$u_name" 2>/dev/null || true
            sudo systemctl disable "$u_name" 2>/dev/null || true
            sudo rm -f "$sys_unit"
        else
            printf '[DRY-RUN] sudo systemctl disable --now %s && sudo rm -f %s\n' "$u_name" "$sys_unit"
        fi
    fi
done
shopt -u nullglob

# 5. Clean untracked legacy system files that would conflict with pacman package ownership
log "Cleaning untracked legacy system files..."
shopt -s nullglob
for f in \
    /usr/bin/inerium* \
    /usr/bin/set-wallpaper \
    /usr/bin/dolphin-convert \
    /usr/bin/phone-webcam* \
    /usr/bin/novpn* \
    /usr/bin/msi-fan-regulator \
    /usr/bin/hypr-ipc-bridge \
    /usr/bin/hypr-screenshot \
    /usr/share/wayland-sessions/hyprland-waybar.desktop \
    /usr/share/applications/inerium-setup.desktop \
    /usr/share/applications/phone-webcam.desktop \
    /usr/share/kio/servicemenus/dolphin-convert*.desktop \
    /usr/lib/tmpfiles.d/inerium-greeter.conf \
    /usr/lib/udev/rules.d/99-inerium-hw.rules \
    /usr/lib/udev/rules.d/99-phone-webcam.rules \
    /etc/udev/rules.d/99-inerium-hw.rules \
    /etc/udev/rules.d/99-phone-webcam.rules \
    /usr/lib/modprobe.d/v4l2loopback.conf \
    /usr/lib/modprobe.d/msi-fan-regulator.conf \
    /etc/modprobe.d/v4l2loopback.conf \
    /etc/modprobe.d/msi-fan-regulator.conf \
    /usr/lib/modules-load.d/v4l2loopback.conf \
    /usr/lib/modules-load.d/msi-ec.conf \
    /usr/lib/modules-load.d/msi-fan-regulator.conf \
    /etc/modules-load.d/v4l2loopback.conf \
    /etc/modules-load.d/msi-ec.conf \
    /etc/modules-load.d/msi-fan-regulator.conf \
    /usr/share/libalpm/hooks/99-inerium-abi-check.hook \
    /etc/pacman.d/hooks/99-inerium-abi-check.hook \
    /etc/pacman.d/hooks/99-inerium-desktop-indexer.hook \
    /usr/lib/NetworkManager/dispatcher.d/98-novpn-sync.sh \
    /etc/NetworkManager/dispatcher.d/98-novpn-sync.sh \
    /etc/sudoers.d/inerium-novpn \
    /etc/sudoers.d/inerium-msi; do
    rm_untracked_root "$f"
done
shopt -u nullglob

if [[ -d /usr/share/inerium-shell ]] && ! pacman -Qo /usr/share/inerium-shell >/dev/null 2>&1; then
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[DRY-RUN] sudo rm -rf /usr/share/inerium-shell\n'
    else
        sudo rm -rf /usr/share/inerium-shell
    fi
fi

# 6. Configure [inerium] repository in /etc/pacman.conf
if ! grep -qE "^\[${REPO_NAME}\]" /etc/pacman.conf; then
    log "Adding [${REPO_NAME}] repository to /etc/pacman.conf..."
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[DRY-RUN] append [%s] repo to /etc/pacman.conf\n' "$REPO_NAME"
    else
        sudo cp -a /etc/pacman.conf "/etc/pacman.conf.bak.inerium.$(date +%Y%m%d%H%M%S)"
        printf '\n[%s]\nSigLevel = Optional TrustAll\nServer = %s\n' "$REPO_NAME" "$REPO_URL" | sudo tee -a /etc/pacman.conf >/dev/null
    fi
else
    log "[${REPO_NAME}] repository already configured in /etc/pacman.conf."
fi

# 7. Sync & install packages
log "Installing Inerium packages via pacman..."
if [[ "$DRY_RUN" -eq 1 ]]; then
    printf '[DRY-RUN] sudo pacman -Syu --needed --noconfirm %s\n' "${PKGS[*]}"
else
    if ! sudo pacman -Syu --needed --noconfirm "${PKGS[@]}"; then
        err "pacman failed. Ensure GitHub Pages for [${REPO_NAME}] is published and reachable at: ${REPO_URL}"
        exit 1
    fi
fi

# 8. Post-migration service & greeter fixups
log "Reloading systemd and updating service/greeter paths..."
if [[ "$DRY_RUN" -eq 0 ]]; then
    sudo systemctl daemon-reload
    systemctl --user daemon-reload || true
    for unit_name in "${prev_enabled_user_units[@]}"; do
        if [[ -f "/usr/lib/systemd/user/${unit_name}" ]]; then
            systemctl --user enable --now "$unit_name" 2>/dev/null || true
        fi
    done
    sudo udevadm control --reload-rules 2>/dev/null || true
    sudo udevadm trigger 2>/dev/null || true

    if [[ "$has_greeter" -eq 1 && -f /etc/greetd/config.toml ]]; then
        if grep -q '/usr/local/bin/inerium-greeter' /etc/greetd/config.toml; then
            sudo sed -i 's|/usr/local/bin/inerium-greeter|/usr/bin/inerium-greeter|g' /etc/greetd/config.toml
        fi
        sudo systemctl reset-failed greetd.service 2>/dev/null || true
    fi

    if [[ "$has_novpn" -eq 1 && "$novpn_was_enabled" -eq 1 ]]; then
        sudo systemctl reset-failed novpn.service 2>/dev/null || true
        sudo systemctl enable --now novpn.service 2>/dev/null || true
    fi

    if [[ "$has_msi" -eq 1 && "$msi_was_enabled" -eq 1 ]]; then
        sudo systemctl reset-failed msi-fan-regulator.service 2>/dev/null || true
        sudo systemctl enable --now msi-fan-regulator.service 2>/dev/null || true
    fi

    # 9. Rewrite legacy hardcoded ~/.local/bin/ and /usr/local/bin/ Inerium paths in preserved user configs -> /usr/bin/
    CFG_ROOT="${XDG_CONFIG_HOME:-$HOME/.config}"
    BIN_PAT='inerium-[a-zA-Z0-9_-]*|hypr-screenshot|hypr-ipc-bridge|set-wallpaper|phone-webcam|phone-webcam-gui|dolphin-convert|novpn'
    for cfg_sub in hypr waybar rofi mako; do
        [[ -d "${CFG_ROOT}/${cfg_sub}" ]] || continue
        while IFS= read -r -d '' cfg_file; do
            [[ -L "$cfg_file" ]] && continue
            if grep -qE "((/usr)?/\.?local/bin/(${BIN_PAT}))" "$cfg_file" 2>/dev/null; then
                sed -i -E \
                    -e "s#home[[:space:]]*\.\.[[:space:]]*\"/\.local/bin/(${BIN_PAT})#\"/usr/bin/\\1#g" \
                    -e "s#(\\\$HOME|~)/\.local/bin/(${BIN_PAT})#/usr/bin/\\2#g" \
                    -e "s#/usr/local/bin/(${BIN_PAT})#/usr/bin/\\1#g" \
                    "$cfg_file"
            fi
        done < <(find "${CFG_ROOT}/${cfg_sub}" -type f \( -name '*.lua' -o -name '*.conf' -o -name '*.json' -o -name '*.jsonc' -o -name '*.sh' \) -print0 2>/dev/null)
    done
    command -v hyprctl >/dev/null 2>&1 && hyprctl reload >/dev/null 2>&1 || true

    echo
    log "Migration complete! User configs and wallpapers were preserved."
    if command -v inerium >/dev/null 2>&1; then
        inerium check || true
    fi
else
    log "Dry-run complete. No changes were made."
fi
