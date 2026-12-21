import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  ChatCircleDotsIcon as AiChat01Icon,
  HardDrivesIcon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { useAgentPrefs } from '../../agent-window/prefs';
import {
  formatScheduleLabel,
  parseScheduleSlashCommand,
  scheduledTasksCreate,
  scheduledTasksList,
} from '../../lib/api/scheduledTasks';
import CommandInputWidget from '../../components/agentic/CommandInputWidget';
import { Loader } from '../../packages/motion';
import ThreadTranscript from '../../components/agentic/thread/ThreadTranscript';
import { useCanonicalThread } from '../../lib/agent/thread/useCanonicalThread';
import { useSurfaceSwitch } from '../../lib/surfaceContext';
import { PlanReview } from '../../components/PlanReview';
import type { ExecutionPlan } from '../../lib/agent/plan-store';
import { RequirementsWizard } from '../../components/panels/RequirementsWizard';
import ChatDock, { type ChatDockSurface } from './ChatDock';

interface ChatPanelProps {
  input: string;
  setInput: (val: string) => void;
  /** Retained for the shell contract; the canonical thread owns sending now. */
  onSubmit?: (text: string) => Promise<void>;
  liveCmdOutput?: string;
}

function ChatPanel({ input, setInput }: ChatPanelProps) {
  const activeExecutionPlan = useStore((s) => s.activeExecutionPlan);
  const projectDir = useStore((s) => s.currentDir);
  const setActiveExecutionPlan = useStore((s) => s.setActiveExecutionPlan);
  const setRequirementsBrief = useStore((s) => s.setRequirementsBrief);
  const projectName = useHaruStore((s) => s.currentProject?.name);
  const setDraft = useAgentPrefs((s) => s.setDraft);
  const surfaceSwitch = useSurfaceSwitch();
  // The IDE stays mounted behind the ADE. Global shortcuts and cross-surface
  // send events belong only to the visible surface.
  const surfaceActive = !surfaceSwitch || surfaceSwitch.surface === 'ide';
  const thread = useCanonicalThread(projectDir ?? null);

  const [showWizard, setShowWizard] = useState(false);
  const [dockOpen, setDockOpen] = useState(false);
  const [dockSurface, setDockSurface] = useState<ChatDockSurface>('sftp');
  const selectRef = useRef<HTMLSelectElement>(null);
  const draftKeyRef = useRef<string | null>(null);
  const lastInputRef = useRef(input);

  // Drafts are keyed exactly like the agent window composer (`threadId`, or
  // `home:<project>` for a new thread), so text typed in either surface is the
  // same draft. The IDE keeps its own visible value but persists through prefs.
  // A thread switch saves the old text first, then restores the new thread's
  // draft — including on first mount after a restart.
  useEffect(() => {
    const previous = draftKeyRef.current;
    if (previous === thread.draftKey) return;
    if (previous !== null) setDraft(previous, input);
    draftKeyRef.current = thread.draftKey;
    const saved = useAgentPrefs.getState().drafts[thread.draftKey] ?? '';
    if (previous === null && input.trim() && !saved) {
      setDraft(thread.draftKey, input);
    } else {
      setInput(saved);
    }
  }, [input, setDraft, setInput, thread.draftKey]);

  // Text can also arrive from outside the composer (`haru:agent-suggestion`,
  // a seeded prompt). Keep the visible draft in sync without letting the
  // switch render above write the previous thread's text into the new key.
  useEffect(() => {
    if (lastInputRef.current === input) return;
    lastInputRef.current = input;
    if (draftKeyRef.current) setDraft(draftKeyRef.current, input);
  }, [input, setDraft]);

  const handleInput = useCallback(
    (value: string) => {
      setInput(value);
      lastInputRef.current = value;
      if (draftKeyRef.current) setDraft(draftKeyRef.current, value);
    },
    [setDraft, setInput],
  );

  const handleOpenThreadPicker = useCallback(() => {
    const select = selectRef.current;
    if (!select) return;
    setDockOpen(false);
    if (typeof select.showPicker === 'function') {
      try {
        select.showPicker();
        return;
      } catch {
        // WebView2 can refuse a synthetic picker; focus still exposes the list.
      }
    }
    select.focus();
  }, []);

  const handleNewThread = useCallback(() => {
    if (dockOpen) setDockOpen(false);
    thread.startNewThread();
  }, [dockOpen, thread]);

  const handleThreadChange = useCallback(
    (event: React.ChangeEvent<HTMLSelectElement>) => {
      const value = event.target.value;
      if (!value) thread.startNewThread();
      else thread.selectThread(value);
    },
    [thread],
  );

  // The dock is a chat-side surface, so its shortcut and the shell-level open
  // events live here rather than in AppShell (whose chrome is owned elsewhere).
  // Ctrl+Alt+F matches the agent window's Server files chord.
  useEffect(() => {
    if (!surfaceActive) return;
    const openSftp = () => {
      setDockSurface('sftp');
      setDockOpen(true);
    };
    const openFiles = () => {
      setDockSurface('files');
      setDockOpen(true);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (!(event.ctrlKey || event.metaKey) || !event.altKey || event.shiftKey) return;
      if (event.key.toLowerCase() !== 'f') return;
      event.preventDefault();
      setDockSurface('sftp');
      setDockOpen((value) => !value);
    };
    window.addEventListener('haru:open-chat-dock', openSftp);
    window.addEventListener('haru:open-chat-files', openFiles);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('haru:open-chat-dock', openSftp);
      window.removeEventListener('haru:open-chat-files', openFiles);
      window.removeEventListener('keydown', onKey);
    };
  }, [surfaceActive]);

  const handleApprovePlan = useCallback((plan: ExecutionPlan) => {
    setActiveExecutionPlan(plan);
  }, [setActiveExecutionPlan]);

  const handleRevisePlan = useCallback(() => {
    setActiveExecutionPlan(null);
    setShowWizard(true);
  }, [setActiveExecutionPlan]);

  const handleCancelPlan = useCallback(() => {
    setActiveExecutionPlan(null);
  }, [setActiveExecutionPlan]);

  const handleWizardComplete = useCallback((brief: string) => {
    setShowWizard(false);
    setRequirementsBrief(brief);
  }, [setRequirementsBrief]);

  const handleSkipWizard = useCallback(() => {
    setShowWizard(false);
  }, []);

  const handleSubmit = useCallback(
    async (text: string, meta?: { skills?: string[] }) => {
      const command = parseScheduleSlashCommand(text);
      if (command) {
        if (!projectDir) {
          setInput(text);
          throw new Error('Select a workspace before scheduling tasks.');
        }
        const store = useStore.getState();
        if (command.kind === 'open_tasks') {
          const list = await scheduledTasksList(projectDir);
          store.addNotification(
            list.length === 0
              ? 'No scheduled tasks for this project yet.'
              : `${list.length} scheduled task${list.length === 1 ? '' : 's'} — open the agent window → Tasks to manage them.`,
            'info',
          );
          return;
        }
        try {
          const profile = store.profile;
          const created = await scheduledTasksCreate({
            dir: projectDir,
            prompt: command.prompt,
            trigger: command.trigger,
            interval_minutes: command.interval_minutes,
            daily_time: command.daily_time,
            chat_pattern: command.chat_pattern,
            provider: profile?.aiEditApiProvider || undefined,
            model: profile?.aiModel || undefined,
            enabled: true,
          });
          store.addNotification(
            `Automation "${created.name}" (${formatScheduleLabel(created)}) saved.`,
            'success',
          );
        } catch (cause) {
          setInput(text);
          throw cause;
        }
        return;
      }

      const result = await thread.send(text, meta);
      if (!result.ok) {
        // The composer clears itself before awaiting; put the text back so a
        // failed send never eats the prompt.
        setInput(text);
        throw new Error(result.error ?? 'The message could not be sent.');
      }
    },
    [projectDir, setInput, thread],
  );

  const handleRegenerate = useCallback(() => {
    if (!thread.lastUserPrompt) return;
    void thread.send(thread.lastUserPrompt).then((result) => {
      if (!result.ok) useStore.getState().addNotification(result.error ?? 'Could not rerun the task.', 'error');
    });
  }, [thread]);

  // One-click prompts from other IDE surfaces (the LSP setup row) join the same
  // canonical thread. The old `haru:agent-suggestion` event still routes through
  // AppShell's legacy send until that listener is retired.
  useEffect(() => {
    if (!surfaceActive) return;
    const handler = (event: Event) => {
      const detail = (event as CustomEvent<{ prompt?: string; send?: boolean }>).detail;
      const prompt = detail?.prompt?.trim();
      if (!prompt || !detail?.send) return;
      void handleSubmit(prompt).catch((cause) => {
        const message = cause instanceof Error ? cause.message : String(cause);
        useStore.getState().addNotification(message, 'error');
      });
    };
    window.addEventListener('haru:canonical-agent-send', handler);
    return () => window.removeEventListener('haru:canonical-agent-send', handler);
  }, [handleSubmit, surfaceActive]);

  const busy = thread.running || thread.busy;
  const canRegenerate = !!thread.lastUserPrompt && !busy;
  const counts = useMemo(() => {
    const total = thread.messages.filter((message) => !message.live).length;
    if (total === 0) return '';
    return `${total} message${total === 1 ? '' : 's'}`;
  }, [thread.messages]);

  const toggleDock = useCallback(() => {
    if (dockOpen && dockSurface === 'sftp') {
      setDockOpen(false);
      return;
    }
    setDockSurface('sftp');
    setDockOpen(true);
  }, [dockOpen, dockSurface]);

  const handleOpenInIde = useCallback((path: string) => {
    void useStore.getState().openFile(path);
    setDockOpen(false);
  }, []);

  const actions = useMemo(
    () => [
      { key: 'regenerate', label: 'Run the last message again', icon: RefreshIcon, disabled: !canRegenerate, active: false, onClick: handleRegenerate },
      { key: 'new', label: 'New thread', icon: Add01Icon, disabled: false, active: thread.threadId === null, onClick: handleNewThread },
      {
        key: 'dock',
        label: dockOpen && dockSurface === 'sftp' ? 'Hide server files' : 'Server files (SFTP)',
        icon: HardDrivesIcon,
        disabled: false,
        active: dockOpen && dockSurface === 'sftp',
        onClick: toggleDock,
      },
    ],
    [canRegenerate, dockOpen, dockSurface, handleNewThread, handleRegenerate, thread.threadId, toggleDock],
  );

  return (
    <>
      {/* PlanReview modal */}
      {activeExecutionPlan && activeExecutionPlan.steps && !activeExecutionPlan.isApproved && (
        <PlanReview
          plan={activeExecutionPlan}
          onApprove={handleApprovePlan}
          onRevise={handleRevisePlan}
          onCancel={handleCancelPlan}
        />
      )}

      {/* RequirementsWizard panel */}
      {showWizard && projectDir && (
        <div className="wizard-overlay">
          <div className="wizard-sidebar">
            <RequirementsWizard
              dir={projectDir}
              onComplete={handleWizardComplete}
              onSkip={handleSkipWizard}
            />
          </div>
        </div>
      )}

      <div className="haru-chat-panel">
        <div className="haru-chat-header">
          <span className="haru-chat-brand" style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
            <PhosphorIcon icon={AiChat01Icon} size={14} strokeWidth={1.5} color="var(--accent)" />
            Haru
          </span>

          <label className="haru-chat-thread" title={projectName ? `Project — ${projectName}` : 'No project selected'}>
            <select
              ref={selectRef}
              value={thread.threadId ?? ''}
              onChange={handleThreadChange}
              disabled={!projectDir || thread.threads.length === 0}
              aria-label="Conversation thread"
            >
              <option value="">New thread</option>
              {thread.threads.map((item) => (
                <option key={item.threadId} value={item.threadId}>
                  {item.title}
                  {item.running ? ' · running' : ''}
                  {item.queuedCount > 0 ? ` · ${item.queuedCount} queued` : ''}
                </option>
              ))}
            </select>
          </label>

          {busy ? (
            <span className="haru-chat-working">
              <Loader variant="dots" size={3} gap={2} style={{ color: 'var(--accent)' }} />
              <span>{thread.running && thread.liveTool ? thread.liveTool : 'working'}</span>
            </span>
          ) : (
            counts && <span className="haru-chat-counts">{counts}</span>
          )}

          <div className="haru-chat-actions">
            {actions.map((a) => (
              <motion.button
                key={a.key}
                type="button"
                className={`haru-chat-action${a.active ? ' is-active' : ''}`}
                title={a.label}
                aria-label={a.label}
                aria-pressed={a.key === 'dock' ? a.active : undefined}
                aria-controls={a.key === 'dock' && dockOpen ? 'haru-chat-dock' : undefined}
                aria-expanded={a.key === 'dock' ? dockOpen : undefined}
                aria-keyshortcuts={a.key === 'dock' ? 'Control+Alt+F' : undefined}
                disabled={a.disabled}
                onClick={a.onClick}
                whileTap={a.disabled ? undefined : { scale: 0.94 }}
                transition={{ duration: 0.14, ease: [0.16, 1, 0.3, 1] }}
              >
                <PhosphorIcon icon={a.icon} size={13} strokeWidth={1.6} color="currentColor" />
              </motion.button>
            ))}
          </div>
        </div>

        <div className="haru-chat-messages">
          <ThreadTranscript
            thread={thread}
            onPickThread={handleOpenThreadPicker}
            onNewThread={handleNewThread}
          />
        </div>

        <ChatDock
          open={dockOpen}
          active={dockSurface}
          onActiveChange={setDockSurface}
          onClose={() => setDockOpen(false)}
          projectDir={projectDir}
          onOpenInIde={handleOpenInIde}
        />

        <div className="haru-chat-composer">
          <div className="haru-chat-inner">
            <CommandInputWidget
              input={input}
              setInput={handleInput}
              onSubmit={handleSubmit}
              agentRunning={thread.running}
              agentBusy={busy}
              canSteer={thread.canSteer}
              disabled={!projectDir}
              onStop={thread.stop}
            />
          </div>
        </div>
      </div>
    </>
  );
}

export default memo(ChatPanel);
