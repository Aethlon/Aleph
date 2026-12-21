//! Standalone CLI entrypoints. The library surface lives in the crate root.

pub mod args;
pub mod commands;
pub mod daemon;
pub mod doctor;
pub mod ipc;

use clap::Parser;
use tracing_subscriber::EnvFilter;

use crate::error::Result;
use args::{Cli, Command};

pub async fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Login {
            relay,
            name,
            token_stdin,
            credential_stdin,
        } => commands::cmd_login(cli.json, relay, name, token_stdin, credential_stdin).await,
        Command::Run { ipc_port } => {
            let filter = EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("aethlon_connect=info"));
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::io::stderr)
                .with_target(false)
                .try_init();
            commands::cmd_run(ipc_port).await
        }
        Command::Expose { port, name, detach } => {
            commands::cmd_expose(cli.json, port, name, detach).await
        }
        Command::List => commands::cmd_list(cli.json).await,
        Command::Status => commands::cmd_status(cli.json).await,
        Command::Inspect { tunnel_id } => commands::cmd_inspect(cli.json, &tunnel_id).await,
        Command::Close { tunnel_id } => commands::cmd_close(cli.json, &tunnel_id).await,
        Command::Doctor { port } => commands::cmd_doctor(cli.json, port).await,
        Command::Logout => commands::cmd_logout(cli.json).await,
    }
}
