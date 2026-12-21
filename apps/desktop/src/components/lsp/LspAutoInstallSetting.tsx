// The auto-install setting, in the place a user looks for settings.
//
// It is a setting rather than a flag because the thing it controls is not
// neutral: HARU downloads a language server on the user's behalf. Two rules
// make that acceptable, and both are stated on screen rather than in a comment
// here.
//
//  * the download goes to `~/.haru/lsp/` and nowhere else, which is why the
//    default is on;
//  * a server that can only be installed into the user's *global* npm prefix is
//    never automatic. That recipe rewrites an installation the user did not ask
//    HARU to touch, so it gets a button and the command, on this panel and in
//    the project context strip. An npm server HARU has a private recipe for is
//    automatic, because the prefix is the difference and nothing outside
//    `~/.haru/lsp/` is touched either way.
//
// The per-language list below the toggle is the other half of the design: a
// language whose automatic attempt is spent is a *visible* state with a Retry,
// not a silent permanent skip. The reference implementation has no such state
// — its process-wide `AtomicBool` fires once and never offers again.

import { useCallback, useEffect, useState } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import { motion } from 'framer-motion';
import {
  ArrowClockwiseIcon as Refresh01Icon,
  DownloadSimpleIcon as Download04Icon,
  StackIcon as ServerStack01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
} from '@phosphor-icons/react';
import { useLspSettings, lspAutoInstallFor } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { useLspStore, rearmInstall as retryInstall } from '../../lib/lsp/lspStore';
import { classifyServerKind, isInstallInFlight, npmSourceFor, type LspInstallState, type LspNpmIndex } from '../../lib/lsp/autoInstall';
import { supportForLanguage } from '../../lib/lsp/support';
import { requestLspAgentSetup } from '../../lib/lsp/agentSetup';
import { fetchLspRuntimeInfo, fetchManagedCatalog, type LspRuntimeInfo } from '../../lib/lsp/installRuntime';
import { lspInstallServer, subscribeLspInstallProgress } from '../../lib/api/lspAdmin';
import { Section, F } from '../settings/shared';
import { Loader } from '../../packages/motion';

const EASE = { duration: 0.2, ease: [0.16, 1, 0.3, 1] as const };

function Toggle({ on, onChange, label }: { on: boolean; onChange: () => void; label: string }) {
  return (
    <button
      type="button"
      onClick={onChange}
      aria-pressed={on}
      aria-label={label}
      data-testid="lsp-autoinstall-toggle"
      style={{
        width: 34, height: 20, borderRadius: 'var(--radius-pill)', border: 'none',
        cursor: 'pointer', padding: 2,
        display: 'flex', alignItems: 'center', justifyContent: on ? 'flex-end' : 'flex-start',
        background: on ? 'var(--success)' : 'var(--bg-active)',
        transition: 'background 0.2s cubic-bezier(0.16,1,0.3,1)',
      }}
    >
      <motion.span
        initial={false}
        transition={EASE}
        style={{ width: 16, height: 16, borderRadius: 'var(--radius-pill)', background: 'var(--bg-base)' }}
      />
    </button>
  );
}

function ghostButton() {
  return {
    display: 'inline-flex', alignItems: 'center', gap: 6,
    background: 'none', border: 'none', cursor: 'pointer',
    color: 'var(--text-main)', fontSize: 'var(--font-xs)', fontFamily: F.sans,
    padding: '4px 0', flexShrink: 0,
  } as const;
}

/**
 * One language: what HARU decided, and the single action that moves it on.
 *
 * `package-manager` and `toolchain` rows get the one-click recipe, because that
 * recipe rewrites a global installation and clicking is the permission. Every
 * other kind re-arms the auto-install latch instead — that is the deliberate
 * retry the reference implementation has no way to express.
 *
 * `privateNpm` is what keeps the second group honest. Without it every npm
 * language classifies `package-manager` here and the row offers an "Install"
 * that runs `npm install -g` on a server HARU is now willing to fetch into its
 * own directory — the exact machine mutation the automatic path exists to avoid,
 * offered by the button that is supposed to be the safe one.
 */
function InstallRow({ state, managedIds, privateNpm }: {
  state: LspInstallState;
  managedIds: ReadonlySet<string> | null;
  privateNpm: LspNpmIndex | null;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The base project for an ephemeral worktree; the worktree itself is not a
  // project key, so its preferences would otherwise be a throwaway override.
  const projectPath =
    useHaruStore((s) => s.currentProject?.policyRoot ?? s.currentProject?.path) ?? '';
  const support = supportForLanguage(state.id);
  const kind = support
    ? classifyServerKind({
        languageId: state.id,
        command: support.command,
        autoInstallable: support.autoInstallable,
        installCommand: support.installCommand,
        prerequisites: support.prerequisites,
        managedLanguageIds: managedIds ?? undefined,
        privateNpm: npmSourceFor(privateNpm, state.id),
      })
    : 'manual';
  const oneClick = kind === 'package-manager' || kind === 'toolchain';

  const run = useCallback(async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    let unlisten: (() => void) | undefined;
    try {
      if (oneClick) {
        unlisten = await subscribeLspInstallProgress(() => {});
        await lspInstallServer(state.id);
      } else {
        await retryInstall(state.id);
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      unlisten?.();
      setBusy(false);
    }
  }, [busy, oneClick, state.id]);

  const inFlight = isInstallInFlight(state.phase);
  const reason = state.error ?? '';

  return (
    <div
      data-testid="lsp-install-row"
      data-language={state.id}
      style={{
        display: 'flex', alignItems: 'flex-start', gap: 12,
        padding: '10px 12px', borderRadius: 'var(--radius-input)',
        background: 'var(--bg-base)', boxShadow: 'var(--dock-ring)',
      }}
    >
      <span style={{ color: 'var(--text-dim)', flexShrink: 0, marginTop: 1 }}>
        <PhosphorIcon icon={ServerStack01Icon} size={13} strokeWidth={1.5} color="currentColor" />
      </span>
      <div style={{ flex: 1, minWidth: 0 }}>
        <div style={{ fontSize: 'var(--font-xs)', fontFamily: F.mono, color: 'var(--text-main)' }}>
          {support?.command || state.id}
        </div>
        <div
          data-testid="lsp-install-reason"
          style={{ fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-muted)', lineHeight: 1.5, marginTop: 2 }}
        >
          {inFlight ? 'Downloading into ~/.haru/lsp…' : reason}
        </div>
        {error && (
          <div style={{ fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--error)', marginTop: 2 }}>
            {error}
          </div>
        )}
        {!oneClick && support && support.installCommand.length > 0 && (
          <div style={{ fontSize: 'var(--font-3xs)', fontFamily: F.mono, color: 'var(--text-dim)', marginTop: 3, wordBreak: 'break-all' }}>
            {support.installCommand.join(' ')}
          </div>
        )}
      </div>
      {projectPath && support && support.installBinary && (
        <button
          type="button"
          onClick={() => requestLspAgentSetup({
            label: support.label,
            languageId: support.languageId,
            server: support.installBinary,
            command: support.command,
            args: support.args,
            fileExtensions: support.fileExtensions,
            installLine: support.installCommand.join(' '),
          })}
          title={`Ask the agent to install ${support.installBinary} and add it to this project's .haru/lsp.json`}
          style={{ ...ghostButton(), color: 'var(--text-dim)' }}
          onMouseEnter={(e) => { e.currentTarget.style.color = 'var(--accent)'; }}
          onMouseLeave={(e) => { e.currentTarget.style.color = 'var(--text-dim)'; }}
        >
          <PhosphorIcon icon={CommentAdd01Icon} size={13} strokeWidth={1.5} color="currentColor" />
          Agent
        </button>
      )}
      <button
        type="button"
        onClick={() => void run()}
        disabled={busy || inFlight}
        data-testid={oneClick ? 'lsp-install-oneclick' : 'lsp-install-retry'}
        style={{ ...ghostButton(), opacity: busy || inFlight ? 0.6 : 1 }}
        onMouseEnter={(e) => { e.currentTarget.style.color = 'var(--accent)'; }}
        onMouseLeave={(e) => { e.currentTarget.style.color = 'var(--text-main)'; }}
      >
        {busy || inFlight ? (
          <Loader size={3} />
        ) : (
          <PhosphorIcon
            icon={oneClick ? Download04Icon : Refresh01Icon}
            size={13}
            strokeWidth={1.5}
            color="currentColor"
          />
        )}
        {oneClick ? 'Install' : 'Retry'}
      </button>
    </div>
  );
}

/**
 * The section. Reads the setting for the project the current workspace inherits
 * from — the store keys the override by project path, and an ephemeral worktree
 * resolves to its base project (`policyRoot`) — and lists the languages whose
 * install did not settle, so a spent latch is something the user can see and
 * re-arm.
 */
export default function LspAutoInstallSetting() {
  const fallback = useLspSettings((s) => s.lspAutoInstall);
  const byProject = useLspSettings((s) => s.lspAutoInstallByProject);
  const setLspAutoInstall = useLspSettings((s) => s.setLspAutoInstall);
  // `policyRoot` is the base project for a worktree checkout. Reading and
  // writing the base key keeps this row consistent with what the worktree
  // actually inherits; a worktree-only override would do nothing.
  const projectPath = useHaruStore((s) => s.currentProject?.policyRoot ?? s.currentProject?.path);
  const inheritedPolicy = useHaruStore((s) => Boolean(s.currentProject?.policyRoot));
  const installs = useLspStore((s) => s.installs);
  const privateNpm = useLspStore((s) => s.privateNpm);
  const [runtime, setRuntime] = useState<LspRuntimeInfo | null>(null);
  const [managedIds, setManagedIds] = useState<ReadonlySet<string> | null>(null);

  const on = lspAutoInstallFor({ lspAutoInstall: fallback, lspAutoInstallByProject: byProject }, projectPath);

  useEffect(() => {
    let alive = true;
    void fetchLspRuntimeInfo().then((info) => { if (alive) setRuntime(info); });
    void fetchManagedCatalog().then((ids) => { if (alive) setManagedIds(ids); });
    return () => { alive = false; };
  }, []);

  const pending = [...installs.values()].filter(
    (s) => s.phase === 'NotInstalled' || s.phase === 'Failed' || isInstallInFlight(s.phase),
  );

  return (
    <Section title="Automatic installation">
      <div style={{ display: 'flex', flexDirection: 'column', gap: 12, maxWidth: 640 }}>
        <div
          style={{
            display: 'flex', alignItems: 'flex-start', gap: 12,
            padding: '10px 12px', borderRadius: 'var(--radius-input)',
            background: 'var(--bg-base)', boxShadow: 'var(--dock-ring)',
          }}
        >
          <div style={{ flex: 1, minWidth: 0 }}>
            <div style={{ fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-main)' }}>
              Install missing language servers automatically
            </div>
            <div style={{ fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-muted)', lineHeight: 1.55, marginTop: 2 }}>
              When a project uses a language whose language server is missing, Aleph downloads a
              managed copy into <code style={{ fontFamily: F.mono }}>~/.haru/lsp/</code> and runs it on
              its own private Node. Nothing outside that directory is changed.
            </div>
            <div style={{ fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-dim)', lineHeight: 1.55, marginTop: 4 }}>
              An npm server whose install would land in your global installation is never installed
              this way — that would rewrite it, so it gets an Install button and the exact command
              instead.
              {projectPath
                ? inheritedPolicy
                  ? ' This choice applies to the base project; this worktree inherits it.'
                  : ' This choice applies to this project.'
                : ' This choice applies to every project.'}
            </div>
          </div>
          <Toggle
            on={on}
            label="Install missing language servers automatically"
            onChange={() => setLspAutoInstall(!on, projectPath ?? null)}
          />
        </div>

        <div style={{ fontSize: 'var(--font-2xs)', fontFamily: F.mono, color: 'var(--text-dim)' }}>
          Managed Node:{' '}
          {runtime === null
            ? 'checking…'
            : runtime.installed && runtime.verified
              ? `${runtime.nodeVersion} (verified) — ${runtime.nodePath}`
              : runtime.installed
                ? `${runtime.nodeVersion || 'installed'} — not verified yet`
                : 'not installed yet — Aleph fetches its own on the first managed download'}
        </div>

        {pending.length > 0 && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            {pending.map((state) => (
              <InstallRow key={state.id} state={state} managedIds={managedIds} privateNpm={privateNpm} />
            ))}
          </div>
        )}
      </div>
    </Section>
  );
}
