#!/usr/bin/env bash
# ============================================================================
# scripts/build-release-tarball.sh — Build reproducible release .tar.zst
# ============================================================================
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION=""
PKGREL="1"
OUT_DIR=""
BIN_DIR="$REPO_DIR/target/release"
SKIP_LDD=0

usage() {
    cat <<'EOF'
Usage: build-release-tarball.sh --version <ver> --out-dir <dir> [options]

Options:
  --version <ver>   Package version without leading 'v' (e.g. 0.3.0)
  --pkgrel <rel>    Package release number (default: 1)
  --out-dir <dir>   Output directory for .tar.zst and .sha256
  --bin-dir <dir>   Directory containing compiled release binaries (default: target/release)
  --skip-ldd        Skip ldd -r ABI verification (only for special cross/staging cases)
  -h, --help        Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --version)
            VERSION="${2:-}"
            shift 2
            ;;
        --pkgrel)
            PKGREL="${2:-}"
            shift 2
            ;;
        --out-dir)
            OUT_DIR="${2:-}"
            shift 2
            ;;
        --bin-dir)
            BIN_DIR="${2:-}"
            shift 2
            ;;
        --skip-ldd)
            SKIP_LDD=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "ERROR: Unknown argument: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

VERSION="${VERSION#v}"
if [[ -z "$VERSION" || -z "$OUT_DIR" ]]; then
    echo "ERROR: --version and --out-dir are required." >&2
    usage >&2
    exit 2
fi

if [[ ! -d "$BIN_DIR" ]]; then
    echo "ERROR: Binary directory not found: $BIN_DIR" >&2
    exit 1
fi

readonly -a BINARIES=(
    inerium-ctl
    inerium-bar
    inerium-shell
    inerium-settings
    inerium-polkit
    inerium-greeter
    inerium-camera
    dolphin-convert
    msi-fan-regulator
)

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

STAGE_PARENT="$(mktemp -d /tmp/inerium-tarball-XXXXXX)"
cleanup() {
    rm -rf "$STAGE_PARENT"
}
trap cleanup EXIT INT TERM

ROOT_NAME="inerium-shell-${VERSION}"
STAGE_DIR="${STAGE_PARENT}/${ROOT_NAME}"
mkdir -p \
    "${STAGE_DIR}/bin" \
    "${STAGE_DIR}/local/bin" \
    "${STAGE_DIR}/local/share/applications" \
    "${STAGE_DIR}/local/share/kio/servicemenus" \
    "${STAGE_DIR}/color-schemes" \
    "${STAGE_DIR}/wallpapers" \
    "${STAGE_DIR}/LICENSES"

echo "[tarball] Verifying and staging binaries from ${BIN_DIR}..."
for bin in "${BINARIES[@]}"; do
    src="${BIN_DIR}/${bin}"
    if [[ ! -f "$src" || ! -x "$src" ]]; then
        echo "ERROR: Missing executable binary: $src" >&2
        exit 1
    fi
    if [[ "$SKIP_LDD" -eq 0 ]]; then
        missing="$(ldd -r "$src" 2>/dev/null | grep -E "not found|undefined symbol" || true)"
        if [[ -n "$missing" ]]; then
            echo "ERROR: ABI / shared library check failed for ${bin}:" >&2
            printf '%s\n' "$missing" >&2
            exit 1
        fi
    fi
    dst="${STAGE_DIR}/bin/${bin}"
    install -m 755 "$src" "$dst"
    if command -v strip >/dev/null 2>&1; then
        strip --strip-unneeded "$dst" 2>/dev/null || true
    fi
done

echo "[tarball] Staging assets, configs, system files, and licenses..."
cp -a "${REPO_DIR}/config" "${STAGE_DIR}/config"
cp -a "${REPO_DIR}/themes" "${STAGE_DIR}/themes"
cp -a "${REPO_DIR}/system" "${STAGE_DIR}/system"
cp -a "${REPO_DIR}/first-login.d" "${STAGE_DIR}/first-login.d"

if [[ -d "${REPO_DIR}/assets/wallpapers" ]]; then
    cp -a "${REPO_DIR}/assets/wallpapers/." "${STAGE_DIR}/wallpapers/"
fi

if [[ -d "${REPO_DIR}/local/share/color-schemes" ]]; then
    cp -a "${REPO_DIR}/local/share/color-schemes/." "${STAGE_DIR}/color-schemes/"
fi

if [[ -d "${REPO_DIR}/local/bin" ]]; then
    for script in "${REPO_DIR}/local/bin/"*; do
        [[ -f "$script" ]] || continue
        install -m 755 "$script" "${STAGE_DIR}/local/bin/$(basename "$script")"
    done
fi

if [[ -d "${REPO_DIR}/local/share/applications" ]]; then
    for app in "${REPO_DIR}/local/share/applications/"*; do
        [[ -f "$app" ]] || continue
        install -m 644 "$app" "${STAGE_DIR}/local/share/applications/$(basename "$app")"
    done
fi

if [[ -d "${REPO_DIR}/local/share/kio/servicemenus" ]]; then
    for kio in "${REPO_DIR}/local/share/kio/servicemenus/"*.desktop; do
        [[ -f "$kio" ]] || continue
        install -m 644 "$kio" "${STAGE_DIR}/local/share/kio/servicemenus/$(basename "$kio")"
    done
fi

install -m 644 "${REPO_DIR}/LICENSE" "${STAGE_DIR}/LICENSE"
install -m 644 "${REPO_DIR}/NOTICE" "${STAGE_DIR}/NOTICE"
install -m 644 "${REPO_DIR}/LICENSES/Apache-2.0.txt" "${STAGE_DIR}/LICENSES/Apache-2.0.txt"

# Remove any unwanted artifacts (ONNX models, backups, VCS, temp files)
find "$STAGE_DIR" -depth \( \
    -name '.git' -o \
    -name '.gitignore' -o \
    -name 'target' -o \
    -name 'silueta.onnx' -o \
    -name '*.bak' -o \
    -name '*.tmp' \
\) -exec rm -rf {} +

ARCHIVE_NAME="inerium-shell-${VERSION}-${PKGREL}-x86_64.tar.zst"
ARCHIVE_PATH="${OUT_DIR}/${ARCHIVE_NAME}"

echo "[tarball] Packing ${ARCHIVE_NAME}..."
tar --sort=name --owner=0 --group=0 --numeric-owner \
    -I 'zstd -19 -T0' \
    -cf "$ARCHIVE_PATH" \
    -C "$STAGE_PARENT" "$ROOT_NAME"

(
    cd "$OUT_DIR"
    sha256sum "$ARCHIVE_NAME" > "${ARCHIVE_NAME}.sha256"
)

echo "[tarball] Done:"
ls -lh "$ARCHIVE_PATH" "${ARCHIVE_PATH}.sha256"
