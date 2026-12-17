//! inerium-ctl — Multicall binary and IPC controller for Inerium desktop tools.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::env;
use std::path::Path;
use std::process;

use inerium_tools::tools::run_tool;

const TOOLS: &[&str] = &[
    "inerium",
    "inerium-dnd",
    "inerium-hotspot",
    "inerium-updates",
    "inerium-clipboard",
    "inerium-popup",
    "inerium-theme",
    "inerium-wallpaper",
];

fn canonical_tool_name(cmd: &str) -> Option<&'static str> {
    if cmd == "set-wallpaper" {
        return Some("inerium-wallpaper");
    }
    for &tool in TOOLS {
        if cmd == tool {
            return Some(tool);
        }
        if let Some(short) = tool.strip_prefix("inerium-")
            && cmd == short
        {
            return Some(tool);
        }
    }
    None
}

fn set_process_name(name: &str) {
    let max_len = 15.min(name.len());
    let truncated = &name[..max_len];
    if let Ok(c_name) = std::ffi::CString::new(truncated) {
        unsafe {
            libc::prctl(libc::PR_SET_NAME, c_name.as_ptr() as libc::c_ulong, 0, 0, 0);
        }
    }
}

fn print_help() {
    println!("inerium-ctl — Multicall dispatcher and IPC manager for Inerium Shell");
    println!();
    println!("USAGE:");
    println!("    inerium-ctl <SUBCOMMAND> [ARGS...]");
    println!("    <tool-symlink> [ARGS...]");
    println!();
    println!("SUBCOMMANDS:");
    println!("    launcher [drun|window|clipboard|clipboard-images]  Open native inerium-shell launcher");
    println!("    bar <hide|show|toggle|reload|reload-theme> [output]  Control inerium-bar");
    println!("    toggle-rofi <drun|window>  Compatibility alias for 'launcher'");
    println!("    osd <subcommand> [args]    Show OSD / adjust volume or brightness");
    println!("    quick-share [files...]     Launch Quick Share client (Packet / RQuickShare)");
    println!("    screenshot-meta <path> [name] [dt]  Register screenshot metadata & rotate cache");
    println!("    --list-tools               Print all multicall tool names and exit");
    println!();
    println!("AVAILABLE TOOLS:");
    for tool in TOOLS {
        println!("    {}", tool);
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let raw_arg0 = args.first().cloned().unwrap_or_default();
    let bin_name = Path::new(&raw_arg0)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&raw_arg0);

    // 1. Direct symlink dispatch based on argv[0] basename
    if let Some(tool) = canonical_tool_name(bin_name) {
        set_process_name(tool);
        let mut tool_args = args.clone();
        if !tool_args.is_empty() {
            tool_args[0] = tool.to_string();
        } else {
            tool_args.push(tool.to_string());
        }
        if let Err(e) = run_tool(tool, &tool_args) {
            eprintln!("Error running {tool}: {e}");
            process::exit(1);
        }
        return;
    }

    // 2. Multicall invocation as inerium-ctl
    if args.len() < 2 {
        print_help();
        return;
    }

    let subcmd = &args[1];
    match subcmd.as_str() {
        "-h" | "--help" | "help" => {
            print_help();
        }
        "--list-tools" => {
            for tool in TOOLS {
                println!("{tool}");
            }
            if !TOOLS.contains(&"set-wallpaper") {
                println!("set-wallpaper");
            }
        }
        "launcher" => {
            if let Err(e) = inerium_tools::tools::launcher::run_launcher(&args[2..]) {
                eprintln!("{e}");
                process::exit(1);
            }
        }
        "bar" => {
            if let Err(e) = inerium_tools::tools::cli::run_bar_ctl(&args[2..]) {
                eprintln!("{e}");
                process::exit(1);
            }
        }
        "toggle-rofi" => {
            if let Err(e) = inerium_tools::tools::launcher::run_toggle_rofi(&args[2..]) {
                eprintln!("{e}");
                process::exit(1);
            }
        }
        "osd" => {
            if let Err(e) = inerium_tools::tools::osd::run_osd(&args[2..]) {
                eprintln!("{e}");
                process::exit(1);
            }
        }
        "quick-share" => {
            if let Err(e) = inerium_tools::desktop::quick_share::run_quick_share(&args[2..]) {
                eprintln!("{e}");
                process::exit(1);
            }
        }
        "screenshot-meta" => {
            if let Err(e) = inerium_tools::tools::clipboard::run_register_screenshot(&args[2..]) {
                eprintln!("{e}");
                process::exit(1);
            }
        }
        other => {
            if let Some(tool) = canonical_tool_name(other) {
                set_process_name(tool);
                let mut tool_args = vec![tool.to_string()];
                tool_args.extend_from_slice(&args[2..]);
                if let Err(e) = run_tool(tool, &tool_args) {
                    eprintln!("Error running {tool}: {e}");
                    process::exit(1);
                }
            } else {
                eprintln!("Unknown command or tool: {other}");
                eprintln!("Run 'inerium-ctl help' for available tools.");
                process::exit(1);
            }
        }
    }
}
