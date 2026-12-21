## Summary

<!-- What does this PR change, and why? Link the issue it addresses. -->

## Testing

<!-- How was this verified? Paste key command output. -->

- [ ] Frontend: `npx tsc --noEmit`, `npm run lint`, `npm run test`, `npm run build` all clean (or N/A)
- [ ] Rust: `cargo check` clean from repo root (or N/A; note if `cargo test` could not run)
- [ ] Manual verification in the app (describe surface: ADE / IDE / CLI)

## Checklist

- [ ] Focused change — one concern, no unrelated refactors bundled in
- [ ] **No secrets** in code, tests, fixtures, screenshots or logs (no API keys, tokens, passwords, signing keys, real user data)
- [ ] `RELEASE_NOTES.md` entry added for user-visible changes (or N/A)
- [ ] Follows the UI style guide for frontend work (`docs/UI_STYLE_GUIDE.md`) — tokens, not hardcoded colours (or N/A)
- [ ] Commits signed off with DCO (`git commit -s`) — see CONTRIBUTING.md
- [ ] Docs updated where behaviour changed (or N/A)
