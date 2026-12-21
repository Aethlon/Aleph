//! Fails when the checked-in TypeScript contracts differ from the emitter.
//!
//! This is the `cargo test` half of the no-drift check; the script half is
//! `scripts/generate-contracts.mjs --check`.

use std::path::Path;

#[test]
fn checked_in_contracts_match_the_generator() {
    // CARGO_MANIFEST_DIR is <repo>/crates/haru-protocol, two levels below root.
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("apps/desktop/src/packages/contracts/generated/index.ts");
    let checked_in = std::fs::read_to_string(&path).unwrap_or_else(|err| {
        panic!(
            "cannot read {}: {err}; run `node scripts/generate-contracts.mjs`",
            path.display()
        )
    });
    let checked_in = checked_in.replace("\r\n", "\n");
    assert_eq!(
        checked_in,
        haru_protocol::typescript(),
        "generated contracts are stale; run `node scripts/generate-contracts.mjs`"
    );
}
