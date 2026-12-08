mod bg_generator;
mod i18n;
mod model;
mod system;
mod theme;
mod ui;

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Application, CssProvider, gio, glib};

use crate::model::{SetupPaths, reset_all_markers};
use crate::system::should_open_autostart;

fn parse_tab_from_args<I, S>(args: I) -> Result<Option<String>, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter();
    let mut tab: Option<String> = None;
    while let Some(arg) = iter.next() {
        match arg.as_ref() {
            "--autostart" | "--reset" => {}
            "--tab" => {
                if let Some(val) = iter.next() {
                    tab = Some(ui::normalize_tab_name(val.as_ref()).to_string());
                } else {
                    return Err("--tab requires an argument".to_string());
                }
            }
            other => return Err(format!("Unknown option: {other}")),
        }
    }
    Ok(tab)
}

fn print_usage() {
    println!(
        "Usage: inerium-settings [OPTIONS]\n\
         \n\
         Options:\n\
           --autostart            Open setup only if wizard or first-login.d steps are pending\n\
           --reset                Reset first-login and wizard completion markers\n\
           --tab <name>           Open specific tab (displays | appearance | panel | input | power | modules | system)\n\
           -h, --help             Show this help"
    );
}

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut autostart = false;
    let mut reset = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--autostart" => autostart = true,
            "--reset" => reset = true,
            "--tab" => {
                i += 1;
                if args.get(i).is_none() {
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

    let mut autostart_only_integrations = false;
    if autostart {
        let (should_open, only_integrations) = should_open_autostart(&paths);
        if !should_open {
            return glib::ExitCode::SUCCESS;
        }
        autostart_only_integrations = only_integrations;
    }

    let app = Application::builder()
        .application_id("org.inerium.settings")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    let tab_cb: ui::TabSelectSlot = Rc::new(RefCell::new(None));
    app.connect_command_line(move |app, cmdline| {
        let raw_args: Vec<String> = cmdline
            .arguments()
            .into_iter()
            .skip(1)
            .map(|s| s.to_string_lossy().into_owned())
            .collect();

        let requested_tab = match parse_tab_from_args(&raw_args) {
            Ok(tab) => tab,
            Err(err) => {
                eprintln!("{err}");
                return glib::ExitCode::FAILURE;
            }
        };

        if let Some(window) = app.active_window() {
            if let Some(ref tab) = requested_tab
                && let Some(ref cb) = *tab_cb.borrow()
            {
                cb(tab);
            }
            window.present();
            return glib::ExitCode::SUCCESS;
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

        let initial_tab = requested_tab.or_else(|| {
            if autostart_only_integrations {
                Some("modules".to_string())
            } else {
                None
            }
        });

        let (win, select_tab) = ui::build_main_window(app, paths.clone(), autostart, initial_tab);
        *tab_cb.borrow_mut() = Some(select_tab);
        win.present();
        glib::ExitCode::SUCCESS
    });

    app.run()
}

#[cfg(test)]
mod tests {
    use crate::ui::normalize_tab_name;

    #[test]
    fn normalize_tab_name_maps_all_seven_tabs_and_aliases() {
        assert_eq!(normalize_tab_name("displays"), "displays");
        assert_eq!(normalize_tab_name("appearance"), "appearance");
        assert_eq!(normalize_tab_name("interface"), "appearance");
        assert_eq!(normalize_tab_name("panel"), "panel");
        assert_eq!(normalize_tab_name("bar"), "panel");
        assert_eq!(normalize_tab_name("input"), "input");
        assert_eq!(normalize_tab_name("keybinds"), "input");
        assert_eq!(normalize_tab_name("power"), "power");
        assert_eq!(normalize_tab_name("hardware"), "power");
        assert_eq!(normalize_tab_name("modules"), "modules");
        assert_eq!(normalize_tab_name("integrations"), "modules");
        assert_eq!(normalize_tab_name("system"), "system");
        assert_eq!(normalize_tab_name("unknown"), "displays");
    }
}
