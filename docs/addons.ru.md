# Inerium Shell — Дополнительные модули и компоненты

В состав Inerium Shell входят опциональные системные модули, которые устанавливаются как отдельные пакеты из репозитория `[inerium]` (`inerium-msi-cooling-bin`, `inerium-novpn`, `inerium-converter-bin`) или системные пакеты Arch (`rclone`, `github-cli`).

---

## 1. Модуль охлаждения MSI (`inerium-msi-cooling-bin`)

- **Описание:** Пропатченный DKMS-драйвер ядра `msi-ec` (пакет `msi-ec-dkms-git` из AUR) и системный демон регулировки скорости кулеров (`msi-fan-regulator`).
- **Совместимость и особенности:**
  - Начиная с версии 0.18 (PR #773), `msi-ec` поддерживает семейство Bravo 15 C7VE / C7V / C7UCX из коробки благодаря сопоставлению префикса прошивки EC (`158NIMS1.1`).
  - Демон регулятора непрерывно считывает температуры CPU/GPU и регулирует обороты кулеров через debug-регистры `ec_sys` (`options ec_sys write_support=1`).
  - Предназначен для ноутбуков MSI, где штатное охлаждение в Linux не справляется или кулеры работают неэффективно.
- **Состав (AUR-пакет `inerium-msi-cooling` / `inerium-msi-cooling-bin`):**
  - Пакет `msi-ec-dkms-git` (AUR)
  - Бинарник `/usr/bin/msi-fan-regulator` (собирается из `crates/inerium-tools` с флагом `--features msi-ec`)
  - `/usr/lib/systemd/system/msi-fan-regulator.service`
  - `/usr/lib/systemd/system-sleep/msi-fan-regulator`
  - `/usr/lib/modprobe.d/msi-fan-regulator.conf` (`options ec_sys write_support=1`)
  - `/usr/lib/modules-load.d/msi-fan-regulator.conf` (`ec_sys`, `msi-ec`)
  - `/usr/lib/udev/rules.d/99-inerium-hw.rules` (из `inerium-shell`)

---

## 2. noVPN — обход VPN для отдельных программ (`inerium-novpn`)

- **Описание:** Легковесная утилита split-tunneling на базе изолированных сетевых пространств имен Linux (`ip netns`). Позволяет запускать выбранные приложения напрямую через физический шлюз провайдера, минуя любой глобальный VPN (AmneziaVPN, WireGuard, OpenVPN).
- **Состав (AUR-пакет `inerium-novpn`):**
  - `/usr/bin/novpn`
  - `/usr/bin/novpn-desktop`
  - `/usr/bin/novpn-exec`
  - `/usr/bin/novpn-up`
  - `/usr/bin/novpn-down`
  - `/usr/lib/systemd/system/novpn.service`
  - `/etc/sudoers.d/inerium-novpn`
- **Примеры использования:**
  - `novpn make-desktop` — универсальный генератор ярлыка прямого доступа для любого установленного браузера (автообнаружение XDG).
  - `novpn curl https://ifconfig.me` — покажет реальный IP-адрес провайдера в консоли с логами.
  - `novpn -b prismalauncher` (или `--bg`, `-d`, `--detach`) — запуск GUI-приложения в фоне с автоматическим отвязыванием от терминала и освобождением консоли.
  - `novpn status` — статус связи и IP-адреса хоста (VPN) и изолированной сети.

---

## 3. Облачное хранилище и Google Drive (`rclone`)

- **Описание:** Прямая фоновая синхронизация и монтирование облачных дисков (включая Google Диск) в файловый менеджер Dolphin через `rclone`.
- **Состав:**
  - `~/.config/rclone/filter.txt`
  - `/usr/lib/systemd/user/inerium-rclone@.service` (и `gdrive.service`)
- **Ключевые возможности:**
  - Монтирует удалённые хранилища с VFS-кэшем и автоматическим переподключением при сбоях сети.
  - Настраивается напрямую в `inerium-settings` (вкладка **«Модули»** -> **«Облачное хранилище»**).

---

## 4. Универсальный конвертер Dolphin (`inerium-converter-bin`)

- **Описание:** Высокопроизводительный нативный Rust-конвертер, интегрированный прямо в контекстное меню Dolphin KIO.
- **Состав (AUR-пакет `inerium-converter` / `inerium-converter-bin`):**
  - `/usr/bin/dolphin-convert`
  - `/usr/share/kio/servicemenus/converter-*.desktop`
  - Опциональная нейросетевая модель: `~/.local/share/inerium/models/silueta.onnx`
- **Ключевые возможности:**
  - Быстрая конвертация офисных документов (PDF, DOCX, ODT через LibreOffice и Pandoc), медиафайлов (MP4, MP3, WAV, WEBP через FFmpeg и ImageMagick).
  - Параллельная обработка очередей файлов на пуле потоков Rayon.
  - Опциональное локальное ИИ-удаление фона с изображений через ONNX Runtime (`silueta.onnx`).

---

## 5. Опциональные модули и Quick Share (`inerium-settings`)

- **Описание:** Дополнительные системные аддоны и интеграции управляются через вкладку **«Модули»** в `inerium-settings`.
- **Доступные карточки:**
  - **Опциональные модули:** установка и статус дополнительных пакетов `[inerium]`.
  - **noVPN:** настройка раздельной маршрутизации и генератор ярлыков.
  - **Облачное хранилище:** настройка `rclone` и управление монтированием через `inerium-rclone@.service`.
  - **Быстрая отправка (Quick Share):** интеграция с Dolphin KIO и `inerium-ctl quick-share`.
