// Project context strip for the files panel.
//
// The per-file surfaces (breadcrumbs, the document outline) legitimately need a
// URI, so they stay lazy. These rows do not: indexing, the repo scan, the
// language servers and workspace symbols are all project-level. Until they were
// surfaced here, opening a project showed an inert file tree and the editor's
// context only appeared after the user clicked a file - the language servers
// were started by the first file of each language, the Problems panel filled
// from their diagnostics, and `set_active_file` was never called at all.
//
// Lives beside `OutlinePanel.tsx` rather than inside it: this module needs the
// stores and the LSP client, and OutlinePanel deliberately imports neither (see
// `__tests__/symbolChainAtLine.test.ts`, which keeps monaco out of its graph).
import { useCallback, useState, type ReactNode } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  ArrowRightIcon as ArrowRight01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  CopyIcon as Copy01Icon,
  DownloadSimpleIcon as Download01Icon,
  ArrowClockwiseIcon as Refresh01Icon,
  MagnifyingGlassIcon as Search01Icon,
  CheckIcon as Tick01Icon,
} from '@phosphor-icons/react';
import { useWorkspaceSymbols, type ProjectContextState } from '../../hooks/useProjectContext';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { explainMissingServer, hasSomethingToSay } from '../../lib/lsp/missing';
import { supportForLanguage } from '../../lib/lsp/support';
import { requestLspAgentSetup } from '../../lib/lsp/agentSetup';
import { npmSourceFor } from '../../lib/lsp/autoInstall';
import { useLspStore } from '../../lib/lsp/lspStore';
import { lspInstallPrivate, lspInstallServer } from '../../lib/api/lspAdmin';
import { Loader } from '../../packages/motion';

function Row({
  children,
  tone = 'muted',
}: {
  children: ReactNode;
  tone?: 'muted' | 'error' | 'ok';
}) {
  const color = tone === 'error' ? 'var(--error)' : tone === 'ok' ? 'var(--text-main)' : 'var(--text-dim)';
  return (
    <div
      style={{
        display: 'flex', alignItems: 'center', gap: 8,
        padding: `0 var(--row-pad-x)`, minHeight: 'var(--row-h)',
        fontSize: 'var(--font-xs)', color, lineHeight: 1.4,
      }}
    >
      <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
        {children}
      </span>
    </div>
  );
}

/** A row that is working, not a spinner: the opencode v2 three-dot pulse. */
function WorkingRow({ label }: { label: string }) {
  return (
    <Row>
      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, width: '100%' }}>
        <Loader variant="dots" size={3} gap={2} style={{ color: 'var(--accent)' }} />
        <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis' }}>{label}</span>
      </span>
    </Row>
  );
}

function ActionButton({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      title={label}
      aria-label={label}
      style={{
        display: 'flex', alignItems: 'center', justifyContent: 'center',
        width: 24, height: 24, flexShrink: 0, padding: 0,
        border: 'none', borderRadius: 5,
        background: 'transparent', color: 'var(--text-muted)',
        cursor: 'pointer',
        transition: 'background 0.12s ease, color 0.12s ease',
      }}
      onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--overlay-hover)'; e.currentTarget.style.color = 'var(--text-main)'; }}
      onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; e.currentTarget.style.color = 'var(--text-muted)'; }}
    >
      <PhosphorIcon icon={Refresh01Icon} size={14} strokeWidth={1.5} color="currentColor" />
    </button>
  );
}

function n(value: number): string {
  return value.toLocaleString('en-US');
}

/** Workspace-symbol search: the project-level query, no file open required. */
function ProjectSymbols() {
  const [query, setQuery] = useState('');
  const { symbols, loading, error, searched } = useWorkspaceSymbols(query);

  // The editor mounts asynchronously after the tab becomes active, so the jump
  // is dispatched once the open resolves - the same handshake the problems panel
  // and the outline use.
  const openAt = useCallback(async (path: string, line: number, character: number) => {
    if (!path) return;
    try {
      await useStore.getState().openFile(path);
    } catch {
      return;
    }
    window.dispatchEvent(new CustomEvent('haru:goto-line', {
      detail: { path, line: line + 1, column: character + 1 },
    }));
  }, []);

  return (
    <div style={{ padding: '2px 0 4px' }}>
      <div
        style={{
          display: 'flex', alignItems: 'center', gap: 6,
          margin: '0 10px 4px', padding: '3px 6px',
          borderRadius: 6, background: 'var(--bg-base)',
          boxShadow: 'inset 0 0 0 1px var(--border)',
          color: 'var(--text-muted)',
        }}
      >
        <PhosphorIcon icon={Search01Icon} size={14} strokeWidth={1.5} color="currentColor" style={{ flexShrink: 0 }} />
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Find a symbol in this project"
          aria-label="Find a symbol in this project"
          spellCheck={false}
          autoComplete="off"
          style={{
            flex: 1, minWidth: 0, border: 'none', outline: 'none', background: 'transparent',
            fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-sans)', color: 'var(--text-main)',
          }}
        />
        {loading && <Loader variant="dots" size={3} gap={2} style={{ color: 'var(--accent)' }} />}
      </div>

      {query.trim().length > 0 && query.trim().length < 2 && (
        <Row>Type at least two characters.</Row>
      )}
      {query.trim().length >= 2 && !loading && (
        error ? (
          <Row tone="error">{error}</Row>
        ) : symbols.length === 0 ? (
          <Row tone={searched === 0 ? 'error' : 'muted'}>
            {searched === 0
              ? 'No language server can search symbols in this project.'
              : 'No symbols match that name.'}
          </Row>
        ) : (
          <div style={{ marginBottom: 4 }}>
            <Row tone="ok">
              <span className="haru-badge">{n(symbols.length)}</span>
              <span>symbol{symbols.length === 1 ? '' : 's'} in this project</span>
            </Row>
            {symbols.slice(0, 40).map((s, i) => (
              <button
                key={`${s.uri}:${s.line}:${i}`}
                type="button"
                className="haru-row"
                title={s.container ? `${s.name} — ${s.container}` : s.path}
                onClick={() => void openAt(s.path, s.line, s.character)}
              >
                <span className="haru-row-label haru-row-label-mono">{s.name}</span>
                <span className="haru-row-meta">{s.container || s.path.split(/[\\/]/).pop()}</span>
              </button>
            ))}
          </div>
        )
      )}
    </div>
  );
}

/**
 * One language whose server is not installed, with the thing that fixes it.
 *
 * A row rather than the full panel: this is a dense strip, and the sentence plus
 * the command is what makes the state actionable without opening anything.
 */
function MissingServerRow({ ext }: { ext: string }) {
  const explanation = explainMissingServer(ext);
  const canInstall = explanation.autoInstallable && explanation.installCommand.length > 0;
  const support = supportForLanguage(explanation.languageId);
  const projectPath = useHaruStore((s) => s.currentProject?.path) ?? '';
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);

  const install = async () => {
    if (!canInstall || busy) return;
    setBusy(true);
    try {
      // Same destination rule as Settings: a language with a private recipe is
      // installed into HARU's own tree, not the user's global npm prefix.
      const privateSource = npmSourceFor(
        useLspStore.getState().privateNpm,
        explanation.languageId,
      );
      if (privateSource) {
        await lspInstallPrivate(explanation.languageId);
      } else {
        await lspInstallServer(explanation.languageId);
      }
    } catch {
      // The toast from the command's rejection is the report; the row returns
      // to its idle state so the user can read the command and do it by hand.
    } finally {
      setBusy(false);
    }
  };

  const copyCommand = async () => {
    if (!explanation.installLine) return;
    try {
      await navigator.clipboard?.writeText(explanation.installLine);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      // Clipboard permission is not worth a second error on a row this small.
    }
  };

  const askAgent = () => {
    if (!projectPath || !explanation.server) return;
    requestLspAgentSetup({
      label: support?.label ?? explanation.label,
      languageId: explanation.languageId,
      server: explanation.server,
      command: support?.command ?? explanation.server,
      args: support?.args ?? [],
      fileExtensions: support?.fileExtensions ?? [explanation.ext],
      installLine: explanation.installLine,
    });
  };

  return (
    <div
      data-testid="lsp-missing-row"
      data-ext={ext}
      style={{ padding: '3px 10px', minHeight: 20, fontSize: 'var(--font-2xs)', lineHeight: 1.4 }}
    >
      <div style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
        <span
          style={{
            flex: 1, minWidth: 0, color: 'var(--text-dim)',
            overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
          }}
          title={explanation.detail}
        >
          {explanation.headline}
        </span>
        {explanation.installLine && (
          <button
            type="button"
            onClick={() => void copyCommand()}
            title={copied ? 'Copied' : 'Copy the install command'}
            aria-label={copied ? 'Copied' : 'Copy the install command'}
            style={{
              flexShrink: 0, display: 'inline-flex', alignItems: 'center', justifyContent: 'center',
              width: 20, height: 18, padding: 0, borderRadius: 4,
              border: 'none', background: 'transparent',
              color: copied ? 'var(--success)' : 'var(--text-dim)', cursor: 'pointer',
            }}
          >
            <PhosphorIcon icon={copied ? Tick01Icon : Copy01Icon} size={11} strokeWidth={1.6} color="currentColor" />
          </button>
        )}
        {projectPath && explanation.server && (
          <button
            type="button"
            onClick={askAgent}
            title="Ask the agent to install the server and add it to this project's .haru/lsp.json"
            style={{
              flexShrink: 0, display: 'inline-flex', alignItems: 'center', gap: 3,
              padding: '1px 6px', borderRadius: 4, border: 'none',
              background: 'transparent', color: 'var(--text-dim)',
              cursor: 'pointer', fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-sans)',
            }}
            onMouseEnter={(e) => { e.currentTarget.style.color = 'var(--accent)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.color = 'var(--text-dim)'; }}
          >
            <PhosphorIcon icon={CommentAdd01Icon} size={11} strokeWidth={1.5} color="currentColor" />
            Agent
          </button>
        )}
        {canInstall && (
          <button
            type="button"
            onClick={() => void install()}
            disabled={busy}
            title={explanation.detail}
            style={{
              flexShrink: 0, display: 'inline-flex', alignItems: 'center', gap: 4,
              padding: '1px 6px', borderRadius: 4,
              border: 'none', background: 'var(--overlay-hover)',
              color: 'var(--text-main)', cursor: busy ? 'default' : 'pointer',
              fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-sans)',
            }}
          >
            {busy ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={Download01Icon} size={11} strokeWidth={1.5} color="currentColor" />}
            {busy ? 'Installing…' : 'Install'}
          </button>
        )}
      </div>
      {explanation.installLine && (
        <div
          style={{
            fontFamily: 'var(--font-mono)', fontSize: 'var(--font-3xs)', color: 'var(--text-faint)',
            overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
          }}
          title={explanation.installLine}
        >
          {explanation.installLine}
        </div>
      )}
    </div>
  );
}

export interface ProjectContextSectionProps {
  /** Driven by the shell, not by this component: the project-open pipeline must
   *  run even when the files panel is collapsed or showing another view. */
  context: ProjectContextState;
}

/**
 * Project context strip for the files panel: what the IDE knows about the
 * project without a file being open. The outline below it stays per-file,
 * because a document outline needs a URI.
 */
export function ProjectContextSection({ context: ctx }: ProjectContextSectionProps) {
  const [open, setOpen] = useState(false);

  if (!ctx.projectPath) return null;

  const running = ctx.servers.filter((s) => s.state === 'running').length;
  const pending = ctx.servers.filter((s) => s.state === 'starting').length;
  // Only extensions HARU actually has something to say about. A data file
  // (`.diff`, `.gitignore`, `.env`, `.example`) has no language-server
  // ecosystem, so its explanation is deliberately empty — and an empty headline
  // in this list rendered as a blank ~20px row, which is a different way of
  // telling the user they have a problem they do not have.
  //
  // One row per *language*, first extension wins. `ctx.servers` is one entry per
  // extension the index found (`hooks/useProjectContext.ts:80`), so `.yaml` and
  // `.yml` are two entries for the one yaml-language-server and the strip
  // rendered the same sentence — and the same Install button — twice. It also
  // made the four-row budget below spend itself on extensions rather than on
  // languages, so a `.ts`/`.tsx` pair could push a different language out of the
  // list entirely.
  const missingExts: string[] = [];
  const seenLanguages = new Set<string>();
  for (const s of ctx.servers) {
    if (s.state !== 'unavailable') continue;
    const explanation = explainMissingServer(s.ext);
    if (!hasSomethingToSay(explanation)) continue;
    const language = explanation.languageId || s.ext;
    if (seenLanguages.has(language)) continue;
    seenLanguages.add(language);
    missingExts.push(s.ext);
  }

  // One line of truth for the collapsed row - the panel's answer to "does this
  // project know anything yet?" without expanding anything.
  //
  // The server count is omitted rather than rendered as "0 servers". A project
  // whose languages have no installed server is not a project with zero of
  // something; printing the zero is what made this read as a broken IDE. Same
  // rule as the status strip: absence is expressed as absence.
  const headline = ctx.error
    ? 'unavailable'
    : ctx.indexing || pending > 0
      ? 'loading…'
      : ctx.files > 0
        ? running > 0
          ? `${n(ctx.files)} files · ${running} server${running === 1 ? '' : 's'}`
          : `${n(ctx.files)} files`
        : 'no index yet';

  let indexLine: ReactNode;
  if (ctx.error) {
    indexLine = <Row tone="error">Project context unavailable — {ctx.error}</Row>;
  } else if (ctx.indexing) {
    indexLine = <WorkingRow label={`${ctx.indexPhase || 'Indexing'}…`} />;
  } else if (ctx.files > 0) {
    indexLine = (
      <Row tone="ok">
        {n(ctx.files)} file{ctx.files === 1 ? '' : 's'} · {n(ctx.symbols)} symbol{ctx.symbols === 1 ? '' : 's'} indexed
      </Row>
    );
  } else {
    indexLine = <Row>No index yet for this project.</Row>;
  }

  let repoLine: ReactNode;
  if (ctx.repoContext === 'error') {
    repoLine = <Row tone="error">Repo scan failed{ctx.repoError ? ` — ${ctx.repoError}` : ''}</Row>;
  } else if (ctx.repoContext === 'scanning') {
    repoLine = <WorkingRow label="Scanning the repository…" />;
  } else if (ctx.repoContext === 'ready') {
    repoLine = <Row tone="ok">Repository context ready</Row>;
  } else {
    repoLine = <Row>Repository context not requested yet.</Row>;
  }

  // "1 language server unavailable" was the dead-end: it named the count and
  // nothing else, so there was no next action. Each missing language now gets
  // its own row saying which server would serve it and how to install it.
  let serverLines: ReactNode;
  if (ctx.servers.length === 0) {
    serverLines = <Row>No language server needed by this project yet.</Row>;
  } else if (pending > 0) {
    serverLines = <WorkingRow label={`Starting language server${ctx.servers.length === 1 ? '' : 's'}…`} />;
  } else {
    serverLines = (
      <>
        {running > 0 && (
          <Row tone="ok">
            {running} language server{running === 1 ? '' : 's'} ready
          </Row>
        )}
        {missingExts.slice(0, 4).map((ext) => (
          <MissingServerRow key={ext} ext={ext} />
        ))}
        {missingExts.length > 4 && (
          <Row>{missingExts.length - 4} more languages have no installed server.</Row>
        )}
      </>
    );
  }

  return (
    <div style={{ flexShrink: 0, paddingBottom: 2, boxShadow: '0 0.5px 0 var(--border-subtle)' }}>
      <button
        type="button"
        className="haru-section"
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
        title="Project context"
      >
        <span className="haru-section-chevron" data-expanded={open}>
          <PhosphorIcon icon={ArrowRight01Icon} size={12} />
        </span>
        <span className="haru-section-title">Project context</span>
        {!open && (
          <span className="haru-section-meta">
            {ctx.files > 0 && (
              <span className="haru-badge" title={`${n(ctx.files)} files indexed`}>
                {n(ctx.files)}
              </span>
            )}
            <span
              className="haru-section-meta-text"
              title={headline}
              style={{ fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono)', textTransform: 'none', color: ctx.phase === 'error' ? 'var(--error)' : 'var(--text-faint)' }}
            >
              {headline}
            </span>
          </span>
        )}
      </button>

      {open && (
        <>
          {indexLine}
          {repoLine}
          {serverLines}
          {(ctx.error || ctx.repoContext === 'error') && (
            <div style={{ display: 'flex', justifyContent: 'flex-end', padding: '0 10px 4px' }}>
              <ActionButton label="Reload project context" onClick={ctx.retry} />
            </div>
          )}
          <ProjectSymbols />
        </>
      )}
    </div>
  );
}

export default ProjectContextSection;
