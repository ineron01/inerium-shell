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

## 3. Интеграция с Google Drive (`rclone`)

- **Описание:** Прямая фоновая синхронизация и монтирование Google Диска в файловый менеджер Dolphin через `rclone`.
- **Состав:**
  - `~/.config/rclone/filter.txt`
  - `~/.config/systemd/user/gdrive.service`
  - `~/.config/inerium/first-login.d/20-gdrive`
- **Ключевые возможности:**
  - Монтирует Google Drive в директорию `~/GoogleDrive` с VFS-кэшем 10 ГБ и автоматическим переподключением при сбоях сети.
  - Интерактивный терминальный виджет авторизации в приложении настроек `inerium-settings` (вкладка «Модули»).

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

## 5. Консольный клиент GitHub (`github-cli`)

- **Описание:** Официальная консольная утилита GitHub (`github-cli` / `gh`), интегрированная в сценарий первого входа для быстрой авторизации, настройки git push по HTTPS и подписи коммитов.
- **Состав:**
  - Пакет `github-cli` (`gh`)
  - `~/.config/inerium/first-login.d/10-github`
- **Ключевые возможности:**
  - Интерактивная авторизация в GitHub через `gh auth login` прямо из `inerium-settings` или терминала.
  - Автоматическая настройка диспетчера учетных данных git (`git credential helper`) для HTTPS-репозиториев.
  - Поддержка создания и привязки ключей для подписи коммитов.
