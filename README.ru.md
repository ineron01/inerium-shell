# Inerium Shell

<p align="center">
  <a href="https://github.com/ineron01/inerium-shell/actions/workflows/ci.yml"><img src="https://github.com/ineron01/inerium-shell/actions/workflows/ci.yml/badge.svg" alt="CI Quality Gate"></a>
  <a href="https://github.com/ineron01/inerium-shell/releases/latest"><img src="https://img.shields.io/github/v/release/ineron01/inerium-shell?color=blue&label=Release" alt="Latest Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-GPL--3.0--or--later-green.svg" alt="Лицензия: GPL-3.0"></a>
  <a href="https://archlinux.org"><img src="https://img.shields.io/badge/Arch%20Linux%20%2F%20CachyOS-Поддерживается-1793d1?logo=archlinux" alt="Arch Linux / CachyOS"></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-2024%20Edition-dea584?logo=rust" alt="Rust 2024 Edition"></a>
</p>

[English](README.md) | [Русский](README.ru.md)

Универсальное окружение рабочего стола для CachyOS / Arch Linux, построенное вокруг **Hyprland (Lua API)**, **Waybar**, **Rofi**, **Mako**, **SwayOSD**, **Dolphin KIO** и нативного набора утилит на **Rust / GTK4** в фирменной цветовой палитре **Inerium Dragon**.

<p align="center">
  <img src="assets/preview/desktop.webp" alt="Рабочий стол Inerium" width="100%" />
</p>

<p align="center">
  <img src="assets/preview/control_center.webp" alt="Центр управления" width="32%" />
  <img src="assets/preview/appearance.webp" alt="Темы и обои" width="32%" />
  <img src="assets/preview/audio_menu.webp" alt="Аудиоустройства" width="32%" />
</p>
<p align="center">
  <img src="assets/preview/network_menu.webp" alt="Сети и Wi-Fi" width="32%" />
  <img src="assets/preview/power_menu.webp" alt="Управление питанием" width="48%" />
  <img src="assets/preview/lockscreen.webp" alt="Экран блокировки" width="16%" />
</p>

> [!NOTE]
> На скриншотах демонстрации используется персональная тема оформления разработчика (**Ineron**). По умолчанию Inerium Desktop поставляется с палитрой **Inerium Dragon**, а также включает готовые палитры сообщества (`inerium-theme list --all`).

---

## Структура репозитория

```
inerium-shell/
├── assets/                  # Обои по умолчанию, снимки витрины и фоны экрана входа
├── config/                  # Разворачиваемые конфигурации по манифесту (~/.config/*)
├── crates/                  # Единый воркспейс утилит на Rust
│   ├── dolphin-converter/   # Конвертер медиа и документов для Dolphin с AI-удалением фона
│   ├── inerium-camera/      # Менеджер виртуальной веб-камеры (Android ADB/Wi-Fi в /dev/video0)
│   ├── inerium-greeter/     # Экран входа greetd на GTK4 с выбором сессий
│   ├── inerium-hw/          # Модуль автоопределения железа и телеметрии sysfs
│   ├── inerium-i18n/        # Каталог двуязычной локализации (RU / EN)
│   ├── inerium-polkit/      # Нативный Polkit-агент аутентификации на GTK4/Relm4
│   ├── inerium-setup/       # Графический мастер настройки экранов и авторизаций
│   ├── inerium-shell/       # Центр управления и интерактивные Relm4-попапы
│   ├── inerium-theme/       # Движок тем оформления, генератор палитр и компилятор токенов
│   └── inerium-tools/       # Демоны телеметрии Waybar, IPC-мосты и контроль кулеров
├── docs/                    # Иллюстрированные руководства, горячие клавиши и инструкции
├── first-login.d/           # Шаги первичной авторизации (GitHub CLI, Google Drive, No-VPN маршрутизация)
├── local/                   # Пользовательские скрипты (~/.local/bin/) и меню Dolphin KIO
├── scripts/install/         # Модульные стадии установки (00-helpers .. 70-summary)
├── system/                  # Системные udev-правила, greetd и юниты systemd
├── themes/                  # Поставляемые цветовые палитры (Kanagawa Dragon, Inerium Light, Tokyo Night и др.)
├── bootstrap.sh             # Однострочный TTY-бутстраппер
└── install.sh               # Универсальный оркестратор установки (--bin, --from-source)
```

---

## Способы установки и быстрый старт

### 1. Пакеты AUR (рекомендуется для Arch / CachyOS)

Установите предсобранный пакет (или `inerium-shell` для сборки из исходников) и инициализируйте пользовательские конфиги:

```bash
paru -S inerium-shell-bin
inerium init
```

Опциональные подпакеты:
- `inerium-greeter-bin`: экран входа Wayland для `greetd` (включается через `sudo inerium greeter enable`)
- `inerium-camera-bin`: виртуальная веб-камера (Android ADB/Wi-Fi → `/dev/video0`)
- `inerium-converter-bin`: быстрый конвертер медиа и документов для Dolphin KIO
- `inerium-novpn`: раздельная маршрутизация трафика в обход VPN
- `inerium-msi-cooling-bin`: демон охлаждения и кривых кулеров для ноутбуков MSI

> **3-зонная модель владения конфигами и управление:**
> - **Зона A (Система, `/usr/share/inerium-shell/` и `/usr/lib/systemd/user/`):** неизменяемые ресурсы, шаблоны и юниты, управляемые `pacman`.
> - **Зона B (Пользователь, `~/.config/`):** конфиги Hyprland, Waybar, Kitty, Rofi, Mako и темы раскладываются один раз через `inerium init` и не перезаписываются при обновлениях пакета.
> - **Зона C (Генерируемая):** файлы `theme-tokens.*` и локальные аппаратные оверлеи, автоматически компилируемые под текущую тему и железо.
> - **Команды CLI:** `inerium init` (первичная раскладка конфигов и включение юнитов), `inerium check [--fix]` (диагностика системы, поиск теневых бинарников и починка юнитов), `sudo inerium greeter enable` (настройка `greetd` + `inerium-greeter`).

### 2. Миграция со старой установки (`install.sh` → AUR)

1. Удалите старые бинарники и пользовательские юниты (сохраняет `~/.config/`):
   ```bash
   ./install.sh --uninstall
   ```
2. Установите пакеты из AUR:
   ```bash
   paru -S inerium-shell-bin   # + нужные опциональные подпакеты
   ```
3. Проверьте и восстановите службы/конфиги (и при необходимости включите гритер):
   ```bash
   inerium check --fix
   sudo inerium greeter enable   # если используется inerium-greeter-bin
   ```

### 3. Альтернатива: быстрый старт с чистого TTY (`bootstrap.sh`)

Для установки с чистого TTY или из клонированного репозитория без AUR-хелперов:

```bash
bash -c "$(curl -fsSL https://raw.githubusercontent.com/ineron01/inerium-shell/main/bootstrap.sh)"
```

- **Тихий режим:** добавьте `-- -y`.
- **Сборка из исходников:** добавьте `-- --from-source` (клонирует в `~/inerium-shell` и собирает через Cargo).
- **Локальный запуск:** `./install.sh --bin --with-greeter --with-gdrive` (путь можно переопределить через `INERIUM_SHELL_DIR=/путь`).

---

## Документация и руководства

- **[Руководство по горячим клавишам, жестам и Waybar](docs/keybindings.ru.md)** ([English version](docs/keybindings.md)) — Полное иллюстрированное руководство по управлению системой, тайлингу окон, шорткатам, жестам тачпада и скрытым возможностям панели Waybar.
- **[Руководство по дополнительным модулям](docs/addons.ru.md)** ([English version](docs/addons.md)) — Подробная документация по Inerium Camera, охлаждению MSI (`msi-ec` DKMS + регулятор кулеров) и noVPN.
- **[Настройка смартфона для Inerium Camera](docs/camera-setup.ru.md)** ([English version](docs/camera-setup.md)) — Пошаговая инструкция по настройке смартфона через ADB для работы в режиме веб-камеры.

---

## Дополнительные системные модули и параметры установщика

Inerium Shell включает опциональные расширения, которые можно выбрать в TUI установщика или включить через флаги командной строки:

### Флаги модулей (Add-ons)
- `--with-gdrive`: **Google Drive Integration** — Фоновая служба `rclone` для удобного доступа к Google Диску в файловом менеджере Dolphin.
- `--with-converter`: **Dolphin Converter** — Конвертер аудио, видео, документов и изображений из контекстного меню Dolphin с опциональным ИИ-вырезанием фона (`silueta.onnx`).
- `--with-camera`: **Inerium Camera** — Использование Android-смартфона как 1080p веб-камеры (`/dev/video0`) с графическим интерфейсом GTK4, горячим переключением камер и поддержкой портретного/альбомного форматов.
- `--with-msi-ec`: **Модуль ядра MSI** — Пропатченный драйвер ядра `msi-ec-dkms-git` для управления лимитом батареи и узлами платформы ноутбуков MSI.
- `--with-fan-regulator`: **Регулятор охлаждения MSI** — Системный демон автоматической регулировки кулеров CPU/GPU (`msi-fan-regulator`) по акустическим кривым (требует железо MSI).
- `--with-novpn`: **noVPN Split-Tunneling** — Прямой запуск выбранных приложений через физический сетевой шлюз в обход активного VPN.
- `--with-github`: **GitHub CLI Integration** — Установка GitHub CLI (`gh`) и регистрация шага первичной авторизации для `git push` и подписи коммитов.
- `--all-addons`: Установка всех доступных дополнительных модулей одновременно (`--with-gdrive`, `--with-converter`, `--with-camera`, `--with-novpn`, `--with-github`, а также `--with-msi-ec` на ноутбуках MSI).

### Флаги конфигурации и управления
- `--update`: Быстрое обновление существующей установки (сохраняет установленные модули и настройки без повтора вводных вопросов).
- `--sysupgrade`, `-Syu`: Выполнить полное обновление операционной системы (`pacman -Syu`) вместе с обновлением Inerium Shell (по умолчанию обновление быстрое и точечное, затрагивает только Inerium и недостающие зависимости).
- `--bin`: Установка готовых скомпилированных бинарников из GitHub Releases (по умолчанию).
- `--rolling`: Использование новейших rolling-сборок бинарников из GitHub Releases (с автоматическим фолбэком на `rolling` при обновлении динамических библиотек и смене ABI в Arch Linux).
- `--from-source`: Локальная компиляция Rust-воркспейса через Cargo.
- `--with-greeter`: Установка и настройка дисплейного менеджера `greetd` + экрана входа `inerium-greeter`.
- `--lang [en|ru]`: Выбор языка установщика и базовой локали системы.
- `--workspaces N`: Число виртуальных рабочих столов на монитор (1-9, по умолчанию: 3).
- `--fetch-model`: Загрузка ИИ-модели удаления фона `silueta.onnx` (~43 МБ).
- `--update-ui`: Обновление только компонентов оформления и оболочки (Waybar, Rofi, темы, анимации; пользовательские бинды и правила окон не затрагиваются).
- `--update-configs[=all|ui]`: Обновление конфигурационных файлов (значение `ui`: только темы и панели; значение `all`: все конфиги с сохранением измененных пользователем файлов в бэкапы `.bak.<timestamp>`).
- `--restore-assets`, `--restore-defaults`: Восстановление стандартных обоев и тем оформления (при обновлении; удаленные пользователем обои по умолчанию не восстанавливаются).
- `--check-abi`: Проверка корректности зависимостей динамических библиотек (`ldd`) для всех установленных бинарников.
- `--prune`: Очистка устаревших файлов относительно предыдущего манифеста установки (выполняется автоматически при обновлении).
- `--dry-run`: Вывод планируемых действий без модификации системы.
- `--non-interactive`, `-y`: Автоматическая установка без интерактивных диалогов TUI.
- `--uninstall`: **Чистое удаление** — Отключает зарегистрированные службы, удаляет все разложенные симлинки, бинарники и шаблоны по манифесту установки (`~/.local/state/inerium/install-manifest`), а также удаляет `~/.local/share/inerium/shell` (и legacy `~/.local/share/inerium-shell`, сохраняя пользовательские конфигурации в `~/.config/` для работоспособности сессии Hyprland и не затрагивая каталоги разработчика).

---

## Первичная настройка (`inerium-setup`)

При первом входе в сессию запускается графический мастер `inerium-setup` (GTK4):
- Калибровка мониторов, частоты обновления и масштабирования.
- Выбор обоев и стилей интерфейса.
- Авторизация в GitHub CLI и Google Drive во встроенных терминалах без лишних окон.

Повторный запуск доступен в любое время из лаунчера или командой `inerium-setup`.


---

## Темы оформления и кастомизация (Theme Engine)

Inerium Desktop включает декларативный движок и компилятор тем оформления (`inerium-theme`), работающий по принципу Single Source of Truth.

### Базовые темы из коробки
- **Inerium Light (`inerium-light`)**: Чистая современная нейтральная светлая тема с высокой контрастностью, белыми карточками (`#ffffff`), глубоким слейт-текстом (`#1e293b`) и стандартной дневной температурой дисплея 6500K.
- **Kanagawa Dragon (`kanagawa-dragon`)**: Тёмная палитра на основе японских чернил суми-э с тёплыми тонами и мягкими акцентами.

### Адаптивный Центр Управления
- **Кнопка оформления (`󰏘`) в шапке**: Нажатие ЛКМ открывает полнофункциональную вкладку **Темы и обои**. Нажатие ПКМ мгновенно переключает оформление между тёмным и светлым режимами (dark ↔ light).

### Создание пользовательской темы
Создайте TOML-файл темы в каталоге `~/.config/inerium/themes/<id>.toml`. Создать подробный шаблон с подсказками можно командой:
```bash
inerium-theme new <id>
```
Или вручную. Парсер поддерживает универсальные форматы (`#hex`, `rgb(...)`, `rgba(...)`, `rgb(r g b / a)`) и автоматически вычисляет промежуточные состояния, обводки и цвета ползунков, если они не указаны:

```toml
[theme]
id = "my-custom-theme"
name = "My Custom Theme"
author = "Ваше Имя"
upstream = "https://github.com/your-username/my-theme"
variant = "dark" # "dark" или "light" (управляет системным переключателем темы GTK)
license = "MIT"
description = "Краткое описание вашей палитры"

[typography]
font_ui = "Inter"                       # Шрифт интерфейса (GTK, попапы, Waybar, Rofi, Mako)
font_mono = "JetBrainsMono Nerd Font"   # Моноширинный шрифт (терминал Kitty, редакторы)
font_size = 11.0                        # Базовый размер шрифта (в пунктах)

[palette]
# Базовые фоновые слои (RGB или RGBA)
bg_canvas         = "rgba(24, 22, 22, 0.97)"
bg_surface        = "#221f1f"
# Дополнительные слои (вычисляются автоматически, если опущены)
bg_surface_alt    = "#1c1a1a"
bg_surface_hover  = "#2d2a2a"
bg_surface_active = "#363434"

# Рамки окон и разделители
border_subtle     = "rgba(197, 201, 197, 0.10)"
border_active     = "#87a987"           # Основная обводка активного окна
border_active_secondary = "#8ba4b0"     # Второй цвет 45° градиента рамок Hyprland

# Цвета текста
text_primary      = "#c5c9c5"
text_heading      = "#e6e2cc"
text_muted        = "#737c73"
text_subtle       = "#a6a69c"
text_inverted     = "#181616"

# Цвета шкал в Центре управления
slider_fill       = "#87a987"           # Шкалы громкости и яркости экрана ноутбука
slider_fill_secondary = "#c4b28a"       # Шкала яркости внешнего монитора DDC/CI

# Акцентные цвета
accent_primary    = "#87a987"
accent_green      = "#87a987"
accent_blue       = "#8ba4b0"
accent_amber      = "#c4b28a"
accent_red        = "#c4746e"
accent_aqua       = "#8ea4a2"
accent_purple     = "#8992a7"

shadow            = "rgba(0, 0, 0, 0.85)"
modal_backdrop    = "rgba(18, 16, 16, 0.48)"
slider_trough     = "rgba(197, 201, 197, 0.10)"
slider_thumb      = "#e6e2cc"

[display]
temperature = 6500 # Цветовая температура экрана в Кельвинах (6500 для нейтрального дня, 5500 для бумаги)
```

### Поставляемые темы (`themes/`)
Помимо основных тёмной и светлой тем (`kanagawa-dragon`, `inerium-light`), Inerium включает коллекцию популярных палитр сообщества в `~/.config/inerium/themes/`:
- **Kanagawa Lotus (`kanagawa-lotus`)**: Тёплая палитра состаренной японской бумаги (автор rebelot) с автоматическим переключением дисплея в мягкие 5500K.
- **Kanagawa Wave (`kanagawa-wave`)**: Классическая тёмная палитра морских глубин (автор rebelot).
- **Tokyo Night (`tokyo-night`)**: Неоновая тёмная киберпанк-палитра (автор folke).
- **Catppuccin Mocha (`catppuccin-mocha`)**: Тёмная пастельная палитра.
- **Catppuccin Latte (`catppuccin-latte`)**: Светлая пастельная палитра.
- **Nord (`nord`)**: Спокойная арктическая сине-холодная палитра.
- **Gruvbox Dark (`gruvbox-dark`)**: Тёплая ретро-палитра в земляных тонах.
- **Dracula (`dracula`)**: Контрастная палитра в фиолетовых тонах.

Шаблон для создания собственной темы доступен в `~/.config/inerium/themes/template.toml.example`.

### Команды CLI
- `inerium-theme new <id>` — Создать чистый шаблон темы с подробнейшими комментариями в `~/.config/inerium/themes/<id>.toml`.
- `inerium-theme watch [id]` — Режим Live Watch: отслеживает сохранение файла и мгновенно перекомпилирует и применяет тему на лету.
- `inerium-theme list [--json]` — Показать доступные темы из `~/.config/inerium/themes/` (`--json` — машинный вывод).
- `inerium-theme set <id>` — Применить тему по её идентификатору.
- `inerium-theme toggle` — Быстрое переключение между светлой и тёмной темой.
- `inerium-theme reload` — Перезагрузить и повторно применить активную тему из текущей конфигурации.
- `inerium-theme current` — Вывести идентификатор текущей активной темы.
- `inerium-theme status` — Вывести метаданные текущей активной темы в формате JSON.

### Пользовательские хуки (`~/.config/inerium/hooks.d/`)
Любой исполняемый файл или скрипт в `~/.config/inerium/hooks.d/` автоматически запускается при смене темы и получает вариант (`dark` или `light`) и идентификатор темы первым и вторым аргументами.

---

## Лицензия и атрибуция

Inerium Shell распространяется под лицензией [GNU General Public License v3.0 or later](LICENSE) (GPL-3.0-or-later).

- Крейт `crates/inerium-polkit` содержит код, основанный на `soteria` (распространяется под лицензией Apache-2.0, см. `crates/inerium-polkit/LICENSE` и `NOTICE`).

