import { useEffect, useMemo, useRef, useState } from 'react';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  CaretDownIcon as ChevronDownIcon,
  FolderIcon as Folder01Icon,
} from '@phosphor-icons/react';
import { useHaruStore, type Project } from '../../store/haruStore';

/**
 * ProjectChip - the target-project control that lives in the composer toolbar.
 * Lists known projects (recent-first) plus an 'Add project…' row using the
 * plugin-dialog browse pattern from ProjectSelector.tsx. Selection is LOCAL to
 * the agent window (never calls selectProject, which would pull Monaco into this
 * graph).
 *
 * `readOnly` renders the same chip without the affordances: a conversation
 * thread's project is fixed, so a dropdown there would offer a choice the
 * follow-up submit path cannot honour.
 */

export function pickProjectDir(projects: Project[], lastProjectPath: string | null): string | null {
  if (lastProjectPath && projects.some((p) => p.path === lastProjectPath)) return lastProjectPath;
  const sorted = [...projects].sort((a, b) => b.last_opened_at - a.last_opened_at);
  return sorted[0]?.path ?? null;
}

export default function ProjectChip({
  value,
  onChange,
  readOnly = false,
}: {
  value: string | null;
  onChange: (path: string) => void;
  readOnly?: boolean;
}) {
  const projects = useHaruStore((s) => s.projects);
  const addProject = useHaruStore((s) => s.addProject);
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    return () => document.removeEventListener('mousedown', onDown);
  }, [open]);

  const sorted = useMemo(
    () => [...projects].sort((a, b) => b.last_opened_at - a.last_opened_at),
    [projects],
  );
  const selected = projects.find((p) => p.path === value) ?? null;
  const label = selected ? selected.name : value ? (value.split(/[/\\]/).pop() ?? value) : 'No project';

  const browseFolder = async () => {
    try {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: 'Select a project directory',
      });
      if (!picked) return;
      const existing = projects.find((p) => p.path === picked);
      if (existing) {
        onChange(existing.path);
      } else {
        const project = await addProject(picked as string);
        onChange(project.path);
      }
    } catch (e) {
      console.warn('[haru-agent] project browse failed', e);
    } finally {
      setOpen(false);
    }
  };

  return (
    <div className="haw-project-chip-root" ref={rootRef}>
      <motion.button
        type="button"
        className={`haw-project-chip${readOnly ? ' haw-static' : ''}`}
        onClick={readOnly ? undefined : () => setOpen((v) => !v)}
        disabled={readOnly}
        whileTap={readOnly ? undefined : { scale: 0.98 }}
        transition={{ duration: 0.14, ease: [0.16, 1, 0.3, 1] }}
        title={selected ? selected.path : readOnly ? label : 'Choose target project'}
        aria-label={readOnly ? `Project: ${label}` : 'Choose target project'}
      >
        <PhosphorIcon icon={Folder01Icon} size={12} strokeWidth={1.7} color="var(--accent)" style={{ flexShrink: 0 }} />
        <span className="haw-project-chip-label">{label}</span>
        {!readOnly && (
          <motion.span
            animate={{ rotate: open ? 180 : 0 }}
            transition={{ duration: 0.15, ease: [0.16, 1, 0.3, 1] }}
            style={{ display: 'flex', flexShrink: 0, opacity: 0.6 }}
          >
            <PhosphorIcon icon={ChevronDownIcon} size={11} strokeWidth={1.8} color="currentColor" />
          </motion.span>
        )}
      </motion.button>

      <AnimatePresence>
        {open && !readOnly && (
          <motion.div
            initial={{ opacity: 0, y: 4, scale: 0.98 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 2, scale: 0.98 }}
            transition={{ duration: 0.16, ease: [0.16, 1, 0.3, 1] }}
            className="haw-project-dropdown"
          >
            {sorted.length === 0 && (
              <div className="haw-project-dd-empty">No projects yet</div>
            )}
            {sorted.map((p) => (
              <button
                key={p.id}
                type="button"
                className={`haw-project-dd-item${p.path === value ? ' haw-active' : ''}`}
                onClick={() => { onChange(p.path); setOpen(false); }}
              >
                <PhosphorIcon icon={Folder01Icon} size={12} strokeWidth={1.6} color="var(--text-dim)" style={{ flexShrink: 0 }} />
                <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{p.name}</span>
              </button>
            ))}
            <div className="haw-project-dd-sep" />
            <button type="button" className="haw-project-dd-item haw-add-row" onClick={() => void browseFolder()}>
              <PhosphorIcon icon={Add01Icon} size={12} strokeWidth={1.8} color="var(--accent)" style={{ flexShrink: 0 }} />
              <span>Add project</span>
            </button>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
