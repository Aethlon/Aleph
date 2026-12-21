//! Foreground daemon entrypoint used by `aethlon-connect run`.

use std::time::Duration;

use tokio::net::TcpListener;

use crate::auth::generate_ipc_token;
use crate::config::{DaemonInfo, remove_daemon_info, save_daemon_info};
use crate::connector::Connector;
use crate::error::{Error, Result};

use super::ipc::{daemon_is_running, serve_ipc};

pub async fn run_daemon(connector: Connector, ipc_port: u16) -> Result<()> {
    if daemon_is_running().await {
        return Err(Error::Config(
            "a connector daemon is already running; stop it before starting another".into(),
        ));
    }
    let listener = TcpListener::bind(("127.0.0.1", ipc_port))
        .await
        .map_err(|e| {
            Error::Io(format!(
                "bind IPC listener on 127.0.0.1:{ipc_port}: {e} (use --ipc-port to choose another port)"
            ))
        })?;
    let port = listener.local_addr()?.port();
    let token = generate_ipc_token()?;
    let info = DaemonInfo {
        port,
        token,
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    };
    save_daemon_info(&info)?;
    tracing::info!(ipc_port = port, "local IPC endpoint ready");

    let connector_for_task = connector.clone();
    let mut connector_task = tokio::spawn(async move { connector_for_task.run().await });
    let ipc_connector = connector.clone();
    let mut ipc_task = tokio::spawn(async move { serve_ipc(listener, info, ipc_connector).await });

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("interrupt received; shutting down");
            connector.shutdown();
        }
        _ = connector.wait_shutdown() => {}
        joined = &mut ipc_task => {
            if let Ok(Err(err)) = joined {
                tracing::error!(error = %err, "IPC server stopped unexpectedly");
            }
            connector.shutdown();
        }
        joined = &mut connector_task => {
            match joined {
                Ok(Err(err)) => tracing::error!(error = %err, "connector loop stopped unexpectedly"),
                Ok(Ok(())) => {}
                Err(err) => tracing::error!(error = %err, "connector task failed"),
            }
            connector.shutdown();
        }
    }

    connector.shutdown();
    if tokio::time::timeout(Duration::from_secs(3), &mut ipc_task)
        .await
        .is_err()
    {
        ipc_task.abort();
    }
    if tokio::time::timeout(Duration::from_secs(5), &mut connector_task)
        .await
        .is_err()
    {
        connector_task.abort();
    }
    let _ = remove_daemon_info();
    tracing::info!("connector daemon stopped");
    Ok(())
}
