# Inerium Shell — Дополнительные модули и компоненты

В состав Inerium Shell входят опциональные системные модули, которые устанавливаются как отдельные пакеты из AUR (либо через флаги `install.sh`: `--with-github`, `--with-gdrive`, `--with-converter`, `--with-camera`, `--with-msi-ec`, `--with-fan-regulator`, `--with-novpn`, `--all-addons`).

---

## 1. Inerium Camera (`--with-camera`)

- **Описание:** Нативный Rust/GTK4 менеджер и стример виртуальной веб-камеры. Превращает Android-смартфон в веб-камеру высокого разрешения (1080p @ 30fps) для Linux по USB (ADB) или Wi-Fi/точке доступа.
- **Состав (AUR-пакет `inerium-camera` / `inerium-camera-bin`):**
  - `/usr/bin/inerium-camera` (алиасы `phone-webcam`, `phone-webcam-gui`)
  - `/usr/lib/systemd/user/inerium-camera-bridge.service`
  - `/usr/lib/udev/rules.d/99-phone-webcam.rules`
  - `/usr/lib/modprobe.d/v4l2loopback.conf`
- **Ключевые возможности:**
  - Создает постоянный узел `/dev/video0` (`PhoneWebcam`), который не закрывается при остановке потока (транслирует студийный черный цвет), защищая звонки в Discord, Telegram, Chrome и OBS от вылетов.
  - Горячее переключение между основной камерой, фронталкой и камерой ноутбука прямо во время созвона.
  - Поддержка форматов 16:9 и портретного 9:16 с автоматическими черными полосами без растягивания кадра.
- **Инструкция по настройке:** См. [Инструкция по подключению смартфона](camera-setup.ru.md).

---

## 2. Модуль охлаждения MSI (`--with-msi-ec`, `--with-fan-regulator`)

- **Описание:** Пропатченный DKMS-драйвер ядра `msi-ec` (пакет `msi-ec-dkms-git` из AUR) и системный демон регулировки скорости кулеров (`msi-fan-regulator`).
- **Флаги:**
  - `--with-msi-ec`: Устанавливает драйвер ядра `msi-ec-dkms-git`, правила udev и модули ядра для лимита батареи и регистров платформы.
  - `--with-fan-regulator`: Устанавливает и активирует службу `msi-fan-regulator.service` (автоматически включает `--with-msi-ec`, если он не был указан).
- **Совместимость и особенности:**
  - Начиная с версии 0.18 (PR #773), `msi-ec` поддерживает семейство Bravo 15 C7VE / C7V / C7UCX из коробки благодаря сопоставлению префикса прошивки EC (`158NIMS1.1`).
  - Демон регулятора непрерывно считывает температуры CPU/GPU и регулирует обороты кулеров через debug-регистры `ec_sys` (`options ec_sys write_support=1`).
  - Предназначен для ноутбуков MSI, где штатное охлаждение в Linux не справляется или кулеры работают неэффективно.
- **Состав (AUR-пакет `inerium-msi-cooling` / `inerium-msi-cooling-bin`):**
  - Пакет `msi-ec-dkms-git` (AUR)
  - Бинарник `/usr/bin/msi-fan-regulator` (собирается из `crates/inerium-tools` с флагом `--features msi-ec`)
  - `/usr/lib/systemd/system/msi-fan-regulator.service`
  - `/usr/lib/modprobe.d/msi-fan-regulator.conf` (`options ec_sys write_support=1`)
  - `/usr/lib/modules-load.d/msi-fan-regulator.conf` (`ec_sys`)
  - `/usr/lib/udev/rules.d/99-inerium-hw.rules` (из `inerium-shell`)
  - `/usr/lib/modules-load.d/msi-ec.conf`

---

## 3. noVPN — обход VPN для отдельных программ (`--with-novpn`)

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

## 4. Интеграция с Google Drive (`--with-gdrive`)

- **Описание:** Прямая фоновая синхронизация и монтирование Google Диска в файловый менеджер Dolphin через `rclone`.
- **Состав:**
  - `~/.config/rclone/filter.txt`
  - `~/.config/systemd/user/gdrive.service`
  - `~/.config/inerium/first-login.d/20-gdrive`
- **Ключевые возможности:**
  - Монтирует Google Drive в директорию `~/GoogleDrive` с VFS-кэшем 10 ГБ и автоматическим переподключением при сбоях сети.
  - Интерактивный терминальный виджет авторизации в мастере настройки `inerium-setup`.

---

## 5. Универсальный конвертер Dolphin (`--with-converter`)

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

## 6. Консольный клиент GitHub (`--with-github`)

- **Описание:** Официальная консольная утилита GitHub (`github-cli` / `gh`), интегрированная в сценарий первого входа для быстрой авторизации, настройки git push по HTTPS и подписи коммитов.
- **Состав:**
  - Пакет `github-cli` (`gh`)
  - `~/.config/inerium/first-login.d/10-github`
- **Ключевые возможности:**
  - Интерактивная авторизация в GitHub через `gh auth login` прямо из мастера `inerium-setup` или терминала.
  - Автоматическая настройка диспетчера учетных данных git (`git credential helper`) для HTTPS-репозиториев.
  - Поддержка создания и привязки ключей для подписи коммитов.
