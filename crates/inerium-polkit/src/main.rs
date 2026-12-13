#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

use std::collections::HashMap;
use std::path::Path;

use authority::{AuthorityProxy, Subject};
use dbus::AuthenticationAgent;
use eyre::{Context, Result, ensure};
use futures_lite::StreamExt;
use tokio::sync::mpsc::channel;
use tracing::level_filters::LevelFilter;
use zbus::conn;
use zbus::zvariant::Value;

use crate::config::SystemConfig;
use crate::events::{AuthenticationAgentEvent, AuthenticationUserEvent};

mod authority;
mod config;
mod constants;
mod dbus;
mod events;
mod ui;

fn setup_tracing() -> Result<()> {
    let subscriber = tracing_subscriber::fmt()
        .with_target(false)
        .with_env_filter(
            tracing_subscriber::EnvFilter::builder()
                .with_default_directive(LevelFilter::INFO.into())
                .from_env_lossy(),
        )
        .finish();
    tracing::subscriber::set_global_default(subscriber)?;

    Ok(())
}

unsafe fn get_current_uid() -> u32 {
    unsafe extern "C" {
        fn getuid() -> u32;
    }
    unsafe { getuid() }
}

fn resolve_session_id() -> String {
    // 1. Check XDG_SESSION_ID environment variable
    if let Ok(id) = std::env::var("XDG_SESSION_ID")
        && !id.trim().is_empty()
    {
        return id.trim().to_string();
    }

    let my_uid = unsafe { get_current_uid() }.to_string();

    // 2. Query loginctl for the current user's session
    if let Ok(output) = std::process::Command::new("loginctl")
        .args(["list-sessions", "--no-legend"])
        .output()
        && let Ok(text) = String::from_utf8(output.stdout)
    {
        for line in text.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 4 && parts[1] == my_uid && parts[3] == "seat0" {
                return parts[0].to_string();
            }
        }
        for line in text.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 && parts[1] == my_uid {
                return parts[0].to_string();
            }
        }
    }

    // 3. Fallback to /proc/self/sessionid
    if let Ok(id) = std::fs::read_to_string("/proc/self/sessionid") {
        let trimmed = id.trim();
        if !trimmed.is_empty() && trimmed != "4294967295" {
            return trimmed.to_string();
        }
    }

    String::new()
}

fn main() -> Result<()> {
    // Isolate polkit dialog styling from external GTK_THEME overrides.
    // SAFETY: Called on the main thread before spawning Tokio worker threads or initializing GTK.
    unsafe {
        std::env::remove_var("GTK_THEME");
    }

    setup_tracing()?;

    let config: SystemConfig = SystemConfig::from_file()?;

    let agent_helper = Path::new(config.get_helper_path());
    let agent_socket = Path::new(config.get_socket_path());

    ensure!(
        agent_helper.exists() || agent_socket.exists(),
        "Helper located at {} and socket located at {} do not exist.",
        &agent_helper.display(),
        &agent_socket.display()
    );

    if agent_socket.exists() {
        tracing::info!("using agent socket at {}", &agent_socket.display());
    } else {
        tracing::info!("using agent helper at {}", &agent_helper.display());
    }

    let (agent_sender, agent_receiver) = channel::<AuthenticationAgentEvent>(32);
    let (user_sender, user_receiver) = channel::<AuthenticationUserEvent>(32);

    let locale = glib::language_names()
        .first()
        .map(|s| s.as_str().to_string())
        .unwrap_or_else(|| "C".to_string());
    let session_id = resolve_session_id();
    tracing::info!(
        "Registering authentication agent for session {} with locale: {}",
        session_id,
        locale
    );

    let subject_kind = "unix-session".to_string();
    let subject_details = HashMap::from([("session-id".to_string(), Value::new(session_id))]);
    let subject = Subject::new(subject_kind, subject_details);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("Failed to build Tokio runtime")?;

    let agent = AuthenticationAgent::new(agent_sender, user_receiver, config);
    let (_connection, proxy, mut owner_change_signal) = rt.block_on(async {
        let connection = conn::Builder::system()?
            .serve_at(constants::SELF_OBJECT_PATH, agent)?
            .build()
            .await?;

        let proxy = AuthorityProxy::new(&connection).await?;
        proxy
            .register_authentication_agent(&subject, &locale, constants::SELF_OBJECT_PATH)
            .await?;

        tracing::info!("Registered as authentication agent.");

        let owner_change_signal = proxy
            .inner()
            .receive_owner_changed()
            .await
            .context("Could not get the signal for owner change?")?;

        Ok::<_, eyre::Report>((connection, proxy, owner_change_signal))
    })?;

    rt.spawn(async move {
        while let Some(result) = owner_change_signal.next().await {
            if result.is_some() {
                tracing::info!("Polkit owner changed, reregistering.");
                if let Err(err) = proxy
                    .register_authentication_agent(&subject, &locale, constants::SELF_OBJECT_PATH)
                    .await
                {
                    tracing::error!("Failed to reregister authentication agent: {}", err);
                }
            }
        }
    });

    let exit_code = ui::run_app(user_sender, agent_receiver, rt.handle().clone());
    if exit_code != glib::ExitCode::SUCCESS {
        tracing::warn!("GTK application exited with code {:?}", exit_code);
    }

    Ok(())
}
