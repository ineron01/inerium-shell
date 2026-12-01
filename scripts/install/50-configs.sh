#!/usr/bin/env bash
# ============================================================================
# scripts/install/50-configs.sh — Thin wrapper delegating user config init
# to `inerium init` and handling root/greeter/desktop cache integration.
# ============================================================================

deploy_user_scripts_and_menus() {
    log "Deploying user scripts & desktop entries..."
    run "mkdir -p '$HOME/.local/bin' '$HOME/.local/share/applications'"
    for script in "$REPO_DIR"/local/bin/*; do
        [[ -e "$script" ]] || continue
        name="$(basename "$script")"
        link_item "$script" "$HOME/.local/bin/$name"
    done
    for desktop in "$REPO_DIR"/local/share/applications/*.desktop; do
        [[ -e "$desktop" ]] || continue
        link_item "$desktop" "$HOME/.local/share/applications/$(basename "$desktop")"
    done

    run "mkdir -p '${XDG_CONFIG_HOME:-$HOME/.config}/inerium/first-login.d'"
    if [[ -d "$REPO_DIR/first-login.d" ]]; then
        for step in "$REPO_DIR"/first-login.d/*; do
            [[ -e "$step" ]] || continue
            local step_name
            step_name="$(basename "$step")"
            [[ "$step_name" == "10-github" ]] && continue  # Managed by --with-github
            [[ "$step_name" == "20-gdrive" ]] && continue  # Managed by --with-gdrive
            [[ "$step_name" == "30-novpn" ]] && continue   # Managed by --with-novpn
            link_item "$step" "${XDG_CONFIG_HOME:-$HOME/.config}/inerium/first-login.d/$step_name"
        done
    fi

    install_root_if_changed 755 "$REPO_DIR/system/usr/bin/inerium-desktop-indexer" /usr/bin/inerium-desktop-indexer
    if [[ -f "$REPO_DIR/system/usr/bin/inerium-abi-check" ]]; then
        install_root_if_changed 755 "$REPO_DIR/system/usr/bin/inerium-abi-check" /usr/bin/inerium-abi-check
    fi
    if [[ "${DRY_RUN:-0}" -eq 0 ]]; then
        sudo rm -f /usr/local/bin/inerium-desktop-indexer /usr/local/bin/inerium-abi-check 2>/dev/null || true
    fi
    if [[ -f "$REPO_DIR/system/etc/pacman.d/hooks/99-inerium-abi-check.hook" ]]; then
        install_root_if_changed 644 "$REPO_DIR/system/etc/pacman.d/hooks/99-inerium-abi-check.hook" /etc/pacman.d/hooks/99-inerium-abi-check.hook
    fi
    if [[ -f "$REPO_DIR/system/etc/udev/rules.d/99-inerium-hw.rules" ]]; then
        install_root_if_changed 644 "$REPO_DIR/system/etc/udev/rules.d/99-inerium-hw.rules" /etc/udev/rules.d/99-inerium-hw.rules
    fi
}

deploy_desktop_configs() {
    log "Initializing desktop configurations via 'inerium init'..."
    local init_args=("--no-systemd")
    [[ "${DRY_RUN:-0}" -eq 1 ]] && init_args+=("--dry-run")

    if [[ -x "$REPO_DIR/target/release/inerium-ctl" ]]; then
        INERIUM_SHELL_DIR="$REPO_DIR" "$REPO_DIR/target/release/inerium-ctl" inerium init "${init_args[@]}"
    elif command -v inerium >/dev/null 2>&1; then
        INERIUM_SHELL_DIR="$REPO_DIR" inerium init "${init_args[@]}"
    elif [[ "${DRY_RUN:-0}" -eq 1 ]]; then
        printf '[DRY-RUN] INERIUM_SHELL_DIR=%s inerium init %s\n' "$REPO_DIR" "${init_args[*]}"
    else
        die "inerium binary not found; cannot initialize desktop configs."
    fi

    if [[ "${DRY_RUN:-0}" -eq 0 && "${IS_UPDATE:-0}" -eq 1 ]]; then
        if [[ -x "$REPO_DIR/target/release/inerium-ctl" ]]; then
            INERIUM_SHELL_DIR="$REPO_DIR" "$REPO_DIR/target/release/inerium-ctl" inerium check --fix >/dev/null 2>&1 || true
        elif command -v inerium >/dev/null 2>&1; then
            INERIUM_SHELL_DIR="$REPO_DIR" inerium check --fix >/dev/null 2>&1 || true
        fi
    fi

    local locale_conf="$HOME/.config/locale.conf"
    if [[ -n "${INSTALL_LANG:-}" && ( "$INSTALL_LANG" == "ru" || "$INSTALL_LANG" == "en" ) ]]; then
        if [[ ! -f "$locale_conf" || "${IS_UPDATE:-0}" -eq 0 || "${EXPLICIT_LANG:-0}" -eq 1 ]]; then
            local loc_content
            if [[ "$INSTALL_LANG" == "ru" ]]; then
                loc_content="LANG=ru_RU.UTF-8"$'\n'"LC_TIME=ru_RU.UTF-8"$'\n'
            else
                loc_content="LANG=en_US.UTF-8"$'\n'"LC_TIME=en_US.UTF-8"$'\n'
            fi
            if [[ "${DRY_RUN:-0}" -eq 1 ]]; then
                printf '[DRY-RUN] write %s -> %s\n' "$INSTALL_LANG" "$locale_conf"
            else
                mkdir -p "$(dirname "$locale_conf")"
                printf '%s' "$loc_content" > "$locale_conf"
            fi
        fi
    fi

    local ws_count_file="$HOME/.config/hypr/config/workspaces_count"
    if [[ -n "${WORKSPACES_PER_MON:-}" && "$WORKSPACES_PER_MON" =~ ^[1-9]$ ]]; then
        if [[ "${DRY_RUN:-0}" -eq 1 ]]; then
            printf '[DRY-RUN] write %s -> %s\n' "$WORKSPACES_PER_MON" "$ws_count_file"
        else
            mkdir -p "$(dirname "$ws_count_file")"
            printf '%s\n' "$WORKSPACES_PER_MON" > "$ws_count_file"
        fi
    fi
}

detect_and_generate_local_overlays() {
    : # Handled natively by 'inerium init'
}

deploy_wallpapers() {
    : # Handled natively by 'inerium init'
}

configure_greeter() {
    for sess in "$REPO_DIR"/system/usr/share/wayland-sessions/*.desktop; do
        [[ -f "$sess" ]] || continue
        install_root_if_changed 644 "$sess" "/usr/share/wayland-sessions/$(basename "$sess")"
    done

    if [[ "$WITH_GREETER" -eq 1 ]]; then
        log "Configuring greetd + inerium-greeter..."
        if [[ "$INSTALL_MODE" == "bin" ]]; then
            if [[ -f "${RELEASE_DIST_DIR:-}/inerium-greeter" ]]; then
                install_root_if_changed 755 "$RELEASE_DIST_DIR/inerium-greeter" /usr/bin/inerium-greeter
                manifest_record_system_file "/usr/bin/inerium-greeter"
            elif [[ "$DRY_RUN" -eq 1 ]]; then
                printf '[DRY-RUN] sudo install -m 755 <release>/inerium-greeter -> /usr/bin/inerium-greeter\n'
            fi
        else
            if [[ "$SKIP_BUILD" -eq 0 ]]; then
                if [[ "$DRY_RUN" -eq 1 ]]; then
                    printf '[DRY-RUN] cargo build --release -p inerium-greeter\n'
                    printf '[DRY-RUN] install -m 755 target/release/inerium-greeter -> /usr/bin/inerium-greeter\n'
                else
                    run_live_step "Building inerium-greeter..." cargo build --release -p inerium-greeter --manifest-path "$REPO_DIR/Cargo.toml"
                    install_root_if_changed 755 "$REPO_DIR/target/release/inerium-greeter" /usr/bin/inerium-greeter
                    manifest_record_system_file "/usr/bin/inerium-greeter"
                fi
            elif [[ -f "$REPO_DIR/target/release/inerium-greeter" ]]; then
                install_root_if_changed 755 "$REPO_DIR/target/release/inerium-greeter" /usr/bin/inerium-greeter
                manifest_record_system_file "/usr/bin/inerium-greeter"
            fi
        fi
        if [[ "$DRY_RUN" -eq 0 ]]; then
            sudo rm -f /usr/local/bin/inerium-greeter 2>/dev/null || true
        fi
        if [[ "$SKIP_PKGS" -eq 0 ]]; then
            if [[ "$DRY_RUN" -eq 1 ]]; then
                printf '[DRY-RUN] install_pkgs greetd cage\n'
            else
                run_step "Installing greetd & cage..." install_pkgs greetd cage
            fi
        fi
        if [[ -f "$REPO_DIR/system/usr/lib/tmpfiles.d/inerium-greeter.conf" ]]; then
            install_root_if_changed 644 "$REPO_DIR/system/usr/lib/tmpfiles.d/inerium-greeter.conf" /usr/lib/tmpfiles.d/inerium-greeter.conf
        fi
        if [[ "$DRY_RUN" -eq 1 ]]; then
            printf '[DRY-RUN] systemd-tmpfiles --create /usr/lib/tmpfiles.d/inerium-greeter.conf (2775 root:greeter /var/cache/inerium)\n'
        else
            if [[ -f /usr/lib/tmpfiles.d/inerium-greeter.conf ]] && command -v systemd-tmpfiles >/dev/null 2>&1; then
                run "sudo systemd-tmpfiles --create /usr/lib/tmpfiles.d/inerium-greeter.conf || sudo install -d -m 2775 -o root -g greeter /var/cache/inerium"
            else
                run "sudo install -d -m 2775 -o root -g greeter /var/cache/inerium"
            fi
            run "sudo usermod -aG greeter '$USER' 2>/dev/null || true"
            sudo rm -rf /var/tmp/inerium 2>/dev/null || true
        fi
        if [[ -f /etc/greetd/config.toml ]] && ! cmp -s "$REPO_DIR/system/etc/greetd/config.toml" /etc/greetd/config.toml 2>/dev/null; then
            log "Backing up existing /etc/greetd/config.toml -> /etc/greetd/config.toml.bak.${BACKUP_STAMP}"
            run "sudo cp -a /etc/greetd/config.toml '/etc/greetd/config.toml.bak.${BACKUP_STAMP}'"
        fi
        if [[ -f /etc/pam.d/greetd ]] && ! cmp -s "$REPO_DIR/system/etc/pam.d/greetd" /etc/pam.d/greetd 2>/dev/null; then
            log "Backing up existing /etc/pam.d/greetd -> /etc/pam.d/greetd.bak.${BACKUP_STAMP}"
            run "sudo cp -a /etc/pam.d/greetd '/etc/pam.d/greetd.bak.${BACKUP_STAMP}'"
        fi
        install_root_if_changed 644 "$REPO_DIR/system/etc/greetd/config.toml" /etc/greetd/config.toml
        install_root_if_changed 644 "$REPO_DIR/system/etc/greetd/environments" /etc/greetd/environments
        if [[ -f "$REPO_DIR/system/etc/pam.d/greetd" ]]; then
            install_root_if_changed 644 "$REPO_DIR/system/etc/pam.d/greetd" /etc/pam.d/greetd
        fi
        if [[ "$DRY_RUN" -eq 1 ]]; then
            printf '[DRY-RUN] render %s -> /etc/greetd/inerium-greeter.json\n' "$REPO_DIR/system/etc/greetd/inerium-greeter.json.template"
        else
            local greeter_tmp
            greeter_tmp="$(mktemp)"
            sed -e "s|__USER__|$USER|g" "$REPO_DIR/system/etc/greetd/inerium-greeter.json.template" > "$greeter_tmp"
            install_root_if_changed 644 "$greeter_tmp" /etc/greetd/inerium-greeter.json
            rm -f "$greeter_tmp"
        fi
        for dm in sddm.service gdm.service lightdm.service; do
            if systemctl is-enabled "$dm" >/dev/null 2>&1; then
                log "Disabling display manager autostart (keeping current session running): $dm"
                run "sudo systemctl disable '$dm'"
            fi
        done
        run "sudo mkdir -p /var/lib/inerium-greeter"
        run "sudo chown -R greeter:greeter /var/lib/inerium-greeter 2>/dev/null || true"
        run "sudo chmod 0755 /var/lib/inerium-greeter"
        manifest_record_addon "greeter"
        if [[ -x /usr/bin/inerium-greeter || "$DRY_RUN" -eq 1 ]]; then
            if ! systemctl is-enabled --quiet greetd.service 2>/dev/null; then
                log "Enabling greetd.service..."
                run "sudo systemctl enable --force greetd.service"
            fi
            manifest_record_system_unit "greetd.service"
        else
            warn "inerium-greeter executable not found in /usr/bin; skipping greetd autostart enable."
        fi
    fi
}

enable_user_services_and_defaults() {
    run "mkdir -p '$HOME/.config/systemd/user/hypridle.service.d' '$HOME/.config/systemd/user/mako.service.d' '$HOME/.config/systemd/user/waybar.service.d'"
    for unit in "$REPO_DIR"/config/systemd/user/*.service "$REPO_DIR"/config/systemd/user/*.timer "$REPO_DIR"/config/systemd/user/*.path; do
        [[ -f "$unit" ]] || continue
        local uname
        uname="$(basename "$unit")"
        [[ "$uname" == "gdrive.service" ]] && continue
        [[ "$uname" == "inerium-camera-bridge.service" ]] && continue
        link_item "$unit" "$HOME/.config/systemd/user/$uname"
    done
    link_item "$REPO_DIR/config/systemd/user/hypridle.service.d/slice.conf" "$HOME/.config/systemd/user/hypridle.service.d/slice.conf"
    link_item "$REPO_DIR/config/systemd/user/mako.service.d/slice.conf" "$HOME/.config/systemd/user/mako.service.d/slice.conf"
    link_item "$REPO_DIR/config/systemd/user/waybar.service.d/bridge.conf" "$HOME/.config/systemd/user/waybar.service.d/bridge.conf"
    link_item "$REPO_DIR/config/systemd/user/waybar.service.d/slice.conf" "$HOME/.config/systemd/user/waybar.service.d/slice.conf"

    local USER_UNITS="cliphist.service cliphist-images.service hypr-ipc-bridge.service hyprpaper.service hypridle.service inerium-desktop-indexer.path inerium-osd-watcher.service inerium-polkit.service inerium-popups.service inerium-updates.timer mako.service swayosd-server.service waybar.service"
    for u in $USER_UNITS; do
        manifest_record_user_unit "$u"
    done
    local MASK_UNITS="hyprpolkitagent.service at-spi2-registryd.service at-spi-dbus-bus.service"

    if systemctl --user show-environment >/dev/null 2>&1; then
        log "Refreshing systemd user daemon & enabling user services..."
        run "systemctl --user daemon-reload"
        run "systemctl --user mask $MASK_UNITS >/dev/null 2>&1 || true"
        for u in $USER_UNITS; do
            if systemctl --user list-unit-files "$u" >/dev/null 2>&1 || [[ -f "$HOME/.config/systemd/user/$u" ]]; then
                run "systemctl --user enable '$u' >/dev/null 2>&1 || true"
            fi
        done
    else
        log "No active systemd --user D-Bus session (TTY/chroot); creating offline .wants/mask links..."
        for m in $MASK_UNITS; do
            run "ln -sfn /dev/null '$HOME/.config/systemd/user/$m'"
        done
        for u in $USER_UNITS; do
            local unit_src
            if ! unit_src="$(user_unit_path "$u")"; then
                log "WARNING: user unit $u not found; skipping offline enable"
                continue
            fi
            for target in $(sed -n 's/^WantedBy=//p' "$unit_src"); do
                run "mkdir -p '$HOME/.config/systemd/user/$target.wants'"
                run "ln -sfn '$unit_src' '$HOME/.config/systemd/user/$target.wants/$u'"
            done
        done
    fi

    if command -v xdg-settings >/dev/null 2>&1; then
        local cur_browser
        cur_browser="$(xdg-settings get default-web-browser 2>/dev/null || true)"
        if [[ -z "$cur_browser" ]]; then
            for b_desk in google-chrome.desktop firefox.desktop brave-browser.desktop chromium.desktop; do
                if [[ -f "/usr/share/applications/$b_desk" || -f "$HOME/.local/share/applications/$b_desk" ]]; then
                    run "xdg-settings set default-web-browser '$b_desk' >/dev/null 2>&1 || true"
                    run "xdg-mime default '$b_desk' x-scheme-handler/http >/dev/null 2>&1 || true"
                    run "xdg-mime default '$b_desk' x-scheme-handler/https >/dev/null 2>&1 || true"
                    run "xdg-mime default '$b_desk' text/html >/dev/null 2>&1 || true"
                    break
                fi
            done
        fi
    fi

    if command -v xdg-mime >/dev/null 2>&1; then
        local user_mime="${XDG_CONFIG_HOME:-$HOME/.config}/mimeapps.list"
        if ! grep -q "^inode/directory=" "$user_mime" 2>/dev/null; then
            for fm_desk in org.kde.dolphin.desktop org.gnome.Nautilus.desktop thunar.desktop nemo.desktop pcmanfm-qt.desktop pcmanfm.desktop; do
                if [[ -f "/usr/share/applications/$fm_desk" || -f "$HOME/.local/share/applications/$fm_desk" ]]; then
                    run "xdg-mime default '$fm_desk' inode/directory >/dev/null 2>&1 || true"
                    break
                fi
            done
        fi
    fi
}

refresh_desktop_caches() {
    log "Refreshing desktop caches & environment..."
    if command -v kbuildsycoca6 >/dev/null 2>&1; then
        run "kbuildsycoca6 --noincremental >/dev/null 2>&1 || true"
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        run "update-desktop-database '$HOME/.local/share/applications' >/dev/null 2>&1 || true"
    fi
    if command -v udevadm >/dev/null 2>&1; then
        run "sudo udevadm control --reload-rules >/dev/null 2>&1 || true"
        run "sudo udevadm trigger >/dev/null 2>&1 || true"
    fi
}
