pub mod model;

use std::cell::RefCell;
use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, EventControllerScroll, EventControllerScrollFlags, Orientation};
use serde::Deserialize;

use inerium_tools::bar::BuiltinModuleConfig;

use self::model::{
    HyprEvent, RawWorkspaceRef, WorkspaceItem, WorkspaceSnapshot, apply_workspaces_config,
    build_focus_workspace_cmd, build_scroll_workspace_cmd, build_toggle_special_cmd,
    is_hypr_ok_response, parse_batch_snapshot, parse_hypr_event,
};

const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const SOCKET2_READ_TIMEOUT: Duration = Duration::from_secs(1);
const BATCH_QUERY: &str = "[[BATCH]]j/workspaces ; j/monitors";

#[derive(Deserialize)]
struct RawClient {
    address: String,
    workspace: RawWorkspaceRef,
}

struct MonitorWsView {
    connector: String,
    container: glib::WeakRef<GtkBox>,
    vertical: bool,
    last_items: Vec<WorkspaceItem>,
}

struct ControllerInner {
    snapshot: WorkspaceSnapshot,
    mod_cfg: Option<BuiltinModuleConfig>,
    views: Vec<MonitorWsView>,
    cmd_tx: mpsc::Sender<String>,
}

/// Manages Hyprland workspace state via `socket2` and renders per-monitor workspace islands.
pub struct WorkspacesController {
    inner: Rc<RefCell<ControllerInner>>,
    cmd_tx: Option<mpsc::Sender<String>>,
    stop_flag: Arc<AtomicBool>,
}

impl Drop for WorkspacesController {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.cmd_tx.take();
    }
}

impl WorkspacesController {
    /// Starts background `socket2` listener and dispatch worker, and subscribes to snapshots on GTK main thread.
    pub fn new(layout_tx: async_channel::Sender<String>) -> Self {
        let (snap_tx, snap_rx) = async_channel::unbounded::<WorkspaceSnapshot>();
        let (cmd_tx, cmd_rx) = mpsc::channel::<String>();
        let stop_flag = Arc::new(AtomicBool::new(false));

        spawn_dispatch_worker(cmd_rx);
        spawn_socket2_listener(snap_tx, layout_tx, Arc::clone(&stop_flag));

        let inner = Rc::new(RefCell::new(ControllerInner {
            snapshot: WorkspaceSnapshot::default(),
            mod_cfg: None,
            views: Vec::new(),
            cmd_tx: cmd_tx.clone(),
        }));

        let weak_inner: Weak<RefCell<ControllerInner>> = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(snapshot) = snap_rx.recv().await {
                let Some(strong) = weak_inner.upgrade() else {
                    break;
                };
                apply_snapshot(&strong, snapshot);
            }
        });

        Self {
            inner,
            cmd_tx: Some(cmd_tx),
            stop_flag,
        }
    }

    /// Returns a cloned sender for dispatching Hyprland IPC commands off the GTK main thread.
    pub fn cmd_sender(&self) -> mpsc::Sender<String> {
        self.inner.borrow().cmd_tx.clone()
    }

    /// Updates `[modules.workspaces]` configuration across live workspace islands.
    pub fn sync_config(&self, cfg: Option<BuiltinModuleConfig>) {
        let snap = {
            let mut st = self.inner.borrow_mut();
            st.mod_cfg = cfg;
            st.snapshot.clone()
        };
        apply_snapshot(&self.inner, snap);
    }

    /// Attaches a workspace island widget to `left_box` for the given monitor `connector`.
    pub fn attach(
        &self,
        connector: &str,
        left_box: &GtkBox,
        vertical: bool,
        mod_cfg: Option<BuiltinModuleConfig>,
    ) {
        let orientation = if vertical {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        };
        let island = GtkBox::builder()
            .orientation(orientation)
            .css_classes(["bar-island", "workspaces-island"])
            .build();

        let (initial_items, cmd_tx) = {
            let mut st = self.inner.borrow_mut();
            st.mod_cfg = mod_cfg;
            let items = apply_workspaces_config(&st.snapshot, connector, st.mod_cfg.as_ref());
            (items, st.cmd_tx.clone())
        };

        let scroll = EventControllerScroll::new(
            EventControllerScrollFlags::VERTICAL | EventControllerScrollFlags::DISCRETE,
        );
        let mon_name = connector.to_string();
        let weak_inner = Rc::downgrade(&self.inner);
        let scroll_tx = cmd_tx.clone();
        let weak_for_scroll = Weak::clone(&weak_inner);
        scroll.connect_scroll(move |_, _, dy| {
            let next = if dy < 0.0 {
                true
            } else if dy > 0.0 {
                false
            } else {
                return glib::Propagation::Proceed;
            };

            let focused_monitor = weak_for_scroll
                .upgrade()
                .and_then(|rc| rc.borrow().snapshot.focused_monitor.clone());
            let cmd = build_scroll_workspace_cmd(&mon_name, focused_monitor.as_deref(), next);
            let _ = scroll_tx.send(cmd);
            glib::Propagation::Stop
        });
        island.add_controller(scroll);

        rebuild_buttons(&island, &initial_items, &cmd_tx, &weak_inner, vertical);
        left_box.append(&island);

        let mut st = self.inner.borrow_mut();
        st.views.retain(|v| v.container.upgrade().is_some());
        st.views.push(MonitorWsView {
            connector: connector.to_string(),
            container: island.downgrade(),
            vertical,
            last_items: initial_items,
        });
    }
}

fn apply_snapshot(inner: &Rc<RefCell<ControllerInner>>, snapshot: WorkspaceSnapshot) {
    let (updates, cmd_tx) = {
        let mut st = inner.borrow_mut();
        st.snapshot = snapshot;
        st.views.retain(|v| v.container.upgrade().is_some());

        let ControllerInner {
            snapshot: ref snap,
            ref mod_cfg,
            ref mut views,
            ref cmd_tx,
        } = *st;

        let mut updates: Vec<(GtkBox, Vec<WorkspaceItem>, bool)> = Vec::new();
        for view in views {
            let items = apply_workspaces_config(snap, &view.connector, mod_cfg.as_ref());
            if view.last_items != items
                && let Some(container) = view.container.upgrade()
            {
                view.last_items = items.clone();
                updates.push((container, items, view.vertical));
            }
        }
        (updates, cmd_tx.clone())
    };

    let weak_inner = Rc::downgrade(inner);
    for (container, items, vertical) in updates {
        rebuild_buttons(&container, &items, &cmd_tx, &weak_inner, vertical);
    }
}

fn rebuild_buttons(
    container: &GtkBox,
    items: &[WorkspaceItem],
    cmd_tx: &mpsc::Sender<String>,
    weak_inner: &Weak<RefCell<ControllerInner>>,
    vertical: bool,
) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }

    for item in items {
        let label = if vertical && item.is_special {
            "\u{f05b2}"
        } else {
            item.label.as_str()
        };
        let btn = Button::with_label(label);
        btn.set_focusable(false);

        let mut classes = vec!["ws-btn"];
        if item.is_active {
            classes.push("active");
        }
        if item.is_urgent {
            classes.push("urgent");
        }
        if item.is_special {
            classes.push("special");
        }
        if item.windows == 0 && !item.is_active && !item.is_special {
            classes.push("empty");
        }
        btn.set_css_classes(&classes);

        if item.is_special {
            let base = inerium_i18n::tr("Scratchpad", "Карман");
            let tip = if item.windows > 0 {
                format!("{base} ({})", item.windows)
            } else {
                base.to_string()
            };
            btn.set_tooltip_text(Some(&tip));

            let tx = cmd_tx.clone();
            let mon = item.monitor.clone();
            let ws_name = item.name.clone();
            let weak = Weak::clone(weak_inner);
            btn.connect_clicked(move |_| {
                let focused_monitor = weak
                    .upgrade()
                    .and_then(|rc| rc.borrow().snapshot.focused_monitor.clone());
                let cmd = build_toggle_special_cmd(&mon, focused_monitor.as_deref(), &ws_name);
                let _ = tx.send(cmd);
            });
        } else {
            let tx = cmd_tx.clone();
            let ws_id = item.id;
            let ws_name = item.name.clone();
            btn.connect_clicked(move |_| {
                let cmd = build_focus_workspace_cmd(ws_id, &ws_name);
                let _ = tx.send(cmd);
            });
        }

        container.append(&btn);
    }

    container.set_visible(!items.is_empty());
}

fn log_dedup(last_err: &mut Option<String>, msg: String) {
    if last_err.as_deref() != Some(msg.as_str()) {
        eprintln!("{msg}");
        *last_err = Some(msg);
    }
}

fn spawn_dispatch_worker(cmd_rx: mpsc::Receiver<String>) {
    thread::spawn(move || {
        while let Ok(cmd) = cmd_rx.recv() {
            match inerium_tools::ipc::hyprland::send_command(&cmd) {
                Ok(resp) if !is_hypr_ok_response(&resp) => {
                    eprintln!(
                        "inerium-bar: Hyprland dispatch returned non-ok response for `{cmd}`: {}",
                        resp.trim()
                    );
                }
                Err(e) => {
                    eprintln!("inerium-bar: Hyprland dispatch failed for `{cmd}`: {e}");
                }
                Ok(_) => {}
            }
        }
    });
}

fn spawn_socket2_listener(
    snap_tx: async_channel::Sender<WorkspaceSnapshot>,
    layout_tx: async_channel::Sender<String>,
    stop_flag: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let mut urgent_keys: HashSet<String> = HashSet::new();
        let mut last_snapshot: Option<WorkspaceSnapshot> = None;
        let mut last_conn_err: Option<String> = None;
        let mut last_refresh_err: Option<String> = None;

        while !stop_flag.load(Ordering::SeqCst) {
            let Some(sock_path) = inerium_tools::ipc::hyprland::get_socket2() else {
                log_dedup(
                    &mut last_conn_err,
                    "inerium-bar: Hyprland socket2 not found".to_string(),
                );
                thread::sleep(RECONNECT_DELAY);
                continue;
            };

            let stream = match UnixStream::connect(&sock_path) {
                Ok(s) => {
                    last_conn_err = None;
                    s
                }
                Err(e) => {
                    log_dedup(
                        &mut last_conn_err,
                        format!(
                            "inerium-bar: failed to connect to Hyprland socket2 ({}): {e}",
                            sock_path.display()
                        ),
                    );
                    thread::sleep(RECONNECT_DELAY);
                    continue;
                }
            };
            let _ = stream.set_read_timeout(Some(SOCKET2_READ_TIMEOUT));

            // Initial snapshot upon connection.
            if !refresh_and_send(
                &mut urgent_keys,
                &mut last_snapshot,
                &mut last_refresh_err,
                &snap_tx,
            ) {
                break;
            }
            if let Some(code) = crate::modules::layout::query_current_layout() {
                let _ = layout_tx.send_blocking(code);
            }

            let mut reader = BufReader::new(stream);
            let mut line = String::new();

            while !stop_flag.load(Ordering::SeqCst) {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => break, // EOF -> reconnect
                    Ok(_) => {
                        let Some(ev) = parse_hypr_event(&line) else {
                            continue;
                        };
                        match ev {
                            HyprEvent::Workspace(_)
                            | HyprEvent::FocusedMon { .. }
                            | HyprEvent::CreateWorkspace(_)
                            | HyprEvent::DestroyWorkspace(_)
                            | HyprEvent::MoveWorkspace { .. }
                            | HyprEvent::ActiveSpecial { .. } => continue,
                            HyprEvent::Urgent { address } => {
                                if let Some(ws_key) = resolve_urgent_workspace(&address) {
                                    urgent_keys.insert(ws_key);
                                }
                            }
                            HyprEvent::WorkspaceV2 { key, .. }
                            | HyprEvent::FocusedMonV2 { key, .. }
                            | HyprEvent::DestroyWorkspaceV2 { key, .. } => {
                                urgent_keys.remove(&key);
                            }
                            HyprEvent::ActiveSpecialV2 { key, .. } => {
                                if !key.is_empty() {
                                    urgent_keys.remove(&key);
                                }
                            }
                            HyprEvent::ActiveLayout(payload) => {
                                if let Some(code) =
                                    crate::modules::layout::parse_active_layout_event(&payload)
                                {
                                    let _ = layout_tx.send_blocking(code);
                                }
                                continue;
                            }
                            _ => {}
                        }
                        if !refresh_and_send(
                            &mut urgent_keys,
                            &mut last_snapshot,
                            &mut last_refresh_err,
                            &snap_tx,
                        ) {
                            return;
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
                    Err(e) => {
                        eprintln!("inerium-bar: socket2 read error: {e}");
                        break;
                    }
                }
            }

            if !stop_flag.load(Ordering::SeqCst) {
                thread::sleep(RECONNECT_DELAY);
            }
        }
    });
}

fn refresh_and_send(
    urgent_keys: &mut HashSet<String>,
    last_snapshot: &mut Option<WorkspaceSnapshot>,
    last_err: &mut Option<String>,
    snap_tx: &async_channel::Sender<WorkspaceSnapshot>,
) -> bool {
    let resp = match inerium_tools::ipc::hyprland::send_command(BATCH_QUERY) {
        Ok(r) => r,
        Err(e) => {
            log_dedup(
                last_err,
                format!("inerium-bar: workspace batch query failed: {e}"),
            );
            return true;
        }
    };
    let snapshot = match parse_batch_snapshot(resp.as_bytes(), urgent_keys) {
        Ok(s) => {
            *last_err = None;
            s
        }
        Err(e) => {
            log_dedup(
                last_err,
                format!("inerium-bar: workspace snapshot parse failed: {e}"),
            );
            return true;
        }
    };

    if let Some(focused_mon) = snapshot.focused_monitor.as_deref()
        && let Some(items) = snapshot.by_monitor.get(focused_mon)
    {
        for item in items {
            if item.is_active {
                urgent_keys.remove(&item.key);
            }
        }
    }

    if last_snapshot.as_ref() != Some(&snapshot) {
        if snap_tx.send_blocking(snapshot.clone()).is_err() {
            return false;
        }
        *last_snapshot = Some(snapshot);
    }
    true
}

fn resolve_urgent_workspace(address: &str) -> Option<String> {
    let norm_target = address.trim().trim_start_matches("0x");
    if norm_target.is_empty() {
        return None;
    }
    let clients: Vec<RawClient> = match inerium_tools::ipc::hyprland::query_json("clients") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("inerium-bar: failed to query clients for urgent window: {e}");
            return None;
        }
    };
    clients
        .into_iter()
        .find(|c| {
            c.address
                .trim()
                .trim_start_matches("0x")
                .eq_ignore_ascii_case(norm_target)
        })
        .and_then(|c| c.workspace.canonical_key())
}
