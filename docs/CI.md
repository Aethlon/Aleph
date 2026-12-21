# CI and the Rust test baseline

## Workflows

| Workflow | Runner | What it runs |
|---|---|---|
| `frontend-checks.yml` | ubuntu | `npx tsc --noEmit`, `npm run lint`, `npm run test`, `npm run build` in `apps/desktop/` |
| `backend-linux-tests.yml` | ubuntu | `cargo test -p haru --lib`, changed-file rustfmt, Clippy and `cargo check`, Linux smoke test |
| `backend-windows-tests.yml` | windows-latest (GNU) | changed-file rustfmt, Clippy, `cargo check`, `cargo test -p haru --lib` on the pinned Windows GNU toolchain |

All workflows are triggered by pull requests, pushes to `main`/`master`, and
manual dispatch. No secrets are required.

## Toolchain pin

`rust-toolchain.toml` pins `1.95.0-x86_64-pc-windows-gnu` because the verified
HARU development host is Windows with the GNU toolchain, and rustup's default
host there is MSVC (which has no working linker in this environment). A
toolchain file overrides the user's default, so the host is part of the pin.
Other hosts must set `RUSTUP_TOOLCHAIN` to their own 1.95.0 toolchain instead
of editing the file; the Linux CI job does exactly that for every Rust step.

## Windows Common Controls manifest

The Tauri-linked dependency tree imports `TaskDialogIndirect` from
`comctl32.dll`. Windows resolves that DLL to the Common Controls v5 assembly
unless the executable's manifest requests v6, and v5 does not export the
symbol, so the process exits with `STATUS_ENTRYPOINT_NOT_FOUND`
(`0xC0000139`) before `main`.

`apps/desktop/src-tauri/haru.rc` + `apps/desktop/src-tauri/haru.manifest` embed one v6 manifest into every
binary-like target (`cargo:rustc-link-arg`), including the lib unit-test
harness. `apps/desktop/src-tauri/build.rs` also disables `tauri-build`'s own manifest so each
executable has exactly one `RT_MANIFEST`. `windres` is used on GNU, `rc.exe` on
MSVC.

Verification on the Windows GNU host:

```powershell
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml -p haru --lib --no-run
```

## Formatting baseline

The tree has pre-existing rustfmt debt in nearly every crate. A strict
`cargo fmt --all -- --check` would fail every PR, so
`scripts/ci-rustfmt-changed.mjs` runs the real check and fails only for files
changed by the PR. Existing debt is printed as advisory output. Use
`cargo fmt --all` in `apps/desktop/src-tauri/` before committing Rust changes.
