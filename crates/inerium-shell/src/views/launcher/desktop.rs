#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use inerium_i18n::Lang;

use super::search::{expand_query_variants, score_text_match};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Parsed Freedesktop `.desktop` application entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopApp {
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub generic_name: String,
    pub comment: String,
    pub exec: String,
    pub icon: String,
    pub keywords: Vec<String>,
    pub terminal: bool,
    pub working_dir: Option<PathBuf>,
    pub desktop_path: PathBuf,
    pub is_action: bool,
}

/// Returns XDG application directories in Freedesktop priority order (user first, then system).
pub fn xdg_application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();

    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| inerium_hw::sysfs::home_dir().join(".local/share"));
    let user_apps = data_home.join("applications");
    if seen.insert(user_apps.clone()) {
        dirs.push(user_apps);
    }

    let data_dirs_raw = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());

    for raw_dir in data_dirs_raw.split(':') {
        let trimmed = raw_dir.trim();
        if trimmed.is_empty() {
            continue;
        }
        let app_dir = PathBuf::from(trimmed).join("applications");
        if seen.insert(app_dir.clone()) {
            dirs.push(app_dir);
        }
    }

    dirs
}

fn collect_desktop_files(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return files;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name_os) = path.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();

        let Ok(sym_meta) = fs::symlink_metadata(&path) else {
            continue;
        };

        if sym_meta.file_type().is_dir() {
            // 1-level subdirectory per XDG spec without following symlinked directories.
            let Ok(sub_entries) = fs::read_dir(&path) else {
                continue;
            };
            for sub_entry in sub_entries.flatten() {
                let sub_path = sub_entry.path();
                if sub_path.extension().and_then(|e| e.to_str()) == Some("desktop")
                    && sub_path.is_file()
                {
                    let sub_name = sub_entry.file_name();
                    let id = format!("{}-{}", name, sub_name.to_string_lossy());
                    files.push((id, sub_path));
                }
            }
        } else if path.extension().and_then(|e| e.to_str()) == Some("desktop") && path.is_file() {
            files.push((name.into_owned(), path));
        }
    }

    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

#[derive(Default)]
struct RawDesktopAction {
    id: String,
    name_en: Option<String>,
    name_ru: Option<String>,
    name_ru_full: Option<String>,
    exec: Option<String>,
    icon: Option<String>,
}

enum DesktopSection {
    None,
    DesktopEntry,
    DesktopAction(usize),
}

fn pick_localized_name(
    lang: Lang,
    name_en: Option<String>,
    name_ru: Option<String>,
    name_ru_full: Option<String>,
) -> Option<(String, String)> {
    let name_en_val = name_en.filter(|s| !s.trim().is_empty());
    let localized = match lang {
        Lang::Ru => name_ru
            .filter(|s| !s.trim().is_empty())
            .or_else(|| name_ru_full.filter(|s| !s.trim().is_empty()))
            .or_else(|| name_en_val.clone()),
        Lang::En => name_en_val.clone(),
    }?;
    let en_final = name_en_val.unwrap_or_else(|| localized.clone());
    Some((localized, en_final))
}

fn parse_desktop_file(
    id: String,
    path: &Path,
    current_desktops: &[String],
    lang: Lang,
    include_actions: bool,
) -> Vec<DesktopApp> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };

    let mut section = DesktopSection::None;
    let mut entry_type: Option<String> = None;
    let mut name_en: Option<String> = None;
    let mut name_ru: Option<String> = None;
    let mut name_ru_full: Option<String> = None;
    let mut generic_en: Option<String> = None;
    let mut generic_ru: Option<String> = None;
    let mut generic_ru_full: Option<String> = None;
    let mut comment_en: Option<String> = None;
    let mut comment_ru: Option<String> = None;
    let mut comment_ru_full: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut icon = String::new();
    let mut keywords: Vec<String> = Vec::new();
    let mut terminal = false;
    let mut working_dir: Option<PathBuf> = None;
    let mut no_display = false;
    let mut hidden = false;
    let mut only_show_in: Option<Vec<String>> = None;
    let mut not_show_in: Option<Vec<String>> = None;
    let mut try_exec: Option<String> = None;
    let mut raw_actions: Vec<RawDesktopAction> = Vec::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if line == "[Desktop Entry]" {
                section = DesktopSection::DesktopEntry;
            } else if let Some(action_id) = line
                .strip_prefix("[Desktop Action ")
                .and_then(|s| s.strip_suffix(']'))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let idx = raw_actions.len();
                raw_actions.push(RawDesktopAction {
                    id: action_id.to_string(),
                    ..Default::default()
                });
                section = DesktopSection::DesktopAction(idx);
            } else {
                section = DesktopSection::None;
            }
            continue;
        }

        let Some((raw_key, raw_val)) = line.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        let val = raw_val.trim();

        match section {
            DesktopSection::None => continue,
            DesktopSection::DesktopAction(idx) => {
                if let Some(act) = raw_actions.get_mut(idx) {
                    match key {
                        "Name" => act.name_en = Some(val.to_string()),
                        "Name[ru]" => act.name_ru = Some(val.to_string()),
                        "Name[ru_RU]" => act.name_ru_full = Some(val.to_string()),
                        "Exec" => act.exec = Some(val.to_string()),
                        "Icon" if !val.is_empty() => act.icon = Some(val.to_string()),
                        _ => {}
                    }
                }
                continue;
            }
            DesktopSection::DesktopEntry => {}
        }

        match key {
            "Type" => entry_type = Some(val.to_string()),
            "Name" => name_en = Some(val.to_string()),
            "Name[ru]" => name_ru = Some(val.to_string()),
            "Name[ru_RU]" => name_ru_full = Some(val.to_string()),
            "GenericName" => generic_en = Some(val.to_string()),
            "GenericName[ru]" => generic_ru = Some(val.to_string()),
            "GenericName[ru_RU]" => generic_ru_full = Some(val.to_string()),
            "Comment" => comment_en = Some(val.to_string()),
            "Comment[ru]" => comment_ru = Some(val.to_string()),
            "Comment[ru_RU]" => comment_ru_full = Some(val.to_string()),
            "Exec" => exec = Some(val.to_string()),
            "Icon" => icon = val.to_string(),
            "Keywords" | "Keywords[ru]" | "Keywords[ru_RU]" => {
                for kw in val.split(';') {
                    let trimmed = kw.trim();
                    if !trimmed.is_empty() {
                        keywords.push(trimmed.to_string());
                    }
                }
            }
            "Terminal" => terminal = val.eq_ignore_ascii_case("true"),
            "Path" => {
                if !val.is_empty() {
                    working_dir = Some(PathBuf::from(val));
                }
            }
            "NoDisplay" => no_display = val.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
            "OnlyShowIn" => {
                let list: Vec<String> = val
                    .split(';')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                only_show_in = Some(list);
            }
            "NotShowIn" => {
                let list: Vec<String> = val
                    .split(';')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                not_show_in = Some(list);
            }
            "TryExec" if !val.is_empty() => {
                try_exec = Some(val.to_string());
            }
            _ => {}
        }
    }

    if entry_type.as_deref() != Some("Application") {
        return Vec::new();
    }
    if no_display || hidden {
        return Vec::new();
    }

    let desktops_lower: Vec<String> = current_desktops
        .iter()
        .map(|d| d.trim().to_ascii_lowercase())
        .filter(|d| !d.is_empty())
        .collect();

    if let Some(only) = only_show_in
        && !only.is_empty()
        && !only.iter().any(|d| desktops_lower.contains(d))
    {
        return Vec::new();
    }
    if let Some(not_in) = not_show_in
        && not_in.iter().any(|d| desktops_lower.contains(d))
    {
        return Vec::new();
    }

    if let Some(ref try_bin) = try_exec
        && !inerium_tools::desktop::command_in_path(try_bin)
    {
        return Vec::new();
    }

    let Some(exec_val) = exec.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    let Some((localized_name, name_en_final)) =
        pick_localized_name(lang, name_en, name_ru, name_ru_full)
    else {
        return Vec::new();
    };

    let generic_name = match lang {
        Lang::Ru => generic_ru
            .or(generic_ru_full)
            .or(generic_en)
            .unwrap_or_default(),
        Lang::En => generic_en.unwrap_or_default(),
    };
    let comment = match lang {
        Lang::Ru => comment_ru
            .or(comment_ru_full)
            .or(comment_en)
            .unwrap_or_default(),
        Lang::En => comment_en.unwrap_or_default(),
    };

    let mut result = Vec::with_capacity(1 + if include_actions { raw_actions.len() } else { 0 });
    result.push(DesktopApp {
        id: id.clone(),
        name: localized_name.clone(),
        name_en: name_en_final.clone(),
        generic_name,
        comment,
        exec: exec_val,
        icon: icon.clone(),
        keywords: keywords.clone(),
        terminal,
        working_dir: working_dir.clone(),
        desktop_path: path.to_path_buf(),
        is_action: false,
    });

    if include_actions {
        for act in raw_actions {
            let Some(act_exec) = act.exec.filter(|s| !s.trim().is_empty()) else {
                continue;
            };
            let Some((act_name, act_name_en)) =
                pick_localized_name(lang, act.name_en, act.name_ru, act.name_ru_full)
            else {
                continue;
            };
            result.push(DesktopApp {
                id: format!("{id}#{}", act.id),
                name: format!("{localized_name} — {act_name}"),
                name_en: format!("{name_en_final} — {act_name_en}"),
                generic_name: localized_name.clone(),
                comment: String::new(),
                exec: act_exec,
                icon: act.icon.unwrap_or_else(|| icon.clone()),
                keywords: keywords.clone(),
                terminal: false,
                working_dir: working_dir.clone(),
                desktop_path: path.to_path_buf(),
                is_action: true,
            });
        }
    }

    result
}

/// Scans `.desktop` applications across `dirs` in priority order, optionally expanding `[Desktop Action ...]`.
pub fn scan_desktop_apps_with_options(
    dirs: &[PathBuf],
    current_desktops: &[String],
    lang: Lang,
    include_actions: bool,
) -> Vec<DesktopApp> {
    let mut apps = Vec::new();
    let mut seen_ids = HashSet::new();

    for dir in dirs {
        for (id, path) in collect_desktop_files(dir) {
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            apps.extend(parse_desktop_file(
                id,
                &path,
                current_desktops,
                lang,
                include_actions,
            ));
        }
    }

    apps
}

/// Scans `.desktop` applications across `dirs` in priority order.
/// Higher-priority directories shadow lower-priority entries with the same `id`
/// (including hiding them via `Hidden=true` or `NoDisplay=true`).
pub fn scan_desktop_apps_in(
    dirs: &[PathBuf],
    current_desktops: &[String],
    lang: Lang,
) -> Vec<DesktopApp> {
    scan_desktop_apps_with_options(dirs, current_desktops, lang, true)
}

/// Scans `.desktop` applications using system XDG directories, `$XDG_CURRENT_DESKTOP`, and [`Lang::get`].
pub fn scan_desktop_apps() -> Vec<DesktopApp> {
    let dirs = xdg_application_dirs();
    let current_desktops: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    scan_desktop_apps_in(&dirs, &current_desktops, Lang::get())
}

pub(super) fn tokenize_exec_line(exec_line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in exec_line.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            in_token = true;
            continue;
        }

        match quote {
            Some('"') => {
                if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    quote = None;
                } else {
                    current.push(ch);
                }
                in_token = true;
            }
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
                in_token = true;
            }
            Some(_) => {
                quote = None;
            }
            None => {
                if ch == '\\' {
                    escaped = true;
                    in_token = true;
                } else if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    in_token = true;
                } else if ch.is_whitespace() {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                } else {
                    current.push(ch);
                    in_token = true;
                }
            }
        }
    }

    if in_token {
        tokens.push(current);
    }

    tokens
}

fn process_field_codes(token: &str, app_name: &str, desktop_path: &Path) -> Option<String> {
    let mut out = String::with_capacity(token.len());
    let mut chars = token.chars().peekable();
    let mut had_discarded = false;

    while let Some(ch) = chars.next() {
        if ch == '%'
            && let Some(&next) = chars.peek()
        {
            match next {
                '%' => {
                    chars.next();
                    out.push('%');
                    continue;
                }
                'c' => {
                    chars.next();
                    out.push_str(app_name);
                    continue;
                }
                'k' => {
                    chars.next();
                    out.push_str(&desktop_path.to_string_lossy());
                    continue;
                }
                'f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm' => {
                    chars.next();
                    had_discarded = true;
                    continue;
                }
                _ => {}
            }
        }
        out.push(ch);
    }

    if out.is_empty() && had_discarded {
        None
    } else {
        Some(out)
    }
}

/// Parses a Freedesktop `Exec=` line into an argument vector, handling quotes,
/// escaping, and Freedesktop field codes (`%f`, `%F`, `%u`, `%U`, `%c`, `%i`, `%k`, `%%`, etc.).
pub fn parse_desktop_exec(
    exec_line: &str,
    app_name: &str,
    icon: &str,
    desktop_path: &Path,
) -> Vec<String> {
    let raw_tokens = tokenize_exec_line(exec_line);
    let mut args = Vec::with_capacity(raw_tokens.len());

    for token in raw_tokens {
        if token == "%i" {
            if !icon.trim().is_empty() {
                args.push("--icon".to_string());
                args.push(icon.to_string());
            }
            continue;
        }

        if let Some(expanded) = process_field_codes(&token, app_name, desktop_path) {
            args.push(expanded);
        }
    }

    args
}

/// Extracts the underlying executable basename from an `Exec=` line,
/// skipping `env`, `KEY=VAL` assignments, and `novpn` wrapper flags.
pub fn extract_exec_bin(exec_line: &str) -> String {
    for token in tokenize_exec_line(exec_line) {
        if token == "env"
            || (token.contains('=') && !token.starts_with('='))
            || matches!(
                token.as_str(),
                "novpn" | "-b" | "--bg" | "--background" | "-d" | "--detach"
            )
        {
            continue;
        }
        return Path::new(&token)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
    }
    String::new()
}

fn is_novpn_binary(arg0: &str) -> bool {
    Path::new(arg0)
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|name| name == "novpn")
}

/// Builds the final command argv to launch `app`, optionally wrapping in a terminal,
/// `novpn -b`, or `uwsm app --`.
pub fn build_launch_command(
    app: &DesktopApp,
    use_novpn: bool,
    terminal_bin: Option<&str>,
) -> Option<Vec<String>> {
    let mut argv = parse_desktop_exec(&app.exec, &app.name, &app.icon, &app.desktop_path);
    if argv.is_empty() {
        return None;
    }

    if app.terminal {
        let term = terminal_bin
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(inerium_tools::desktop::resolve_terminal)?;
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        let term_args = inerium_tools::desktop::build_terminal_args(&term, Some(&app.name), &refs);
        let mut wrapped = Vec::with_capacity(1 + term_args.len());
        wrapped.push(term);
        wrapped.extend(term_args);
        argv = wrapped;
    }

    if use_novpn {
        if argv.first().is_some_and(|first| is_novpn_binary(first)) {
            return Some(argv);
        }
        let mut wrapped = Vec::with_capacity(2 + argv.len());
        wrapped.push("novpn".to_string());
        wrapped.push("-b".to_string());
        wrapped.extend(argv);
        Some(wrapped)
    } else {
        let mut wrapped = Vec::with_capacity(3 + argv.len());
        wrapped.push("uwsm".to_string());
        wrapped.push("app".to_string());
        wrapped.push("--".to_string());
        wrapped.extend(argv);
        Some(wrapped)
    }
}

fn spawn_argv(argv: &[String], working_dir: Option<&Path>) -> std::io::Result<()> {
    let Some((program, rest)) = argv.split_first() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Empty command",
        ));
    };

    let mut cmd = Command::new(program);
    cmd.args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(dir) = working_dir
        && dir.is_dir()
    {
        cmd.current_dir(dir);
    }

    crate::hw::spawn_reaped(cmd)
}

/// Launches `app` asynchronously with process reaping, falling back to direct spawn
/// if `uwsm` fails to execute.
pub fn launch_desktop_app(app: &DesktopApp, use_novpn: bool) -> Result<(), String> {
    let argv = build_launch_command(app, use_novpn, None)
        .ok_or_else(|| format!("Failed to build launch command for {}", app.id))?;

    let working_dir = app.working_dir.as_deref();
    match spawn_argv(&argv, working_dir) {
        Ok(()) => Ok(()),
        Err(err) => {
            if !use_novpn
                && argv.first().is_some_and(|s| s == "uwsm")
                && let Some(direct_argv) = argv.get(3..)
                && !direct_argv.is_empty()
            {
                return spawn_argv(direct_argv, working_dir)
                    .map_err(|e| format!("Failed to launch {}: {e}", app.id));
            }
            Err(format!("Failed to launch {}: {err}", app.id))
        }
    }
}

/// Returns the path to the launcher frecency history JSON file.
pub fn history_file_path() -> PathBuf {
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| inerium_hw::sysfs::home_dir().join(".local/state"));
    state_home.join("inerium/launcher_history.json")
}

/// Loads frecency launch counts from `path`, returning an empty map on missing or invalid files.
pub fn load_history_from(path: &Path) -> HashMap<String, u32> {
    if path.is_symlink() || !path.is_file() {
        return HashMap::new();
    }
    let Ok(content) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    serde_json::from_str(&content).unwrap_or_default()
}

/// Atomically increments the launch count for `desktop_id` in `path`.
/// Refuses to overwrite if `path` is a symlink.
pub fn record_launch_to(path: &Path, desktop_id: &str) -> Result<(), String> {
    if path.is_symlink() {
        return Err(format!(
            "Refusing to overwrite symlink history file: {}",
            path.display()
        ));
    }

    let Some(parent) = path.parent() else {
        return Err(format!("Invalid history file path: {}", path.display()));
    };
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create history dir {}: {e}", parent.display()))?;

    let mut history = load_history_from(path);
    let entry = history.entry(desktop_id.to_string()).or_insert(0);
    *entry = entry.saturating_add(1);

    let json = serde_json::to_string_pretty(&history)
        .map_err(|e| format!("Failed to serialize history: {e}"))?;

    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".launcher_history.{}.{seq}.tmp", std::process::id());
    let tmp_path = parent.join(tmp_name);

    let write_res = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .and_then(|mut f| {
            f.write_all(json.as_bytes())?;
            f.sync_all()
        });

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to write temp history file: {err}"));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to replace history file: {err}"));
    }

    Ok(())
}

/// Filters and sorts `apps` by match score, frecency history count, and alphabetical name.
pub fn filter_and_sort_apps<'a>(
    apps: &'a [DesktopApp],
    query: &str,
    history: &HashMap<String, u32>,
) -> Vec<&'a DesktopApp> {
    let variants = expand_query_variants(query);
    let mut scored: Vec<(u32, u32, &'a DesktopApp)> = Vec::new();

    for app in apps {
        let exec_bin = extract_exec_bin(&app.exec);

        let mut secondary: Vec<&str> = Vec::with_capacity(4 + app.keywords.len());
        secondary.push(&app.name_en);
        secondary.push(&app.generic_name);
        secondary.push(&exec_bin);
        secondary.push(&app.id);
        for kw in &app.keywords {
            secondary.push(kw.as_str());
        }

        if let Some(score) = score_text_match(&variants, &app.name, &secondary) {
            let freq = history.get(&app.id).copied().unwrap_or(0);
            scored.push((score, freq, app));
        }
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.is_action.cmp(&b.2.is_action))
            .then_with(|| a.2.name.to_lowercase().cmp(&b.2.name.to_lowercase()))
            .then_with(|| a.2.id.cmp(&b.2.id))
    });

    scored.into_iter().map(|(_, _, app)| app).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn make_temp_dir(label: &str) -> PathBuf {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "inerium-launcher-test-{label}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn test_scan_desktop_apps_priority_hidden_filters_and_actions() {
        let root = make_temp_dir("scan");
        let user_dir = root.join("user_apps");
        let sys_dir = root.join("sys_apps");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&sys_dir).unwrap();

        // System app shadowed by user Hidden=true
        fs::write(
            sys_dir.join("hidden-app.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hidden App\nExec=true\n",
        )
        .unwrap();
        fs::write(
            user_dir.join("hidden-app.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hidden App\nExec=true\nHidden=true\n",
        )
        .unwrap();

        // User overrides system with localized Name[ru] and has [Desktop Action]
        fs::write(
            sys_dir.join("calc.desktop"),
            "[Desktop Entry]\nType=Application\nName=System Calc\nExec=false\n",
        )
        .unwrap();
        fs::write(
            user_dir.join("calc.desktop"),
            "[Desktop Entry]\nType=Application\nName=Calculator\nName[ru]=Калькулятор\nExec=true %u\n\n[Desktop Action New]\nName=Action Name Should Not Overwrite\nExec=should-not-overwrite\n",
        )
        .unwrap();

        // OnlyShowIn / NotShowIn checks
        fs::write(
            sys_dir.join("hypr-only.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hypr Only\nExec=true\nOnlyShowIn=Hyprland;\n",
        )
        .unwrap();
        fs::write(
            sys_dir.join("not-hypr.desktop"),
            "[Desktop Entry]\nType=Application\nName=Not Hypr\nExec=true\nNotShowIn=Hyprland;GNOME;\n",
        )
        .unwrap();

        let desktops = vec!["Hyprland".to_string()];
        let apps_no_actions = scan_desktop_apps_with_options(
            &[user_dir.clone(), sys_dir.clone()],
            &desktops,
            Lang::Ru,
            false,
        );
        assert_eq!(apps_no_actions.len(), 2);

        let apps = scan_desktop_apps_in(&[user_dir, sys_dir], &desktops, Lang::Ru);

        assert_eq!(apps.len(), 3);
        let calc = apps.iter().find(|a| a.id == "calc.desktop").unwrap();
        assert!(!calc.is_action);
        assert_eq!(calc.name, "Калькулятор");
        assert_eq!(calc.name_en, "Calculator");
        assert_eq!(calc.exec, "true %u");

        let calc_action = apps.iter().find(|a| a.id == "calc.desktop#New").unwrap();
        assert!(calc_action.is_action);
        assert_eq!(
            calc_action.name,
            "Калькулятор — Action Name Should Not Overwrite"
        );
        assert_eq!(calc_action.exec, "should-not-overwrite");

        assert!(apps.iter().any(|a| a.id == "hypr-only.desktop"));
        assert!(!apps.iter().any(|a| a.id == "hidden-app.desktop"));
        assert!(!apps.iter().any(|a| a.id == "not-hypr.desktop"));

        // Localized [Desktop Action ...] with Name[ru]
        let action_dir = root.join("actions_apps");
        fs::create_dir_all(&action_dir).unwrap();
        fs::write(
            action_dir.join("browser.desktop"),
            concat!(
                "[Desktop Entry]\n",
                "Type=Application\n",
                "Name=Browser\n",
                "Name[ru]=Браузер\n",
                "Exec=browser %u\n",
                "Icon=web-browser\n",
                "Actions=new-window;private-window;\n\n",
                "[Desktop Action new-window]\n",
                "Name=New Window\n",
                "Name[ru]=Новое окно\n",
                "Exec=browser --new-window\n\n",
                "[Desktop Action private-window]\n",
                "Name=Private Window\n",
                "Name[ru]=Приватное окно\n",
                "Exec=browser --private-window\n",
            ),
        )
        .unwrap();
        let ru_apps = scan_desktop_apps_in(&[action_dir], &desktops, Lang::Ru);
        assert_eq!(ru_apps.len(), 3);
        let priv_act = ru_apps
            .iter()
            .find(|a| a.id == "browser.desktop#private-window")
            .unwrap();
        assert!(priv_act.is_action);
        assert_eq!(priv_act.name, "Браузер — Приватное окно");
        assert_eq!(priv_act.name_en, "Browser — Private Window");
        assert_eq!(priv_act.exec, "browser --private-window");
        assert_eq!(priv_act.icon, "web-browser");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_parse_desktop_exec_and_build_launch_command() {
        let desktop_path = Path::new("/usr/share/applications/demo.desktop");
        let parsed = parse_desktop_exec(
            r#""/usr/bin/my app" --title="%c" %i --percent=%% --fmt=%%u %U --flag='hello world'"#,
            "Demo App",
            "demo-icon",
            desktop_path,
        );
        assert_eq!(
            parsed,
            vec![
                "/usr/bin/my app",
                "--title=Demo App",
                "--icon",
                "demo-icon",
                "--percent=%",
                "--fmt=%u",
                "--flag=hello world",
            ]
        );

        assert_eq!(
            extract_exec_bin(r#"env VAR=1 /usr/bin/foo --flag"#),
            "foo"
        );
        assert_eq!(
            extract_exec_bin(r#"novpn -b firefox %u"#),
            "firefox"
        );
        assert_eq!(
            extract_exec_bin(r#""/opt/my app/bin/launcher" --arg"#),
            "launcher"
        );

        // Unclosed quote should not panic.
        let unclosed = parse_desktop_exec(r#"myapp "unclosed arg"#, "App", "", desktop_path);
        assert_eq!(unclosed, vec!["myapp", "unclosed arg"]);

        let normal_app = DesktopApp {
            id: "demo.desktop".to_string(),
            name: "Demo".to_string(),
            name_en: "Demo".to_string(),
            generic_name: String::new(),
            comment: String::new(),
            exec: "demo %u".to_string(),
            icon: String::new(),
            keywords: Vec::new(),
            terminal: false,
            working_dir: None,
            desktop_path: desktop_path.to_path_buf(),
            is_action: false,
        };
        assert_eq!(
            build_launch_command(&normal_app, false, None),
            Some(vec![
                "uwsm".to_string(),
                "app".to_string(),
                "--".to_string(),
                "demo".to_string(),
            ])
        );
        assert_eq!(
            build_launch_command(&normal_app, true, None),
            Some(vec![
                "novpn".to_string(),
                "-b".to_string(),
                "demo".to_string(),
            ])
        );

        let term_app = DesktopApp {
            terminal: true,
            exec: "btop".to_string(),
            ..normal_app.clone()
        };
        assert_eq!(
            build_launch_command(&term_app, false, Some("kitty")),
            Some(vec![
                "uwsm".to_string(),
                "app".to_string(),
                "--".to_string(),
                "kitty".to_string(),
                "--title".to_string(),
                "Demo".to_string(),
                "-e".to_string(),
                "btop".to_string(),
            ])
        );

        // *-direct.desktop already starts with novpn -> no double wrapping.
        let direct_app = DesktopApp {
            id: "telegram-direct.desktop".to_string(),
            exec: "novpn -b telegram-desktop".to_string(),
            ..normal_app
        };
        assert_eq!(
            build_launch_command(&direct_app, true, None),
            Some(vec![
                "novpn".to_string(),
                "-b".to_string(),
                "telegram-desktop".to_string(),
            ])
        );
    }

    #[test]
    fn test_frecency_history_roundtrip_and_symlink_protection() {
        let root = make_temp_dir("history");
        let hist_path = root.join("launcher_history.json");

        record_launch_to(&hist_path, "org.telegram.desktop.desktop").unwrap();
        record_launch_to(&hist_path, "org.telegram.desktop.desktop").unwrap();
        record_launch_to(&hist_path, "kitty.desktop").unwrap();

        let loaded = load_history_from(&hist_path);
        assert_eq!(loaded.get("org.telegram.desktop.desktop"), Some(&2));
        assert_eq!(loaded.get("kitty.desktop"), Some(&1));

        let target = root.join("victim.txt");
        fs::write(&target, "keep").unwrap();
        let sym_hist = root.join("sym_history.json");
        symlink(&target, &sym_hist).unwrap();

        assert!(record_launch_to(&sym_hist, "kitty.desktop").is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");

        let _ = fs::remove_dir_all(&root);
    }
}
