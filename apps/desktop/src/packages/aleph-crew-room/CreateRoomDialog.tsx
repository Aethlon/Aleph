import { useEffect, useMemo, useState } from 'react';
import { Modal } from '../ui/primitives/Modal';
import type { CrewRoomCreateInput } from '../../lib/api/crewRooms';
import { basename, errorMessage, ROOM_KINDS } from './roomModel';

export interface CreateRoomDialogProps {
  open: boolean;
  onClose: () => void;
  projectDir: string | null;
  lastProjectPath: string | null;
  projects: Array<{ name: string; path: string }>;
  onCreate: (input: CrewRoomCreateInput) => Promise<void>;
}

const CUSTOM_WORKSPACE = '__custom__';

export default function CreateRoomDialog({
  open,
  onClose,
  projectDir,
  lastProjectPath,
  projects,
  onCreate,
}: CreateRoomDialogProps) {
  const workspaceOptions = useMemo(() => {
    const seen = new Set<string>();
    const options: Array<{ value: string; label: string }> = [];
    const add = (path: string | null | undefined, label: string) => {
      if (!path || seen.has(path)) return;
      seen.add(path);
      options.push({ value: path, label });
    };
    for (const project of projects) {
      add(project.path, project.name || basename(project.path));
    }
    if (projectDir) add(projectDir, `${basename(projectDir)} (current)`);
    if (lastProjectPath) add(lastProjectPath, `${basename(lastProjectPath)} (last opened)`);
    return options;
  }, [projectDir, lastProjectPath, projects]);

  const [name, setName] = useState('');
  const [objective, setObjective] = useState('');
  const [kind, setKind] = useState('general');
  const [workspaceChoice, setWorkspaceChoice] = useState(CUSTOM_WORKSPACE);
  const [customDir, setCustomDir] = useState('');
  const [createWorktree, setCreateWorktree] = useState(false);
  const [autoPlan, setAutoPlan] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (!open) return;
    const defaultDir = projectDir ?? lastProjectPath ?? projects[0]?.path ?? '';
    const known = workspaceOptions.some((option) => option.value === defaultDir);
    setName('');
    setObjective('');
    setKind('general');
    setWorkspaceChoice(known && defaultDir ? defaultDir : CUSTOM_WORKSPACE);
    setCustomDir(defaultDir && !known ? defaultDir : '');
    setCreateWorktree(false);
    setAutoPlan(true);
    setError(null);
    setSubmitting(false);
  }, [open, projectDir, lastProjectPath, projects, workspaceOptions]);

  const workspaceDir = workspaceChoice === CUSTOM_WORKSPACE ? customDir.trim() : workspaceChoice;

  const submit = async () => {
    const trimmedName = name.trim();
    const trimmedObjective = objective.trim();
    if (!trimmedName) {
      setError('Give the room a name.');
      return;
    }
    if (!trimmedObjective) {
      setError('Describe the room objective.');
      return;
    }
    if (!workspaceDir) {
      setError('Choose a workspace directory.');
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await onCreate({
        name: trimmedName,
        objective: trimmedObjective,
        kind,
        workspace_dir: workspaceDir,
        create_worktree: createWorktree,
        auto_plan: autoPlan,
      });
      onClose();
    } catch (cause) {
      setError(errorMessage(cause, 'Could not create the room.'));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Modal open={open} onClose={onClose} title="New room" size="md" ariaLabel="New room">
      <form
        className="haru-room-form haru-room-create-form"
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <label className="haru-room-field">
          <span>Name</span>
          <input
            type="text"
            aria-label="Room name"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder="Release triage"
            autoFocus
          />
        </label>

        <label className="haru-room-field">
          <span>Objective</span>
          <textarea
            aria-label="Room objective"
            value={objective}
            onChange={(event) => setObjective(event.target.value)}
            placeholder="What should this room accomplish?"
            rows={3}
          />
        </label>

        <div className="haru-room-field-row">
          <label className="haru-room-field">
            <span>Kind</span>
            <select
              aria-label="Room kind"
              value={kind}
              onChange={(event) => setKind(event.target.value)}
            >
              {ROOM_KINDS.map((entry) => (
                <option key={entry.value} value={entry.value}>
                  {entry.label}
                </option>
              ))}
            </select>
          </label>

          <label className="haru-room-field">
            <span>Workspace</span>
            <select
              aria-label="Workspace"
              value={workspaceChoice}
              onChange={(event) => setWorkspaceChoice(event.target.value)}
            >
              {workspaceOptions.map((option) => (
                <option key={option.value} value={option.value}>
                  {option.label}
                </option>
              ))}
              <option value={CUSTOM_WORKSPACE}>Custom path…</option>
            </select>
          </label>
        </div>

        {workspaceChoice === CUSTOM_WORKSPACE ? (
          <label className="haru-room-field">
            <span>Workspace directory</span>
            <input
              type="text"
              aria-label="Workspace directory"
              value={customDir}
              onChange={(event) => setCustomDir(event.target.value)}
              placeholder="C:/work/project"
              spellCheck={false}
            />
          </label>
        ) : null}

        <div className="haru-room-checkbox-row">
          <label className="haru-room-checkbox">
            <input
              type="checkbox"
              aria-label="Create worktree"
              checked={createWorktree}
              onChange={(event) => setCreateWorktree(event.target.checked)}
            />
            <span>Create worktree</span>
          </label>
          <label className="haru-room-checkbox">
            <input
              type="checkbox"
              aria-label="Auto plan"
              checked={autoPlan}
              onChange={(event) => setAutoPlan(event.target.checked)}
            />
            <span>Auto plan</span>
          </label>
        </div>

        {error ? (
          <p className="haru-room-error" role="alert">
            {error}
          </p>
        ) : null}

        <div className="haru-room-dialog-actions">
          <button
            type="button"
            className="haru-room-btn"
            onClick={onClose}
            disabled={submitting}
          >
            Cancel
          </button>
          <button
            type="submit"
            className="haru-room-btn haru-room-btn-primary"
            disabled={submitting}
          >
            {submitting ? 'Creating…' : 'Create room'}
          </button>
        </div>
      </form>
    </Modal>
  );
}
