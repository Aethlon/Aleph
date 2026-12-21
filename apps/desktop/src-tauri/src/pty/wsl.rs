use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WslDistro {
    pub name: String,
    pub wsl_version: u8,
    pub is_default: bool,
    pub state: String,
}

/// Discovers installed WSL distributions on Windows systems using `wsl.exe -l -v`.
pub fn list_wsl_distros() -> Vec<WslDistro> {
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
    #[cfg(target_os = "windows")]
    {
        let output = match crate::proc::hidden_cmd("wsl.exe")
            .args(["-l", "-v"])
            .output()
        {
            Ok(o) => o,
            Err(_) => return Vec::new(),
        };

        if !output.status.success() {
            return Vec::new();
        }

        // WSL output is UTF-16LE encoded on Windows
        let text = if output.stdout.starts_with(&[0xFF, 0xFE]) {
            let u16_slice: Vec<u16> = output.stdout[2..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&u16_slice)
        } else {
            String::from_utf8_lossy(&output.stdout).to_string()
        };

        let mut distros = Vec::new();
        for line in text.lines().skip(1) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            let is_default = trimmed.starts_with('*');
            let clean = trimmed.trim_start_matches('*').trim();
            let parts: Vec<&str> = clean.split_whitespace().collect();

            if parts.len() >= 3 {
                let name = parts[0].to_string();
                let state = parts[1].to_string();
                let wsl_version = parts[2].parse::<u8>().unwrap_or(2);

                distros.push(WslDistro {
                    name,
                    wsl_version,
                    is_default,
                    state,
                });
            }
        }
        distros
    }
}
