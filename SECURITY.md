# Security Policy

## Reporting a vulnerability

**Do not open a public issue for a security vulnerability.** HARU handles user
code, provider credentials, SSH profiles and local databases, so a public
exploit report can put users at risk before a fix exists.

Report privately through GitHub's
[Private Vulnerability Reporting](https://github.com/Aethlon/Aleph/security/advisories/new)
("Report a vulnerability" under the repository's Security tab). If private
reporting is unavailable, contact a maintainer privately instead of filing a
public issue.

Please include:

- Affected component (agent harness, host boundary, remote daemon, provider
  auth, editor, CLI, …) and HARU version or commit.
- Reproduction steps or a proof of concept, **redacted** — never paste real
  API keys, tokens, passwords, signing keys, or user data.
- Impact: what an attacker gains, and what (if anything) they must already
  control.

Maintainers will acknowledge reports promptly and to coordinate a disclosure
timeline with the reporter; HARU is pre-1.0 with a small team, so response is
best-effort rather than SLA-bound.

## Supported versions

HARU is **pre-1.0 (0.1.0)**. Only the latest `master` (and the most recent
preview build derived from it) receives security fixes. There is no support
window for older preview builds; upgrade to the newest build if you are
evaluating HARU at all.

| Version | Supported |
|---|---|
| `master` / latest preview | ✅ security fixes |
| Older preview builds | ❌ upgrade |

## Handling notes for users and contributors

- **Never commit secrets.** Provider API keys, database passwords, SSH
  credentials and the Tauri updater (minisign) private key live outside the
  repo (OS app-data store, encrypted at rest). `*.key`, `.tauri/` and `.env`
  are git-ignored — keep it that way, and never paste these into an issue,
  PR or screenshot.
- **Remote access is loopback-only by design.** The daemon binds `127.0.0.1`;
  exposing it beyond that is the user's tunnel's responsibility. Reports about
  "no TLS on loopback" should explain how the additional exposure is reached
  before it is treated as a vulnerability.
- **Redact logs** before attaching them anywhere public: strip paths, tokens,
  prompts and file contents you would not publish.

## Disclosure

Once a fix is released, HARU will publish a security advisory crediting the
reporter (unless they prefer anonymity). Exploit details stay private until
the fix is public.
