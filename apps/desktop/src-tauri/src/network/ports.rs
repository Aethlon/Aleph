use serde::Serialize;

fn is_developer_port(port: u16) -> bool {
    matches!(port, 80 | 443 | 1313 | 4200 | 6006 | 8050 | 8501 | 8888 | 9999 | 3000..=3100 | 4000..=4100 | 5000..=5100 | 5173..=5200 | 8000..=8100 | 9000..=9100)
}

/// A single listening TCP port surfaced to the Ports panel, enriched with
/// the owning process so the UI can show more than a bare number (and offer
/// a "kill" action scoped to that PID).
#[derive(Debug, Clone, Serialize)]
pub struct PortEntry {
    pub port: u16,
    /// Owning process ID, when the platform can resolve it (always available
    /// on Windows via `GetExtendedTcpTable`; best-effort on Unix).
    pub pid: Option<u32>,
    /// Process name resolved via `sysinfo`, when `pid` is known.
    pub process_name: Option<String>,
}

/// Back-compat shape for existing callers that only want the bare port list.
pub async fn detect_localhost_ports() -> Result<Vec<u16>, String> {
    Ok(detect_localhost_ports_detailed()
        .await?
        .into_iter()
        .map(|e| e.port)
        .collect())
}

/// Listening dev ports with owning PID + process name, sorted by port.
pub async fn detect_localhost_ports_detailed() -> Result<Vec<PortEntry>, String> {
    #[cfg(windows)]
    let raw = windows::get_listening_ports()?;
    #[cfg(not(windows))]
    let raw = unix::get_listening_ports()?;

    let mut filtered: Vec<(u16, Option<u32>)> = raw
        .into_iter()
        .filter(|(p, _)| is_developer_port(*p))
        .collect();
    filtered.sort_unstable_by_key(|(p, _)| *p);
    filtered.dedup_by_key(|(p, _)| *p);

    // Resolve process names for any entries with a known PID. One `System`
    // refresh shared across all entries - cheaper than a refresh per row.
    let mut sys = sysinfo::System::new();
    let needs_names = filtered.iter().any(|(_, pid)| pid.is_some());
    if needs_names {
        sys.refresh_processes();
    }

    let entries = filtered
        .into_iter()
        .map(|(port, pid)| {
            let process_name = pid.and_then(|p| {
                sys.process(sysinfo::Pid::from(p as usize))
                    .map(|proc_| proc_.name().to_string())
            });
            PortEntry {
                port,
                pid,
                process_name,
            }
        })
        .collect();

    Ok(entries)
}

/// Kill the process bound to a detected dev port (used by the Ports panel's
/// "stop" action). Windows: `taskkill /F /T /PID` — matches the process-tree
/// kill pattern already used for PTY/agent processes elsewhere in the app.
/// Refuses PID 0/4 (System/Idle) as a safety guard against killing the OS.
pub fn kill_port_owner(pid: u32) -> Result<(), String> {
    if pid == 0 || pid == 4 {
        return Err("Refusing to kill a system process".to_string());
    }
    #[cfg(windows)]
    {
        let status = crate::proc::hidden_cmd("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("taskkill exited with status {:?}", status.code()))
        }
    }
    #[cfg(not(windows))]
    {
        let status = crate::proc::hidden_cmd("kill")
            .args(["-9", &pid.to_string()])
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("kill exited with status {:?}", status.code()))
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::ptr;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPTABLE_OWNER_PID, MIB_TCP_STATE_LISTEN, TCP_TABLE_OWNER_PID_ALL,
    };
    use windows_sys::Win32::Networking::WinSock::AF_INET;

    /// Returns `(port, Some(owning_pid))` for every LISTEN-state IPv4 TCP
    /// socket. `dwOwningPid` comes for free from `TCP_TABLE_OWNER_PID_ALL` —
    /// previously read from the table and discarded.
    pub fn get_listening_ports() -> Result<Vec<(u16, Option<u32>)>, String> {
        let mut size = 0;
        // First call to determine size
        unsafe {
            GetExtendedTcpTable(
                ptr::null_mut(),
                &mut size,
                1,
                AF_INET as u32,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            );
        }

        let mut buffer = vec![0u8; size as usize];
        let ret = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr() as *mut _,
                &mut size,
                1,
                AF_INET as u32,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };

        if ret != 0 {
            return Err(format!("GetExtendedTcpTable failed with {}", ret));
        }

        let table = unsafe { &*(buffer.as_ptr() as *const MIB_TCPTABLE_OWNER_PID) };
        let mut ports = Vec::new();

        for i in 0..table.dwNumEntries as usize {
            let entry = unsafe { *table.table.as_ptr().add(i) };
            if entry.dwState == MIB_TCP_STATE_LISTEN as u32 {
                // dwLocalPort is in network byte order (Big Endian)
                let port = u16::from_be(entry.dwLocalPort as u16);
                if port > 0 {
                    ports.push((port, Some(entry.dwOwningPid)));
                }
            }
        }

        Ok(ports)
    }
}

#[cfg(not(windows))]
mod unix {
    use std::fs::File;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// `/proc/net/tcp` exposes the owning inode, not the PID directly —
    /// resolving inode ? PID requires walking `/proc/*/fd`, which is more
    /// than this best-effort fallback needs. Returns `(port, None)` for the
    /// primary path and the bind-probe fallback; PID enrichment on Unix is a
    /// future improvement, not a blocker for the Ports panel to be useful.
    pub fn get_listening_ports() -> Result<Vec<(u16, Option<u32>)>, String> {
        if let Some(ports) = parse_proc_net_tcp() {
            Ok(ports.into_iter().map(|p| (p, None)).collect())
        } else {
            Ok(get_listening_ports_fallback()
                .into_iter()
                .map(|p| (p, None))
                .collect())
        }
    }

    fn parse_proc_net_tcp() -> Option<Vec<u16>> {
        let file = File::open("/proc/net/tcp").ok()?;
        let reader = BufReader::new(file);
        let mut ports = Vec::new();

        for line in reader.lines().skip(1) {
            if let Ok(line) = line {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 4 {
                    // Local address is at index 1: e.g. "0100007F:0050"
                    let local_addr = parts[1];
                    // Connection state is at index 3: e.g. "0A" (TCP_LISTEN)
                    let state = parts[3];

                    if state == "0A" {
                        if let Some(pos) = local_addr.find(':') {
                            let port_hex = &local_addr[pos + 1..];
                            if let Ok(port) = u16::from_str_radix(port_hex, 16) {
                                if !ports.contains(&port) {
                                    ports.push(port);
                                }
                            }
                        }
                    }
                }
            }
        }
        Some(ports)
    }

    fn get_listening_ports_fallback() -> Vec<u16> {
        let mut ports = Vec::new();
        let common_ports = vec![
            80, 443, 3000, 3001, 3002, 3003, 3004, 3005, 3006, 3007, 3008, 3009, 3010, 4000, 4200,
            5000, 5001, 5173, 5174, 5175, 5176, 7000, 8000, 8080, 8081, 8082, 8083, 8084, 8085,
            9000, 9001, 9002, 9090, 9229, 9999,
        ];
        for port in common_ports {
            if TcpListener::bind(format!("127.0.0.1:{}", port)).is_err() {
                ports.push(port);
            }
        }
        ports
    }
}
