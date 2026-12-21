import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  ArrowClockwiseIcon,
  CopyIcon,
  UserMinusIcon,
  XIcon,
} from '@phosphor-icons/react';
import { BotAvatar } from '../../components/BotAvatar';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  BOT_PERMISSION_LEVELS,
  botCreate,
  botList,
  botUpdate,
  type BotPermissionLevel,
  type BotProfile,
} from '../../lib/api/bots';
import {
  roomAddMember,
  roomGet,
  roomMemberUpdate,
  roomRemoveMember,
  type CrewRoomDetail,
  type CrewRoomMember,
} from '../../lib/api/crewRooms';
import { providerList, type ProviderInfo } from '../../lib/api/providers';
import { ModelSuggestions } from './ModelSuggestions';
import {
  agentStatusTone,
  errorMessage,
  formatLabel,
  memberDisplayName,
  memberIsUnavailable,
} from './roomModel';

const PERMISSION_LABELS: Record<BotPermissionLevel, string> = {
  ask: 'Ask first (read-only)',
  edits: 'Edits allowed',
  auto: 'Autonomous',
  full: 'Full access',
  custom: 'Custom tool rules',
};

function splitTools(raw: string): string[] {
  return raw
    .split(/[,\n]/)
    .map((entry) => entry.trim())
    .filter(Boolean);
}

/**
 * Crew member inspector shown from the right when a member avatar is clicked.
 * Edits the real bot profile (name, instructions, model, folder, memory,
 * permissions) and the member's role in this room.
 */
export default function MemberPanel({
  detail,
  member,
  onClose,
  onDetail,
}: {
  detail: CrewRoomDetail;
  member: CrewRoomMember;
  onClose: () => void;
  onDetail: (next: CrewRoomDetail) => void;
}) {
  const unavailable = memberIsUnavailable(member);
  const [tab, setTab] = useState<'details' | 'advanced'>('details');
  const [bot, setBot] = useState<BotProfile | null>(null);
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [loading, setLoading] = useState(!unavailable);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const [name, setName] = useState(memberDisplayName(member));
  const [role, setRole] = useState(member.role || 'member');
  const [persona, setPersona] = useState('');
  const [dir, setDir] = useState(detail.room.workspace_dir || '');
  const [provider, setProvider] = useState('');
  const [model, setModel] = useState('');
  const [memoryEnabled, setMemoryEnabled] = useState(true);
  const [memoryNotes, setMemoryNotes] = useState('');
  const [permission, setPermission] = useState<BotPermissionLevel>('auto');
  const [allowedTools, setAllowedTools] = useState('');
  const [deniedTools, setDeniedTools] = useState('');

  const hydrate = useCallback((next: BotProfile) => {
    setBot(next);
    setName(next.name);
    setPersona(next.persona);
    setDir(next.dir);
    setProvider(next.provider ?? '');
    setModel(next.model ?? '');
    setMemoryEnabled(next.memory_enabled);
    setMemoryNotes(next.memory_notes);
    setPermission(next.permission_level || 'auto');
    setAllowedTools(next.allowed_tools.join(', '));
    setDeniedTools(next.denied_tools.join(', '));
  }, []);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [bots, providerRows] = await Promise.all([
        botList().catch(() => [] as BotProfile[]),
        providerList().catch(() => [] as ProviderInfo[]),
      ]);
      setProviders(Array.isArray(providerRows) ? providerRows : []);
      const found = (Array.isArray(bots) ? bots : []).find((entry) => entry.id === member.bot_id) ?? null;
      if (found) hydrate(found);
    } catch (cause) {
      setError(errorMessage(cause, 'Could not load this member.'));
    } finally {
      setLoading(false);
    }
  }, [member.bot_id, hydrate]);

  useEffect(() => {
    if (!unavailable) void load();
  }, [unavailable, load]);

  const providerOptions = useMemo(() => {
    const seen = new Set<string>();
    const options: Array<{ value: string; label: string }> = [
      { value: 'crew-local-claude', label: 'Claude Code · local sign-in (text only)' },
    ];
    seen.add('crew-local-claude');
    for (const info of providers) {
      const value = info.provider?.trim();
      if (!value || seen.has(value)) continue;
      seen.add(value);
      options.push({ value, label: info.name?.trim() || value });
    }
    const current = provider.trim();
    if (current && !seen.has(current)) options.push({ value: current, label: current });
    return options;
  }, [providers, provider]);

  const refreshRoom = async () => {
    const next = await roomGet(detail.room.id);
    onDetail(next);
  };

  const save = async () => {
    if (busy) return;
    setBusy('save');
    setError(null);
    setNotice(null);
    try {
      if (bot) {
        const updated = await botUpdate(bot.id, {
          name: name.trim(),
          persona,
          dir: dir.trim(),
          provider: provider.trim() || null,
          model: model.trim() || null,
          memory_enabled: memoryEnabled,
          memory_notes: memoryNotes,
          permission_level: permission,
          allowed_tools: splitTools(allowedTools),
          denied_tools: splitTools(deniedTools),
        });
        hydrate(updated);
      }
      if (role.trim() !== (member.role || 'member')) {
        await roomMemberUpdate(detail.room.id, member.bot_id, role.trim() || 'member');
      }
      await refreshRoom();
      setNotice('Saved.');
    } catch (cause) {
      setError(errorMessage(cause, 'Could not save this member.'));
    } finally {
      setBusy(null);
    }
  };

  const duplicate = async () => {
    if (!bot || busy) return;
    setBusy('duplicate');
    setError(null);
    setNotice(null);
    try {
      const copy = await botCreate({
        name: `${bot.name} copy`,
        persona: bot.persona,
        kind: bot.kind,
        provider: bot.provider,
        model: bot.model,
        dir: bot.dir,
        max_turns: bot.max_turns,
        avatar: bot.avatar,
        memory_enabled: bot.memory_enabled,
        memory_notes: bot.memory_notes,
        permission_level: bot.permission_level,
        allowed_tools: bot.allowed_tools,
        denied_tools: bot.denied_tools,
      });
      await roomAddMember(detail.room.id, copy.id, role.trim() || 'member');
      await refreshRoom();
      setNotice(`Duplicated as ${copy.name}.`);
    } catch (cause) {
      setError(errorMessage(cause, 'Could not duplicate this member.'));
    } finally {
      setBusy(null);
    }
  };

  const remove = async () => {
    if (busy) return;
    setBusy('remove');
    setError(null);
    try {
      await roomRemoveMember(detail.room.id, member.bot_id);
      await refreshRoom();
      onClose();
    } catch (cause) {
      setError(errorMessage(cause, 'Could not remove this member.'));
    } finally {
      setBusy(null);
    }
  };

  return (
    <aside className="haru-room-member-drawer" aria-label={`${name} details`}>
      <header className="haru-room-member-drawer-head">
        <span className="haru-room-member-drawer-avatar">
          <BotAvatar id={member.bot_id} size={56} running={agentStatusTone(member.status) === 'running'} />
        </span>
        <div className="haru-room-member-drawer-title">
          <strong>{name}</strong>
          <span>
            {formatLabel(member.role || 'member')} · {unavailable ? 'Unavailable' : member.status || 'idle'}
          </span>
        </div>
        <button type="button" className="haru-room-icon-btn" aria-label="Close member details" onClick={onClose}>
          <PhosphorIcon icon={XIcon} size={16} strokeWidth={1.8} color="currentColor" />
        </button>
      </header>

      <div className="haru-room-member-tabs" role="tablist" aria-label="Member sections">
        <button
          type="button"
          role="tab"
          aria-selected={tab === 'details'}
          className={tab === 'details' ? 'is-active' : undefined}
          onClick={() => setTab('details')}
        >
          Details
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === 'advanced'}
          className={tab === 'advanced' ? 'is-active' : undefined}
          onClick={() => setTab('advanced')}
        >
          Advanced
        </button>
      </div>

      <div className="haru-room-member-body">
        {unavailable ? (
          <p className="haru-room-muted">This member's bot profile was deleted. Remove the member from the room.</p>
        ) : loading ? (
          <p className="haru-room-muted">Loading crew details…</p>
        ) : !bot ? (
          <p className="haru-room-muted">No saved profile was found for {member.bot_id}. Role can still be edited.</p>
        ) : null}

        {tab === 'details' ? (
          <>
            <section className="haru-room-member-section" aria-label="Profile">
              <h4>This bot</h4>
              <div className="haru-room-member-card">
                <label className="haru-room-field">
                  <span>Name</span>
                  <input value={name} onChange={(event) => setName(event.target.value)} disabled={!bot} />
                </label>
                <label className="haru-room-field">
                  <span>Role in room</span>
                  <input value={role} onChange={(event) => setRole(event.target.value)} />
                </label>
                <label className="haru-room-field">
                  <span>Instructions</span>
                  <textarea
                    rows={4}
                    value={persona}
                    placeholder="What should this crew member do?"
                    onChange={(event) => setPersona(event.target.value)}
                    disabled={!bot}
                  />
                </label>
                <label className="haru-room-field">
                  <span>Working folder</span>
                  <input value={dir} onChange={(event) => setDir(event.target.value)} disabled={!bot} spellCheck={false} />
                </label>
              </div>
            </section>

            <section className="haru-room-member-section" aria-label="Model">
              <h4>Model</h4>
              <div className="haru-room-member-card">
                <label className="haru-room-field">
                  <span>Provider</span>
                  <select
                    value={provider}
                    disabled={!bot}
                    onChange={(event) => setProvider(event.target.value)}
                  >
                    <option value="">Use room / app default</option>
                    {providerOptions.map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="haru-room-field">
                  <span>Model</span>
                  <input
                    value={model}
                    disabled={!bot}
                    placeholder={provider === 'crew-local-claude' ? 'sonnet, opus or haiku (default sonnet)' : 'Use default model'}
                    spellCheck={false}
                    onChange={(event) => setModel(event.target.value)}
                  />
                </label>
                <ModelSuggestions
                  provider={provider}
                  model={model}
                  onPick={(nextProvider, nextModel) => {
                    setProvider(nextProvider);
                    setModel(nextModel);
                  }}
                />
              </div>
            </section>

            <section className="haru-room-member-section" aria-label="Memory">
              <h4>What it remembers</h4>
              <div className="haru-room-member-card">
                <label className="haru-room-member-check">
                  <input
                    type="checkbox"
                    checked={memoryEnabled}
                    disabled={!bot}
                    onChange={(event) => setMemoryEnabled(event.target.checked)}
                  />
                  <span>Remember facts between runs</span>
                </label>
                <label className="haru-room-field">
                  <span>Memory notes</span>
                  <textarea
                    rows={3}
                    value={memoryNotes}
                    disabled={!bot}
                    placeholder="Nothing saved yet"
                    onChange={(event) => setMemoryNotes(event.target.value)}
                  />
                </label>
              </div>
            </section>
          </>
        ) : (
          <>
            <section className="haru-room-member-section" aria-label="Permissions">
              <h4>Access</h4>
              <div className="haru-room-member-card">
                <label className="haru-room-field">
                  <span>Permissions</span>
                  <select
                    value={permission}
                    disabled={!bot}
                    onChange={(event) => setPermission(event.target.value as BotPermissionLevel)}
                  >
                    {BOT_PERMISSION_LEVELS.map((level) => (
                      <option key={level} value={level}>
                        {PERMISSION_LABELS[level]}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="haru-room-field">
                  <span>Allowed tools</span>
                  <input
                    value={allowedTools}
                    disabled={!bot}
                    placeholder="All tools when empty"
                    spellCheck={false}
                    onChange={(event) => setAllowedTools(event.target.value)}
                  />
                </label>
                <label className="haru-room-field">
                  <span>Denied tools</span>
                  <input
                    value={deniedTools}
                    disabled={!bot}
                    placeholder="None"
                    spellCheck={false}
                    onChange={(event) => setDeniedTools(event.target.value)}
                  />
                </label>
              </div>
            </section>

            <section className="haru-room-member-section" aria-label="Member actions">
              <h4>Actions</h4>
              <div className="haru-room-member-actions">
                <button type="button" className="haru-room-member-action" onClick={() => void duplicate()} disabled={!bot || busy !== null}>
                  <PhosphorIcon icon={CopyIcon} size={14} strokeWidth={1.7} color="currentColor" />
                  {busy === 'duplicate' ? 'Duplicating…' : 'Duplicate member'}
                </button>
                <button type="button" className="haru-room-member-action" onClick={() => { setProvider(''); setModel(''); }} disabled={!bot}>
                  <PhosphorIcon icon={ArrowClockwiseIcon} size={14} strokeWidth={1.7} color="currentColor" />
                  Reset model to default
                </button>
                <button type="button" className="haru-room-member-action is-danger" onClick={() => void remove()} disabled={busy !== null}>
                  <PhosphorIcon icon={UserMinusIcon} size={14} strokeWidth={1.7} color="currentColor" />
                  {busy === 'remove' ? 'Removing…' : 'Remove from room'}
                </button>
              </div>
            </section>
          </>
        )}

        {notice ? <p className="haru-room-notice-inline" role="status">{notice}</p> : null}
        {error ? <p className="haru-room-error" role="alert">{error}</p> : null}
      </div>

      <footer className="haru-room-member-drawer-foot">
        <button type="button" className="haru-room-btn" onClick={onClose}>Close</button>
        <button
          type="button"
          className="haru-room-btn haru-room-btn-primary"
          onClick={() => void save()}
          disabled={busy !== null || (!bot && role.trim() === (member.role || 'member'))}
        >
          {busy === 'save' ? 'Saving…' : 'Save changes'}
        </button>
      </footer>
    </aside>
  );
}
