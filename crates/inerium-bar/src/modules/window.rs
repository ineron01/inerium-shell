#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, EventControllerScroll, EventControllerScrollFlags, GestureClick, Label,
};
use inerium_tools::bar::{BuiltinModuleConfig, render_module_template};

use crate::ipc;
use crate::monitors::BarWindowContext;

const DEFAULT_TITLE_MAX_LEN: usize = 48;
const MIN_TITLE_MAX_LEN: usize = 8;
const MAX_TITLE_MAX_LEN: usize = 200;
const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const SOCKET2_READ_TIMEOUT: Duration = Duration::from_secs(1);

/// Active Hyprland window metadata displayed in the bar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ActiveWindowState {
    pub title: String,
    pub class: String,
}

/// Parses `hyprctl activewindow -j` JSON into [`ActiveWindowState`].
pub fn parse_activewindow_json(val: &serde_json::Value) -> ActiveWindowState {
    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let class = val
        .get("class")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    ActiveWindowState { title, class }
}

/// Parses a Hyprland `socket2` `activewindow>><class>,<title>` payload.
pub fn parse_socket2_activewindow(data: &str) -> ActiveWindowState {
    let trimmed = data.trim_end_matches(['\r', '\n']);
    let Some((class, title)) = trimmed.split_once(',') else {
        return ActiveWindowState::default();
    };
    ActiveWindowState {
        title: title.trim().to_string(),
        class: class.trim().to_string(),
    }
}

/// Truncates `title` to at most `max_len` Unicode scalar values, replacing newlines with spaces.
pub fn truncate_window_title(title: &str, max_len: usize) -> String {
    let cleaned = title.replace(['\r', '\n'], " ");
    let trimmed = cleaned.trim();
    let limit = max_len.clamp(MIN_TITLE_MAX_LEN, MAX_TITLE_MAX_LEN);
    if trimmed.chars().count() <= limit {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(limit.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Formats the bar button label for `state` according to `[modules.window]` config.
/// Returns an empty string when both `title` and `class` are empty.
pub fn format_window_label(state: &ActiveWindowState, cfg: Option<&BuiltinModuleConfig>) -> String {
    let raw_title = state.title.trim();
    let raw_class = state.class.trim();
    if raw_title.is_empty() && raw_class.is_empty() {
        return String::new();
    }

    let max_len = cfg
        .and_then(|c| c.title_max_len)
        .unwrap_or(DEFAULT_TITLE_MAX_LEN)
        .clamp(MIN_TITLE_MAX_LEN, MAX_TITLE_MAX_LEN);
    let base_title = if raw_title.is_empty() {
        raw_class
    } else {
        raw_title
    };
    let title = truncate_window_title(base_title, max_len);

    let icon = cfg
        .and_then(|c| c.format_icons.as_ref())
        .and_then(|fi| {
            let lower = raw_class.to_ascii_lowercase();
            fi.pick_by_key(raw_class).or_else(|| fi.pick_by_key(&lower))
        })
        .unwrap_or("");

    if let Some(tpl) = cfg
        .and_then(|c| c.format.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return render_module_template(
            tpl,
            &[
                ("title", &title),
                ("class", raw_class),
                ("icon", icon),
                ("text", &title),
            ],
        )
        .trim()
        .to_string();
    }

    if icon.is_empty() {
        title
    } else {
        format!("{icon} {title}")
    }
}

fn query_active_window() -> ActiveWindowState {
    match inerium_tools::ipc::hyprland::query_json::<serde_json::Value>("activewindow") {
        Ok(val) => parse_activewindow_json(&val),
        Err(_) => ActiveWindowState::default(),
    }
}

struct WindowSlot {
    button: glib::WeakRef<Button>,
    label: glib::WeakRef<Label>,
    vertical: bool,
}

struct WindowInner {
    state: ActiveWindowState,
    mod_cfg: Option<BuiltinModuleConfig>,
    slots: Vec<WindowSlot>,
    worker_started: bool,
    ui_tx: async_channel::Sender<ActiveWindowState>,
    stop_flag: Arc<AtomicBool>,
}

/// Shared active-window indicator controller across all monitor bar windows.
pub struct WindowController {
    inner: Rc<RefCell<WindowInner>>,
}

impl Drop for WindowController {
    fn drop(&mut self) {
        let mut st = self.inner.borrow_mut();
        st.stop_flag.store(true, Ordering::SeqCst);
        st.slots.clear();
    }
}

impl WindowController {
    /// Creates the shared active-window controller (background listener starts lazily on attach).
    pub fn new() -> Rc<Self> {
        let (ui_tx, ui_rx) = async_channel::unbounded::<ActiveWindowState>();
        let inner = Rc::new(RefCell::new(WindowInner {
            state: ActiveWindowState::default(),
            mod_cfg: None,
            slots: Vec::new(),
            worker_started: false,
            ui_tx,
            stop_flag: Arc::new(AtomicBool::new(false)),
        }));

        let weak_inner = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(state) = ui_rx.recv().await {
                if let Some(strong) = weak_inner.upgrade() {
                    apply_window_state(&strong, state);
                } else {
                    break;
                }
            }
        });

        Rc::new(Self { inner })
    }

    /// Updates `[modules.window]` configuration across live widgets.
    pub fn sync_config(&self, cfg: Option<BuiltinModuleConfig>) {
        let state = {
            let mut st = self.inner.borrow_mut();
            st.mod_cfg = cfg;
            st.state.clone()
        };
        apply_window_state(&self.inner, state);
    }

    /// Attaches an active-window widget to `container` and starts `socket2` listener if needed.
    pub fn attach(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let mod_cfg = ctx.config.modules.get("window").cloned();
        let vertical = ctx.resolved.position.is_vertical();
        let (state, should_start, ui_tx, stop_flag) = {
            let mut st = self.inner.borrow_mut();
            st.mod_cfg = mod_cfg.clone();
            let should_start = !st.worker_started;
            if should_start {
                st.worker_started = true;
            }
            (
                st.state.clone(),
                should_start,
                st.ui_tx.clone(),
                Arc::clone(&st.stop_flag),
            )
        };

        if should_start {
            spawn_window_listener(ui_tx, stop_flag);
        }

        let lbl = Label::new(None);
        lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        lbl.set_single_line_mode(true);
        if vertical {
            lbl.set_hexpand(true);
            lbl.set_halign(gtk4::Align::Center);
            lbl.set_xalign(0.5);
        }

        let btn = Button::builder()
            .focusable(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "window-btn",
            ])
            .build();
        btn.set_child(Some(&lbl));

        update_window_widget(&btn, &lbl, &state, mod_cfg.as_ref(), vertical);

        if let Some(lmb_cmd) = mod_cfg.as_ref().and_then(|c| c.on_click.clone()) {
            btn.connect_clicked(move |_| {
                ipc::spawn_shell_action(&lmb_cmd);
            });
        }
        if let Some(rmb_cmd) = mod_cfg.as_ref().and_then(|c| c.on_click_right.clone()) {
            let rmb = GestureClick::builder().button(3).build();
            rmb.connect_released(move |gesture, _, _, _| {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                ipc::spawn_shell_action(&rmb_cmd);
            });
            btn.add_controller(rmb);
        }
        let up_cmd = mod_cfg.as_ref().and_then(|c| c.on_scroll_up.clone());
        let down_cmd = mod_cfg.as_ref().and_then(|c| c.on_scroll_down.clone());
        if up_cmd.is_some() || down_cmd.is_some() {
            let scroll = EventControllerScroll::new(
                EventControllerScrollFlags::VERTICAL | EventControllerScrollFlags::DISCRETE,
            );
            scroll.connect_scroll(move |_, _, dy| {
                if dy < 0.0
                    && let Some(ref cmd) = up_cmd
                {
                    ipc::spawn_shell_action(cmd);
                    return glib::Propagation::Stop;
                }
                if dy > 0.0
                    && let Some(ref cmd) = down_cmd
                {
                    ipc::spawn_shell_action(cmd);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            btn.add_controller(scroll);
        }

        container.append(&btn);

        let mut st = self.inner.borrow_mut();
        st.slots.retain(|s| s.button.upgrade().is_some());
        st.slots.push(WindowSlot {
            button: btn.downgrade(),
            label: lbl.downgrade(),
            vertical,
        });
    }
}

fn update_window_widget(
    btn: &Button,
    lbl: &Label,
    state: &ActiveWindowState,
    cfg: Option<&BuiltinModuleConfig>,
    vertical: bool,
) {
    let text = format_window_label(state, cfg);
    if text.is_empty() {
        btn.set_visible(false);
        return;
    }

    if vertical {
        let short: String = text.chars().take(6).collect();
        lbl.set_label(&short);
    } else {
        lbl.set_label(&text);
    }
    let tip = if state.class.is_empty() {
        state.title.clone()
    } else if state.title.is_empty() {
        state.class.clone()
    } else {
        format!("{}\n({})", state.title, state.class)
    };
    btn.set_tooltip_text(Some(&tip));
    btn.set_visible(true);
}

fn apply_window_state(inner: &Rc<RefCell<WindowInner>>, state: ActiveWindowState) {
    let (cfg, live_slots) = {
        let mut st = inner.borrow_mut();
        st.state = state.clone();
        st.slots.retain(|s| s.button.upgrade().is_some());
        let live: Vec<(Button, Label, bool)> = st
            .slots
            .iter()
            .filter_map(|s| Some((s.button.upgrade()?, s.label.upgrade()?, s.vertical)))
            .collect();
        (st.mod_cfg.clone(), live)
    };

    for (btn, lbl, vertical) in live_slots {
        update_window_widget(&btn, &lbl, &state, cfg.as_ref(), vertical);
    }
}

fn spawn_window_listener(ui_tx: async_channel::Sender<ActiveWindowState>, stop: Arc<AtomicBool>) {
    thread::Builder::new()
        .name("inerium-bar-window".to_string())
        .spawn(move || {
            let mut last_sent: Option<ActiveWindowState> = None;
            while !stop.load(Ordering::SeqCst) {
                let initial = query_active_window();
                if last_sent.as_ref() != Some(&initial) {
                    last_sent = Some(initial.clone());
                    if ui_tx.send_blocking(initial).is_err() {
                        return;
                    }
                }

                let Some(sock_path) = inerium_tools::ipc::hyprland::get_socket2() else {
                    thread::sleep(RECONNECT_DELAY);
                    continue;
                };
                let Ok(stream) = UnixStream::connect(&sock_path) else {
                    thread::sleep(RECONNECT_DELAY);
                    continue;
                };
                let _ = stream.set_read_timeout(Some(SOCKET2_READ_TIMEOUT));

                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while !stop.load(Ordering::SeqCst) {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            let trimmed = line.trim_end_matches(['\r', '\n']);
                            let Some((event, data)) = trimmed.split_once(">>") else {
                                continue;
                            };
                            let next_state = match event {
                                "activewindow" => Some(parse_socket2_activewindow(data)),
                                "activewindowv2" | "closewindow" | "windowtitle"
                                | "windowtitlev2" => Some(query_active_window()),
                                _ => None,
                            };
                            if let Some(st) = next_state
                                && last_sent.as_ref() != Some(&st)
                            {
                                last_sent = Some(st.clone());
                                if ui_tx.send_blocking(st).is_err() {
                                    return;
                                }
                            }
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            continue;
                        }
                        Err(_) => break,
                    }
                }

                if !stop.load(Ordering::SeqCst) {
                    thread::sleep(RECONNECT_DELAY);
                }
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use inerium_tools::bar::FormatIcons;
    use std::collections::BTreeMap;

    #[test]
    fn parses_activewindow_json_and_socket2() {
        let json = serde_json::json!({
            "class": "firefox",
            "title": "Rust Documentation — Mozilla Firefox"
        });
        let st = parse_activewindow_json(&json);
        assert_eq!(st.class, "firefox");
        assert_eq!(st.title, "Rust Documentation — Mozilla Firefox");

        let empty = parse_activewindow_json(&serde_json::json!({}));
        assert_eq!(empty, ActiveWindowState::default());

        let s2 = parse_socket2_activewindow("kitty,nvim src/main.rs, line 10\n");
        assert_eq!(s2.class, "kitty");
        assert_eq!(s2.title, "nvim src/main.rs, line 10");
    }

    #[test]
    fn format_window_label_supports_max_len_template_and_icons() {
        let empty = ActiveWindowState::default();
        assert_eq!(format_window_label(&empty, None), "");

        let long = ActiveWindowState {
            class: "firefox".to_string(),
            title: "A very long window title that exceeds the limit easily".to_string(),
        };
        let mut map = BTreeMap::new();
        map.insert("firefox".to_string(), "󰈹".to_string());
        map.insert("default".to_string(), "".to_string());

        let cfg = BuiltinModuleConfig {
            title_max_len: Some(20),
            format: Some("{icon} {title} [{class}]".to_string()),
            format_icons: Some(FormatIcons::Map(map)),
            ..Default::default()
        };
        let formatted = format_window_label(&long, Some(&cfg));
        assert_eq!(formatted, "󰈹 A very long window … [firefox]");
    }
}
