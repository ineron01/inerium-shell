use crate::device::DeviceManager;
use crate::scrcpy::StreamingManager;
use crate::types::{CameraSource, Orientation};
use inerium_i18n::tr;

#[derive(Debug, PartialEq, Eq)]
pub enum Commands {
    Gui,
    Start {
        source: String,
        orientation: String,
        torch: bool,
        audio: bool,
        ip: Option<String>,
    },
    Stop,
    Reset,
    Toggle,
    Status,
    Preview,
    WifiScan,
    InternalBridge {
        v4l2: Option<String>,
    },
}

pub fn parse_cli_args() -> Commands {
    let args: Vec<String> = std::env::args().collect();
    parse_cli_args_from(&args)
}

pub fn parse_cli_args_from(args: &[String]) -> Commands {
    if args.len() <= 1 {
        return Commands::Gui;
    }

    let mut source = "back".to_string();
    let mut orientation = "16:9".to_string();
    let mut torch = false;
    let mut audio = false;
    let mut ip = None;
    let mut is_start = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "gui" => return Commands::Gui,
            "stop" => return Commands::Stop,
            "reset" | "--reset" => return Commands::Reset,
            "toggle" => return Commands::Toggle,
            "status" => return Commands::Status,
            "preview" => return Commands::Preview,
            "wifi-scan" => return Commands::WifiScan,
            "_bridge" => {
                let mut v4l2 = None;
                let mut j = i + 1;
                while j < args.len() {
                    if args[j] == "--v4l2" && j + 1 < args.len() {
                        v4l2 = Some(args[j + 1].clone());
                        break;
                    }
                    j += 1;
                }
                return Commands::InternalBridge { v4l2 };
            }
            "start" => {
                is_start = true;
            }
            "-f" | "--front" => {
                is_start = true;
                source = "front".to_string();
            }
            "-b" | "--back" => {
                is_start = true;
                source = "back".to_string();
            }
            "-l" | "--builtin" | "--laptop" => {
                is_start = true;
                source = "builtin".to_string();
            }
            "-t" | "--torch" => {
                is_start = true;
                torch = true;
            }
            "-m" | "-a" | "--audio" | "--mic" => {
                is_start = true;
                audio = true;
            }
            "-s" | "--source" => {
                if i + 1 < args.len() {
                    i += 1;
                    source = args[i].clone();
                    is_start = true;
                }
            }
            "-o" | "--orientation" => {
                if i + 1 < args.len() {
                    i += 1;
                    orientation = args[i].clone();
                    is_start = true;
                }
            }
            "--ip" => {
                if i + 1 < args.len() {
                    i += 1;
                    ip = Some(args[i].clone());
                    is_start = true;
                }
            }
            "--help" | "-h" => {
                print_help();
                std::process::exit(0);
            }
            _ => {}
        }
        i += 1;
    }

    if is_start {
        Commands::Start {
            source,
            orientation,
            torch,
            audio,
            ip,
        }
    } else {
        Commands::Gui
    }
}

fn print_help() {
    println!("{}", tr(
r#"inerium-camera — Minimalist, zero-freeze camera streamer and manager

USAGE:
  inerium-camera [COMMAND | FLAGS]

COMMANDS:
  gui            Launch GTK4 graphical interface (default)
  start          Start video streaming pipeline
  stop           Stop stream and release devices
  reset          Emergency reset of all processes, ADB, and bridge
  toggle         Fast toggle (start / stop)
  status         Show stream and device status
  preview        Open floating PIP preview window
  wifi-scan      Scan phone via Wi-Fi (LAN / hotspot 10.42.0.x) and connect ADB

START FLAGS:
  -s, --source <builtin|back|front>   Camera source selection
  -b, --back                          Quick-select main rear camera
  -f, --front                         Quick-select front selfie camera
  -l, --builtin                       Quick-select built-in laptop camera
  -o, --orientation <16:9|9:16>       Aspect ratio (landscape / portrait)
  -t, --torch                         Turn on flash / torch (main camera)
  -m, --audio                         Stream microphone audio
  --ip <IP>                           Manual IP address for Wi-Fi connection
"#,
r#"inerium-camera — Minimalist, zero-freeze camera streamer and manager

ИСПОЛЬЗОВАНИЕ:
  inerium-camera [КОМАНДА | ФЛАГИ]

КОМАНДЫ:
  gui            Запустить графический интерфейс GTK4 (по умолчанию)
  start          Запустить трансляцию видеопотока
  stop           Остановить трансляцию и освободить устройства
  reset          Аварийный сброс всех процессов, ADB и перезапуск моста
  toggle         Быстрое переключение (старт / стоп)
  status         Показать статус сессии и устройств
  preview        Открыть плавающее PIP-окно превью
  wifi-scan      Поиск телефона по Wi-Fi (локальная сеть и точка доступа 10.42.0.x) и подключение ADB

ПАРАМЕТРЫ СТАРТА:
  -s, --source <builtin|back|front>   Выбор камеры (встроенная ноутбука, внешняя основная/фронтальная)
  -b, --back                          Быстрый выбор основной камеры
  -f, --front                         Быстрый выбор фронтальной камеры
  -l, --builtin                       Быстрый выбор встроенной камеры ноутбука
  -o, --orientation <16:9|9:16>       Соотношение сторон (альбомная / портретная)
  -t, --torch                         Включить подсветку / вспышку (основная камера)
  -m, --audio                         Передавать звук микрофона
  --ip <IP>                           Ручной IP-адрес для подключения по Wi-Fi
"#));
}

pub async fn handle_cli(cmd: Commands) {
    match cmd {
        Commands::Gui => {
            crate::gui::run_gui();
        }
        Commands::Start {
            source,
            orientation,
            torch,
            audio,
            ip,
        } => {
            let src = match source.to_lowercase().as_str() {
                "builtin" | "laptop" | "встроенная" => CameraSource::Builtin,
                "front" | "фронтальная" => CameraSource::ExternalFront,
                _ => CameraSource::ExternalBack,
            };

            let orient = match orientation.as_str() {
                "9:16" | "portrait" | "вертикальная" => Orientation::Portrait,
                _ => Orientation::Landscape,
            };

            println!("{} ({})...", tr("Starting camera stream", "Запуск трансляции камеры"), src.label());
            match StreamingManager::start_stream(src, orient, torch, audio, ip.as_deref()).await {
                Ok(info) => {
                    println!("{}", tr("Stream started successfully:", "Трансляция успешно запущена:"));
                    println!("  {}: {}", tr("Source", "Источник"), info.source.label());
                    println!("  {}: {}", tr("Orientation", "Ориентация"), info.orientation.label());
                    println!("  {}: {}", tr("Device", "Устройство"), info.conn_type.as_deref().unwrap_or(""));
                    if let Some(dev) = info.v4l2_device {
                        println!("  {}: {}", tr("V4L2 node", "V4L2 узел"), dev);
                    }
                }
                Err(e) => {
                    eprintln!("{}: {}", tr("Failed to start", "Ошибка запуска"), e);
                    std::process::exit(1);
                }
            }
        }
        Commands::Stop => {
            println!("{}", tr("Stopping stream...", "Остановка трансляции..."));
            if let Err(e) = StreamingManager::stop_stream().await {
                eprintln!("{}: {}", tr("Error", "Ошибка"), e);
                std::process::exit(1);
            }
            println!("{}", tr("Stream stopped, resources released.", "Трансляция остановлена, ресурсы освобождены."));
        }
        Commands::Reset => {
            println!("{}", tr("Emergency reset in progress...", "Выполняется аварийный сброс камеры и процессов..."));
            if let Err(e) = StreamingManager::force_reset().await {
                eprintln!("{}: {}", tr("Reset error", "Ошибка сброса"), e);
                std::process::exit(1);
            }
            println!("{}", tr("All processes terminated, ADB disconnected, bridge reset to clean state.", "Все процессы завершены, ADB отключен, видеомост сброшен в исходное состояние."));
        }
        Commands::Toggle => {
            let session = StreamingManager::get_current_session();
            if session.is_streaming {
                println!("{}", tr("Stopping active stream...", "Остановка активной трансляции..."));
                let _ = StreamingManager::stop_stream().await;
                println!("{}", tr("Camera turned off.", "Камера выключена."));
            } else {
                println!("{}", tr("Starting stream...", "Запуск трансляции..."));
                match StreamingManager::start_stream(
                    CameraSource::ExternalBack,
                    Orientation::Landscape,
                    false,
                    false,
                    None,
                )
                .await
                {
                    Ok(info) => println!("{} ({})", tr("Stream is active", "Трансляция активна"), info.source.label()),
                    Err(e) => {
                        eprintln!("{}: {}", tr("Error", "Ошибка"), e);
                        std::process::exit(1);
                    }
                }
            }
        }
        Commands::Status => {
            let session = StreamingManager::get_current_session();
            if session.is_streaming {
                println!("{}: {}", tr("Status", "Статус"), tr("ACTIVE", "АКТИВНА"));
                println!("{}: {}", tr("Source", "Источник"), session.source.label());
                println!("{}: {}", tr("Orientation", "Ориентация"), session.orientation.label());
                println!("{}: {}", tr("Connection", "Подключение"), session.conn_type.as_deref().unwrap_or("N/A"));
                println!("V4L2: {}", session.v4l2_device.as_deref().unwrap_or("N/A"));
                if let Some(pid) = session.pid {
                    println!("PID: {}", pid);
                }
            } else {
                println!("{}: {}", tr("Status", "Статус"), tr("INACTIVE", "НЕ АКТИВНА"));
                let builtin = DeviceManager::detect_builtin_webcam();
                println!("{}: {:?}", tr("Built-in camera", "Встроенная камера"), builtin);
            }
        }
        Commands::Preview => {
            let sock = crate::scrcpy::preview_shm_socket();
            if !sock.exists() {
                eprintln!(
                    "{}: {}",
                    tr("Error", "Ошибка"),
                    tr(
                        "Camera bridge is not running (preview socket not found). Start the stream or GUI first.",
                        "Видеомост не запущен (сокет превью не найден). Сначала запустите трансляцию или GUI."
                    )
                );
                std::process::exit(1);
            }
            println!("{}", tr("Opening preview window...", "Запуск окна превью..."));
            let _ = std::process::Command::new("gst-launch-1.0")
                .args([
                    "-q",
                    "shmsrc",
                    &format!("socket-path={}", sock.display()),
                    "is-live=true",
                    "do-timestamp=true",
                    "!",
                    "video/x-raw,format=I420,width=1920,height=1080,framerate=30/1",
                    "!",
                    "videoconvert",
                    "!",
                    "autovideosink",
                ])
                .spawn();
        }
        Commands::InternalBridge { v4l2 } => {
            if let Err(e) = crate::bridge::run_bridge(v4l2).await {
                eprintln!("{}", e);
                std::process::exit(1);
            }
        }
        Commands::WifiScan => {
            println!("{}", tr("Scanning phone via Wi-Fi (LAN and hotspot)...", "Поиск телефона по Wi-Fi (локальная сеть и точка доступа)..."));
            if let Some(target) = DeviceManager::discover_wifi_device().await {
                println!("{}: {}", tr("Connected device", "Подключено устройство"), target);
            } else {
                println!("{}", tr("No phone with ADB TCP/IP (port 5555) found on Wi-Fi networks.", "Телефон с ADB TCP/IP (порт 5555) в сетях Wi-Fi не найден."));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parse_cli_args_basic_commands() {
        assert_eq!(parse_cli_args_from(&args(&["inerium-camera"])), Commands::Gui);
        assert_eq!(parse_cli_args_from(&args(&["inerium-camera", "gui"])), Commands::Gui);
        assert_eq!(parse_cli_args_from(&args(&["inerium-camera", "stop"])), Commands::Stop);
        assert_eq!(parse_cli_args_from(&args(&["inerium-camera", "reset"])), Commands::Reset);
        assert_eq!(parse_cli_args_from(&args(&["inerium-camera", "--reset"])), Commands::Reset);
        assert_eq!(parse_cli_args_from(&args(&["inerium-camera", "toggle"])), Commands::Toggle);
        assert_eq!(parse_cli_args_from(&args(&["inerium-camera", "status"])), Commands::Status);
        assert_eq!(parse_cli_args_from(&args(&["inerium-camera", "preview"])), Commands::Preview);
        assert_eq!(parse_cli_args_from(&args(&["inerium-camera", "wifi-scan"])), Commands::WifiScan);
    }

    #[test]
    fn parse_cli_args_start_flags_and_bridge() {
        assert_eq!(
            parse_cli_args_from(&args(&[
                "inerium-camera",
                "-f",
                "-o",
                "9:16",
                "-m",
                "--ip",
                "192.168.1.50"
            ])),
            Commands::Start {
                source: "front".to_string(),
                orientation: "9:16".to_string(),
                torch: false,
                audio: true,
                ip: Some("192.168.1.50".to_string()),
            }
        );

        assert_eq!(
            parse_cli_args_from(&args(&["inerium-camera", "-b", "-t"])),
            Commands::Start {
                source: "back".to_string(),
                orientation: "16:9".to_string(),
                torch: true,
                audio: false,
                ip: None,
            }
        );

        assert_eq!(
            parse_cli_args_from(&args(&["inerium-camera", "-l"])),
            Commands::Start {
                source: "builtin".to_string(),
                orientation: "16:9".to_string(),
                torch: false,
                audio: false,
                ip: None,
            }
        );

        assert_eq!(
            parse_cli_args_from(&args(&["inerium-camera", "_bridge", "--v4l2", "/dev/video0"])),
            Commands::InternalBridge {
                v4l2: Some("/dev/video0".to_string()),
            }
        );

        assert_eq!(
            parse_cli_args_from(&args(&["inerium-camera", "--ip", "192.168.1.50"])),
            Commands::Start {
                source: "back".to_string(),
                orientation: "16:9".to_string(),
                torch: false,
                audio: false,
                ip: Some("192.168.1.50".to_string()),
            }
        );

        assert_eq!(
            parse_cli_args_from(&args(&["inerium-camera", "-m"])),
            Commands::Start {
                source: "back".to_string(),
                orientation: "16:9".to_string(),
                torch: false,
                audio: true,
                ip: None,
            }
        );

        assert_eq!(
            parse_cli_args_from(&args(&["inerium-camera", "-o", "9:16"])),
            Commands::Start {
                source: "back".to_string(),
                orientation: "9:16".to_string(),
                torch: false,
                audio: false,
                ip: None,
            }
        );
    }
}
