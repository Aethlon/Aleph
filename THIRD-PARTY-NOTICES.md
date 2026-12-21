# Third-Party Notices

Everything HARU vendors, links, or ports, with the licence that governs it.

Read this before redistributing HARU. Two obligations live here:

- **`mermaid-rs-renderer` is compiled into the shipped binary.** Its MIT
  notice must accompany any distributed copy or installer (full text in
  [`NOTICE`](NOTICE)).
- **The Graphify-derived graph subsystems are Apache-2.0 derivative works.**
  They require attribution and in-file change notices (full text in
  [`NOTICE`](NOTICE)).

HARU is licensed under MIT — see [`LICENSE`](LICENSE).

---

## 1. Compiled into the product

Vendored as a git submodule, but this one is a real build dependency.

| Component | Upstream | Pinned commit | Licence | Ships in binary |
|---|---|---|---|---|
| `mermaid-rs-renderer` (`mmdr`) | https://github.com/1jehuang/mermaid-rs-renderer | `7ff1196ed297c32a65a6b3cdc28f3ca3787fb65e` | MIT | **Yes** |

Declared twice in `apps/desktop/src-tauri/Cargo.toml` — as a workspace member (line 39) and
as a path dependency (line 46) — so it is statically linked into the `haru`
executable. Its own `LICENSE` lives inside the crate directory, which means it
is present in a git checkout but **absent from a distributed installer**. The
installer build must therefore copy `NOTICE` (and this file) alongside the
binary.

---

## 2. Derived from (ported, not vendored)

Not present as vendored source, but HARU's own Rust files are ports of this
project and inherit its terms.

| Component | Upstream | Pinned commit | Licence | Ships in binary |
|---|---|---|---|---|
| Graphify | https://github.com/Graphify-Labs/graphify | `00efd6e7969837ae4a9f11d8d504dcd3b20b09df` | Apache-2.0 (with portions retained under MIT, see `LICENSE-MIT` upstream) | **Yes** (ported into `apps/desktop/src-tauri/src/memory/graph/` and `crates/vanta-index/`) |

Graphify is dual-origin: the project is currently Apache-2.0, and its `NOTICE`
records that "Portions of this software were contributed under the MIT License
prior to the relicensing and remain available under those terms." HARU's Rust
ports were made from the Apache-2.0 relicensed sources, so **Apache-2.0 is the
operative licence for the ported code**; MIT continues to apply only to the
specific pre-relicensing contributions those ports were derived from.

Exact attribution text is in [`NOTICE`](NOTICE), reproduced verbatim from
Graphify's own `NOTICE`, plus the Apache-2.0 §4(d) statement that the files
were modified.

---

## 3. External engines invoked at runtime (not bundled)

These are separately installed local engines HARU can drive. Their executables
and models belong to the user's own installation; HARU neither vendors nor
redistributes their code.

| Component | Upstream | Licence | Bundled |
|---|---|---|---|
| Hex (`hex service --embedded`) | https://github.com/anomalyco/hex | MIT | **No** |

Hex is an optional local voice engine for dictation (Settings → Agent →
Dictation). HARU talks to it only over its documented, authenticated loopback
HTTP API; no Hex source is copied into this repository. Hex is MIT-licensed,
© 2026 Christopher Langton; any distribution that bundles Hex itself must carry
its MIT notice.

---

## 4. Reference checkouts — NOT dependencies

These are vendored **only to be read**. HARU does not link against them, does
not compile them, and does not redistribute their code. Their licences do not
attach to HARU's output.

| Path | Upstream | Pinned commit | Licence | Compiled? |
|---|---|---|---|---|
| `zed/` | https://github.com/zed-industries/zed | `f620cbc04e8855a38a822ce7cf19e9ed44b00808` | Apache-2.0 **and** GPL-3.0 (dual) | No — design reference |
| `opencode/` | https://github.com/anomalyco/opencode | `7565e03536d19e850f9996c407f9bf5e932b5f7a` | MIT | No — design reference |
| `firstmate/` | https://github.com/kunchenguid/firstmate | `cd73e75e02a1c1e74811b00c5ee08ffae8a59e1e` | MIT | No — design reference |
| `reference code/atrium/` | https://github.com/greerviau/atrium | `bdaf41ebbb57d1efd60ddea977bca0c5484ad119` | **None declared — all rights reserved** | No — design reference |
| `reference code/opencode/` | https://github.com/anomalyco/opencode | `1882c33827cf0ce5c948b69ab5a87ed8f6790cf8` | MIT | No — design reference |
| `reference code/pi/` | https://github.com/earendil-works/pi | `4279da1b7f27926216836393dc1a50bd6a2487b3` | MIT | No — design reference |
| `graphify/` | https://github.com/Graphify-Labs/graphify | `00efd6e7969837ae4a9f11d8d504dcd3b20b09df` | Apache-2.0 (+ MIT history) | No — but **ported from**, see §2 |

### Zed licensing, precisely

`zed/` ships **both** `LICENSE-APACHE` (Apache-2.0, "Copyright 2022 - 2025 Zed
Industries, Inc.") **and** `LICENSE-GPL` (GPL-3.0). Individual crates in the Zed
workspace are licensed under one or the other — this is a per-crate split, not a
repo-wide dual licence, so "Zed is Apache-2.0" is not a safe blanket statement.
Anyone porting from `zed/` must check the specific crate's own header.

Because `zed/` is **never linked or compiled** — it is read for theme tokens
and chrome concepts — neither licence attaches to HARU's output. Copying the
*idea* of a design token is not copying the licensed expression. See §5 for the
one place where that distinction was actually tested.

### Atrium licensing — open risk

`reference code/atrium/` has **no LICENSE file at any depth**, and its
`package.json` declares no `license` field. Absent a licence grant it is
all-rights-reserved by default, and there is no permission on record to copy
its source.

`docs/UI_STYLE_GUIDE.md:12-13` states HARU's shell techniques were "borrowed
from" `reference code/atrium/src/styles/`. This was checked against the
actual files:

- Atrium's `src/styles/app.css` defines 38 unique hex colours, all behind
  `--atrium-*`-prefixed custom properties (`--atrium-bg-base`,
  `--atrium-bg-surface`, `--atrium-border`, …).
- HARU's `apps/desktop/src/styles/tokens.css` defines 177 unique hex colours under
  a different, unprefixed vocabulary (`--bg-deep`, `--bg-surface`, `--bg-base`,
  `--text-main`, `--text-muted`, `--border`, …).
- The **only** shared hex value between the two files is `#000000`.
- Atrium's `src/styles/markdown.css` contains no hex colours at all (variables
  only).

**Assessment: low risk of verbatim copying, real risk of uncredited idea
borrowing.** What crossed over is the *architecture* — a three-step surface
ladder, floating dock cards, alpha overlay states — which is not protectable
expression, and is independently common IDE practice. What did not cross over
is any specific colour, spacing, or token value.

Residual exposure is narrow but not zero: (a) ideas are not copyrightable, but
a claim that HARU's tokens were "borrowed from" Atrium inverts the usual
burden and invites one; (b) if the checkout is ever treated as more than a
reference, or if any file is pasted, the position collapses. **Mitigation, not
done here:** reword `docs/UI_STYLE_GUIDE.md` to cite Atrium as *influential*
rather than *borrowed from*, and if the atrium dependency is dropped, drop the
citation with it. Flagging only — this file changes no code or doc prose.

---

## 5. Pin integrity

Every gitlink SHA was cross-checked against the submodule working tree's
`HEAD`. **Three do not match** — the working trees have been moved off the
pinned commit:

| Path | Pinned (index) | Working-tree `HEAD` | Status |
|---|---|---|---|
| `crates/mermaid-rs-renderer` | `7ff1196e…` | `7ff1196e…` | match |
| `reference code/atrium` | `bdaf41eb…` | `bdaf41eb…` | match |
| `reference code/opencode` | `1882c338…` | `1882c338…` | match |
| `reference code/pi` | `4279da1b…` | `4279da1b…` | match |
| `graphify` | `00efd6e7…` | *(checkout absent)* | unverifiable — SHA confirmed to exist upstream (2026-08-01) |
| `zed` | `f620cbc0…` | `3135cdf8…` | **MISMATCH** |
| `opencode` | `7565e035…` | `36b20537…` | **MISMATCH** |
| `firstmate` | `cd73e75e…` | `07450b92…` | **MISMATCH** |

The mismatches are not a licence problem — the licences of all three are
recorded above and are unaffected by commit. They mean a fresh
`git submodule update --init` will check out different code than a developer
currently has on disk. That is the *intended* behaviour of pinning; the
working trees were simply advanced without re-pinning. Whoever reconciles this
should run `git submodule update --init --recursive` and re-verify the rows
above, or deliberately re-pin to the newer commits.

---

## 6. Not third-party

Rust crates pulled from crates.io and npm packages from the registry are
governed by their own manifests and are out of scope for this file. When HARU
publishes a beta, generate that inventory from the resolved lockfiles
(`Cargo.lock`, `apps/desktop/package-lock.json`) — HARU does not currently
carry a licence-audit script for it.
