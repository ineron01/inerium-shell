#!/usr/bin/env bash
# ============================================================================
# scripts/install/40-binaries.sh — Prebuilt binary delivery & Cargo build
# ============================================================================

# Core universal standalone binaries installed for all configurations
USER_BINS_STR="inerium-ctl inerium-shell inerium-setup inerium-polkit"

# Multicall utilities symlinked directly to inerium-ctl
MULTICALL_TOOLS_STR="inerium hypr-ipc-bridge inerium-battery inerium-bluetooth inerium-clipboard inerium-clock inerium-dnd inerium-hotspot inerium-hwmon inerium-layout inerium-network inerium-osd-watcher inerium-popup inerium-updates inerium-wallpaper inerium-theme"

install_from_binaries() {
    local base_url="${1:-$RELEASE_BASE_URL}"
    local bin tool missing_libs dl_tmp
    local -a user_bins multicall_tools
    read -ra user_bins <<< "$USER_BINS_STR"
    read -ra multicall_tools <<< "$MULTICALL_TOOLS_STR"

    if [[ -z "${RELEASE_DIST_DIR:-}" || ! -d "$RELEASE_DIST_DIR" ]]; then
        RELEASE_DIST_DIR="$(mktemp -d /tmp/inerium-dist-XXXXXX)"
        export RELEASE_DIST_DIR
    fi

    dl_tmp="$(mktemp -d)"
    trap 'rm -rf "${dl_tmp:-}"; trap - RETURN' RETURN

    local zst_url="" zst_name="" zst_sha_url="" zst_sha_name=""
    if [[ "$base_url" == *"github.com/ineron01/inerium-shell/releases/latest/download"* ]] && command -v zstd >/dev/null 2>&1; then
        local rel_json=""
        rel_json="$(curl -fsSL --max-time 15 "https://api.github.com/repos/ineron01/inerium-shell/releases/latest" 2>/dev/null || true)"
        zst_url="$(printf '%s\n' "$rel_json" | grep -oE 'https://[^"]+inerium-shell-[^"]+x86_64\.tar\.zst' | head -n1 || true)"
        if [[ -n "$zst_url" ]]; then
            zst_name="$(basename "$zst_url")"
            zst_sha_url="${zst_url}.sha256"
            zst_sha_name="${zst_name}.sha256"
        fi
    fi

    if [[ -n "$zst_url" ]]; then
        log "Fetching release archive ${zst_url}..."
        if ! download_file "$zst_url" "${dl_tmp}/${zst_name}" 300; then
            warn "Failed to download ${zst_url}"
            return 1
        fi
        log "Fetching checksum ${zst_sha_url}..."
        if ! download_file "$zst_sha_url" "${dl_tmp}/${zst_sha_name}" 60; then
            warn "Failed to download ${zst_sha_url}"
            return 1
        fi
        if ! (cd "$dl_tmp" && sha256sum -c "$zst_sha_name" >/dev/null 2>&1); then
            warn "SHA256 verification failed for ${zst_name}"
            return 1
        fi
        tar --zstd -xf "${dl_tmp}/${zst_name}" -C "$RELEASE_DIST_DIR" --strip-components=2 --wildcards 'inerium-shell-*/bin/*' || return 1
    else
        log "Fetching release archive ${base_url}/${BIN_ARCHIVE}..."
        if ! download_file "${base_url}/${BIN_ARCHIVE}" "${dl_tmp}/${BIN_ARCHIVE}" 300; then
            warn "Failed to download ${base_url}/${BIN_ARCHIVE}"
            return 1
        fi
        log "Fetching checksum ${base_url}/${BIN_SHA}..."
        if ! download_file "${base_url}/${BIN_SHA}" "${dl_tmp}/${BIN_SHA}" 60; then
            warn "Failed to download ${base_url}/${BIN_SHA}"
            return 1
        fi
        if ! (cd "$dl_tmp" && sha256sum -c "$BIN_SHA" >/dev/null 2>&1); then
            warn "SHA256 verification failed for ${BIN_ARCHIVE}"
            return 1
        fi

        tar -xzf "${dl_tmp}/${BIN_ARCHIVE}" -C "$RELEASE_DIST_DIR" || return 1
    fi

    # Smoke-test shared library dependencies via ldd for core binaries and active optional modules
    local -a test_bins=("${user_bins[@]}")
    [[ "${WITH_GREETER:-0}" -eq 1 ]] && test_bins+=(inerium-greeter)
    [[ "${WITH_CONVERTER:-0}" -eq 1 ]] && test_bins+=(dolphin-convert)
    [[ "${WITH_CAMERA:-0}" -eq 1 ]] && test_bins+=(inerium-camera)
    [[ "${WITH_FAN_REGULATOR:-0}" -eq 1 ]] && test_bins+=(msi-fan-regulator)

    for bin in "${test_bins[@]}"; do
        if [[ ! -x "${RELEASE_DIST_DIR}/${bin}" ]]; then
            warn "Missing binary in release archive: ${bin}"
            return 1
        fi
        missing_libs="$(ldd -r "${RELEASE_DIST_DIR}/${bin}" 2>/dev/null | grep -E "not found|undefined symbol" || true)"
        if [[ -n "$missing_libs" ]]; then
            warn "Shared library mismatch in ${bin}:"
            printf '%s\n' "$missing_libs" >&2
            return 1
        fi
    done

    mkdir -p "$HOME/.local/bin"
    for bin in "${user_bins[@]}"; do
        install -m 755 "${RELEASE_DIST_DIR}/${bin}" "$HOME/.local/bin/${bin}" || return 1
        manifest_record_binary "$HOME/.local/bin/${bin}"
    done

    for tool in "${multicall_tools[@]}"; do
        ln -sfn inerium-ctl "$HOME/.local/bin/${tool}"
        manifest_record_symlink "$HOME/.local/bin/${tool}" "inerium-ctl"
    done

    ln -sfn inerium-wallpaper "$HOME/.local/bin/set-wallpaper"
    manifest_record_symlink "$HOME/.local/bin/set-wallpaper" "inerium-wallpaper"

    return 0
}

build_from_source() {
    local -a user_bins multicall_tools
    read -ra user_bins <<< "$USER_BINS_STR"
    read -ra multicall_tools <<< "$MULTICALL_TOOLS_STR"

    if command -v rustup >/dev/null 2>&1 && ! rustc --version >/dev/null 2>&1; then
        run_live_step "Initializing default Rust toolchain..." rustup default stable
    fi

    run_live_step "Compiling core Rust workspace (this may take 10-15 min)..." \
        cargo build --manifest-path "$REPO_DIR/Cargo.toml" --release \
            -p inerium-tools -p inerium-shell -p inerium-setup -p inerium-polkit

    log "Installing core binaries and symlinks atomically..."
    mkdir -p "$HOME/.local/bin"
    for bin in "${user_bins[@]}"; do
        install -m 755 "$REPO_DIR/target/release/$bin" "$HOME/.local/bin/$bin"
        manifest_record_binary "$HOME/.local/bin/$bin"
    done

    for tool in "${multicall_tools[@]}"; do
        ln -sfn inerium-ctl "$HOME/.local/bin/${tool}"
        manifest_record_symlink "$HOME/.local/bin/${tool}" "inerium-ctl"
    done

    ln -sfn inerium-wallpaper "$HOME/.local/bin/set-wallpaper"
    manifest_record_symlink "$HOME/.local/bin/set-wallpaper" "inerium-wallpaper"
}

check_installed_binaries_abi() {
    local -a user_bins
    read -ra user_bins <<< "$USER_BINS_STR"
    local -a all_check_bins=("${user_bins[@]}" dolphin-convert inerium-camera)
    local has_broken=0
    for bin in "${all_check_bins[@]}"; do
        local bpath="$HOME/.local/bin/$bin"
        if [[ -x "$bpath" ]]; then
            local missing
            missing="$(ldd -r "$bpath" 2>/dev/null | grep -E "not found|undefined symbol" || true)"
            if [[ -n "$missing" ]]; then
                warn "ABI mismatch in $bin:"
                printf '%s\n' "$missing" >&2
                has_broken=1
            fi
        fi
    done
    for sbin in /usr/bin/inerium-greeter /usr/bin/msi-fan-regulator; do
        if [[ -x "$sbin" ]]; then
            local missing
            missing="$(ldd -r "$sbin" 2>/dev/null | grep -E "not found|undefined symbol" || true)"
            if [[ -n "$missing" ]]; then
                warn "ABI mismatch in $sbin:"
                printf '%s\n' "$missing" >&2
                has_broken=1
            fi
        fi
    done

    if [[ "$has_broken" -eq 1 ]]; then
        warn "One or more binaries have broken dynamic library dependencies."
        return 1
    fi
    log "All installed binaries have healthy library dependencies."
    return 0
}

deliver_binaries() {
    local -a user_bins multicall_tools
    read -ra user_bins <<< "$USER_BINS_STR"
    read -ra multicall_tools <<< "$MULTICALL_TOOLS_STR"

    if [[ "$SKIP_BUILD" -eq 1 ]]; then
        log "Skipping binary delivery (--skip-build)."
        for bin in "${user_bins[@]}"; do
            [[ -x "$HOME/.local/bin/$bin" ]] && manifest_record_binary "$HOME/.local/bin/$bin"
        done
        for tool in "${multicall_tools[@]}"; do
            if [[ -e "$HOME/.local/bin/$tool" || -L "$HOME/.local/bin/$tool" ]]; then
                manifest_record_symlink "$HOME/.local/bin/$tool" "inerium-ctl"
            fi
        done
        [[ -e "$HOME/.local/bin/set-wallpaper" || -L "$HOME/.local/bin/set-wallpaper" ]] && manifest_record_symlink "$HOME/.local/bin/set-wallpaper" "inerium-wallpaper"
        [[ -e "/usr/bin/inerium-greeter" ]] && manifest_record_system_file "/usr/bin/inerium-greeter"
        return 0
    fi

    if [[ "$DRY_RUN" -eq 1 ]]; then
        if [[ "$INSTALL_MODE" == "bin" ]]; then
            local download_url="$RELEASE_BASE_URL"
            [[ "${USE_ROLLING:-0}" -eq 1 ]] && download_url="$ROLLING_BASE_URL"
            printf '[DRY-RUN] Download %s/%s + %s, verify sha256, run ldd smoke-test, install core binaries (inerium-ctl, inerium-shell, inerium-setup, inerium-polkit) to ~/.local/bin\n' \
                "$download_url" "$BIN_ARCHIVE" "$BIN_SHA"
        else
            printf '[DRY-RUN] cargo build --manifest-path %s/Cargo.toml --release -p inerium-tools -p inerium-shell -p inerium-setup -p inerium-polkit\n' "$REPO_DIR"
            printf '[DRY-RUN] install core binaries -> ~/.local/bin/\n'
        fi
        printf '[DRY-RUN] create symlinks for 16 tools (inerium, inerium-clock, etc.) -> inerium-ctl\n'
        printf '[DRY-RUN] ln -sfn inerium-wallpaper -> ~/.local/bin/set-wallpaper\n'
        return 0
    fi

    if [[ "$INSTALL_MODE" == "bin" ]]; then
        RELEASE_DIST_DIR="$(mktemp -d /tmp/inerium-dist-XXXXXX)"
        export RELEASE_DIST_DIR
        local bin_success=0

        if [[ "${USE_ROLLING:-0}" -eq 1 ]]; then
            log "Using rolling binary channel: $ROLLING_BASE_URL"
            if run_step "Downloading & verifying rolling prebuilt binaries..." install_from_binaries "$ROLLING_BASE_URL"; then
                bin_success=1
            fi
        else
            if run_step "Downloading & verifying prebuilt binaries..." install_from_binaries "$RELEASE_BASE_URL"; then
                bin_success=1
            else
                warn "Prebuilt binary verification failed for latest release. Retrying with rolling channel ($ROLLING_BASE_URL)..."
                rm -rf "${RELEASE_DIST_DIR:?}"/*
                if run_step "Downloading & verifying rolling prebuilt binaries..." install_from_binaries "$ROLLING_BASE_URL"; then
                    bin_success=1
                fi
            fi
        fi

        if [[ "$bin_success" -eq 0 ]]; then
            warn "Prebuilt binary installation failed or shared libraries did not match."
            rm -rf "${RELEASE_DIST_DIR:?}"/*
            local do_fallback=1
            if use_tui; then
                local rc=0
                gum confirm "Fall back to local Cargo compilation (--from-source)?" --default=true || rc=$?
                if [[ "$rc" -eq 130 ]]; then
                    exit 130
                elif [[ "$rc" -ne 0 ]]; then
                    do_fallback=0
                fi
            fi
            if [[ "$do_fallback" -eq 1 ]]; then
                INSTALL_MODE="source"
                if [[ "$SKIP_PKGS" -eq 0 ]]; then
                    run_live_step "Installing Rust build toolchain..." install_pkgs rust base-devel pkgconf clang mold
                fi
                build_from_source
            else
                exit 1
            fi
        fi
    else
        build_from_source
    fi
}
