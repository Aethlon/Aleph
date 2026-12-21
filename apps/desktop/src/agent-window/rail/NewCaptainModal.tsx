import { useEffect, useMemo, useRef, useState } from 'react';
import { Modal } from '../../packages/ui/primitives/Modal';
import { BotAvatar, crew } from '../../components/BotAvatar';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  DesktopIcon,
  FolderIcon,
  GlobeIcon,
  PlusIcon,
} from '@phosphor-icons/react';
import { botCreate, type BotProfile } from '../../lib/api/bots';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { useAgentPrefs } from '../prefs';
import { resolveDefaultWorkspaceDir } from '../canvas/defaultWorkspace';

export interface NewCaptainModalProps {
  open: boolean;
  onClose: () => void;
  onCreated: (bot: BotProfile) => void;
}

/**
 * New Crew dialog: avatar, name, project, machine, model, access and
 * subscribers in one quiet card. It writes a real Crew bot profile, so the
 * crew member appears in the rail and keeps its own thread.
 */
export default function NewCaptainModal({ open, onClose, onCreated }: NewCaptainModalProps) {
  const projects = useHaruStore((s) => s.projects);
  const lastProjectPath = useAgentPrefs((s) => s.lastProjectPath);
  const profile = useStore((s) => s.profile);

  const [name, setName] = useState('');
  const [avatar, setAvatar] = useState(crew[0]);
  const [dir, setDir] = useState('');
  const [subscriber, setSubscriber] = useState('');
  const [subscribers, setSubscribers] = useState<string[]>([]);
  const [defaultWorkspacePath, setDefaultWorkspacePath] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    void resolveDefaultWorkspaceDir()
      .then((path) => {
        if (alive) setDefaultWorkspacePath(path);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  const defaultDir = useMemo(() => {
    if (defaultWorkspacePath) return defaultWorkspacePath;
    if (lastProjectPath && projects.some((project) => project.path === lastProjectPath)) {
      return lastProjectPath;
    }
    return [...projects].sort((a, b) => b.last_opened_at - a.last_opened_at)[0]?.path ?? '';
  }, [defaultWorkspacePath, lastProjectPath, projects]);

  const defaultDirRef = useRef(defaultDir);
  defaultDirRef.current = defaultDir;

  useEffect(() => {
    if (!open) return;
    setName('');
    setAvatar(crew[0]);
    setDir(defaultDirRef.current);
    setSubscriber('');
    setSubscribers([]);
    setError(null);
    setBusy(false);
  }, [open]);

  useEffect(() => {
    if (!open || !defaultWorkspacePath) return;
    setDir((current) => current || defaultWorkspacePath);
  }, [open, defaultWorkspacePath]);

  const ownerName = profile?.displayName?.trim() || profile?.email?.trim() || 'You';
  const provider = profile?.aiEditApiProvider?.trim() || null;
  const model = profile?.aiModel?.trim() || null;

  const addSubscriber = () => {
    const value = subscriber.trim();
    if (!value || subscribers.includes(value)) return;
    setSubscribers((current) => [...current, value]);
    setSubscriber('');
  };

  const submit = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      let targetDir = dir.trim();
      if (!targetDir) {
        try {
          targetDir = await resolveDefaultWorkspaceDir();
        } catch {
          targetDir = '.';
        }
      }
      const created = await botCreate({
        name: name.trim() || 'Crew',
        persona: 'Handles other crew members or talks with you directly',
        kind: 'general',
        provider,
        model,
        dir: targetDir,
        max_turns: null,
        avatar,
        memory_enabled: false,
        memory_notes: '',
        permission_level: 'ask',
        allowed_tools: [],
        denied_tools: [],
      });
      onCreated(created);
      onClose();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      title="New crew"
      ariaLabel="New crew"
      style={{ width: 440, padding: '18px 20px 18px' }}
    >
      <div className="haw-new-captain">
        <div className="haw-new-captain-avatar">
          <BotAvatar id="new-crew" avatar={avatar} size={76} editName="New crew" onChange={setAvatar} />
        </div>
        <input
          className="haw-new-captain-name"
          aria-label="Crew member name"
          value={name}
          onChange={(event) => setName(event.target.value)}
          placeholder="Crew"
          autoFocus
        />

        <div className="haw-new-captain-rows">
          <label className="haw-new-captain-row">
            <span className="haw-new-captain-key">Project</span>
            <span className="haw-new-captain-value">
              <PhosphorIcon icon={FolderIcon} size={14} strokeWidth={1.7} color="currentColor" />
              <select
                aria-label="Crew project"
                value={dir}
                onChange={(event) => setDir(event.target.value)}
              >
                <option value={defaultWorkspacePath || ''}>
                  default - no repository
                </option>
                {projects
                  .filter((project) => project.path !== (defaultWorkspacePath || ''))
                  .map((project) => (
                    <option key={project.id} value={project.path}>
                      {project.name}
                    </option>
                  ))}
              </select>
            </span>
          </label>
          <div className="haw-new-captain-row">
            <span className="haw-new-captain-key">Machine</span>
            <span className="haw-new-captain-value">
              <PhosphorIcon icon={DesktopIcon} size={14} strokeWidth={1.7} color="currentColor" />
              This computer
              <span className="haw-new-captain-dot" aria-hidden="true" />
            </span>
          </div>
          <div className="haw-new-captain-row">
            <span className="haw-new-captain-key">Model</span>
            <span className="haw-new-captain-value" title={provider ? `${provider} · ${model ?? 'default'}` : 'Session default'}>
              {model || 'Default model'}
            </span>
          </div>
          <div className="haw-new-captain-row">
            <span className="haw-new-captain-key">Access</span>
            <span className="haw-new-captain-value">
              <PhosphorIcon icon={GlobeIcon} size={14} strokeWidth={1.7} color="currentColor" />
              Only you
            </span>
          </div>
        </div>

        <div className="haw-new-captain-subscribers">
          <div className="haw-new-captain-add">
            <input
              aria-label="Add subscriber"
              placeholder="Add subscriber"
              value={subscriber}
              onChange={(event) => setSubscriber(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault();
                  addSubscriber();
                }
              }}
            />
            <button type="button" aria-label="Add subscriber" onClick={addSubscriber}>
              <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={2} color="currentColor" />
            </button>
          </div>
          <ul className="haw-new-captain-sub-list">
            <li>
              <span className="haw-new-captain-sub-avatar" aria-hidden="true">
                {ownerName.slice(0, 1).toUpperCase()}
              </span>
              <span className="haw-new-captain-sub-name">{ownerName}</span>
              <span className="haw-new-captain-sub-role">Owner</span>
            </li>
            {subscribers.map((entry) => (
              <li key={entry}>
                <span className="haw-new-captain-sub-avatar" aria-hidden="true">
                  {entry.slice(0, 1).toUpperCase()}
                </span>
                <span className="haw-new-captain-sub-name">{entry}</span>
                <span className="haw-new-captain-sub-role">Member</span>
              </li>
            ))}
          </ul>
        </div>

        {error && (
          <p className="haw-new-captain-error" role="alert">
            {error}
          </p>
        )}
        {!dir && !error && (
          <p className="haw-new-captain-hint">Add a project folder first so the crew member has somewhere to work.</p>
        )}

        <div className="haw-new-captain-actions">
          <button
            type="button"
            className="haw-new-captain-create"
            disabled={busy || !dir}
            onClick={() => void submit()}
          >
            {busy ? 'Creating…' : 'Create Crew'}
          </button>
        </div>
      </div>
    </Modal>
  );
}
