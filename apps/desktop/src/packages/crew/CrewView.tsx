/**
 * Crew - the roster + bot workspace for headless bots.
 *
 * The view is a renderer over `config.ts`: the roster card, the centre
 * sections, the right-hand panel sections and every action come from that
 * file. This component owns only the page state (selection, search, notices,
 * onboarding) and the one switch that maps a centre section `kind` to its
 * body.
 *
 * Two sources feed the roster: persistent local device profiles (`bot_*`) and
 * Aleph server agents (`crew_*`). Each entity is tagged with its source so the
 * UI never presents a local profile as a server agent.
 */

import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  ArrowClockwiseIcon as RefreshIcon,
  GearIcon,
  MagnifyingGlassIcon,
  PlusIcon,
  RobotIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { crewCreateAgent, crewSendTask, localRunBot } from './client';
import {
  AGENT_ACTIONS,
  AGENT_CARD_FIELDS,
  AGENT_DETAIL_SECTIONS,
  NEW_AGENT_FIELDS,
  ROSTER_CONFIG,
  agentDraftFromForm,
  type CrewActionContext,
} from './config';
import { CrewSettingsForm } from './CrewSettingsForm';
import {
  useCrewAgents,
  useCrewEvents,
  useCrewSettings,
  useCrewTasks,
  useCrewTriggers,
  useLocalCrewAgents,
  useLocalCrewTasks,
} from './useCrew';
import { toCrewError, type CrewAgent, type CrewSource, type CrewTaskDraft } from './types';
import { crewAgentKey, isLocalAgent } from './local';
import { memberForAgent } from './members';
import { onboardingDone } from './onboarding';
import { modelLabel, statusTone } from './format';
import { EntityCard } from './components/EntityRow';
import { ConfigForm } from './components/ConfigForm';
import { InlineNotice, StatePanel } from './components/Feedback';
import { PromptComposer } from './components/PromptComposer';
import { EventStream } from './components/EventStream';
import { TaskSection } from './components/TaskSection';
import { ActionBar } from './components/ActionBar';
import { BotPanel } from './components/BotPanel';
import { CrewOnboarding } from './components/Onboarding';
import { MemberAvatar } from './components/MemberAvatar';
import { LocalSyncControl } from './components/LocalSyncControl';

interface Notice {
  message: string;
  tone: 'info' | 'error';
}

type SourceFilter = 'all' | CrewSource;

const SOURCE_FILTERS: readonly { id: SourceFilter; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'local', label: 'Local device' },
  { id: 'remote', label: 'Aleph server' },
];

function sourceOf(agent: CrewAgent): CrewSource {
  return agent.source ?? 'remote';
}

function sourceLabel(agent: CrewAgent): string {
  return sourceOf(agent) === 'local' ? 'Local device' : 'Aleph server';
}

function SectionTitle({ children }: { children: React.ReactNode }) {
  return <h3 className="crew-section-title">{children}</h3>;
}

export function CrewView() {
  const remoteAgents = useCrewAgents();
  const localAgents = useLocalCrewAgents();
  const triggers = useCrewTriggers();
  const settings = useCrewSettings();
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>('all');
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [search, setSearch] = useState('');
  const [newAgentOpen, setNewAgentOpen] = useState(false);
  const [creating, setCreating] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [onboardingOpen, setOnboardingOpen] = useState(() => !onboardingDone());

  const refreshLocalAgents = localAgents.refresh;
  const refreshRemoteAgents = remoteAgents.refresh;
  const refreshSettings = settings.refresh;

  const roster = useMemo<CrewAgent[]>(
    () => [
      ...localAgents.agents,
      ...remoteAgents.agents.map((agent) =>
        agent.source === 'remote' ? agent : { ...agent, source: 'remote' as const },
      ),
    ],
    [localAgents.agents, remoteAgents.agents],
  );

  const sourceVisible = useMemo(
    () =>
      roster.filter(
        (agent) => sourceFilter === 'all' || sourceOf(agent) === sourceFilter,
      ),
    [roster, sourceFilter],
  );

  const selected = useMemo(
    () => roster.find((agent) => crewAgentKey(agent) === selectedKey) ?? null,
    [roster, selectedKey],
  );

  const remoteSelectedId = selected && !isLocalAgent(selected) ? selected.id : null;
  const localSelected = selected && isLocalAgent(selected) ? selected : null;
  const remoteTasks = useCrewTasks(remoteSelectedId);
  const localTasks = useLocalCrewTasks(
    localSelected?.id ?? null,
    localSelected?.cwd ?? '',
  );
  const tasks = isLocalAgent(selected) ? localTasks : remoteTasks;
  const events = useCrewEvents(remoteSelectedId);

  const serverConfigured =
    settings.info?.configured ?? remoteAgents.agents.length > 0;
  const remoteAvailable = serverConfigured || remoteAgents.agents.length > 0;
  const remoteNeedsServer = !remoteAvailable && !remoteAgents.loading;
  const newAgentDisabled = onboardingOpen || creating || !remoteAvailable;

  // Keep a selection while the roster loads or changes underneath it.
  useEffect(() => {
    if (sourceVisible.length === 0) {
      if (sourceFilter !== 'all') setSelectedKey(null);
      return;
    }
    if (
      !selectedKey ||
      !sourceVisible.some((agent) => crewAgentKey(agent) === selectedKey)
    ) {
      setSelectedKey(crewAgentKey(sourceVisible[0]));
    }
  }, [sourceVisible, selectedKey, sourceFilter]);

  const refreshAll = useCallback(async () => {
    await Promise.all([refreshLocalAgents(), refreshRemoteAgents()]);
  }, [refreshLocalAgents, refreshRemoteAgents]);

  const refreshTasks = tasks.refresh;
  const refreshTriggers = triggers.refresh;

  const context: CrewActionContext = useMemo(
    () => ({
      refresh: async () => {
        await refreshAll();
      },
      refreshTasks: async () => {
        await refreshTasks();
      },
      refreshTriggers: async () => {
        await refreshTriggers();
      },
      notify: (message, tone = 'info') => setNotice({ message, tone }),
      confirm: (message) => window.confirm(message),
    }),
    [refreshAll, refreshTasks, refreshTriggers],
  );

  const filtered = useMemo(() => {
    const needle = search.trim().toLowerCase();
    if (!needle) return sourceVisible;
    return sourceVisible.filter((agent) =>
      [
        agent.name,
        agent.description,
        agent.provider,
        agent.model,
        agent.status,
        agent.cwd,
        sourceLabel(agent),
      ]
        .join(' ')
        .toLowerCase()
        .includes(needle),
    );
  }, [sourceVisible, search]);

  const createAgent = useCallback(
    async (values: Record<string, string>) => {
      setCreating(true);
      try {
        const draft = agentDraftFromForm(values);
        if (!draft.name) {
          setNotice({ message: 'Give the bot a name first.', tone: 'error' });
          return;
        }
        const created = await crewCreateAgent(draft);
        setNewAgentOpen(false);
        setNotice({ message: `${created.name} joined the crew.`, tone: 'info' });
        await refreshRemoteAgents();
        setSelectedKey(`remote:${created.id}`);
      } catch (cause) {
        setNotice({ message: toCrewError(cause).message, tone: 'error' });
      } finally {
        setCreating(false);
      }
    },
    [refreshRemoteAgents],
  );

  // The onboarding form owns its own error line, so this one rethrows.
  const createFirstBot = useCallback(
    async (values: Record<string, string>) => {
      const draft = agentDraftFromForm(values);
      const created = await crewCreateAgent(draft);
      await refreshRemoteAgents();
      setSelectedKey(`remote:${created.id}`);
      setNotice({ message: `${created.name} joined the crew.`, tone: 'info' });
    },
    [refreshRemoteAgents],
  );

  const sendPrompt = useCallback(
    async (draft: CrewTaskDraft) => {
      if (!selected) return;
      if (isLocalAgent(selected)) {
        await localRunBot(selected.id, draft.prompt);
        setNotice({ message: `Prompt sent to ${selected.name}.`, tone: 'info' });
        await refreshTasks();
        await refreshLocalAgents();
      } else {
        await crewSendTask(selected.id, draft);
        setNotice({ message: `Prompt sent to ${selected.name}.`, tone: 'info' });
        await refreshTasks();
      }
    },
    [selected, refreshTasks, refreshLocalAgents],
  );

  const localError = localAgents.error;
  const remoteError = remoteAgents.error;
  const allLoading =
    roster.length === 0 &&
    ((localAgents.loading && localAgents.agents.length === 0) ||
      (remoteAgents.loading && remoteAgents.agents.length === 0));
  const filterLoading =
    sourceFilter === 'local'
      ? localAgents.loading && localAgents.agents.length === 0
      : sourceFilter === 'remote'
        ? remoteAgents.loading && remoteAgents.agents.length === 0
        : allLoading;

  const renderEmpty = () => (
    <StatePanel
      icon={<RobotIcon size={20} />}
      sentence={
        search.trim()
          ? 'No bot matches that filter.'
          : sourceFilter === 'local'
            ? 'No local bots yet.'
            : sourceFilter === 'remote'
              ? ROSTER_CONFIG.empty.sentence
              : ROSTER_CONFIG.empty.sentence
      }
      hint={
        search.trim()
          ? 'Try another word, or clear the search.'
          : sourceFilter === 'local'
            ? 'Create a local bot to keep a persistent profile on this device.'
            : ROSTER_CONFIG.empty.hint
      }
      actionLabel={
        search.trim() || !remoteAvailable ? undefined : ROSTER_CONFIG.newAgentLabel
      }
      onAction={
        search.trim() || !remoteAvailable ? undefined : () => setNewAgentOpen(true)
      }
    />
  );

  const renderCards = () => (
    <ul className="crew-cards">
      {filtered.map((agent) => (
        <EntityCard
          key={crewAgentKey(agent)}
          entity={agent}
          title={agent.name}
          fields={AGENT_CARD_FIELDS}
          selected={crewAgentKey(agent) === selectedKey}
          onSelect={() => setSelectedKey(crewAgentKey(agent))}
          ariaLabel={`Open ${agent.name}`}
          leading={<MemberAvatar member={memberForAgent(agent)} size={80} />}
          trailing={
            <span className="crew-card-meta">
              <span className="crew-source-chip" data-source={sourceOf(agent)}>
                {sourceOf(agent) === 'local' ? 'Local' : 'Server'}
              </span>
              <span className="crew-status" data-tone={statusTone(agent.status)}>
                <span className="crew-status-dot" aria-hidden="true" />
                {agent.status || 'unknown'}
              </span>
            </span>
          }
        />
      ))}
    </ul>
  );

  const renderRosterBody = () => {
    if (filterLoading) {
      return <StatePanel icon={<RobotIcon size={20} />} sentence="Loading the crew…" busy />;
    }
    if (sourceFilter === 'local') {
      if (localError) {
        return (
          <StatePanel
            icon={<WarningCircleIcon size={20} />}
            tone="error"
            sentence={localError.message}
            actionLabel={localError.retryable ? 'Retry' : undefined}
            onAction={localError.retryable ? () => void refreshLocalAgents() : undefined}
          />
        );
      }
      return filtered.length === 0 ? renderEmpty() : renderCards();
    }
    if (sourceFilter === 'remote') {
      if (remoteNeedsServer) {
        return (
          <StatePanel
            icon={<RobotIcon size={20} />}
            sentence="No Aleph server connected."
            hint="Add a server address and token in Crew settings to see server agents and save local profiles."
            actionLabel="Server settings"
            onAction={() => setSettingsOpen(true)}
          />
        );
      }
      if (remoteError && !remoteError.needsConfiguration) {
        return (
          <StatePanel
            icon={<WarningCircleIcon size={20} />}
            tone="error"
            sentence={remoteError.message}
            actionLabel={remoteError.retryable ? 'Retry' : undefined}
            onAction={
              remoteError.retryable ? () => void refreshRemoteAgents() : undefined
            }
          />
        );
      }
      return filtered.length === 0 ? renderEmpty() : renderCards();
    }
    if (roster.length === 0) {
      if (localError) {
        return (
          <StatePanel
            icon={<WarningCircleIcon size={20} />}
            tone="error"
            sentence={localError.message}
            actionLabel={localError.retryable ? 'Retry' : undefined}
            onAction={localError.retryable ? () => void refreshLocalAgents() : undefined}
          />
        );
      }
      return renderEmpty();
    }
    return filtered.length === 0 ? renderEmpty() : renderCards();
  };

  return (
    <div className="crew-view">
      <header className="crew-view-head">
        <div className="crew-view-heading">
          <h1>{ROSTER_CONFIG.title}</h1>
          <p>{ROSTER_CONFIG.subtitle}</p>
        </div>
        <div className="crew-view-head-actions">
          <button
            type="button"
            className="crew-icon-btn"
            aria-label="Refresh crew"
            title="Refresh crew"
            disabled={localAgents.loading || remoteAgents.loading}
            onClick={() => void refreshAll()}
          >
            <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.7} color="currentColor" />
          </button>
          <button
            type="button"
            className="crew-icon-btn"
            aria-label="Crew server settings"
            title="Crew server settings"
            aria-expanded={settingsOpen}
            onClick={() => setSettingsOpen((open) => !open)}
          >
            <PhosphorIcon icon={GearIcon} size={14} strokeWidth={1.7} color="currentColor" />
          </button>
          <button
            type="button"
            className="crew-btn crew-btn-primary"
            disabled={newAgentDisabled}
            title={
              remoteAvailable
                ? undefined
                : 'Connect an Aleph server to create server agents.'
            }
            onClick={() => setNewAgentOpen((open) => !open)}
          >
            <PhosphorIcon icon={PlusIcon} size={12} strokeWidth={2} color="currentColor" />
            {ROSTER_CONFIG.newAgentLabel}
          </button>
        </div>
      </header>

      {notice ? (
        <InlineNotice
          message={notice.message}
          tone={notice.tone}
          onDismiss={() => setNotice(null)}
        />
      ) : null}

      {settingsOpen ? (
        <section className="crew-settings-panel" aria-label="Crew server settings">
          <SectionTitle>Aleph server</SectionTitle>
          <CrewSettingsForm
            compact
            onChanged={async () => {
              await Promise.all([refreshSettings(), refreshRemoteAgents()]);
            }}
          />
          {remoteError?.needsConfiguration ? (
            <p className="crew-hint">
              Server agents stay offline until the server address is reachable and the token is
              accepted. Local device bots keep working without a server.
            </p>
          ) : null}
        </section>
      ) : null}

      {onboardingOpen ? (
        <CrewOnboarding
          onCreateBot={createFirstBot}
          onFinish={() => setOnboardingOpen(false)}
        />
      ) : (
        <div className="crew-view-body">
          <aside className="crew-roster" aria-label="Crew bots">
            <label className="crew-search">
              <PhosphorIcon icon={MagnifyingGlassIcon} size={13} strokeWidth={1.7} color="currentColor" />
              <input
                type="search"
                value={search}
                placeholder={ROSTER_CONFIG.searchPlaceholder}
                aria-label={ROSTER_CONFIG.searchPlaceholder}
                onChange={(event) => setSearch(event.target.value)}
              />
            </label>

            <div className="crew-source-switch" role="group" aria-label="Crew source">
              {SOURCE_FILTERS.map((option) => {
                const count =
                  option.id === 'all'
                    ? roster.length
                    : option.id === 'local'
                      ? localAgents.agents.length
                      : remoteAgents.agents.length;
                return (
                  <button
                    key={option.id}
                    type="button"
                    className="crew-source-btn"
                    aria-pressed={sourceFilter === option.id}
                    onClick={() => setSourceFilter(option.id)}
                  >
                    {option.label}
                    <span className="crew-source-count">{count}</span>
                  </button>
                );
              })}
            </div>

            {sourceFilter === 'all' && roster.length > 0 ? (
              <>
                {localError ? (
                  <InlineNotice tone="error" message={localError.message} />
                ) : null}
                {remoteError && !remoteError.needsConfiguration ? (
                  <InlineNotice tone="error" message={remoteError.message} />
                ) : null}
              </>
            ) : null}

            {newAgentOpen ? (
              <ConfigForm
                fields={NEW_AGENT_FIELDS}
                submitLabel="Create bot"
                busyLabel="Creating…"
                busy={creating}
                onSubmit={createAgent}
                onCancel={() => setNewAgentOpen(false)}
              />
            ) : null}

            {renderRosterBody()}
          </aside>

          <section className="crew-detail" aria-label="Bot detail">
            {!selected ? (
              <StatePanel
                icon={<RobotIcon size={20} />}
                sentence={
                  roster.length === 0
                    ? 'Create a bot to send it work.'
                    : 'Select a bot to see its profile, runs and triggers.'
                }
              />
            ) : (
              <>
                <header className="crew-detail-head">
                  <div className="crew-detail-identity">
                    <MemberAvatar member={memberForAgent(selected)} size={132} />
                    <div className="crew-detail-heading">
                      <h2>{selected.name}</h2>
                      <p>{selected.description || memberForAgent(selected).tagline}</p>
                      <div className="crew-detail-meta">
                        <span
                          className="crew-source-chip"
                          data-source={sourceOf(selected)}
                        >
                          {sourceLabel(selected)}
                        </span>
                        <span
                          className="crew-status"
                          data-tone={statusTone(selected.status)}
                        >
                          <span className="crew-status-dot" aria-hidden="true" />
                          {selected.status || 'unknown'}
                        </span>
                        <span className="crew-meta-chip">{modelLabel(selected.provider, selected.model)}</span>
                      </div>
                    </div>
                  </div>
                  <div className="crew-detail-actions">
                    {isLocalAgent(selected) && selected.local_profile ? (
                      <LocalSyncControl
                        profile={selected.local_profile}
                        serverConfigured={serverConfigured}
                        notify={context.notify}
                        onSynced={async () => {
                          await refreshRemoteAgents();
                        }}
                      />
                    ) : null}
                    <ActionBar
                      entity={selected}
                      actions={AGENT_ACTIONS}
                      context={context}
                      label={`${selected.name} actions`}
                    />
                  </div>
                </header>

                <div className="crew-detail-columns">
                  <div className="crew-chat">
                    {AGENT_DETAIL_SECTIONS.map((section) => {
                      switch (section.kind) {
                        case 'composer':
                          return (
                            <section className="crew-section" key={section.id} aria-label={section.title}>
                              <SectionTitle>{section.title}</SectionTitle>
                              <PromptComposer agent={selected} onSend={sendPrompt} />
                            </section>
                          );
                        case 'tasks':
                          return (
                            <section className="crew-section" key={section.id} aria-label={section.title}>
                              <SectionTitle>{section.title}</SectionTitle>
                              <TaskSection
                                tasks={tasks.tasks}
                                loading={tasks.loading}
                                error={tasks.error}
                                context={context}
                                onRetry={() => void refreshTasks()}
                              />
                            </section>
                          );
                        case 'events':
                          return (
                            <section className="crew-section" key={section.id} aria-label={section.title}>
                              <SectionTitle>{section.title}</SectionTitle>
                              {isLocalAgent(selected) ? (
                                <StatePanel
                                  icon={<RobotIcon size={20} />}
                                  sentence="Live events are not streamed for local device bots."
                                  hint="Local run status refreshes by polling while a task is running."
                                />
                              ) : (
                                <EventStream
                                  events={events.events}
                                  state={events.streamState}
                                  error={events.streamError}
                                  onClear={events.clear}
                                />
                              )}
                            </section>
                          );
                        default:
                          return null;
                      }
                    })}
                  </div>

                  <BotPanel
                    agent={selected}
                    tasks={tasks.tasks}
                    triggers={triggers.triggers}
                    triggersLoading={triggers.loading}
                    triggersError={triggers.error}
                    triggersMissing={triggers.missing}
                    context={context}
                    onTriggersChanged={async () => {
                      await refreshTriggers();
                      await refreshTasks();
                    }}
                  />
                </div>
              </>
            )}
          </section>
        </div>
      )}
    </div>
  );
}
