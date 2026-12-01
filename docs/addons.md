# Inerium Shell — Optional Modules & Add-ons

Inerium Shell includes optional system modules that can be installed as split AUR packages (or selected via `install.sh` flags: `--with-github`, `--with-gdrive`, `--with-converter`, `--with-camera`, `--with-msi-ec`, `--with-fan-regulator`, `--with-novpn`, `--all-addons`).

---

## 1. Inerium Camera (`--with-camera`)

- **Description:** Native Rust/GTK4 virtual webcam manager and streamer. Turns an Android smartphone into a high-definition (1080p @ 30fps) webcam for Linux via USB ADB or wireless Wi-Fi/Hotspot.
- **Components (AUR package `inerium-camera` / `inerium-camera-bin`):**
  - `/usr/bin/inerium-camera` (symlinks: `phone-webcam`, `phone-webcam-gui`)
  - `/usr/lib/systemd/user/inerium-camera-bridge.service`
  - `/usr/lib/udev/rules.d/99-phone-webcam.rules`
  - `/usr/lib/modprobe.d/v4l2loopback.conf`
- **Key Features:**
  - Exposes a persistent `/dev/video0` node (`PhoneWebcam`) that remains active across stream stops (streaming studio black), preventing meeting apps (Discord, Telegram, Chrome, OBS) from crashing.
  - Hot-swapping between phone back camera, front camera, and laptop webcam during active calls.
  - Automatic 16:9 landscape and 9:16 portrait modes with true pillarboxed 1:1 aspect ratio.
- **Setup Guide:** See [Android Phone Setup Guide](camera-setup.md).

---

## 2. MSI Cooling & Fan Regulator (`--with-msi-ec`, `--with-fan-regulator`)

- **Description:** Patched `msi-ec` DKMS kernel driver (`msi-ec-dkms-git` package from AUR) and background software fan regulator daemon (`msi-fan-regulator`).
- **Flags:**
  - `--with-msi-ec`: Installs `msi-ec-dkms-git` kernel driver, udev rules, and kernel module configuration for battery threshold and platform registers.
  - `--with-fan-regulator`: Installs and activates `msi-fan-regulator.service` (automatically implies `--with-msi-ec` if not already specified).
- **Hardware Compatibility & Notice:**
  - Starting with version 0.18 (PR #773), `msi-ec` natively supports the Bravo 15 C7VE / C7V / C7UCX family out of the box via EC firmware prefix matching (`158NIMS1.1`).
  - The fan regulator daemon monitors CPU/GPU temperatures and dynamically regulates fan speed curves via `ec_sys` debug registers (`options ec_sys write_support=1`).
  - Designed for MSI laptops where standard Linux fan curves either fail to cool or let fans run at excessive noise levels.
- **Components (AUR package `inerium-msi-cooling` / `inerium-msi-cooling-bin`):**
  - `msi-ec-dkms-git` package (AUR)
  - `/usr/bin/msi-fan-regulator` (built from `crates/inerium-tools` with `--features msi-ec`)
  - `/usr/lib/systemd/system/msi-fan-regulator.service`
  - `/usr/lib/modprobe.d/msi-fan-regulator.conf` (`options ec_sys write_support=1`)
  - `/usr/lib/modules-load.d/msi-fan-regulator.conf` (`ec_sys`)
  - `/usr/lib/udev/rules.d/99-inerium-hw.rules` (from `inerium-shell`)
  - `/usr/lib/modules-load.d/msi-ec.conf`

---

## 3. noVPN Split-Tunneling (`--with-novpn`)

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

## 4. Google Drive Integration (`--with-gdrive`)

- **Description:** Direct background synchronization and mounting of Google Drive inside Dolphin file manager via `rclone`.
- **Components:**
  - `~/.config/rclone/filter.txt`
  - `~/.config/systemd/user/gdrive.service`
  - `~/.config/inerium/first-login.d/20-gdrive`
- **Key Features:**
  - Mounts Google Drive at `~/GoogleDrive` with 10 GB VFS cache and automatic retry on network drops.
  - Interactive authentication terminal widget integrated in `inerium-setup` onboarding wizard.

---

## 5. Dolphin Converter (`--with-converter`)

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

## 6. GitHub CLI (`--with-github`)

- **Description:** Official GitHub CLI tool (`gh`) integrated with the first-login onboarding workflow for seamless authentication, HTTPS git credentials, and commit signing.
- **Components:**
  - `github-cli` package (`gh`)
  - `~/.config/inerium/first-login.d/10-github`
- **Key Features:**
  - Interactive GitHub authentication via `gh auth login` in terminal widget or `inerium-setup`.
  - Automatic git credential helper configuration for HTTPS repositories.
  - SSH and GPG commit signing setup assistance.
