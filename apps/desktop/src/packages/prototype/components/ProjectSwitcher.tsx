import { useEffect, useMemo, useRef, useState } from 'react';
import { CaretDownIcon, CheckIcon, FolderSimpleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';

export interface ProjectEntry {
  id: string;
  name: string;
  path: string;
}

function baseName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

/**
 * Floating project selector (bottom-left). Lists the projects the window
 * knows, marks the active canvas scope, and switches the whole workspace -
 * frames, previews and chat - to the chosen project. It never changes the
 * window's current project; the canvas scope is local to this surface.
 */
export default function ProjectSwitcher({
  projects,
  activeDir,
  onSelect,
}: {
  projects: readonly ProjectEntry[];
  activeDir: string;
  onSelect: (path: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const buttonRef = useRef<HTMLButtonElement | null>(null);

  const entries = useMemo<ProjectEntry[]>(() => {
    const list = [...projects];
    if (activeDir && !list.some((entry) => entry.path === activeDir)) {
      list.unshift({ id: activeDir, name: baseName(activeDir), path: activeDir });
    }
    return list;
  }, [activeDir, projects]);

  const active = entries.find((entry) => entry.path === activeDir) ?? entries[0];
  const label = active?.name || baseName(activeDir) || 'No project';

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.stopPropagation();
      setOpen(false);
      buttonRef.current?.focus();
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [open]);

  return (
    <div className="hp-project" ref={rootRef}>
      <button
        ref={buttonRef}
        type="button"
        className="hp-project-btn"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={`Canvas project: ${label}. Switch project`}
        onClick={() => setOpen((value) => !value)}
      >
        <PhosphorIcon icon={FolderSimpleIcon} size={14} strokeWidth={1.6} color="currentColor" />
        <span className="hp-project-name">{label}</span>
        <PhosphorIcon icon={CaretDownIcon} size={11} strokeWidth={1.8} color="currentColor" />
      </button>

      {open && (
        <div className="hp-popover hp-project-menu" role="menu" aria-label="Canvas project">
          {entries.length === 0 ? (
            <div className="hp-popover-empty">
              <strong>No projects yet</strong>
              <span>Open a project in the IDE first.</span>
            </div>
          ) : (
            entries.map((entry) => {
              const selected = entry.path === activeDir;
              return (
                <button
                  key={entry.id}
                  type="button"
                  role="menuitemradio"
                  aria-checked={selected}
                  className="hp-menu-item"
                  onClick={() => {
                    setOpen(false);
                    if (!selected) onSelect(entry.path);
                  }}
                >
                  <span className="hp-menu-item-main">
                    <span className="hp-menu-item-label">{entry.name || baseName(entry.path)}</span>
                    <span className="hp-menu-item-hint" title={entry.path}>
                      {entry.path}
                    </span>
                  </span>
                  {selected && (
                    <PhosphorIcon icon={CheckIcon} size={12} strokeWidth={2} color="var(--accent)" />
                  )}
                </button>
              );
            })
          )}
        </div>
      )}
    </div>
  );
}
