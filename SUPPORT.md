# Support

HARU is pre-1.0 (0.1.0) and maintained by a small team on a best-effort basis.
Here is where to ask what — and what never to post publicly.

## Where to ask

| Question | Where |
|---|---|
| "How do I …?", usage help, feature discussion | [GitHub Discussions](https://github.com/Aethlon/Aleph/discussions) |
| A bug you can reproduce | [Bug report issue](.github/ISSUE_TEMPLATE/bug_report.yml) |
| A feature idea | [Feature request issue](.github/ISSUE_TEMPLATE/feature_request.yml) |
| A security vulnerability | **[Private — see SECURITY.md](SECURITY.md)**. Never a public issue. |
| Contribution setup | [CONTRIBUTING.md](CONTRIBUTING.md) |

Before asking, check the [documentation](docs/) — especially
[`docs/FUNCTIONAL_CHECKLIST.md`](docs/FUNCTIONAL_CHECKLIST.md) (what each
subsystem does and how to test it) and
[`docs/UI_STYLE_GUIDE.md`](docs/UI_STYLE_GUIDE.md) for frontend work. Search
existing issues and discussions first; duplicates slow everyone down.

## What to include in a bug report

- HARU version or commit, OS/platform, and whether you were on the ADE
  (agent window) or IDE surface.
- Minimal reproduction steps.
- **Redacted** logs — strip API keys, tokens, passwords, absolute user paths,
  prompts and file contents.

## What NOT to report publicly

- **Secrets of any kind**: provider API keys, database passwords, SSH
  credentials, pairing tokens, the updater signing key. If you pasted one
  into a public issue by mistake, rotate it immediately and tell a maintainer
  privately.
- **Vulnerabilities and exploits** — use the private reporting path in
  [`SECURITY.md`](SECURITY.md).
- **Private code or data**: crashes involving your own proprietary code should
  be reduced to a minimal example before posting; never attach real projects,
  databases or conversation history.
- Support requests for older preview builds — post against the latest
  `master` instead.

## Expectations

There is no support SLA. Questions and issues are answered as maintainer time
allows. For anything beyond that, please limit yourself to the channels above;
unsolicited private messages to maintainers about product support may not be
answered.
