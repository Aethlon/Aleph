//! Command-line argument definitions.

use clap::{Parser, Subcommand};

use crate::config::DEFAULT_IPC_PORT;

#[derive(Parser, Debug)]
#[command(
    name = "aethlon-connect",
    version,
    about = "Aethlon Connect — lightweight authenticated reverse tunnel connector",
    long_about = "Connects explicitly approved localhost services to an Aethlon Connect relay over an outbound WSS connection. Run `aethlon-connect login` once, then `aethlon-connect run` in the foreground or as a systemd user service."
)]
pub struct Cli {
    /// Print machine-readable JSON (where supported)
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Enroll this device with a relay using a one-time enrollment token
    Login {
        /// Relay origin, e.g. https://relay.aethlon.xyz
        #[arg(long)]
        relay: Option<String>,
        /// Device name shown in the relay's device list
        #[arg(long)]
        name: Option<String>,
        /// Read the enrollment token from stdin instead of prompting without echo
        #[arg(long)]
        token_stdin: bool,
        /// Read an Aleph-issued device credential JSON object from stdin
        #[arg(long)]
        credential_stdin: bool,
    },
    /// Run the connector daemon and its protected local IPC endpoint
    Run {
        /// Loopback IPC port used by CLI commands
        #[arg(long, default_value_t = DEFAULT_IPC_PORT)]
        ipc_port: u16,
    },
    /// Expose an explicitly approved local port and wait until Ctrl+C (or use --detach)
    Expose {
        /// Loopback port on this machine, e.g. 3000
        #[arg(long)]
        port: u16,
        /// Optional label for the tunnel
        #[arg(long)]
        name: Option<String>,
        /// Register the tunnel and exit instead of waiting for Ctrl+C
        #[arg(long)]
        detach: bool,
    },
    /// List tunnels registered by this connector
    List,
    /// Show connector connection status
    Status,
    /// Show one tunnel
    Inspect {
        /// Tunnel identifier, e.g. demo-x7k2
        tunnel_id: String,
    },
    /// Close a tunnel
    Close {
        /// Tunnel identifier, e.g. demo-x7k2
        tunnel_id: String,
    },
    /// Diagnose DNS, TLS, relay, credential, WebSocket, local service and tunnel authorization
    Doctor {
        /// Also check reachability of this local port
        #[arg(long)]
        port: Option<u16>,
    },
    /// Stop the daemon if running and delete local credentials and cached state
    Logout,
}
