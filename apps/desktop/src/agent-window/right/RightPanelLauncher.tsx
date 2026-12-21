import { useMemo, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  FileIcon as File01Icon,
  GitBranchIcon,
  GitDiffIcon as GitCompareIcon,
  GlobeIcon,
  HardDrivesIcon,
  TreeStructureIcon as HierarchyIcon,
  PaintBrushIcon as PaintBoardIcon,
  PlusIcon as PlusSignIcon,
  MagnifyingGlassIcon as Search01Icon,
  TerminalIcon,
  UsersThreeIcon as UserGroupIcon,
} from '@phosphor-icons/react';
import type { RightPanelKind } from './types';

const OPTIONS: {
  id: RightPanelKind;
  label: string;
  hint: string;
  shortcut: string;
  icon: typeof GitCompareIcon;
}[] = [
  { id: 'review', label: 'Review', hint: 'Changed files, diffs and checkpoints', shortcut: 'CTRL ALT R', icon: GitCompareIcon },
  { id: 'browser', label: 'Browser', hint: 'Preview the running app and inspect elements', shortcut: 'CTRL ALT B', icon: GlobeIcon },
  { id: 'terminal', label: 'Terminal', hint: "This thread's commands", shortcut: 'CTRL ALT T', icon: TerminalIcon },
  { id: 'files', label: 'Open file', hint: 'Find a file in the project', shortcut: 'CTRL ALT P', icon: File01Icon },
  { id: 'graph', label: 'Graph', hint: 'Code logic, dependencies and shared notes', shortcut: 'CTRL ALT G', icon: HierarchyIcon },
  { id: 'git', label: 'Git', hint: 'Status, changes, branches and commits', shortcut: 'CTRL ALT S', icon: GitBranchIcon },
  { id: 'sftp', label: 'Server files', hint: 'Browse saved SSH servers over SFTP', shortcut: 'CTRL ALT F', icon: HardDrivesIcon },
  { id: 'supervisor', label: 'Supervisor', hint: 'Background tasks, dispatches and approval gates', shortcut: 'CTRL ALT U', icon: UserGroupIcon },
  { id: 'canvas', label: 'Canvas', hint: 'Review plans and preview components', shortcut: 'CTRL ALT C', icon: PaintBoardIcon },
];

const META = new Map(OPTIONS.map((option) => [option.id, option]));

const OPEN_CARDS: { id: string; label: string; icon: typeof GitCompareIcon; run: (open: (id: RightPanelKind) => void, close?: () => void) => void }[] = [
  {
    id: 'chat',
    label: 'Side chat',
    icon: CommentAdd01Icon,
    run: (_open, close) => {
      document.querySelector<HTMLTextAreaElement>('.haw-composer-textarea')?.focus();
      close?.();
    },
  },
  { id: 'changes', label: 'Changes', icon: GitCompareIcon, run: (open) => open('review') },
  { id: 'terminal', label: 'Terminal', icon: TerminalIcon, run: (open) => open('terminal') },
  { id: 'sftp', label: 'Server files', icon: HardDrivesIcon, run: (open) => open('sftp') },
  {
    id: 'new-page',
    label: 'New page',
    icon: PlusSignIcon,
    run: (open) => {
      open('browser');
      window.setTimeout(() => window.dispatchEvent(new Event('haru:browser-home')), 120);
    },
  },
];

/**
 * The + surface. A dashboard home (search, Open cards, Suggested) with the
 * complete surface list underneath, so it stays both beautiful and complete.
 */
export default function RightPanelLauncher({
  onOpen,
  recent,
  onClose,
}: {
  onOpen: (panel: RightPanelKind) => void;
  recent: RightPanelKind[];
  onClose?: () => void;
}) {
  const [query, setQuery] = useState('');

  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return OPTIONS;
    return OPTIONS.filter((option) =>
      `${option.label} ${option.hint}`.toLowerCase().includes(needle),
    );
  }, [query]);

  const suggestions = useMemo(() => {
    const seen = new Set<RightPanelKind>();
    const out: RightPanelKind[] = [];
    for (const kind of recent) {
      if (!seen.has(kind)) {
        seen.add(kind);
        out.push(kind);
      }
      if (out.length >= 2) break;
    }
    if (out.length === 0) return ['canvas', 'graph'] as RightPanelKind[];
    return out;
  }, [recent]);

  return (
    <div className="haw-right-launcher-panel">
      <div className="haw-launcher-home">
        <div className="haw-right-launcher-head">
          <div className="haw-right-launcher-titles">
            <span className="haw-right-launcher-title">Workspace</span>
            <span className="haw-right-launcher-hint">Open a surface, or search for one</span>
          </div>
          {onClose && (
            <button
              type="button"
              className="haw-icon-btn"
              aria-label="Close new tab"
              title="Close"
              onClick={onClose}
            >
              <PhosphorIcon icon={Cancel01Icon} size={15} strokeWidth={1.8} color="currentColor" />
            </button>
          )}
        </div>

        <label className="haw-launcher-search">
          <PhosphorIcon icon={Search01Icon} size={15} strokeWidth={1.8} color="currentColor" />
          <input
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="Search surfaces"
            aria-label="Search surfaces"
            spellCheck={false}
          />
          <kbd>Esc</kbd>
        </label>

        <div className="haw-launcher-section">
          <div className="haw-launcher-section-head">Open</div>
          <div className="haw-launcher-cards">
            {OPEN_CARDS.map((card) => (
              <button
                key={card.id}
                type="button"
                className="haw-launcher-card"
                onClick={() => card.run(onOpen, onClose)}
              >
                <PhosphorIcon icon={card.icon} size={17} strokeWidth={1.7} color="currentColor" />
                <span>{card.label}</span>
              </button>
            ))}
          </div>
        </div>

        <div className="haw-launcher-section">
          <div className="haw-launcher-section-head">Suggested</div>
          <div className="haw-launcher-suggested">
            {suggestions.map((kind) => {
              const meta = META.get(kind);
              if (!meta) return null;
              return (
                <button
                  key={kind}
                  type="button"
                  className="haw-launcher-suggestion"
                  onClick={() => onOpen(kind)}
                  title={meta.hint}
                >
                  <span className="haw-launcher-suggestion-icon">
                    <PhosphorIcon icon={meta.icon} size={20} strokeWidth={1.6} color="currentColor" />
                  </span>
                  <span className="haw-launcher-suggestion-name">{meta.label}</span>
                  <small>{recent.includes(kind) ? 'Recently closed' : 'Suggested surface'}</small>
                </button>
              );
            })}
          </div>
        </div>

        <div className="haw-launcher-section">
          <div className="haw-launcher-section-head">
            All surfaces
            <span>{filtered.length}</span>
          </div>
          <div className="haw-right-launcher-list">
            {filtered.map((option) => (
              <button
                key={option.id}
                type="button"
                className="haw-right-launcher-row"
                aria-label={option.label}
                onClick={() => onOpen(option.id)}
              >
                <span className="haw-right-launcher-icon">
                  <PhosphorIcon icon={option.icon} size={17} strokeWidth={1.6} color="currentColor" />
                </span>
                <span className="haw-right-launcher-copy">
                  <span>{option.label}</span>
                  <span>{option.hint}</span>
                </span>
                <kbd>{option.shortcut}</kbd>
              </button>
            ))}
            {filtered.length === 0 && <div className="haw-launcher-empty">No surfaces match “{query.trim()}”.</div>}
          </div>
        </div>
      </div>
    </div>
  );
}
