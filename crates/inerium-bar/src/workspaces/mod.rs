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

use self::model::{
    HyprEvent, WorkspaceItem, WorkspaceSnapshot, build_focus_workspace_cmd,
    build_scroll_workspace_cmd, parse_batch_snapshot, parse_hypr_event,
};

const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const SOCKET2_READ_TIMEOUT: Duration = Duration::from_secs(1);
const BATCH_QUERY: &str = "[[BATCH]]j/workspaces ; j/monitors";

#[derive(Deserialize)]
struct RawClient {
    address: String,
    workspace: RawClientWorkspace,
}

#[derive(Deserialize)]
struct RawClientWorkspace {
    id: i32,
}

struct MonitorWsView {
    connector: String,
    container: glib::WeakRef<GtkBox>,
    last_items: Vec<WorkspaceItem>,
}

struct ControllerInner {
    snapshot: WorkspaceSnapshot,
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

    /// Attaches a workspace island widget to `left_box` for the given monitor `connector`.
    pub fn attach(&self, connector: &str, left_box: &GtkBox) {
        let island = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .css_classes(["bar-island", "workspaces-island"])
            .build();

        let (initial_items, cmd_tx) = {
            let st = self.inner.borrow();
            let items = st
                .snapshot
                .by_monitor
                .get(connector)
                .cloned()
                .unwrap_or_default();
            (items, st.cmd_tx.clone())
        };

        let scroll = EventControllerScroll::new(
            EventControllerScrollFlags::VERTICAL | EventControllerScrollFlags::DISCRETE,
        );
        let mon_name = connector.to_string();
        let weak_inner = Rc::downgrade(&self.inner);
        let scroll_tx = cmd_tx.clone();
        scroll.connect_scroll(move |_, _, dy| {
            let next = if dy < 0.0 {
                true
            } else if dy > 0.0 {
                false
            } else {
                return glib::Propagation::Proceed;
            };

            let focused_monitor = weak_inner
                .upgrade()
                .and_then(|rc| rc.borrow().snapshot.focused_monitor.clone());
            let cmd = build_scroll_workspace_cmd(&mon_name, focused_monitor.as_deref(), next);
            let _ = scroll_tx.send(cmd);
            glib::Propagation::Stop
        });
        island.add_controller(scroll);

        rebuild_buttons(&island, &initial_items, &cmd_tx);
        left_box.append(&island);

        let mut st = self.inner.borrow_mut();
        st.views.retain(|v| v.container.upgrade().is_some());
        st.views.push(MonitorWsView {
            connector: connector.to_string(),
            container: island.downgrade(),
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
            ref mut views,
            ref cmd_tx,
        } = *st;

        let mut updates: Vec<(GtkBox, Vec<WorkspaceItem>)> = Vec::new();
        for view in views {
            let items = snap
                .by_monitor
                .get(&view.connector)
                .cloned()
                .unwrap_or_default();
            if view.last_items != items
                && let Some(container) = view.container.upgrade()
            {
                view.last_items = items.clone();
                updates.push((container, items));
            }
        }
        (updates, cmd_tx.clone())
    };

    for (container, items) in updates {
        rebuild_buttons(&container, &items, &cmd_tx);
    }
}

fn rebuild_buttons(container: &GtkBox, items: &[WorkspaceItem], cmd_tx: &mpsc::Sender<String>) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }

    for item in items {
        let btn = Button::with_label(&item.label);
        btn.set_focusable(false);

        let mut classes = vec!["ws-btn"];
        if item.is_active {
            classes.push("active");
        }
        if item.is_urgent {
            classes.push("urgent");
        }
        if item.windows == 0 && !item.is_active {
            classes.push("empty");
        }
        btn.set_css_classes(&classes);

        let tx = cmd_tx.clone();
        let ws_id = item.id;
        let ws_name = item.name.clone();
        btn.connect_clicked(move |_| {
            let cmd = build_focus_workspace_cmd(ws_id, &ws_name);
            let _ = tx.send(cmd);
        });

        container.append(&btn);
    }

    container.set_visible(!items.is_empty());
}

fn spawn_dispatch_worker(cmd_rx: mpsc::Receiver<String>) {
    thread::spawn(move || {
        while let Ok(cmd) = cmd_rx.recv() {
            let _ = inerium_tools::ipc::hyprland::send_command(&cmd);
        }
    });
}

fn spawn_socket2_listener(
    snap_tx: async_channel::Sender<WorkspaceSnapshot>,
    layout_tx: async_channel::Sender<String>,
    stop_flag: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let mut urgent_ids: HashSet<i32> = HashSet::new();
        let mut last_snapshot: Option<WorkspaceSnapshot> = None;

        while !stop_flag.load(Ordering::SeqCst) {
            let Some(sock_path) = inerium_tools::ipc::hyprland::get_socket2() else {
                thread::sleep(RECONNECT_DELAY);
                continue;
            };

            let Ok(stream) = UnixStream::connect(&sock_path) else {
                thread::sleep(RECONNECT_DELAY);
                continue;
            };
            let _ = stream.set_read_timeout(Some(SOCKET2_READ_TIMEOUT));

            // Initial snapshot upon connection.
            if !refresh_and_send(&mut urgent_ids, &mut last_snapshot, &snap_tx) {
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
                            | HyprEvent::MoveWorkspace { .. } => continue,
                            HyprEvent::Urgent { address } => {
                                if let Some(ws_id) = resolve_urgent_workspace(&address) {
                                    urgent_ids.insert(ws_id);
                                }
                            }
                            HyprEvent::WorkspaceV2 { id, .. }
                            | HyprEvent::FocusedMonV2 { workspace_id: id, .. }
                            | HyprEvent::DestroyWorkspaceV2 { id, .. } => {
                                urgent_ids.remove(&id);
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
                        if !refresh_and_send(&mut urgent_ids, &mut last_snapshot, &snap_tx) {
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
                    Err(_) => break,
                }
            }

            if !stop_flag.load(Ordering::SeqCst) {
                thread::sleep(RECONNECT_DELAY);
            }
        }
    });
}

fn refresh_and_send(
    urgent_ids: &mut HashSet<i32>,
    last_snapshot: &mut Option<WorkspaceSnapshot>,
    snap_tx: &async_channel::Sender<WorkspaceSnapshot>,
) -> bool {
    let Ok(resp) = inerium_tools::ipc::hyprland::send_command(BATCH_QUERY) else {
        return true;
    };
    let Ok(snapshot) = parse_batch_snapshot(resp.as_bytes(), urgent_ids) else {
        return true;
    };

    if let Some(focused_mon) = snapshot.focused_monitor.as_deref()
        && let Some(items) = snapshot.by_monitor.get(focused_mon)
    {
        for item in items {
            if item.is_active {
                urgent_ids.remove(&item.id);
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

fn resolve_urgent_workspace(address: &str) -> Option<i32> {
    let norm_target = address.trim().trim_start_matches("0x");
    if norm_target.is_empty() {
        return None;
    }
    let clients: Vec<RawClient> =
        inerium_tools::ipc::hyprland::query_json("clients").ok()?;
    clients
        .into_iter()
        .find(|c| c.address.trim().trim_start_matches("0x").eq_ignore_ascii_case(norm_target))
        .map(|c| c.workspace.id)
}
