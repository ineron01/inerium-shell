mod i18n;
mod model;
mod system;
mod theme;
mod ui;
mod update;

use gtk4::prelude::*;
use gtk4::{Application, CssProvider, glib};

use crate::model::{SetupPaths, reset_all_markers};
use crate::system::should_open_autostart;

fn print_usage() {
    println!(
        "Usage: inerium-settings [OPTIONS]\n\
         \n\
         Options:\n\
           --autostart            Open setup only if wizard or first-login.d steps are pending\n\
           --reset                Reset first-login and wizard completion markers\n\
           --tab <name>           Open specific tab (displays | appearance | input | power | modules | system)\n\
           -h, --help             Show this help"
    );
}

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut autostart = false;
    let mut reset = false;
    let mut initial_tab: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--autostart" => autostart = true,
            "--reset" => reset = true,
            "--tab" => {
                i += 1;
                if let Some(val) = args.get(i) {
                    let normalized = match val.as_str() {
                        "appearance" | "interface" => "interface",
                        "modules" | "integrations" => "integrations",
                        other => other,
                    };
                    initial_tab = Some(normalized.to_string());
                } else {
                    eprintln!("--tab requires an argument");
                    return glib::ExitCode::FAILURE;
                }
            }
            "-h" | "--help" => {
                print_usage();
                return glib::ExitCode::SUCCESS;
            }
            other => {
                eprintln!("Unknown option: {other}");
                print_usage();
                return glib::ExitCode::FAILURE;
            }
        }
        i += 1;
    }

    let paths = SetupPaths::from_env();

    if reset {
        if let Err(e) = reset_all_markers(&paths) {
            eprintln!("Failed to reset setup markers: {e}");
            return glib::ExitCode::FAILURE;
        }
        println!("First-login setup markers have been reset.");
        if !autostart {
            return glib::ExitCode::SUCCESS;
        }
    }

    let mut start_tab = initial_tab;

    if autostart {
        let (should_open, only_integrations) = should_open_autostart(&paths);
        if !should_open {
            return glib::ExitCode::SUCCESS;
        }
        if only_integrations && start_tab.is_none() {
            start_tab = Some("integrations".to_string());
        }
    }

    let app = Application::builder()
        .application_id("org.inerium.settings")
        .build();

    let initial_tab = start_tab;
    app.connect_activate(move |app| {
        if let Some(window) = app.active_window() {
            window.present();
            return;
        }

        let provider = CssProvider::new();
        theme::init_theme(&provider);

        if let Some(display) = gdk4::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let win = ui::build_main_window(app, paths.clone(), autostart, initial_tab.clone());
        win.present();
    });

    app.run_with_args(&Vec::<String>::new())
}
