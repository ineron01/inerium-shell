# Inerium Shell

<p align="center">
  <a href="https://github.com/ineron01/inerium-shell/actions/workflows/ci.yml"><img src="https://github.com/ineron01/inerium-shell/actions/workflows/ci.yml/badge.svg" alt="CI Quality Gate"></a>
  <a href="https://github.com/ineron01/inerium-shell/releases/latest"><img src="https://img.shields.io/github/v/release/ineron01/inerium-shell?color=blue&label=Release" alt="Latest Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-GPL--3.0--or--later-green.svg" alt="Лицензия: GPL-3.0"></a>
  <a href="https://archlinux.org"><img src="https://img.shields.io/badge/Arch%20Linux%20%2F%20CachyOS-Поддерживается-1793d1?logo=archlinux" alt="Arch Linux / CachyOS"></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-2024%20Edition-dea584?logo=rust" alt="Rust 2024 Edition"></a>
</p>

[English](README.md) | [Русский](README.ru.md)

Универсальное окружение рабочего стола для CachyOS / Arch Linux, построенное вокруг **Hyprland (Lua API)**, **Inerium Bar**, **Rofi**, **Mako**, **Dolphin KIO** и нативного набора утилит на **Rust / GTK4** (Центр управления, попапы, встроенный OSD и Настройки) в фирменной цветовой палитре **Inerium Dragon**.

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
> На скриншотах демонстрации используется персональная тема оформления разработчика (**Ineron**). По умолчанию Inerium Desktop поставляется с палитрой **Inerium Dragon**, а также включает готовые палитры сообщества (`inerium-theme list`).

---

## Структура репозитория

```
inerium-shell/
├── assets/                  # Обои по умолчанию, снимки витрины и фоны экрана входа
├── config/                  # Конфигурации рабочего стола, разворачиваемые через inerium init (~/.config/*)
├── crates/                  # Единый воркспейс утилит на Rust
│   ├── dolphin-converter/   # Конвертер медиа и документов для Dolphin с AI-удалением фона
│   ├── inerium-bar/         # Нативная статусная панель на GTK4 Layer-Shell, воркспейсы, календарь и трей
│   ├── inerium-camera/      # Менеджер виртуальной веб-камеры (Android ADB/Wi-Fi в /dev/video0)
│   ├── inerium-greeter/     # Экран входа greetd на GTK4 с выбором сессий
│   ├── inerium-hw/          # Модуль автоопределения железа и телеметрии sysfs
│   ├── inerium-i18n/        # Каталог двуязычной локализации (RU / EN)
│   ├── inerium-polkit/      # Нативный Polkit-агент аутентификации на GTK4/Relm4
│   ├── inerium-settings/    # Единый центр настроек на GTK4, студия тем/обоев и первый вход
│   ├── inerium-shell/       # Центр управления, попапы и встроенный OSD на чистом gtk4-rs
│   ├── inerium-theme/       # Движок тем оформления, генератор палитр и компилятор токенов
│   └── inerium-tools/       # Нативные CLI/IPC-утилиты (`inerium-ctl`), провайдеры телеметрии и контроль кулеров
├── docs/                    # Иллюстрированные руководства, горячие клавиши и инструкции
├── first-login.d/           # Шаги первичной авторизации (GitHub CLI, Google Drive, No-VPN маршрутизация)
├── local/                   # Пользовательские скрипты (~/.local/bin/) и меню Dolphin KIO
├── system/                  # Системные udev-правила, greetd и юниты systemd
├── themes/                  # Поставляемые цветовые палитры (Kanagawa Dragon, Inerium Light, Tokyo Night и др.)
└── bootstrap.sh             # Однострочный TTY-бутстраппер
```

---

## Способы установки и быстрый старт

### 1. Однострочный Bootstrap (рекомендуется для Arch / CachyOS)

Настраивает pacman-репозиторий `[inerium]`, устанавливает `inerium-shell-bin` (и выбранные модули), а затем запускает `inerium init`:

```bash
bash -c "$(curl -fsSL https://raw.githubusercontent.com/ineron01/inerium-shell/main/bootstrap.sh)"
```

- **Неинтерактивный режим:** добавьте `-- -y` (устанавливает `inerium-shell-bin`, а на ноутбуках MSI также `inerium-msi-cooling-bin`).
- **Пробный запуск:** добавьте `-- --dry-run` для вывода планируемых действий без изменения системы.

### 2. Ручное подключение pacman-репозитория `[inerium]`

Добавьте секцию `[inerium]` в `/etc/pacman.conf`:

```ini
[inerium]
SigLevel = Optional TrustAll
Server = https://ineron01.github.io/inerium-shell/$arch
```

Затем установите базовый пакет и инициализируйте пользовательские конфиги:

```bash
sudo pacman -Syu inerium-shell-bin
inerium init
```

Опциональные сплит-пакеты:
- `inerium-greeter-bin`: экран входа Wayland для `greetd` (включается через `sudo inerium greeter enable`)
- `inerium-camera-bin`: виртуальная веб-камера (Android ADB/Wi-Fi → `/dev/video0`)
- `inerium-converter-bin`: быстрый конвертер медиа и документов для Dolphin KIO
- `inerium-novpn`: раздельная маршрутизация трафика в обход VPN
- `inerium-msi-cooling-bin`: демон охлаждения и кривых кулеров для ноутбуков MSI (требует `msi-ec-dkms-git` из AUR)

> **3-зонная модель владения конфигами и управление:**
> - **Зона A (Система, `/usr/share/inerium-shell/` и `/usr/lib/systemd/user/`):** неизменяемые ресурсы, шаблоны и юниты, управляемые `pacman`.
> - **Зона B (Пользователь, `~/.config/`):** конфиги Hyprland, Inerium Bar (`bar.toml`/`bar.css`), Центра управления (`control_center.toml`), Kitty, Rofi, Mako и темы раскладываются один раз через `inerium init` и не перезаписываются при обновлениях пакета.
> - **Зона C (Генерируемая):** файлы `theme-tokens.*` и локальные аппаратные оверлеи, автоматически компилируемые под текущую тему и железо.

### 3. Миграция со старой установки (`install.sh`)

1. Подключите `[inerium]` (через `bootstrap.sh` или вручную) и установите пакеты:
   ```bash
   sudo pacman -Syu inerium-shell-bin   # + нужные опциональные подпакеты
   ```
2. Очистите устаревшие локальные тени, проверьте и восстановите службы/конфиги (и при необходимости включите гритер):
   ```bash
   inerium check --fix
   sudo inerium greeter enable   # если используется inerium-greeter-bin
   ```

---

## Документация и руководства

- **[Руководство по горячим клавишам, жестам и Inerium Bar](docs/keybindings.ru.md)** ([English version](docs/keybindings.md)) — Полное иллюстрированное руководство по управлению системой, тайлингу окон, шорткатам, жестам тачпада и интерактивным возможностям панели Inerium Bar.
- **[Руководство по дополнительным модулям](docs/addons.ru.md)** ([English version](docs/addons.md)) — Подробная документация по Inerium Camera, охлаждению MSI (`msi-ec` DKMS + регулятор кулеров) и noVPN.
- **[Настройка смартфона для Inerium Camera](docs/camera-setup.ru.md)** ([English version](docs/camera-setup.md)) — Пошаговая инструкция по настройке смартфона через ADB для работы в режиме веб-камеры.

---

## Дополнительные системные модули и CLI `inerium`

### Опциональные пакеты `[inerium]`
- `inerium-greeter-bin`: **Inerium Greeter** — экран входа Wayland на GTK4 с выбором сессий для `greetd`.
- `inerium-camera-bin`: **Inerium Camera** — использование Android-смартфона (ADB/Wi-Fi) как 1080p веб-камеры (`/dev/video0`) с интерфейсом GTK4.
- `inerium-converter-bin`: **Dolphin Converter** — конвертер аудио, видео, документов и PDF из контекстного меню Dolphin с опциональным ИИ-удалением фона.
- `inerium-novpn`: **noVPN Split-Tunneling** — запуск выбранных приложений через физический сетевой шлюз в обход активного VPN.
- `inerium-msi-cooling-bin`: **MSI Cooling Regulator** — демон управления кулерами (`msi-fan-regulator`) по акустическим кривым для ноутбуков MSI (требует `msi-ec-dkms-git` из AUR).

### Шпаргалка по командам CLI `inerium`
- `inerium init`: первичная раскладка пользовательских конфигов в `~/.config/` и включение юнитов systemd.
- `inerium update`: обновление системы (`paru` / `yay` / `sudo pacman -Syu`) и прогон `inerium check`.
- `inerium check --fix`: диагностика системы, очистка устаревших теневых бинарников и починка пользовательских юнитов.
- `inerium abi`: проверка зависимостей динамических библиотек (`ldd`) для установленных бинарников Inerium.
- `inerium status`: режим установки, версия, Wayland-сессия, активная тема и установленные модули.
- `inerium greeter enable|status`: настройка `greetd` + `inerium-greeter` или проверка статуса гритера.
- `inerium distro [list|<name>|auto]`: просмотр или выбор иконки дистрибутива на панели Inerium Bar.
- `inerium theme`: управление темами оформления и перегенерация токенов (подробнее ниже о `inerium-theme`).

---

## Центр настроек и первый вход (`inerium-settings`)

`inerium-settings` — единое приложение настроек на GTK4 (также запускается автоматически при первом входе через `inerium-settings --autostart`), разделённое на 7 вкладок:
1. **Экраны (Displays):** разрешение, частота обновления, масштабирование, расположение мониторов и быстрый доступ к `monitors.lua`.
2. **Оформление (Appearance):** галерея тем, **Theme Studio** (редактор токенов), **IneriumColorPicker**, **Background Studio** (обои и процедурный генератор) и **Ночной свет** (`hyprsunset`).
3. **Панель (Panel):** настройка **Inerium Bar**, порядок модулей, кастомные кнопки (`bar.toml`/`bar.css`) и параметры **Центра управления** (`control_center.toml`).
4. **Ввод и клавиши (Input & Keybinds):** раскладка клавиатуры, параметры тачпада/мыши и интерактивный справочник горячих клавиш.
5. **Питание и железо (Power & Hardware):** профили питания, порог заряда батареи и управление термопрофилями/кулерами (на поддерживаемом оборудовании).
6. **Модули (Modules):** статус опциональных аддонов и встроенная VTE4-авторизация (GitHub CLI, Google Drive `rclone`, No-VPN маршрутизация).
7. **Система (System):** диагностика состояния, проверки `inerium` CLI и системные параметры.

Повторный запуск доступен в любое время из лаунчера или командой `inerium-settings`.


---

## Темы оформления и кастомизация (Theme Engine)

Inerium Desktop включает декларативный движок и компилятор тем оформления (`inerium-theme`), работающий по принципу Single Source of Truth.

### Базовые темы из коробки
- **Inerium Light (`inerium-light`)**: Чистая современная нейтральная светлая тема с высокой контрастностью, белыми карточками (`#ffffff`), глубоким слейт-текстом (`#1e293b`) и стандартной дневной температурой дисплея 6500K.
- **Kanagawa Dragon (`kanagawa-dragon`)**: Тёмная палитра на основе японских чернил суми-э с тёплыми тонами и мягкими акцентами.

### Адаптивный Центр Управления
- **Кнопка настроек (`󰒓`) в шапке**: Нажатие ЛКМ открывает **Настройки Inerium** (`inerium-settings`). Нажатие ПКМ мгновенно переключает оформление между тёмным и светлым режимами (dark ↔ light).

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
font_ui = "Inter"                       # Шрифт интерфейса (GTK, попапы, Inerium Bar, Rofi, Mako)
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

