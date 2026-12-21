import { useEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  CheckCircleIcon,
  FolderIcon,
  FolderPlusIcon,
  MagnifyingGlassIcon,
} from '@phosphor-icons/react';
import { Modal } from '../../packages/ui/primitives/Modal';
import type { Project } from '../../store/haruStore';
import { useNarrowRail } from '../layout';

/**
 * Reusable project picker: a large command-palette-style dialog, not a tiny
 * dropdown under the scope row. It is searchable, keeps the current project
 * obvious, and has one real "new project" action. Other surfaces that need to
 * choose a project can mount this directly with their own project list.
 */
export interface ProjectPickerDialogProps {
  open: boolean;
  projects: Project[];
  currentPath: string | null;
  onClose: () => void;
  onSelect: (path: string | null) => void;
  onNewProject: () => void | Promise<void>;
}

function projectInitial(name: string): string {
  return (Array.from(name.trim())[0] ?? '?').toUpperCase();
}

function projectTone(projects: Project[], path: string): number {
  const index = Math.max(0, projects.findIndex((project) => project.path === path));
  return (index % 8) + 1;
}

export default function ProjectPickerDialog({
  open,
  projects,
  currentPath,
  onClose,
  onSelect,
  onNewProject,
}: ProjectPickerDialogProps) {
  const narrow = useNarrowRail();
  const [query, setQuery] = useState('');
  const [adding, setAdding] = useState(false);
  const searchRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    setAdding(false);
    // Modal's focus trap initially lands on the close button; move the caret to
    // the search field once that has settled.
    const timer = window.setTimeout(() => searchRef.current?.focus(), 0);
    return () => window.clearTimeout(timer);
  }, [open]);

  const sorted = useMemo(
    () => [...projects].sort((a, b) => b.last_opened_at - a.last_opened_at),
    [projects],
  );

  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return sorted;
    return sorted.filter(
      (project) =>
        project.name.toLowerCase().includes(needle) ||
        project.path.toLowerCase().includes(needle),
    );
  }, [query, sorted]);

  const moveInList = (event: ReactKeyboardEvent<HTMLElement>, direction: 1 | -1) => {
    const items = Array.from(
      listRef.current?.querySelectorAll<HTMLButtonElement>('[role="option"]') ?? [],
    );
    if (items.length === 0) return;
    const active = document.activeElement as HTMLElement | null;
    const index = active ? items.indexOf(active as HTMLButtonElement) : -1;
    event.preventDefault();
    if (event.key === 'Home') {
      items[0].focus();
      return;
    }
    if (event.key === 'End') {
      items[items.length - 1].focus();
      return;
    }
    if (direction > 0) items[(index + 1 + items.length) % items.length].focus();
    else if (index <= 0) items[items.length - 1].focus();
    else items[index - 1].focus();
  };

  const onSearchKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      moveInList(event, event.key === 'ArrowDown' ? 1 : -1);
      return;
    }
    if (event.key === 'Enter' && filtered.length > 0) {
      event.preventDefault();
      onSelect(filtered[0].path);
      onClose();
    }
  };

  const onListKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    moveInList(event, event.key === 'ArrowUp' ? -1 : 1);
  };

  const choose = (path: string | null) => {
    onSelect(path);
    onClose();
  };

  const addProject = async () => {
    if (adding) return;
    setAdding(true);
    try {
      await onNewProject();
    } finally {
      setAdding(false);
    }
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      ariaLabel="Choose project"
      size="lg"
      style={
        narrow
          ? {
              // Narrow: anchored to the bottom as a sheet (the shared Modal
              // backdrop/focus/Esc handling stays); desktop keeps the
              // centred dialog exactly as before.
              width: 'calc(100vw - 24px)',
              maxWidth: 'none',
              maxHeight: 'min(78dvh, 680px)',
              padding: 0,
              overflow: 'hidden',
              borderRadius: 18,
              alignSelf: 'flex-end',
              marginBottom: 12,
            }
          : {
              width: 'min(760px, calc(100vw - 24px))',
              maxHeight: 'min(680px, calc(100vh - 40px))',
              padding: 0,
              overflow: 'hidden',
              borderRadius: 16,
            }
      }
    >
      <div className="haw-project-picker">
        <header className="haw-project-picker-head">
          <span className="haw-project-picker-eyebrow">Session target</span>
          <h2>Choose a project</h2>
          <p>Choose a folder, or use the default workspace without a project.</p>
        </header>

        <label className="haw-project-picker-search">
          <PhosphorIcon icon={MagnifyingGlassIcon} size={18} strokeWidth={1.7} color="currentColor" />
          <input
            ref={searchRef}
            type="search"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={onSearchKeyDown}
            placeholder="Search by name or path"
            aria-label="Search projects"
          />
          {query && (
            <button
              type="button"
              className="haw-project-picker-clear"
              aria-label="Clear project search"
              onClick={() => {
                setQuery('');
                searchRef.current?.focus();
              }}
            >
              Clear
            </button>
          )}
        </label>

        <div
          ref={listRef}
          className="haw-project-picker-list"
          role="listbox"
          aria-label="Projects"
          onKeyDown={onListKeyDown}
        >
          {(!query.trim() || 'no project default workspace'.includes(query.trim().toLowerCase())) && (
            <button
              type="button"
              role="option"
              aria-selected={currentPath === null}
              className="haw-project-picker-row"
              data-active={currentPath === null}
              onClick={() => choose(null)}
            >
              <span className="haw-project-picker-avatar" data-tone="1" aria-hidden="true">
                <PhosphorIcon icon={FolderIcon} size={16} strokeWidth={1.7} color="currentColor" />
              </span>
              <span className="haw-project-picker-copy">
                <span className="haw-project-picker-name">
                  No project
                  {currentPath === null && <span className="haw-project-picker-current">Current</span>}
                </span>
                <span className="haw-project-picker-path">Use Aleph's default workspace</span>
              </span>
              {currentPath === null ? (
                <PhosphorIcon icon={CheckCircleIcon} size={18} strokeWidth={1.8} color="var(--accent)" />
              ) : (
                <PhosphorIcon
                  icon={FolderIcon}
                  size={17}
                  strokeWidth={1.6}
                  color="currentColor"
                  style={{ opacity: 0.45 }}
                />
              )}
            </button>
          )}

          {filtered.map((project) => {
            const current = project.path === currentPath;
            return (
              <button
                key={project.id}
                type="button"
                role="option"
                aria-selected={current}
                className="haw-project-picker-row"
                data-active={current}
                onClick={() => choose(project.path)}
              >
                <span
                  className="haw-project-picker-avatar"
                  data-tone={projectTone(sorted, project.path)}
                  aria-hidden="true"
                >
                  {projectInitial(project.name)}
                </span>
                <span className="haw-project-picker-copy">
                  <span className="haw-project-picker-name">
                    {project.name}
                    {current && <span className="haw-project-picker-current">Current</span>}
                  </span>
                  <span className="haw-project-picker-path">{project.path}</span>
                </span>
                {current ? (
                  <PhosphorIcon icon={CheckCircleIcon} size={18} strokeWidth={1.8} color="var(--accent)" />
                ) : (
                  <PhosphorIcon
                    icon={FolderIcon}
                    size={17}
                    strokeWidth={1.6}
                    color="currentColor"
                    style={{ opacity: 0.45 }}
                  />
                )}
              </button>
            );
          })}

          {filtered.length === 0 && (
            <div className="haw-project-picker-empty">
              {projects.length === 0
                ? 'No projects yet. Add a folder or use the default workspace.'
                : `No project matches “${query.trim()}”.`}
            </div>
          )}
        </div>

        <footer className="haw-project-picker-foot">
          <button
            type="button"
            className="haw-project-picker-new"
            onClick={() => void addProject()}
            disabled={adding}
          >
            <PhosphorIcon icon={FolderPlusIcon} size={17} strokeWidth={1.8} color="currentColor" />
            <span>{adding ? 'Opening folder picker…' : 'New project'}</span>
            <span className="haw-project-picker-new-hint">Pick a folder on this machine</span>
          </button>
          <button type="button" className="haw-mini-btn" onClick={onClose}>
            Cancel
          </button>
        </footer>
      </div>
    </Modal>
  );
}
