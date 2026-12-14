# Inerium Shell — Optional Modules & Add-ons

Inerium Shell includes optional system modules that can be installed as split packages from the `[inerium]` repository (`inerium-msi-cooling-bin`, `inerium-novpn`, `inerium-converter-bin`) or standard Arch packages (`rclone`, `github-cli`).

---

## 1. MSI Cooling & Fan Regulator (`inerium-msi-cooling-bin`)

- **Description:** Patched `msi-ec` DKMS kernel driver (`msi-ec-dkms-git` package from AUR) and background software fan regulator daemon (`msi-fan-regulator`).
- **Hardware Compatibility & Notice:**
  - Starting with version 0.18 (PR #773), `msi-ec` natively supports the Bravo 15 C7VE / C7V / C7UCX family out of the box via EC firmware prefix matching (`158NIMS1.1`).
  - The fan regulator daemon monitors CPU/GPU temperatures and dynamically regulates fan speed curves via `ec_sys` debug registers (`options ec_sys write_support=1`).
  - Designed for MSI laptops where standard Linux fan curves either fail to cool or let fans run at excessive noise levels.
- **Components (AUR package `inerium-msi-cooling` / `inerium-msi-cooling-bin`):**
  - `msi-ec-dkms-git` package (AUR)
  - `/usr/bin/msi-fan-regulator` (built from `crates/inerium-tools` with `--features msi-ec`)
  - `/usr/lib/systemd/system/msi-fan-regulator.service`
  - `/usr/lib/systemd/system-sleep/msi-fan-regulator`
  - `/usr/lib/modprobe.d/msi-fan-regulator.conf` (`options ec_sys write_support=1`)
  - `/usr/lib/modules-load.d/msi-fan-regulator.conf` (`ec_sys`, `msi-ec`)
  - `/usr/lib/udev/rules.d/99-inerium-hw.rules` (from `inerium-shell`)

---

## 2. noVPN Split-Tunneling (`inerium-novpn`)

- **Description:** Lightweight network-namespace-based split-tunneling utility to route specific applications directly through the physical ISP gateway, bypassing any active global VPN (AmneziaVPN, WireGuard, OpenVPN).
- **Components (AUR package `inerium-novpn`):**
  - `/usr/bin/novpn`
  - `/usr/bin/novpn-desktop`
  - `/usr/bin/novpn-exec`
  - `/usr/bin/novpn-up`
  - `/usr/bin/novpn-down`
  - `/usr/lib/systemd/system/novpn.service`
  - `/etc/sudoers.d/inerium-novpn`
- **Usage:**
  - `novpn make-desktop` — universal direct shortcut generator for any installed browser (XDG discovery).
  - `novpn curl https://ifconfig.me` — runs curl showing physical IP address in terminal with full logs.
  - `novpn -b prismalauncher` (or `--bg`, `-d`, `--detach`) — launches GUI application detached in background without holding terminal or spamming logs.
  - `novpn status` — displays connectivity and public IP for both VPN host and direct network namespace.

---

## 3. Google Drive Integration (`rclone`)

- **Description:** Direct background synchronization and mounting of Google Drive inside Dolphin file manager via `rclone`.
- **Components:**
  - `~/.config/rclone/filter.txt`
  - `~/.config/systemd/user/gdrive.service`
  - `~/.config/inerium/first-login.d/20-gdrive`
- **Key Features:**
  - Mounts Google Drive at `~/GoogleDrive` with 10 GB VFS cache and automatic retry on network drops.
  - Interactive authentication terminal widget integrated in `inerium-settings` (Modules tab).

---

## 4. Dolphin Converter (`inerium-converter-bin`)

- **Description:** High-performance native Rust context menu converter integrated directly into Dolphin KIO service menus.
- **Components (AUR package `inerium-converter` / `inerium-converter-bin`):**
  - `/usr/bin/dolphin-convert`
  - `/usr/share/kio/servicemenus/converter-*.desktop`
  - Optional AI model: `~/.local/share/inerium/models/silueta.onnx`
- **Key Features:**
  - Fast conversion for office documents (PDF, DOCX, ODT via LibreOffice & Pandoc), media formats (MP4, MP3, WAV, WEBP via FFmpeg & ImageMagick).
  - Rayon-based multi-threaded parallel file processing.
  - Optional AI background removal powered by local ONNX runtime (`silueta.onnx`).

---

## 5. GitHub CLI (`github-cli`)

- **Description:** Official GitHub CLI tool (`gh`) integrated with the first-login onboarding workflow for seamless authentication, HTTPS git credentials, and commit signing.
- **Components:**
  - `github-cli` package (`gh`)
  - `~/.config/inerium/first-login.d/10-github`
- **Key Features:**
  - Interactive GitHub authentication via `gh auth login` in terminal widget or `inerium-settings`.
  - Automatic git credential helper configuration for HTTPS repositories.
  - SSH and GPG commit signing setup assistance.
