import { useEffect, useMemo, useState } from 'react';
import { createRoot } from 'react-dom/client';
import {
  ChatCircleDotsIcon,
  CheckCircleIcon,
  FolderIcon,
  GitBranchIcon,
  GearSixIcon,
  MagnifyingGlassIcon,
  SidebarSimpleIcon,
  SparkleIcon,
  WarningCircleIcon,
  XCircleIcon,
  InfoIcon,
} from '@phosphor-icons/react';
import { THEMES, type ThemeEntry } from '../src/lib/theme/themes';
import '../src/packages/ui/tokens/index.css';
import '../src/styles/base.css';
import '../src/styles/syntax.css';
import './theme-fixture.css';

// The app asserts this at boot so theme tokens swap instantly; without it a
// fresh fixture paints through every 150ms colour transition while a
// screenshot is being taken.
document.documentElement.classList.add('no-theme-transition');

/*
 * A theme-only visual fixture. It imports the real token sheet and renders the
 * surfaces a preset has to cover - shell, rail, sidebar, editor, chat,
 * composer, menus, status tones, focus and disabled controls - without booting
 * the Tauri app. `?theme=light` picks the light default; `?view=swatches`
 * renders the palette contact sheet. Swatches read computed values from a
 * throwaway element carrying each theme class, so the picture cannot drift
 * from the stylesheet.
 */

const TOKEN_KEYS = ['--bg-deep', '--bg-surface', '--bg-panel', '--accent', '--text-main'] as const;

interface ComputedSwatch {
  entry: ThemeEntry;
  colors: string[];
}

function computedSwatch(entry: ThemeEntry): string[] {
  const probe = document.createElement('div');
  probe.className = `theme-${entry.id}`;
  probe.style.cssText = 'position:absolute;width:0;height:0;visibility:hidden;pointer-events:none';
  document.documentElement.appendChild(probe);
  const computed = getComputedStyle(probe);
  const colors = TOKEN_KEYS.map((key) => computed.getPropertyValue(key).trim());
  probe.remove();
  return colors;
}

function setTheme(id: string) {
  const root = document.documentElement;
  const kept = [...root.classList].filter((name) => !name.startsWith('theme-'));
  root.className = [...kept, `theme-${id}`].join(' ');
  root.style.colorScheme = THEMES.find((theme) => theme.id === id)?.mode ?? 'dark';
}

function Swatches({ colors, size = 10 }: { colors: string[]; size?: number }) {
  return (
    <span className="tf-swatches" aria-hidden="true">
      {colors.map((color, index) => (
        <span key={`${color}-${index}`} className="tf-swatch" style={{ background: color, width: size, height: size }} />
      ))}
    </span>
  );
}

function PaletteSheet() {
  const rows = useMemo<ComputedSwatch[]>(
    () => THEMES.map((entry) => ({ entry, colors: computedSwatch(entry) })),
    [],
  );
  return (
    <main className="tf-sheet">
      <header className="tf-sheet-head">
        <span className="tf-wordmark">HARU</span>
        <span className="tf-sheet-kicker">theme atlas</span>
        <span className="tf-sheet-count">{rows.length} presets · deep / surface / panel / accent / ink</span>
      </header>
      <div className="tf-sheet-grid">
        {rows.map(({ entry, colors }) => (
          <section key={entry.id} className={`theme-${entry.id} tf-sheet-card`}>
            <Swatches colors={colors} size={18} />
            <div className="tf-sheet-name">{entry.label}</div>
            <div className="tf-sheet-id">{entry.id} · {entry.mode}</div>
            <div className="tf-sheet-sample" style={{ background: colors[0], color: colors[4] }}>
              <span style={{ color: colors[3] }}>const</span> signal = <span style={{ color: colors[4] }}>“{entry.label}”</span>;
            </div>
          </section>
        ))}
      </div>
    </main>
  );
}

function FileRow({ name, active, depth = 0 }: { name: string; active?: boolean; depth?: number }) {
  return (
    <div className={`tf-file${active ? ' is-active' : ''}`} style={{ paddingLeft: 10 + depth * 14 }}>
      <span className="tf-file-dot" aria-hidden="true" />
      <span className="tf-file-name">{name}</span>
      {active && <span className="tf-file-meta">M</span>}
    </div>
  );
}

const CODE_LINES = [
  'pub struct RunGuard {',
  '    session: SessionId,',
  '    task: Option<WorldTask>,',
  '}',
  '',
  'impl RunGuard {',
  '    fn settle(&mut self, outcome: Outcome) {',
  '        world::settle(self.task.take(), outcome);',
  '    }',
  '}',
];

function CodeLine({ line }: { line: string }) {
  if (!line) return <span className="tf-code-line">&nbsp;</span>;
  // A deliberately tiny highlighter: enough to show keyword/type/function
  // tokens and their contrast, not a second parser.
  const parts = line.split(/(pub|struct|impl|fn|Option|Outcome|RunGuard|self|world::settle|SessionId|WorldTask)/g);
  return (
    <span className="tf-code-line">
      {parts.map((part, index) => {
        const kind =
          /^(pub|struct|impl|fn|self)$/.test(part) ? 'keyword'
            : /^(RunGuard|SessionId|WorldTask|Option|Outcome)$/.test(part) ? 'type'
              : /^world::settle$/.test(part) ? 'function'
                : '';
        return kind ? <span key={index} className={`tok-${kind}`}>{part}</span> : <span key={index}>{part}</span>;
      })}
    </span>
  );
}

function Shell({ option }: { option: ThemeEntry }) {
  const [menuOpen, setMenuOpen] = useState(true);
  const [draft, setDraft] = useState('Tighten the run guard so a cancelled turn always settles its Vanta task.');
  const [queued, setQueued] = useState(true);

  useEffect(() => setTheme(option.id), [option.id]);

  return (
    <div className="tf-shell">
      <header className="tf-titlebar">
        <div className="tf-brand">
          <span className="tf-wordmark">HARU</span>
          <span className="tf-project"><FolderIcon size={13} /> haru</span>
          <span className="tf-branch"><GitBranchIcon size={13} /> agent/runtime</span>
        </div>
        <div className="tf-title-actions">
          <button className="tf-icon-button" aria-label="Search"><MagnifyingGlassIcon size={15} /></button>
          <button className="tf-icon-button" aria-label="Toggle sidebar"><SidebarSimpleIcon size={15} /></button>
          <span className="tf-window-dot" />
          <span className="tf-window-dot" />
          <span className="tf-window-dot is-close" />
        </div>
      </header>

      <div className="tf-workspace">
        <nav className="tf-rail" aria-label="Workspace">
          <div className="tf-rail-group">
            <button className="tf-rail-item is-active" aria-label="Agent"><ChatCircleDotsIcon size={20} weight="fill" /></button>
            <button className="tf-rail-item" aria-label="Files"><FolderIcon size={20} /></button>
            <button className="tf-rail-item" aria-label="Source control"><GitBranchIcon size={20} /></button>
          </div>
          <button className="tf-rail-item" aria-label="Settings"><GearSixIcon size={20} /></button>
        </nav>

        <aside className="tf-sidebar">
          <div className="tf-side-head">
            <span>Explorer</span>
            <span className="tf-side-hint">haru</span>
          </div>
          <div className="tf-side-body">
            <FileRow name="src" />
            <FileRow name="agent" depth={1} />
            <FileRow name="run_loop.rs" depth={2} active />
            <FileRow name="harness.rs" depth={2} />
            <FileRow name="prompt.rs" depth={2} />
            <FileRow name="styles" depth={1} />
            <FileRow name="tokens.css" depth={2} />
            <FileRow name="theme.ts" depth={2} />
          </div>
          <div className="tf-side-foot">
            <span className="tf-status-chip is-ok"><CheckCircleIcon size={12} /> Indexed</span>
            <span className="tf-status-chip"><SparkleIcon size={12} /> Vanta on</span>
          </div>
        </aside>

        <main className="tf-editor">
          <div className="tf-tabs">
            <span className="tf-tab is-active">run_loop.rs<span className="tf-tab-dot" /></span>
            <span className="tf-tab">theme.ts</span>
            <span className="tf-tab is-muted">tokens.css</span>
          </div>
          <div className="tf-breadcrumb">src / agent / <b>run_loop.rs</b> <span className="tf-branch-label">agent/runtime</span></div>
          <div className="tf-code">
            {CODE_LINES.map((line, index) => (
              <div key={index} className="tf-code-row">
                <span className="tf-line-no">{index + 1}</span>
                <CodeLine line={line} />
              </div>
            ))}
          </div>
          <div className="tf-terminal">
            <div className="tf-terminal-bar">
              <span>TERMINAL</span>
              <span className="tf-terminal-cwd">~/haru</span>
              <span className="tf-terminal-ok">✓ 12.4s</span>
            </div>
            <div className="tf-terminal-line"><span className="tf-prompt">$</span> cargo check</div>
            <div className="tf-terminal-line is-dim">    Finished dev profile in 1.28s</div>
          </div>
        </main>

        <section className="tf-chat" aria-label="Agent chat">
          <div className="tf-chat-head">
            <div>
              <div className="tf-chat-title">Runtime guard</div>
              <div className="tf-chat-sub">agent window · 2m ago</div>
            </div>
            <span className="tf-live"><span className="tf-live-dot" /> running</span>
          </div>
          <div className="tf-transcript">
            <div className="tf-turn is-user">
              <div className="tf-turn-label">You</div>
              <p>Make sure a cancelled turn always settles its Vanta task, even when the model stream errors.</p>
            </div>
            <div className="tf-turn">
              <div className="tf-turn-label">HARU <span className="tf-turn-meta">run 418</span></div>
              <p>I found the unwind path in <code className="tf-inline-code">RunGuard</code> and the checkpoint call. The task is settled in <code className="tf-inline-code">Drop</code>, but the error path skips it.</p>
              <div className="tf-quote">
                <span>run_loop.rs · 188–204</span>
                <p>world::settle(self.task.take(), outcome);</p>
              </div>
              <div className="tf-tool-line"><span className="tf-tool-dot" /> read_file <span className="tf-tool-meta">run_loop.rs</span></div>
            </div>
            <div className="tf-turn-note">
              <WarningCircleIcon size={13} /> 1 warning · unused import
            </div>
          </div>
          <div className="tf-composer">
            <div className="tf-quote-echo">
              <span>Quoted from src/agent/run_loop.rs</span>
              <button className="tf-quote-x" aria-label="Remove quote">×</button>
            </div>
            <textarea
              className="tf-composer-input"
              value={draft}
              onChange={(event) => setDraft(event.target.value)}
              aria-label="Message HARU"
            />
            <div className="tf-composer-bar">
              <div className="tf-composer-left">
                <span className="tf-model-chip">Gemini 2.5 Pro <span className="tf-chip-caret">▾</span></span>
                <span className="tf-composer-hint">⏎ send · ⇧⏎ newline</span>
              </div>
              <div className="tf-composer-actions">
                <button className="tf-ghost-button" onClick={() => setQueued((value) => !value)}>
                  {queued ? 'Queue' : 'Send'}
                </button>
                <button className="tf-primary-button">
                  Send <span className="tf-send-arrow">↗</span>
                </button>
              </div>
            </div>
          </div>
        </section>
      </div>

      <footer className="tf-statusbar">
        <span className="tf-status-chip"><GitBranchIcon size={12} /> agent/runtime</span>
        <span className="tf-status-chip is-ok"><CheckCircleIcon size={12} /> 0 errors</span>
        <span className="tf-status-chip is-warn"><WarningCircleIcon size={12} /> 1 warning</span>
        <span className="tf-status-chip is-muted">LSP ready · 2 servers</span>
        <span className="tf-status-spacer" />
        <span className="tf-status-chip is-muted">UTF-8 · LF · Rust</span>
      </footer>

      <div className="tf-menu-layer">
        {menuOpen && (
          <div className="tf-menu" role="menu">
            <div className="tf-menu-head">run_loop.rs</div>
            <button role="menuitem" className="tf-menu-item"><span>Reveal in explorer</span><span className="tf-menu-kbd">⌘⇧E</span></button>
            <button role="menuitem" className="tf-menu-item is-active"><span>Open in split</span><span className="tf-menu-kbd">⌘\</span></button>
            <button role="menuitem" className="tf-menu-item"><span>Copy path</span><span className="tf-menu-kbd">⌘C</span></button>
            <div className="tf-menu-sep" />
            <button role="menuitem" className="tf-menu-item is-danger"><span>Discard changes</span><span className="tf-menu-kbd">⌫</span></button>
          </div>
        )}
      </div>

      <div className="tf-state-strip" aria-label="Control states">
        <button className="tf-focus-sample" autoFocus>Keyboard focus</button>
        <button className="tf-disabled-sample" disabled>Disabled</button>
        <span className="tf-alert is-error"><XCircleIcon size={13} weight="fill" /> Build failed</span>
        <span className="tf-alert is-warn"><WarningCircleIcon size={13} weight="fill" /> 1 warning</span>
        <span className="tf-alert is-success"><CheckCircleIcon size={13} weight="fill" /> Checks pass</span>
        <span className="tf-alert is-info"><InfoIcon size={13} weight="fill" /> Indexing</span>
        <Swatches colors={computedSwatch(option)} size={12} />
        <span className="tf-state-label">{option.label}</span>
      </div>

      <div className="tf-a11y-live" aria-live="polite">Theme {option.label}</div>
      <button className="tf-menu-toggle" onClick={() => setMenuOpen((value) => !value)} aria-label="Toggle context menu">
        {menuOpen ? 'Hide menu' : 'Show menu'}
      </button>
    </div>
  );
}

function App() {
  const params = new URLSearchParams(window.location.search);
  const requested = params.get('theme') ?? 'dark';
  const option = THEMES.find((theme) => theme.id === requested) ?? THEMES[0];

  useEffect(() => {
    setTheme(option.id);
    // A compact audit hook for the capture script: the swatches are read from
    // the live stylesheet, and this exposes the same values it drew.
    (window as unknown as { __themeAudit?: unknown }).__themeAudit = () =>
      THEMES.map((entry) => ({
        id: entry.id,
        mode: entry.mode,
        declared: entry.c,
        computed: computedSwatch(entry),
      }));
  }, [option.id]);

  if (params.get('view') === 'swatches') {
    setTheme(option.id);
    return <PaletteSheet />;
  }
  return <Shell option={option} />;
}

createRoot(document.getElementById('theme-fixture-root') as HTMLElement).render(<App />);
