//! Writes (or checks) the generated TypeScript contract module.
//!
//! ```text
//! cargo run -p haru-protocol --bin generate-contracts
//! cargo run -p haru-protocol --bin generate-contracts -- --check
//! cargo run -p haru-protocol --bin generate-contracts -- --out path/to/index.ts
//! ```
//!
//! Run through `scripts/generate-contracts.mjs` (or `npm run contracts` once the
//! root alias is wired). Exits non-zero when `--check` finds a diff.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use haru_protocol::contracts;

const DEFAULT_RELATIVE_OUT: &str = "apps/desktop/src/packages/contracts/generated/index.ts";

fn repo_root() -> PathBuf {
    // CARGO_MANIFEST_DIR is <repo>/crates/haru-protocol, two levels below the
    // repository root.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

fn main() -> ExitCode {
    let mut check = false;
    let mut out: Option<PathBuf> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--out" => match args.next() {
                Some(path) => out = Some(PathBuf::from(path)),
                None => {
                    eprintln!("generate-contracts: --out needs a path");
                    return ExitCode::FAILURE;
                }
            },
            "--help" | "-h" => {
                println!("usage: generate-contracts [--check] [--out <path>]");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("generate-contracts: unknown argument {other:?}");
                return ExitCode::FAILURE;
            }
        }
    }

    let out = out.unwrap_or_else(|| repo_root().join(DEFAULT_RELATIVE_OUT));
    let generated = contracts::typescript();

    if check {
        let existing = match std::fs::read_to_string(&out) {
            Ok(existing) => existing,
            Err(err) => {
                eprintln!(
                    "generate-contracts: cannot read {} for --check: {err}",
                    out.display()
                );
                return ExitCode::FAILURE;
            }
        };
        // Git may check the file out with CRLF on Windows; the contract is LF.
        let existing = existing.replace("\r\n", "\n");
        if existing == generated {
            println!("generate-contracts: {} is up to date", out.display());
            return ExitCode::SUCCESS;
        }
        eprintln!(
            "generate-contracts: {} is stale; re-run without --check",
            out.display()
        );
        return ExitCode::FAILURE;
    }

    if let Some(parent) = out.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            eprintln!(
                "generate-contracts: cannot create {}: {err}",
                parent.display()
            );
            return ExitCode::FAILURE;
        }
    }
    if let Err(err) = std::fs::write(&out, generated) {
        eprintln!("generate-contracts: cannot write {}: {err}", out.display());
        return ExitCode::FAILURE;
    }
    println!("generate-contracts: wrote {}", out.display());
    ExitCode::SUCCESS
}
