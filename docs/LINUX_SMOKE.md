# Linux smoke test (headless server + CLI)

`scripts/linux-smoke.sh` is the end-to-end smoke test for HARU's **headless**
Linux path. It builds `haru-server` and `haru-cli`, starts a real server, and
drives it over HTTP and SSE with a deterministic mock model provider.

## Scope

This test validates:

- the Linux build of `haru-server` and `haru-cli`;
- server startup with a temp data dir, a random API token and a mock provider;
- `GET /health` and `GET /readyz`;
- auth rejection (missing token and wrong token return 401);
- task creation, the agent loop, and the SSE event stream
  (`/v1/tasks/:id/events`);
- the Markdown artifact (`/v1/tasks/:id/artifact`) and the git checkpoint diff
  (`/v1/tasks/:id/diff`);
- cancellation of a running task and its terminal state;
- `haru-cli` connecting to the server (`status`, `tasks`, `task-artifact`,
  `task-diff`);
- graceful shutdown on `SIGTERM` (drain, exit 0).

It does **not** validate:

- the **Windows NSIS installer** - that is a Windows-only artifact and cannot
  be exercised on Linux;
- the **Tauri desktop GUI** - that would need WebKitGTK plus a virtual display
  (xvfb) and is not claimed here;
- real model providers - the test uses a local mock, never a real API key;
- the desktop agent window, Vanta, LSP, indexing or any other desktop-only
  subsystem.

The point is the opposite of an installer test: it proves the headless daemon
and the terminal client work on Linux, where the Windows installer cannot run.

## Requirements

- Linux (native, WSL, or a Linux container)
- `bash`, `cargo` (Rust toolchain), `python3`, `curl`, `git`

GitHub CI (`backend-linux-tests.yml`) runs this script on an Ubuntu runner
with exactly these tools.

## Running it

From the repository root on Linux:

```bash
bash scripts/linux-smoke.sh
```

Success ends with exactly:

```
LINUX SMOKE OK
```

### In WSL

```bash
wsl -d Ubuntu-24.04 -- bash -lc 'cd /mnt/c/path/to/HARU && bash scripts/linux-smoke.sh'
```

WSL works only if the Rust toolchain and the Linux build dependencies
(`libssl-dev`, `pkg-config`, `build-essential`, `python3`, `curl`, `git`) are
installed there.

### In CI

`.github/workflows/backend-linux-tests.yml` runs the script on the Ubuntu
runner after the backend unit tests.

## Environment knobs

| Variable | Default | Meaning |
| --- | --- | --- |
| `HARU_SMOKE_PROFILE` | `debug` | Cargo profile: `debug` or `release`. |
| `HARU_SMOKE_KEEP` | `0` | `1` keeps the temp dir (logs, artifact, diff, mock log) for inspection. |
| `CARGO_TARGET_DIR` | `<repo>/target` | Cargo target directory. |
| `RUSTUP_TOOLCHAIN` | unset | Set when a rustup install must not follow `rust-toolchain.toml`'s Windows GNU pin. The script falls back to the installed Linux toolchain automatically when it detects that case. |

The script only writes to a `mktemp -d` directory and a throwaway git repo
inside it. It does not touch the desktop app, the real `~/.haru` config, or any
provider key.

## Notes

- Ports are chosen dynamically (loopback only), so the test can run in
  parallel with other work.
- The mock provider is an OpenAI-compatible HTTP server embedded in the
  script. Its scripted turns are: a `write_file` tool call (which creates the
  checkpoint), a final answer, and a deliberately slow turn for the
  cancellation check.
- A failed run prints the server log tail and the mock log, and keeps the
  artifacts for debugging even without `HARU_SMOKE_KEEP=1`.
