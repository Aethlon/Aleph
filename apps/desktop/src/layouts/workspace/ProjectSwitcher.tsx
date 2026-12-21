// ProjectSwitcher — the project/folder picker in the titlebar.
//
// It is deliberately a portal rather than a menu nested in the header: the
// header sits above the workbench, and a dropdown that lives inside it is one
// clipping ancestor away from disappearing behind the editor. The popover has
// search, keyboard navigation and the two folder actions the old menu lacked.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  CaretDownIcon as ArrowDown01Icon,
  FolderOpenIcon,
  SignOutIcon as Logout03Icon,
  MagnifyingGlassIcon as Search01Icon,
  CheckIcon as Tick02Icon,
} from '@phosphor-icons/react';
import { open } from '@tauri-apps/plugin-dialog';
import { useHaruStore, type Project } from '../../store/haruStore';
import type { CSSProperties } from 'react';

const AVATAR_COLORS = [
  'var(--avatar-1)', 'var(--avatar-2)', 'var(--avatar-3)', 'var(--avatar-4)',
  'var(--avatar-5)', 'var(--avatar-6)', 'var(--avatar-7)', 'var(--avatar-8)',
];

function projectColor(name: string): string {
  let hash = 0;
  for (let i = 0; i < name.length; i++) hash = name.charCodeAt(i) + ((hash << 5) - hash);
  return AVATAR_COLORS[Math.abs(hash) % AVATAR_COLORS.length];
}

function ProjectAvatar({ project, size = 24 }: { project: Project; size?: number }) {
  return (
    <span
      aria-hidden="true"
      style={{
        width: size,
        height: size,
        borderRadius: Math.round(size * 0.26),
        flexShrink: 0,
        background: projectColor(project.name),
        color: 'var(--accent-fg)',
        fontSize: size <= 20 ? 'var(--font-3xs)' : 'var(--font-2xs)',
        fontWeight: 700,
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
      }}
    >
      {project.name.charAt(0).toUpperCase()}
    </span>
  );
}

function shortPath(path: string): string {
  const parts = path.replace(/\\/g, '/').split('/').filter(Boolean);
  return parts.length <= 2 ? path : `…/${parts.slice(-2).join('/')}`;
}

export default function ProjectSwitcher({ onBackToProjects }: { onBackToProjects: () => void }) {
  const activeProject = useHaruStore((s) => s.currentProject);
  const projects = useHaruStore((s) => s.projects);
  const selectProject = useHaruStore((s) => s.selectProject);
  const addProject = useHaruStore((s) => s.addProject);

  const [openState, setOpenState] = useState(false);
  const [query, setQuery] = useState('');
  const [cursor, setCursor] = useState(0);
  const [rect, setRect] = useState<DOMRect | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const popoverRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  const sorted = useMemo(
    () => [...projects].sort((a, b) => b.last_opened_at - a.last_opened_at),
    [projects],
  );
  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return sorted;
    return sorted.filter((p) => p.name.toLowerCase().includes(needle) || p.path.toLowerCase().includes(needle));
  }, [sorted, query]);

  const close = useCallback((restoreFocus = false) => {
    setOpenState(false);
    setQuery('');
    setCursor(0);
    if (restoreFocus) triggerRef.current?.focus();
  }, []);

  const openMenu = useCallback(() => {
    const r = triggerRef.current?.getBoundingClientRect();
    if (!r) return;
    setRect(r);
    setOpenState(true);
    setQuery('');
    setCursor(0);
  }, []);

  useEffect(() => {
    if (!openState) return;
    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as Node;
      if (!popoverRef.current?.contains(target) && !triggerRef.current?.contains(target)) {
        close();
      }
    };
    const onResize = () => close();
    window.addEventListener('mousedown', onPointerDown);
    window.addEventListener('resize', onResize);
    return () => {
      window.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('resize', onResize);
    };
  }, [openState, close]);

  useEffect(() => {
    if (!openState) return;
    const frame = requestAnimationFrame(() => inputRef.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, [openState]);

  useEffect(() => {
    if (cursor >= filtered.length) setCursor(Math.max(0, filtered.length - 1));
  }, [filtered.length, cursor]);

  const choose = async (project: Project) => {
    close();
    await selectProject(project);
  };

  const browse = async () => {
    close();
    try {
      const selected = await open({ directory: true, multiple: false, title: 'Open a project folder' });
      if (!selected || typeof selected !== 'string') return;
      const existing = projects.find((p) => p.path === selected);
      await selectProject(existing ?? await addProject(selected));
    } catch {
      /* the dialog is best-effort */
    }
  };

  const onKeyDown = (event: React.KeyboardEvent) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      close(true);
      return;
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      setCursor((value) => (filtered.length ? (value + 1) % filtered.length : 0));
      return;
    }
    if (event.key === 'ArrowUp') {
      event.preventDefault();
      setCursor((value) => (filtered.length ? (value - 1 + filtered.length) % filtered.length : 0));
      return;
    }
    if (event.key === 'Enter' && filtered[cursor]) {
      event.preventDefault();
      void choose(filtered[cursor]);
    }
  };

  const popoverStyle: CSSProperties | null = rect
    ? {
        position: 'fixed',
        top: rect.bottom + 6,
        left: Math.max(8, Math.min(rect.left, window.innerWidth - 376)),
        width: 360,
        maxHeight: Math.min(440, window.innerHeight - rect.bottom - 16),
        zIndex: 800,
        display: 'flex',
        flexDirection: 'column',
        overflow: 'hidden',
        borderRadius: 'var(--radius-card)',
        background: 'var(--bg-panel)',
        boxShadow: 'var(--elevation-modal)',
        color: 'var(--text-main)',
      }
    : null;

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className="haru-project-trigger haru-no-drag"
        title={`Switch project${activeProject ? ` — ${activeProject.path}` : ''}`}
        aria-haspopup="listbox"
        aria-expanded={openState}
        onClick={() => (openState ? close(true) : openMenu())}
      >
        {activeProject ? <ProjectAvatar project={activeProject} /> : (
          <span className="haru-project-avatar-fallback" aria-hidden="true">W</span>
        )}
        <span className="haru-project-name">{activeProject?.name || 'Workspace'}</span>
        <PhosphorIcon icon={ArrowDown01Icon} size={13} strokeWidth={1.5} color="var(--text-dim)" />
      </button>

      {openState && popoverStyle && createPortal(
        <div
          ref={popoverRef}
          className="haru-project-popover"
          role="dialog"
          aria-label="Switch project"
          style={popoverStyle}
          onKeyDown={onKeyDown}
        >
          <div className="haru-project-search">
            <PhosphorIcon icon={Search01Icon} size={14} strokeWidth={1.5} color="var(--text-dim)" />
            <input
              ref={inputRef}
              value={query}
              onChange={(event) => { setQuery(event.target.value); setCursor(0); }}
              placeholder="Search projects…"
              aria-label="Search projects"
              spellCheck={false}
            />
          </div>

          <div className="haru-project-list" role="listbox" aria-label="Projects">
            {filtered.map((project, index) => {
              const current = project.path === activeProject?.path;
              return (
                <button
                  type="button"
                  key={project.path}
                  role="option"
                  aria-selected={current}
                  className={`haru-project-option${index === cursor ? ' cursor' : ''}${current ? ' current' : ''}`}
                  onMouseEnter={() => setCursor(index)}
                  onClick={() => void choose(project)}
                  title={project.path}
                >
                  <ProjectAvatar project={project} size={22} />
                  <span className="haru-project-option-main">
                    <span className="haru-project-option-name">{project.name}</span>
                    <span className="haru-project-option-path">{shortPath(project.path)}</span>
                  </span>
                  {current && (
                    <PhosphorIcon icon={Tick02Icon} size={14} strokeWidth={1.5} color="var(--accent)" />
                  )}
                </button>
              );
            })}
            {filtered.length === 0 && (
              <div className="haru-project-empty">No project matches “{query.trim()}”.</div>
            )}
          </div>

          <div className="haru-project-actions">
            <button type="button" onClick={() => void browse()}>
              <PhosphorIcon icon={FolderOpenIcon} size={14} strokeWidth={1.5} />
              Open folder…
            </button>
            <button type="button" onClick={() => { close(); onBackToProjects(); }}>
              <PhosphorIcon icon={Logout03Icon} size={14} strokeWidth={1.5} />
              Back to project hub
            </button>
          </div>
        </div>,
        document.body,
      )}
    </>
  );
}
