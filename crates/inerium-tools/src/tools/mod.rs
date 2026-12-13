//! Inerium Tools — Individual tool implementations unified under inerium-ctl

pub mod check;
pub mod cli;
pub mod clipboard;
pub mod dnd;
pub mod greeter;
pub mod hotspot;
pub mod init;
pub mod osd;
pub mod popup;
pub mod launcher;
pub mod theme;
pub mod updates;
pub mod wallpaper;

/// Run a tool by its name or alias.
pub fn run_tool(name: &str, args: &[String]) -> Result<(), String> {
    match name {
        "inerium" => cli::run(args),
        "inerium-dnd" | "dnd" => dnd::run(args),
        "inerium-hotspot" | "hotspot" => hotspot::run(args),
        "inerium-updates" | "updates" => updates::run(args),
        "inerium-clipboard" | "clipboard" => clipboard::run(args),
        "inerium-popup" | "popup" => popup::run(args),
        "inerium-theme" | "theme" => theme::run(args),
        "inerium-wallpaper" | "wallpaper" => wallpaper::run(args),
        _ => return Err(format!("Unknown tool: {}", name)),
    }
    Ok(())
}
