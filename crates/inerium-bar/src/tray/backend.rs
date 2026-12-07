use std::thread::JoinHandle;

use async_channel::Sender;
use system_tray::client::{ActivateRequest, Client, Event, UpdateEvent};
use system_tray::item::StatusNotifierItem;
use system_tray::menu::TrayMenu;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

/// Snapshot entry for a single tray item.
pub type TraySnapshotItem = (String, StatusNotifierItem, Option<TrayMenu>);

/// Events sent from the Tokio `system-tray` worker thread to the GTK main thread.
#[derive(Debug, Clone)]
pub enum TrayEvent {
    Snapshot(Vec<TraySnapshotItem>),
    Add(String, Box<StatusNotifierItem>),
    Update(String, UpdateEvent),
    Remove(String),
}

/// Commands sent from the GTK main thread to the Tokio `system-tray` worker thread.
#[derive(Debug, Clone)]
pub enum TrayCommand {
    Activate {
        address: String,
        x: i32,
        y: i32,
    },
    SecondaryActivate {
        address: String,
        x: i32,
        y: i32,
    },
    MenuItemClick {
        address: String,
        menu_path: String,
        submenu_id: i32,
    },
    AboutToShow {
        address: String,
        menu_path: String,
        id: i32,
    },
    Shutdown,
}

/// Handle to the dedicated Tokio background thread running `system_tray::client::Client`.
pub struct TrayBackendHandle {
    pub cmd_tx: UnboundedSender<TrayCommand>,
    pub event_rx: async_channel::Receiver<TrayEvent>,
    _thread: Option<JoinHandle<()>>,
}

/// Spawns the dedicated Tokio thread for SNI + DBusMenu communication.
pub fn spawn_tray_backend() -> TrayBackendHandle {
    let (event_tx, event_rx) = async_channel::unbounded::<TrayEvent>();
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<TrayCommand>();

    let thread = std::thread::Builder::new()
        .name("inerium-bar-tray".to_string())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    eprintln!("inerium-bar: failed to build tray tokio runtime: {err}");
                    return;
                }
            };

            rt.block_on(run_tray_loop(event_tx, cmd_rx));
        })
        .ok();

    TrayBackendHandle {
        cmd_tx,
        event_rx,
        _thread: thread,
    }
}

async fn run_tray_loop(
    event_tx: Sender<TrayEvent>,
    mut cmd_rx: UnboundedReceiver<TrayCommand>,
) {
    let client = match Client::new().await {
        Ok(client) => client,
        Err(err) => {
            eprintln!("inerium-bar: failed to initialize system-tray client: {err}");
            return;
        }
    };

    let mut tray_rx = client.subscribe();
    send_snapshot(&client, &event_tx);

    loop {
        tokio::select! {
            recv_res = tray_rx.recv() => {
                match recv_res {
                    Ok(ev) => {
                        let mapped = match ev {
                            Event::Add(addr, item) => TrayEvent::Add(addr, item),
                            Event::Update(addr, upd) => TrayEvent::Update(addr, upd),
                            Event::Remove(addr) => TrayEvent::Remove(addr),
                        };
                        if event_tx.send(mapped).await.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        eprintln!("inerium-bar: tray event stream lagged by {skipped} messages, resyncing");
                        send_snapshot(&client, &event_tx);
                    }
                    Err(RecvError::Closed) => break,
                }
            }
            cmd_opt = cmd_rx.recv() => {
                match cmd_opt {
                    Some(TrayCommand::Shutdown) | None => break,
                    Some(cmd) => handle_command(&client, cmd).await,
                }
            }
        }
    }
}

fn send_snapshot(client: &Client, event_tx: &Sender<TrayEvent>) {
    let items_arc = client.items();
    let snapshot: Vec<TraySnapshotItem> = match items_arc.lock() {
        Ok(guard) => guard
            .iter()
            .map(|(addr, (item, menu))| (addr.clone(), item.clone(), menu.clone()))
            .collect(),
        Err(poisoned) => poisoned
            .into_inner()
            .iter()
            .map(|(addr, (item, menu))| (addr.clone(), item.clone(), menu.clone()))
            .collect(),
    };
    let _ = event_tx.try_send(TrayEvent::Snapshot(snapshot));
}

async fn handle_command(client: &Client, cmd: TrayCommand) {
    match cmd {
        TrayCommand::Activate { address, x, y } => {
            if let Err(err) = client
                .activate(ActivateRequest::Default { address, x, y })
                .await
            {
                eprintln!("inerium-bar: tray activate failed: {err}");
            }
        }
        TrayCommand::SecondaryActivate { address, x, y } => {
            if let Err(err) = client
                .activate(ActivateRequest::Secondary { address, x, y })
                .await
            {
                eprintln!("inerium-bar: tray secondary activate failed: {err}");
            }
        }
        TrayCommand::MenuItemClick {
            address,
            menu_path,
            submenu_id,
        } => {
            if let Err(err) = client
                .activate(ActivateRequest::MenuItem {
                    address,
                    menu_path,
                    submenu_id,
                })
                .await
            {
                eprintln!("inerium-bar: tray menu click failed: {err}");
            }
        }
        TrayCommand::AboutToShow {
            address,
            menu_path,
            id,
        } => {
            if let Err(err) = client.about_to_show_menuitem(address, menu_path, id).await {
                eprintln!("inerium-bar: tray about_to_show failed: {err}");
            }
        }
        TrayCommand::Shutdown => {}
    }
}
