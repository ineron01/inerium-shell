#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::{Cell, RefCell};
use std::env;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process;
use std::rc::Rc;

use gdk4::Key;
use gio::prelude::*;
use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, CssProvider, EventControllerKey, GestureClick,
    Orientation, PasswordEntry, PropagationPhase,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use inerium_i18n::{tr, Lang};
use inerium_theme::{ThemeMode, DRAGON_VARS, LOTUS_VARS};
use zeroize::Zeroizing;

const ASKPASS_CSS_RULES: &str = r#"
window {
    font-family: "Inter", "JetBrainsMono Nerd Font", sans-serif, monospace;
}

window.askpass-window,
window.askpass-window.background,
window.askpass-window decoration {
    background: transparent;
    background-color: transparent;
    border: none;
    box-shadow: none;
}

.askpass-backdrop {
    background-color: @cc_modal_backdrop;
}

.askpass-modal {
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    border-radius: 16px;
    padding: 22px 24px;
    box-shadow: 0 16px 48px @cc_shadow;
    color: @cc_fg;
}

.askpass-header {
    margin-bottom: 4px;
}

.askpass-icon {
    color: @cc_primary;
    font-size: 22px;
    margin-right: 4px;
}

.askpass-title {
    font-size: 15px;
    font-weight: 700;
    color: @cc_fg_bright;
}

.askpass-prompt-box {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 10px;
    padding: 10px 14px;
    margin-top: 8px;
    margin-bottom: 10px;
}

.askpass-prompt {
    font-size: 12px;
    color: @cc_fg;
    line-height: 1.35;
}

.askpass-input {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 10px;
    color: @cc_fg_bright;
    padding: 8px 12px;
    font-size: 13px;
    min-height: 38px;
}

.askpass-input:focus-within {
    border-color: @cc_primary;
    box-shadow: 0 0 0 1px @cc_primary;
}

.askpass-actions {
    margin-top: 12px;
}

.askpass-btn-cancel {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 10px;
    color: @cc_fg;
    font-size: 12px;
    font-weight: 600;
    padding: 8px 18px;
    min-height: 36px;
    min-width: 90px;
    transition: all 120ms ease;
}

.askpass-btn-cancel:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.askpass-btn-confirm {
    background-color: @cc_primary;
    border: 1px solid @cc_primary_border;
    border-radius: 10px;
    color: @cc_fg_on_accent;
    font-size: 12px;
    font-weight: 700;
    padding: 8px 20px;
    min-height: 36px;
    min-width: 110px;
    transition: all 120ms ease;
}

.askpass-btn-confirm:hover {
    opacity: 0.9;
}
"#;

enum CliAction {
    Help,
    Version,
    Prompt(Option<String>),
}

fn parse_cli_args<I>(args: I) -> CliAction
where
    I: IntoIterator<Item = String>,
{
    let mut prompt_parts: Vec<String> = Vec::new();
    let mut after_dash_dash = false;

    for arg in args.into_iter().skip(1) {
        if !after_dash_dash {
            match arg.as_str() {
                "-h" | "--help" => return CliAction::Help,
                "-V" | "--version" => return CliAction::Version,
                "--" => {
                    after_dash_dash = true;
                    continue;
                }
                _ => {}
            }
        }
        prompt_parts.push(arg);
    }

    if prompt_parts.is_empty() {
        CliAction::Prompt(None)
    } else {
        CliAction::Prompt(Some(prompt_parts.join(" ")))
    }
}

fn print_help() {
    println!(
        "Usage: inerium-askpass [OPTIONS] [PROMPT]\n\n\
         Native GTK4 Layer-Shell password prompt for sudo/ssh.\n\n\
         Options:\n  \
         -h, --help     Print help\n  \
         -V, --version  Print version"
    );
}

fn detect_wayland_display_in(runtime_dir: &Path) -> Option<String> {
    let entries = fs::read_dir(runtime_dir).ok()?;
    let mut candidates: Vec<(u32, String)> = Vec::new();

    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(suffix) = name.strip_prefix("wayland-") else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_socket() {
            continue;
        }
        let num = suffix.parse::<u32>().unwrap_or(u32::MAX);
        candidates.push((num, name));
    }

    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    candidates.into_iter().next().map(|(_, name)| name)
}

fn prepare_environment() {
    // Isolate shell styling from external GTK_THEME overrides.
    // Safety: called in main thread before GTK or background threads start.
    unsafe {
        env::remove_var("GTK_THEME");
    }

    let runtime_dir: PathBuf = match env::var_os("XDG_RUNTIME_DIR") {
        Some(val) if !val.is_empty() => PathBuf::from(val),
        _ => {
            let rt = inerium_tools::sys::runtime_dir();
            unsafe {
                env::set_var("XDG_RUNTIME_DIR", &rt);
            }
            rt
        }
    };

    let has_wayland = env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    if !has_wayland && let Some(sock) = detect_wayland_display_in(&runtime_dir) {
        unsafe {
            env::set_var("WAYLAND_DISPLAY", sock);
        }
    }
}

fn clean_prompt(raw: Option<&str>, lang: Lang) -> String {
    let default = match lang {
        Lang::Ru => "Требуется подтверждение пароля",
        Lang::En => "Authentication required",
    };

    let Some(s) = raw else {
        return default.to_string();
    };

    let trimmed = s.trim();
    let stripped = trimmed
        .strip_prefix("[sudo] ")
        .unwrap_or(trimmed)
        .trim_end_matches(':')
        .trim();

    if stripped.is_empty() {
        default.to_string()
    } else {
        stripped.to_string()
    }
}

fn build_askpass_css(
    vars_css: Option<&str>,
    appearance_css: Option<&str>,
    mode: ThemeMode,
) -> String {
    let vars = match vars_css {
        Some(s) if !s.trim().is_empty() => s,
        _ => match mode {
            ThemeMode::Dark => DRAGON_VARS,
            ThemeMode::Light => LOTUS_VARS,
        },
    };

    match appearance_css {
        Some(app_css) if !app_css.trim().is_empty() => {
            format!("{vars}\n{ASKPASS_CSS_RULES}\n{app_css}")
        }
        _ => format!("{vars}\n{ASKPASS_CSS_RULES}"),
    }
}

fn build_askpass_window(
    app: &Application,
    prompt_text: &str,
    secret_out: &Rc<RefCell<Option<Zeroizing<String>>>>,
) {
    let win = ApplicationWindow::builder()
        .application(app)
        .decorated(false)
        .build();
    win.add_css_class("askpass-window");

    win.init_layer_shell();
    win.set_namespace(Some("inerium-askpass"));
    win.set_layer(Layer::Overlay);
    win.set_keyboard_mode(KeyboardMode::Exclusive);
    win.set_exclusive_zone(-1);
    win.set_anchor(Edge::Top, true);
    win.set_anchor(Edge::Bottom, true);
    win.set_anchor(Edge::Left, true);
    win.set_anchor(Edge::Right, true);

    let backdrop = gtk4::Box::builder()
        .orientation(Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();
    backdrop.add_css_class("askpass-backdrop");

    let modal = gtk4::Box::builder()
        .orientation(Orientation::Vertical)
        .spacing(6)
        .width_request(440)
        .halign(Align::Center)
        .valign(Align::Center)
        .hexpand(true)
        .vexpand(true)
        .build();
    modal.add_css_class("askpass-modal");

    // Header
    let header = gtk4::Box::builder()
        .orientation(Orientation::Horizontal)
        .spacing(10)
        .build();
    header.add_css_class("askpass-header");

    let icon = gtk4::Label::builder().label("󰌾").build();
    icon.add_css_class("askpass-icon");
    header.append(&icon);

    let title = gtk4::Label::builder()
        .label(tr("Authentication", "Аутентификация"))
        .xalign(0.0)
        .build();
    title.add_css_class("askpass-title");
    header.append(&title);
    modal.append(&header);

    // Prompt text
    let prompt_box = gtk4::Box::builder()
        .orientation(Orientation::Vertical)
        .build();
    prompt_box.add_css_class("askpass-prompt-box");

    let prompt_label = gtk4::Label::builder()
        .label(prompt_text)
        .wrap(true)
        .xalign(0.0)
        .max_width_chars(52)
        .build();
    prompt_label.add_css_class("askpass-prompt");
    prompt_box.append(&prompt_label);
    modal.append(&prompt_box);

    // Password input
    let entry = PasswordEntry::builder()
        .show_peek_icon(true)
        .hexpand(true)
        .placeholder_text(tr("Enter password…", "Введите пароль…"))
        .build();
    entry.add_css_class("askpass-input");
    modal.append(&entry);

    // Action buttons
    let actions = gtk4::Box::builder()
        .orientation(Orientation::Horizontal)
        .spacing(10)
        .halign(Align::End)
        .build();
    actions.add_css_class("askpass-actions");

    let cancel_btn = gtk4::Button::builder()
        .label(tr("Cancel", "Отмена"))
        .build();
    cancel_btn.add_css_class("askpass-btn-cancel");

    let confirm_btn = gtk4::Button::builder()
        .label(tr("Authenticate", "Подтвердить"))
        .build();
    confirm_btn.add_css_class("askpass-btn-confirm");

    actions.append(&cancel_btn);
    actions.append(&confirm_btn);
    modal.append(&actions);

    backdrop.append(&modal);
    win.set_child(Some(&backdrop));

    let acted = Rc::new(Cell::new(false));

    let submit: Rc<dyn Fn()> = {
        let app = app.clone();
        let entry = entry.clone();
        let acted = Rc::clone(&acted);
        let secret_out = Rc::clone(secret_out);
        Rc::new(move || {
            if acted.replace(true) {
                return;
            }
            let secret = Zeroizing::new(entry.text().to_string());
            entry.set_text("");
            *secret_out.borrow_mut() = Some(secret);
            app.quit();
        })
    };

    let cancel: Rc<dyn Fn()> = {
        let app = app.clone();
        let entry = entry.clone();
        let acted = Rc::clone(&acted);
        Rc::new(move || {
            if acted.replace(true) {
                return;
            }
            entry.set_text("");
            app.quit();
        })
    };

    // Enter in PasswordEntry submits
    {
        let submit = Rc::clone(&submit);
        entry.connect_activate(move |_| {
            submit();
        });
    }

    // Button clicks
    {
        let submit = Rc::clone(&submit);
        confirm_btn.connect_clicked(move |_| {
            submit();
        });
    }
    {
        let cancel = Rc::clone(&cancel);
        cancel_btn.connect_clicked(move |_| {
            cancel();
        });
    }

    // Escape key cancels (Capture phase so PasswordEntry doesn't swallow it)
    let key_ctrl = EventControllerKey::new();
    key_ctrl.set_propagation_phase(PropagationPhase::Capture);
    {
        let cancel = Rc::clone(&cancel);
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == Key::Escape {
                cancel();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    win.add_controller(key_ctrl);

    // Click outside modal cancels
    let modal_weak = modal.downgrade();
    let click_gesture = GestureClick::new();
    {
        let cancel = Rc::clone(&cancel);
        click_gesture.connect_released(move |gesture, _, x, y| {
            if let Some(target) = gesture.widget()
                && let Some(m) = modal_weak.upgrade()
                && let Some(rect) = m.compute_bounds(&target)
            {
                let rx = f64::from(rect.x());
                let ry = f64::from(rect.y());
                let rw = f64::from(rect.width());
                let rh = f64::from(rect.height());
                if x >= rx && x <= rx + rw && y >= ry && y <= ry + rh {
                    return;
                }
            }
            cancel();
        });
    }
    backdrop.add_controller(click_gesture);

    // Autofocus password entry once mapped
    let entry_weak = entry.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(e) = entry_weak.upgrade() {
            e.grab_focus();
        }
    });

    win.present();
}

fn main() {
    let raw_prompt = match parse_cli_args(env::args()) {
        CliAction::Help => {
            print_help();
            process::exit(0);
        }
        CliAction::Version => {
            println!("inerium-askpass {}", env!("CARGO_PKG_VERSION"));
            process::exit(0);
        }
        CliAction::Prompt(p) => p,
    };

    prepare_environment();

    let prompt_text = clean_prompt(raw_prompt.as_deref(), Lang::get());
    let secret_out: Rc<RefCell<Option<Zeroizing<String>>>> = Rc::new(RefCell::new(None));

    let app = Application::builder()
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    app.connect_startup(|_| {
        let mode = inerium_theme::detect_theme();
        if let Some(settings) = gtk4::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(mode == ThemeMode::Dark);
        }

        let vars = inerium_theme::read_theme_vars_css();
        let appearance = inerium_theme::read_appearance_css();
        let css = build_askpass_css(vars.as_deref(), appearance.as_deref(), mode);

        let provider = CssProvider::new();
        provider.load_from_data(&css);
        if let Some(display) = gdk4::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 100,
            );
        }
    });

    {
        let secret_out = Rc::clone(&secret_out);
        let prompt_text = prompt_text.clone();
        app.connect_activate(move |app| {
            build_askpass_window(app, &prompt_text, &secret_out);
        });
    }

    let _exit_code = app.run_with_args::<&str>(&[]);

    let maybe_secret = secret_out.borrow_mut().take();
    if let Some(secret) = maybe_secret {
        let mut stdout = io::stdout().lock();
        let write_ok = stdout.write_all(secret.as_bytes()).is_ok()
            && stdout.write_all(b"\n").is_ok()
            && stdout.flush().is_ok();
        drop(secret);
        if write_ok {
            process::exit(0);
        }
    }

    process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = env::temp_dir().join(format!("{prefix}_{}_{}", process::id(), nanos));
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn clean_prompt_strips_sudo_and_colon() {
        assert_eq!(
            clean_prompt(Some("[sudo] password for alice:"), Lang::En),
            "password for alice"
        );
        assert_eq!(
            clean_prompt(Some("Enter passphrase for key:"), Lang::En),
            "Enter passphrase for key"
        );
    }

    #[test]
    fn clean_prompt_falls_back_to_localized_default() {
        assert_eq!(clean_prompt(None, Lang::En), "Authentication required");
        assert_eq!(
            clean_prompt(Some("   "), Lang::Ru),
            "Требуется подтверждение пароля"
        );
        assert_eq!(
            clean_prompt(Some("[sudo] : "), Lang::Ru),
            "Требуется подтверждение пароля"
        );
    }

    #[test]
    fn detect_wayland_display_in_picks_only_wayland_sockets() {
        let dir = TempDir::new("inerium_askpass_wl");

        // Regular file named wayland-0 must be ignored (not a socket).
        fs::write(dir.path.join("wayland-0"), b"").expect("write regular file");

        // Unrelated socket must be ignored.
        let _other = UnixListener::bind(dir.path.join("other.sock")).expect("bind other.sock");

        // Valid wayland-1 socket must be selected.
        let _wl1 = UnixListener::bind(dir.path.join("wayland-1")).expect("bind wayland-1");

        assert_eq!(
            detect_wayland_display_in(&dir.path),
            Some("wayland-1".to_string())
        );
    }

    #[test]
    fn zeroizing_and_css_assembly() {
        let secret = Zeroizing::new("s3cr3t".to_string());
        assert_eq!(secret.as_str(), "s3cr3t");
        drop(secret);

        let css = build_askpass_css(None, None, ThemeMode::Dark);
        assert!(css.contains("@cc_bg"));
        assert!(css.contains("@cc_primary"));
        assert!(css.contains(".askpass-modal"));
    }
}
