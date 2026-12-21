import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AnimatePresence, motion, type Transition } from 'framer-motion';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import QuestionWidget from './QuestionWidget';
import {
  ArrowRightIcon as ArrowRight01Icon,
  SquareIcon as Square01Icon,
  FolderIcon as Folder01Icon,
  CaretUpIcon as ArrowUp01Icon,
  CaretDownIcon as ArrowDown01Icon,
  CheckIcon as Tick01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  LightningIcon as FlashIcon,
  PuzzlePieceIcon as PuzzleIcon,
  XIcon as Cancel01Icon,
  QuestionIcon,
} from '@phosphor-icons/react';
import { useStore } from '../../../store';
import { useHaruStore, type Project } from '../../../store/haruStore';
import { FONTS } from '../../../components/agentic/constants';
import { Loader } from '../../../packages/motion';
import {
  ActiveDot,
  BUILTIN_COMPOSER_ACTIONS,
  detectComposerTriggers,
  ModelPicker,
  smooth,
  snap,
  useMentions,
  useSlashActions,
} from './index';
import type { ComposerAction } from './index';
import { DictationButton, DictationStatusBar } from '../../../components/dictation/DictationControls';
import { DictationGhost } from '../../../components/dictation/DictationGhost';
import { useDictation } from '../../../components/dictation/useDictation';
import { dictationKeyAction } from '../../../components/dictation/dictationCore';

// ─── Transitions ────────────────────────────────────────────────────────────

const spring: Transition = { type: 'spring', stiffness: 420, damping: 34, mass: 0.7 };

// --- Composer feedback -------------------------------------------------------

/**
 * Every send / steer / stop path ends in a visible, honest outcome.
 *
 * Previously: `handleSend` swallowed a rejection into `console.error`, and
 * `kill_background_command` was `.catch(() => {})` — a failed stop was
 * indistinguishable from a successful one, and the user had no way to learn
 * their message never left the box.
 */
type FeedbackTone = 'ok' | 'error' | 'busy';

interface Feedback {
  tone: FeedbackTone;
  text: string;
}

const FEEDBACK_MS = 4000;

const FEEDBACK_COLOR: Record<FeedbackTone, string> = {
  ok: 'var(--success)',
  error: 'var(--error)',
  busy: 'var(--accent)',
};

function feedbackText(err: unknown, verb: string): string {
  const detail =
    err instanceof Error ? err.message : typeof err === 'string' ? err : String(err ?? 'unknown error');
  return `${verb} failed — ${detail}`;
}

// ─── Props ───────────────────────────────────────────────────────────────────

interface CommandInputWidgetProps {
  isExpanded?: boolean;
  onExpand?: () => void;
  input: string;
  setInput: (val: string) => void;
  onSubmit?: (text: string, meta?: { skills?: string[] }) => Promise<void>;
  /** Canonical thread state; when supplied these override the legacy store flags. */
  agentRunning?: boolean;
  agentBusy?: boolean;
  canSteer?: boolean;
  disabled?: boolean;
  onStop?: () => Promise<void> | void;
}

// ─── Micro-components ────────────────────────────────────────────────────────

// ─── Component ───────────────────────────────────────────────────────────────

export default function CommandInputWidget({
  input,
  setInput,
  onSubmit,
  agentRunning,
  agentBusy,
  canSteer: canSteerOverride,
  disabled = false,
  onStop,
}: CommandInputWidgetProps) {
  const addPilotChatMessage  = useStore((s) => s.addPilotChatMessage);
  const activeTask            = useStore((s) => s.activeTask);
  const pilotChatBusy         = useStore((s) => s.pilotChatBusy);
  const taskList              = useStore((s) => s.taskList);

  const isRunning    = agentRunning ?? activeTask?.status === 'running';
  const isAgentBusy  = agentBusy ?? (pilotChatBusy || isRunning);

  const [busy,          setBusy]          = useState(false);
  const [feedback,      setFeedback]      = useState<Feedback | null>(null);
  const [isProjectOpen, setIsProjectOpen]   = useState(false);
  const [isTodoOpen, setIsTodoOpen]    = useState(true);
  const [showHelp, setShowHelp]       = useState(false);
  const [focused,       setFocused]       = useState(false);

  const composerRef = useRef<HTMLDivElement>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const projectRef  = useRef<HTMLDivElement>(null);
  const helpRef     = useRef<HTMLDivElement>(null);

  // Project Root integration
  const currentProject = useHaruStore((s) => s.currentProject);
  const projects       = useHaruStore((s) => s.projects);
  const selectProject  = useHaruStore((s) => s.selectProject);
  const addProject     = useHaruStore((s) => s.addProject);
  const currentDir      = useStore((s) => s.currentDir);

  const currentFolderLabel = useMemo(() => {
    if (currentProject?.name) return currentProject.name;
    if (currentDir) {
      const parts = currentDir.replace(/[/\\]+$/, '').split(/[/\\]/);
      const lastPart = parts[parts.length - 1];
      return lastPart || currentDir;
    }
    return 'Workspace';
  }, [currentProject, currentDir]);

  const handleSwitchProject = useCallback(async (proj: Project) => {
    await selectProject(proj);
    setIsProjectOpen(false);
  }, [selectProject]);

  const handleBrowseProject = useCallback(async () => {
    try {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const sel = await open({ directory: true, multiple: false, title: 'Select Project Directory' });
      if (sel && typeof sel === 'string') {
        const existing = projects.find((p) => p.path === sel);
        const proj = existing || (await addProject(sel));
        await selectProject(proj);
      }
    } catch (e) {
      console.error('Failed to browse directory:', e);
    }
    setIsProjectOpen(false);
  }, [projects, addProject, selectProject]);

  const handleNewSessionInFolder = useCallback(async () => {
    try {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const sel = await open({ directory: true, multiple: false, title: 'Select Folder for New Session' });
      if (sel && typeof sel === 'string') {
        const existing = projects.find((p) => p.path === sel);
        const proj = existing || (await addProject(sel));
        await selectProject(proj);
      }
    } catch (e) {
      console.error('Failed to create session in folder:', e);
    }
    setIsProjectOpen(false);
  }, [projects, addProject, selectProject]);

  const hasContent    = input.trim().length > 0;
  // While a harness run is active the input is live for steering.
  const harnessSessionId = useStore((s) => s.harnessSessionId);
  const canSteer      = canSteerOverride ?? (isAgentBusy && !!harnessSessionId);
  const isBusyOrAgent = disabled || busy || (isAgentBusy && !canSteer);

  // Keep a ref so send/keydown callbacks don't rebuild on every keystroke
  const inputRef      = useRef(input);
  const busyRef       = useRef(busy);
  const agentBusyRef  = useRef(isAgentBusy);
  const canSteerRef   = useRef(canSteer);
  useEffect(() => { inputRef.current     = input;       }, [input]);
  useEffect(() => { busyRef.current      = busy;        }, [busy]);
  useEffect(() => { agentBusyRef.current = isAgentBusy; }, [isAgentBusy]);
  useEffect(() => { canSteerRef.current  = canSteer;    }, [canSteer]);

  // ── Textarea auto-resize — called inline in onChange, no effect needed ───
  const resizeTextarea = useCallback(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = 'auto';
    const next = Math.min(el.scrollHeight, 220);
    el.style.height = `${next}px`;
  }, []);

  // Only needed on mount to size correctly if input has initial value
  useEffect(() => {
    resizeTextarea();
  }, [resizeTextarea]);

  const applyDictationText = useCallback((value: string) => {
    inputRef.current = value;
    setInput(value);
  }, [setInput]);

  const handleDictationInserted = useCallback(() => {
    resizeTextarea();
    setFeedback({ tone: 'ok', text: 'Transcript inserted — review before sending.' });
  }, [resizeTextarea]);

  const dictation = useDictation({
    rootRef: composerRef,
    textareaRef,
    getValue: () => inputRef.current,
    setValue: applyDictationText,
    onInserted: handleDictationInserted,
    disabled: isBusyOrAgent,
  });
  // Stable members for the keyboard handler's dependency list.
  const dictationPhase = dictation.phase;
  const stopDictation = dictation.stop;

  // ── Close dropdowns on outside click ────────────────────────────────────
  useEffect(() => {
    const handler = (e: MouseEvent) => {
      if (projectRef.current  && !projectRef.current.contains(e.target as Node))  setIsProjectOpen(false);
      if (helpRef.current     && !helpRef.current.contains(e.target as Node))     setShowHelp(false);
    };
    document.addEventListener('mousedown', handler);
    return () => document.removeEventListener('mousedown', handler);
  }, []);

  // ── Auto-focus on mount & event ───────────────────────────────────────────
  useEffect(() => {
    const id = window.setTimeout(() => textareaRef.current?.focus(), 28);
    const handleFocus = () => textareaRef.current?.focus();
    window.addEventListener('haru:focus-input', handleFocus);
    return () => {
      window.clearTimeout(id);
      window.removeEventListener('haru:focus-input', handleFocus);
    };
  }, []);

  // ── Handlers ─────────────────────────────────────────────────────────────

  // Composer core: @mentions + slash actions
  const projectRoot = currentDir || null;
  const mentions = useMentions({
    projectRoot,
    input,
    setInput,
    inputRef,
    textareaRef,
  });
  const slash = useSlashActions({
    projectRoot,
    inputRef,
    textareaRef,
    setInput,
    onSkillPill: mentions.addSkillPill,
  });
  const { skillLabels, clearPills } = mentions;

  const handleSend = useCallback(async () => {
    const text = inputRef.current.trim();
    if (!text || disabled || busyRef.current || (agentBusyRef.current && !canSteerRef.current)) return;
    const skills = skillLabels();
    const steering = canSteerRef.current;
    clearPills();
    setInput('');
    setBusy(true);
    setFeedback({ tone: 'busy', text: steering ? 'Steering the running task…' : 'Sending…' });
    try {
      if (onSubmit) {
        await onSubmit(text, skills.length > 0 ? { skills } : undefined);
      } else {
        await addPilotChatMessage('user', text);
      }
      setFeedback({
        tone: 'ok',
        text: steering ? 'Sent - delivered to the running task' : 'Sent',
      });
    } catch (err) {
      console.error('Send failed:', err);
      setFeedback({ tone: 'error', text: feedbackText(err, steering ? 'Steering' : 'Send') });
    } finally {
      setBusy(false);
    }
  }, [addPilotChatMessage, disabled, onSubmit, setInput, skillLabels, clearPills]);

  /**
   * Stop / abort.
   *
   * Three outcomes, all reported: the local abort flag, the `haru:cancel-command`
   * event the message-level Reject button uses, and the backend kill for a
   * background command. The kill used to be fire-and-forget, so a rejected
   * invoke left the user staring at a button that looked like it had worked.
   */
  const handleStop = useCallback(async () => {
    if (onStop) {
      setFeedback({ tone: 'busy', text: 'Stopping…' });
      try {
        await onStop();
        setFeedback({ tone: 'ok', text: 'Stop requested' });
      } catch (err) {
        console.error('Stop failed:', err);
        setFeedback({ tone: 'error', text: feedbackText(err, 'Stop') });
      }
      return;
    }
    useStore.getState().setAgentAborted(true);
    useStore.setState({ pilotChatBusy: false });
    window.dispatchEvent(new CustomEvent('haru:cancel-command', { detail: { source: 'composer' } }));

    const at = useStore.getState().activeTask;
    if (!at) {
      setFeedback({ tone: 'ok', text: 'Stopped' });
      setBusy(false);
      return;
    }

    setFeedback({ tone: 'busy', text: 'Stopping…' });
    useStore.getState().setActiveTask(null);
    setBusy(false);
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      // `dir` lets the backend mark the chat row cancelled; the process kill
      // itself is keyed on msgId and fails loudly when nothing is running.
      const projectPath = (await import('../../../store/haruStore')).useHaruStore.getState()
        .currentProject?.path;
      await invoke('kill_background_command', { msgId: at.id, dir: projectPath ?? null });
      setFeedback({ tone: 'ok', text: 'Stop requested' });
    } catch (err) {
      console.error('Stop failed:', err);
      setFeedback({ tone: 'error', text: feedbackText(err, 'Stop') });
    }
  }, [onStop]);

  // Confirmation fades on its own; a failure stays until the next action,
  // because it is the one case the user has to act on.
  const feedbackKey = feedback ? `${feedback.tone}:${feedback.text}` : null;
  useEffect(() => {
    if (!feedback || feedback.tone === 'error') return;
    const id = window.setTimeout(() => setFeedback(null), FEEDBACK_MS);
    return () => window.clearTimeout(id);
  }, [feedbackKey, feedback]);

  const handleKeyDown = useCallback(    (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
      if (slash.query !== null) {
        if (e.key === 'ArrowDown') {
          e.preventDefault();
          slash.moveDown();
          return;
        }
        if (e.key === 'ArrowUp') {
          e.preventDefault();
          slash.moveUp();
          return;
        }
        if (e.key === 'Enter' || e.key === 'Tab') {
          e.preventDefault();
          slash.confirm();
          return;
        }
        if (e.key === 'Escape') {
          slash.close();
          return;
        }
      }

      if (mentions.query !== null && mentions.results.length > 0) {
        if (e.key === 'ArrowDown') {
          e.preventDefault();
          mentions.moveDown();
          return;
        }
        if (e.key === 'ArrowUp') {
          e.preventDefault();
          mentions.moveUp();
          return;
        }
        if (e.key === 'Enter' || e.key === 'Tab') {
          e.preventDefault();
          mentions.choose(mentions.results[mentions.selectedIndex]);
          return;
        }
        if (e.key === 'Escape') {
          mentions.close();
          return;
        }
      }

      if (e.key === 'Enter' && (!e.shiftKey || e.metaKey || e.ctrlKey)) {
        // While dictating, Enter commits the take instead of sending;
        // Esc (handled by the dictation hook) cancels.
        if (dictationKeyAction(e.nativeEvent, dictationPhase) === 'commit') {
          e.preventDefault();
          stopDictation();
          return;
        }
        e.preventDefault();
        handleSend();
        return;
      }
      if (e.key === 'Escape') {
        setInput('');
        setShowHelp(false);
      }
    },
    [handleSend, setInput, slash, mentions, dictationPhase, stopDictation],
  );

  // ─── Render ───────────────────────────────────────────────────────────────

  return (
    <div style={{ width: '100%', maxWidth: '100%' }}>
      {/* Minimal compose box */}
      <div
        ref={composerRef}
        style={{
          borderRadius: 'var(--radius-card)',
          background: focused ? 'var(--bg-base)' : 'var(--bg-panel)',
          border: `1px solid ${focused ? 'color-mix(in srgb, var(--text-main) 17%, var(--border-subtle))' : 'var(--border-subtle)'}`,
          boxShadow: focused
            ? 'var(--dock-ring), 0 0 0 1px color-mix(in srgb, var(--text-main) 5%, transparent)'
            : 'var(--dock-ring)',
          overflow: 'visible',
          transition: 'background-color 0.15s ease, border-color 0.15s ease, box-shadow 0.15s ease',
        }}
      >
        {/* ── QuestionWidget embedded at top ── */}
        <QuestionWidget />
        {/* ── TO-DO List (read-only, above toolbar) ── */}
        {taskList.length > 0 && !taskList.every((t) => t.done) && (
          <div style={{ borderBottom: '1px solid var(--border)' }}>
            {/* TO-DO header */}
            <button
              type="button"
              onClick={() => setIsTodoOpen((v) => !v)}
              style={{
                width: '100%',
                display: 'flex',
                alignItems: 'center',
                gap: 8,
                padding: '6px 10px',
                background: 'transparent',
                border: 'none',
                cursor: 'pointer',
                textAlign: 'left',
              }}
            >
              <span
                style={{
                  fontSize: 'var(--font-2xs)',
                  fontFamily: FONTS.sans,
                  fontWeight: 500,
                  color: taskList.every((t) => t.done) ? 'var(--success)' : 'var(--text-muted)',
                  flex: 1,
                  letterSpacing: '0.02em',
                }}
              >
                TO-DO ({taskList.filter((t) => t.done).length}/{taskList.length})
              </span>
              <span style={{ color: 'var(--text-dim)', display: 'flex', flexShrink: 0 }}>
                <PhosphorIcon icon={isTodoOpen ? ArrowUp01Icon : ArrowDown01Icon} size={12} strokeWidth={1.75} color="currentColor" />
              </span>
            </button>

            {/* TO-DO items */}
            <AnimatePresence initial={false}>
              {isTodoOpen && (
                <motion.div
                  initial={{ height: 0, opacity: 0 }}
                  animate={{ height: 'auto', opacity: 1 }}
                  exit={{ height: 0, opacity: 0 }}
                  transition={{ duration: 0.3, ease: [0.16, 1, 0.3, 1] }}
                  style={{ overflow: 'hidden' }}
                >
                  <div
                    style={{
                      padding: '0 6px 6px',
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 1,
                    }}
                  >
                    {taskList.map((task) => (
                      <div
                        key={task.id}
                        style={{
                          display: 'flex',
                          alignItems: 'center',
                          gap: 8,
                          padding: '3px 6px',
                          borderRadius: 'var(--radius-sm)',
                          cursor: 'default',
                        }}
                      >
                        <span
                          style={{
                            display: 'flex',
                            alignItems: 'center',
                            justifyContent: 'center',
                            flexShrink: 0,
                            width: 14,
                            height: 14,
                            borderRadius: 'var(--radius-sm)',
                            border: `1.5px solid ${task.done ? 'var(--success)' : 'color-mix(in srgb, var(--accent) 25%, transparent)'}`,
                            background: task.done
                              ? 'color-mix(in srgb, var(--success) 15%, transparent)'
                              : 'transparent',
                            color: task.done ? 'var(--success)' : 'transparent',
                            transition: 'background 0.15s, border-color 0.15s',
                          }}
                        >
                          {task.done && <PhosphorIcon icon={Tick01Icon} size={9} strokeWidth={2.5} color="var(--success)" />}
                        </span>
                        <span
                          style={{
                            fontSize: 'var(--font-xs)',
                            fontFamily: FONTS.sans,
                            fontWeight: 300,
                            color: task.done ? 'var(--text-dim)' : 'var(--text-main)',
                            textDecoration: task.done ? 'line-through' : 'none',
                            flex: 1,
                            overflow: 'hidden',
                            textOverflow: 'ellipsis',
                            whiteSpace: 'nowrap',
                          }}
                        >
                          {task.description}
                        </span>
                      </div>
                    ))}
                  </div>
                </motion.div>
              )}
            </AnimatePresence>
          </div>
        )}

        {/* ── Toolbar row ── */}
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: 4,
            padding: '5px 8px 0 8px',
          }}
        >
          {/* Provider & model picker (composer core) */}
          <ModelPicker />

          {/* Project Root picker */}
          <div ref={projectRef} style={{ position: 'relative' }}>
            <motion.button
              type="button"
              whileHover={{ backgroundColor: 'var(--overlay-hover)' }}
              whileTap={{ scale: 0.96 }}
              transition={snap}
              onClick={() => setIsProjectOpen((v) => !v)}
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 5,
                height: 24,
                padding: '0 6px',
                borderRadius: 'var(--radius-sm)',
                border: 'none',
                background: isProjectOpen ? 'var(--overlay-active)' : 'transparent',
                color: isProjectOpen ? 'var(--text-main)' : 'var(--text-dim)',
                cursor: 'pointer',
                fontSize: 'var(--font-xs)',
                fontWeight: 400,
                fontFamily: FONTS.sans,
                letterSpacing: '0.01em',
                transition: 'color 0.15s ease, background 0.15s ease',
              }}
              title={`Current session root: ${currentDir || 'Not set'}`}
            >
              <PhosphorIcon icon={Folder01Icon} size={12} strokeWidth={1.4} color="currentColor" />
              <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', maxWidth: 120 }}>{currentFolderLabel}</span>
              <motion.svg
                animate={{ rotate: isProjectOpen ? 180 : 0 }}
                transition={snap}
                width="8" height="8" viewBox="0 0 10 10" fill="none"
                style={{ opacity: 0.45 }}
              >
                <path d="M2 3.5L5 6.5L8 3.5" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
              </motion.svg>
            </motion.button>

            <AnimatePresence>
              {isProjectOpen && (
                <motion.div
                  initial={{ opacity: 0, y: 10, scale: 0.95 }}
                  animate={{ opacity: 1, y: 0,  scale: 1    }}
                  exit={  { opacity: 0, y: 8,  scale: 0.95 }}
                  transition={smooth}
                  style={{
                    position: 'absolute',
                    left: 0,
                    bottom: 'calc(100% + 10px)',
                    width: 230,
                    maxHeight: 280,
                    overflowY: 'auto',
                    zIndex: 200,
                    borderRadius: 'var(--radius-card)',
                    border: '1px solid var(--border-strong)',
                    background: 'var(--bg-panel)',
                    boxShadow: 'var(--elevation-modal)',
                    padding: 4,
                  }}
                >
                  <div style={{
                    padding: '4px 8px 6px',
                    fontSize: 'var(--font-3xs)',
                    fontFamily: FONTS.sans,
                    fontWeight: 500,
                    letterSpacing: '0.1em',
                    textTransform: 'uppercase',
                    color: 'var(--text-faint)',
                  }}>
                    Session Root Folder
                  </div>

                  {projects.map((proj) => {
                    const active = currentProject?.id === proj.id || currentDir === proj.path;
                    return (
                      <motion.button
                        key={proj.id}
                        type="button"
                        whileHover={{ backgroundColor: 'var(--overlay-hover)' }}
                        whileTap={{ scale: 0.985 }}
                        transition={snap}
                        onClick={() => handleSwitchProject(proj)}
                        style={{
                          width: '100%',
                          display: 'flex',
                          justifyContent: 'space-between',
                          alignItems: 'center',
                          gap: 8,
                          padding: '6px 8px',
                          borderRadius: 'var(--radius-input)',
                          border: 'none',
                          background: active ? 'var(--overlay-active)' : 'transparent',
                          color: active ? 'var(--text-main)' : 'var(--text-muted)',
                          cursor: 'pointer',
                          fontSize: 'var(--font-xs)',
                          fontWeight: active ? 500 : 300,
                          fontFamily: FONTS.sans,
                          textAlign: 'left',
                        }}
                      >
                        <div style={{ display: 'flex', alignItems: 'center', gap: 6, minWidth: 0 }}>
                          {active ? <ActiveDot /> : <span style={{ width: 4 }} />}
                          <PhosphorIcon icon={Folder01Icon} size={13} strokeWidth={1.5} color="var(--warning)" style={{ flexShrink: 0 }} />
                          <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{proj.name}</span>
                        </div>
                        {active && <PhosphorIcon icon={Tick01Icon} size={12} strokeWidth={2.5} color="var(--success)" style={{ flexShrink: 0 }} />}
                      </motion.button>
                    );
                  })}

                  <div style={{ height: 1, background: 'var(--overlay-active)', margin: '4px 0' }} />

                  <motion.button
                    type="button"
                    whileHover={{ backgroundColor: 'var(--overlay-hover)' }}
                    whileTap={{ scale: 0.985 }}
                    transition={snap}
                    onClick={handleBrowseProject}
                    style={{
                      width: '100%',
                      display: 'flex',
                      alignItems: 'center',
                      gap: 7,
                      padding: '6px 8px',
                      borderRadius: 'var(--radius-input)',
                      border: 'none',
                      background: 'transparent',
                      color: 'var(--text-muted)',
                      cursor: 'pointer',
                      fontSize: 'var(--font-xs)',
                      fontFamily: FONTS.sans,
                    }}
                  >
                    <PhosphorIcon icon={Folder01Icon} size={13} strokeWidth={1.5} color="var(--accent)" />
                    <span>Change session folder...</span>
                  </motion.button>

                  <motion.button
                    type="button"
                    whileHover={{ backgroundColor: 'var(--overlay-hover)' }}
                    whileTap={{ scale: 0.985 }}
                    transition={snap}
                    onClick={handleNewSessionInFolder}
                    style={{
                      width: '100%',
                      display: 'flex',
                      alignItems: 'center',
                      gap: 7,
                      padding: '6px 8px',
                      borderRadius: 'var(--radius-input)',
                      border: 'none',
                      background: 'transparent',
                      color: 'var(--accent)',
                      cursor: 'pointer',
                      fontSize: 'var(--font-xs)',
                      fontFamily: FONTS.sans,
                    }}
                  >
                    <PhosphorIcon icon={Folder01Icon} size={13} strokeWidth={1.5} color="var(--accent)" />
                    <span>+ New Session in folder...</span>
                  </motion.button>
                </motion.div>
              )}
            </AnimatePresence>
          </div>

          {/* Spacer */}
          <div style={{ flex: 1 }} />
        </div>

        {/* ── Slash Commands Autocomplete Popup ── */}
        <AnimatePresence>
          {slash.isOpen && (
            <motion.div
              initial={{ opacity: 0, y: 8, scale: 0.96 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, y: 6, scale: 0.96 }}
              transition={smooth}
              style={{
                position: 'absolute',
                left: 8,
                right: 8,
                bottom: 'calc(100% + 8px)',
                maxHeight: 260,
                overflowY: 'auto',
                zIndex: 9999,
                borderRadius: 'var(--radius-card)',
                border: '1px solid var(--border-strong)',
                background: 'var(--bg-panel)',
                boxShadow: 'var(--dock-shadow)',
                padding: 6,
              }}
            >
              <div style={{ padding: '4px 8px 6px', fontSize: 'var(--font-3xs)', fontFamily: FONTS.sans, fontWeight: 600, letterSpacing: '0.1em', textTransform: 'uppercase', color: 'var(--accent)' }}>
                {slash.hasExactMatch
                  ? 'Slash Commands'
                  : `No exact match for /${slash.query} — Available Commands:`}
              </div>
              {slash.filtered.map((c: ComposerAction, idx: number) => {
                const active = idx === slash.selectedIndex;
                const displayLabel = c.source === 'skill' ? `/skill:${c.title}` : c.title;
                return (
                  <button
                    key={c.id}
                    type="button"
                    onClick={() => slash.select(c)}
                    style={{
                      width: '100%',
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: 8,
                      padding: '7px 10px',
                      borderRadius: 'var(--radius-input)',
                      border: 'none',
                      background: active ? 'var(--accent-purple-glow)' : 'transparent',
                      color: 'var(--text-main)',
                      cursor: 'pointer',
                      fontSize: 'var(--font-xs)',
                      fontFamily: FONTS.sans,
                      textAlign: 'left',
                    }}
                  >
                    <span style={{ display: 'flex', alignItems: 'center', gap: 7, minWidth: 0, flexShrink: 0 }}>
                      {c.source === 'skill' && <PhosphorIcon icon={CommentAdd01Icon} size={13} strokeWidth={1.6} color="var(--accent)" style={{ flexShrink: 0 }} />}
                      {c.source === 'mcp' && <PhosphorIcon icon={PuzzleIcon} size={13} strokeWidth={1.6} color="var(--warning)" style={{ flexShrink: 0 }} />}
                      {c.source === 'builtin' && <PhosphorIcon icon={FlashIcon} size={13} strokeWidth={1.6} color="var(--accent)" style={{ flexShrink: 0 }} />}
                      <span style={{ fontWeight: 600, color: 'var(--accent)', fontFamily: FONTS.dotmatrix }}>{displayLabel}</span>
                    </span>
                    <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', flex: 1, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{c.description}</span>
                    <span style={{ fontSize: 'var(--font-3xs)', fontFamily: FONTS.mono, letterSpacing: '0.08em', textTransform: 'uppercase', color: 'var(--text-faint)', background: 'var(--overlay-hover)', padding: '1px 5px', borderRadius: 'var(--radius-sm)', flexShrink: 0 }}>
                      {c.source}
                    </span>
                  </button>
                );
              })}
            </motion.div>
          )}
        </AnimatePresence>

        {/* ── @ Mentions Autocomplete Popup ── */}
        <AnimatePresence>
          {mentions.isOpen && (
            <motion.div
              initial={{ opacity: 0, y: 8, scale: 0.96 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, y: 6, scale: 0.96 }}
              transition={smooth}
              style={{
                position: 'absolute',
                left: 8,
                right: 8,
                bottom: 'calc(100% + 8px)',
                maxHeight: 260,
                overflowY: 'auto',
                zIndex: 9999,
                borderRadius: 'var(--radius-card)',
                border: '1px solid var(--border-strong)',
                background: 'var(--bg-panel)',
                boxShadow: 'var(--dock-shadow)',
                padding: 6,
              }}
            >
              <div style={{ padding: '4px 8px 6px', fontSize: 'var(--font-3xs)', fontFamily: FONTS.sans, fontWeight: 600, letterSpacing: '0.1em', textTransform: 'uppercase', color: 'var(--warning)' }}>
                Tag Workspace File Context (@)
              </div>
              {mentions.results.map((file, idx) => {
                const active = idx === mentions.selectedIndex;
                return (
                  <button
                    key={file.path}
                    type="button"
                    onClick={() => mentions.choose(file)}
                    style={{
                      width: '100%',
                      display: 'flex',
                      alignItems: 'center',
                      gap: 8,
                      padding: '7px 10px',
                      borderRadius: 'var(--radius-input)',
                      border: 'none',
                      background: active ? 'var(--accent-purple-glow)' : 'transparent',
                      color: 'var(--text-main)',
                      cursor: 'pointer',
                      fontSize: 'var(--font-xs)',
                      fontFamily: FONTS.sans,
                      textAlign: 'left',
                    }}
                  >
                    <PhosphorIcon icon={Folder01Icon} size={13} strokeWidth={1.5} color="var(--warning)" style={{ flexShrink: 0, opacity: 0.8 }} />
                    <span style={{ fontWeight: 500 }}>{file.name}</span>
                    <span style={{ fontSize: 'var(--font-3xs)', fontFamily: FONTS.mono, color: 'var(--text-muted)', marginLeft: 'auto', maxWidth: 180, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                      {file.path}
                    </span>
                  </button>
                );
              })}
            </motion.div>
          )}
        </AnimatePresence>

        {/* -- Context Pills -- */}
        {mentions.pills.length > 0 && (
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, padding: '6px 12px 0' }}>
            <AnimatePresence initial={false}>
              {mentions.pills.map((pill) => (
                <motion.span
                  key={pill.id}
                  initial={{ opacity: 0, scale: 0.9 }}
                  animate={{ opacity: 1, scale: 1 }}
                  exit={{ opacity: 0, scale: 0.9 }}
                  transition={snap}
                  style={{
                    display: 'inline-flex',
                    alignItems: 'center',
                    gap: 5,
                    height: 22,
                    padding: '0 5px 0 8px',
                    borderRadius: 'var(--radius-card)',
                    background: 'var(--bg-card)',
                    border: '1px solid var(--border)',
                    color: 'var(--text-muted)',
                    fontSize: 'var(--font-2xs)',
                    fontFamily: FONTS.sans,
                    fontWeight: 400,
                    letterSpacing: '0.01em',
                  }}
                >
                  {pill.kind === 'file' ? (
                    <PhosphorIcon icon={Folder01Icon} size={11} strokeWidth={1.5} color="var(--warning)" style={{ flexShrink: 0, opacity: 0.85 }} />
                  ) : (
                    <PhosphorIcon icon={CommentAdd01Icon} size={11} strokeWidth={1.5} color="var(--accent)" />
                  )}
                  <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', maxWidth: 180 }}>
                    {pill.label}
                  </span>
                  <span style={{ fontSize: 'var(--font-3xs)', textTransform: 'uppercase', letterSpacing: '0.06em', color: 'var(--text-faint)', userSelect: 'none' }}>
                    {pill.detail ?? pill.kind}
                  </span>
                  <button
                    type="button"
                    aria-label={`Remove ${pill.kind} ${pill.label}`}
                    onClick={() => mentions.removePill(pill.id)}
                    onMouseEnter={(e) => {
                      e.currentTarget.style.background = 'var(--overlay-hover)';
                      e.currentTarget.style.color = 'var(--text-main)';
                    }}
                    onMouseLeave={(e) => {
                      e.currentTarget.style.background = 'transparent';
                      e.currentTarget.style.color = 'var(--text-faint)';
                    }}
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'center',
                      width: 15,
                      height: 15,
                      borderRadius: 'var(--radius-circle)',
                      border: 'none',
                      background: 'transparent',
                      color: 'var(--text-faint)',
                      cursor: 'pointer',
                      padding: 0,
                      marginLeft: 1,
                      transition: 'background 0.15s ease, color 0.15s ease',
                    }}
                  >
                    <PhosphorIcon icon={Cancel01Icon} size={9} strokeWidth={1.8} color="currentColor" />
                  </button>
                </motion.span>
              ))}
            </AnimatePresence>
          </div>
        )}

        <DictationStatusBar dictation={dictation} />

        {/* ── Textarea ── */}
        <style>{`
          .haru-command-input::placeholder {
            color: var(--text-dim) !important;
          }
        `}</style>
        <div style={{ padding: '7px 12px 1px' }}>
          <div className="haru-dictation-ghost-host">
            <textarea
              className="haru-command-input"
              ref={textareaRef}
              rows={1}
            value={input}
            onChange={(e) => {
              const val = e.target.value;
              inputRef.current = val;
              setInput(val);
              const el = e.target;
              el.style.height = 'auto';
              el.style.height = `${Math.min(el.scrollHeight, 220)}px`;

              const cursorPos = el.selectionStart || val.length;
              const triggers = detectComposerTriggers(val, cursorPos);

              if (triggers.slash !== null) {
                slash.open(triggers.slash);
                mentions.close();
                return;
              }
              slash.close();

              if (triggers.at !== null) {
                mentions.open(triggers.at);
              } else {
                mentions.close();
              }
            }}
            onKeyDown={handleKeyDown}
            onFocus={() => { setFocused(true); slash.refreshSkills(); }}
            onBlur={() => setFocused(false)}
            placeholder={
            canSteer
              ? 'Steer the running agent…'
              : 'Describe a task…'
          }
            disabled={isBusyOrAgent}
            style={{
              width: '100%',
              resize: 'none',
              outline: 'none',
              border: 'none',
              background: 'transparent',
              color: 'var(--text-main)',
              caretColor: 'var(--text-muted)',
              fontFamily: FONTS.sans,
              fontWeight: 300,
              fontSize: 'var(--font-md)',
              lineHeight: 1.55,
              padding: 0,
              margin: 0,
              minHeight: 38,
              maxHeight: 220,
              overflowY: 'auto',
              overflowX: 'hidden',
              opacity: isBusyOrAgent ? 0.5 : 1,
              transition: 'opacity 0.2s ease',
              // Crisp scrollbar
              scrollbarWidth: 'thin',
              scrollbarColor: 'color-mix(in srgb, var(--text-main) 8%, transparent) transparent',
            }}
          />
            <DictationGhost
              textareaRef={textareaRef}
              value={input}
              ghost={dictation.status?.ghost_text_enabled === false ? '' : dictation.partial}
            />
          </div>
        </div>

        {/* ── Active Command & Mention Badges ── */}
        {(() => {
          const activeCommands = BUILTIN_COMPOSER_ACTIONS.filter((c) => input.includes(c.title));
          const pillFileLabels = new Set(mentions.pills.filter((p) => p.kind === 'file').map((p) => p.label));
          const atMentions = [...new Set([...input.matchAll(/@([\w./\\-]+)/g)].map((m) => m[1]).filter(Boolean))]
            .filter((m) => !pillFileLabels.has(m));
          if (activeCommands.length === 0 && atMentions.length === 0) return null;
          return (
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, padding: '4px 12px 0' }}>
              {activeCommands.map((cmd) => (
                <span
                  key={cmd.id}
                  style={{
                    fontSize: 'var(--font-3xs)',
                    fontWeight: 500,
                    fontFamily: FONTS.sans,
                    padding: '1px 7px',
                    borderRadius: 'var(--radius-sm)',
                    background: 'var(--accent-purple-dim)',
                    color: 'var(--accent-purple)',
                    border: '1px solid color-mix(in srgb, var(--accent-purple) 25%, transparent)',
                    letterSpacing: '0.01em',
                  }}
                >
                  {cmd.title}
                </span>
              ))}
              {atMentions.map((mention) => (
                <span
                  key={mention}
                  style={{
                    fontSize: 'var(--font-3xs)',
                    fontWeight: 500,
                    fontFamily: FONTS.sans,
                    padding: '1px 7px',
                    borderRadius: 'var(--radius-sm)',
                    background: 'color-mix(in srgb, var(--warning) 12%, transparent)',
                    color: 'var(--warning)',
                    border: '1px solid color-mix(in srgb, var(--warning) 25%, transparent)',
                    letterSpacing: '0.01em',
                  }}
                >
                  @{mention}
                </span>
              ))}
            </div>
          );
        })()}

        {/* -- Feedback row - every send / steer / stop ends in a visible outcome -- */}
        <AnimatePresence>
          {feedback && (
            <motion.div
              key="haru-composer-feedback"
              role="status"
              aria-live="polite"
              initial={{ opacity: 0, height: 0 }}
              animate={{ opacity: 1, height: 'auto' }}
              exit={{ opacity: 0, height: 0 }}
              transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
              style={{ overflow: 'hidden' }}
            >
              <div
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  gap: 7,
                  margin: '0 12px 6px',
                  padding: '4px 8px',
                  borderRadius: 'var(--radius-sm)',
                  fontSize: 'var(--font-2xs)',
                  fontFamily: FONTS.sans,
                  fontWeight: 300,
                  color: FEEDBACK_COLOR[feedback.tone],
                  background: `color-mix(in srgb, ${FEEDBACK_COLOR[feedback.tone]} 8%, transparent)`,
                  border: `1px solid color-mix(in srgb, ${FEEDBACK_COLOR[feedback.tone]} 20%, transparent)`,
                }}
              >
                {feedback.tone === 'busy' ? (
                  <Loader size={3} gap={2} style={{ flexShrink: 0 }} />
                ) : feedback.tone === 'ok' ? (
                  <PhosphorIcon icon={Tick01Icon} size={10} strokeWidth={2} color="currentColor" style={{ flexShrink: 0 }} />
                ) : (
                  <PhosphorIcon icon={Cancel01Icon} size={10} strokeWidth={1.8} color="currentColor" style={{ flexShrink: 0 }} />
                )}
                <span style={{ minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                  {feedback.text}
                </span>
              </div>
            </motion.div>
          )}
        </AnimatePresence>

        {/* ── Bottom action row ── */}
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'flex-end',
            padding: '2px 8px 7px',
            gap: 6,
          }}
        >
          {/* Keyboard hints and the mode line live behind one `?` toggle - they explain the box, but the box itself should stay minimal. */}
          <div ref={helpRef} style={{ position: 'relative', marginRight: 'auto', paddingLeft: 2, display: 'flex' }}>
            <motion.button
              type="button"
              onClick={() => setShowHelp((v) => !v)}
              whileTap={{ scale: 0.94 }}
              transition={snap}
              title="Keyboard shortcuts"
              aria-label="Keyboard shortcuts"
              aria-expanded={showHelp}
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'center',
                width: 20,
                height: 20,
                borderRadius: 'var(--radius-container)',
                border: 'none',
                background: showHelp ? 'var(--overlay-active)' : 'transparent',
                color: 'var(--text-faint)',
                cursor: 'pointer',
                padding: 0,
                transition: 'background 0.15s ease, color 0.15s ease',
              }}
              onMouseEnter={(e) => {
                e.currentTarget.style.background = 'var(--overlay-hover)';
                e.currentTarget.style.color = 'var(--text-muted)';
              }}
              onMouseLeave={(e) => {
                e.currentTarget.style.background = showHelp ? 'var(--overlay-active)' : 'transparent';
                e.currentTarget.style.color = 'var(--text-faint)';
              }}
            >
              <PhosphorIcon icon={QuestionIcon} size={12} strokeWidth={1.6} color="currentColor" />
            </motion.button>

            <AnimatePresence>
              {showHelp && (
                <motion.div
                  initial={{ opacity: 0, y: 6, scale: 0.97 }}
                  animate={{ opacity: 1, y: 0, scale: 1 }}
                  exit={{ opacity: 0, y: 6, scale: 0.97 }}
                  transition={smooth}
                  style={{
                    position: 'absolute',
                    left: 0,
                    bottom: 'calc(100% + 8px)',
                    width: 232,
                    zIndex: 200,
                    borderRadius: 'var(--radius-card)',
                    background: 'var(--bg-panel)',
                    boxShadow: 'var(--dock-shadow)',
                    padding: '8px 10px',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 5,
                  }}
                >
                  {[
                    { keys: 'Enter', label: 'send' },
                    { keys: 'Shift+Enter', label: 'newline' },
                    { keys: 'Esc', label: 'clear the box' },
                    { keys: '/', label: 'slash commands' },
                    { keys: '@', label: 'attach a file' },
                  ].map((h) => (
                    <span key={h.keys} style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                      {/* The chip itself is `.haru-kbd`; only the label column
                          width is set here so the descriptions line up. */}
                      <span className="haru-kbd" style={{ minWidth: 66, textAlign: 'center' }}>
                        {h.keys}
                      </span>
                      <span style={{ fontSize: 'var(--font-2xs)', fontFamily: FONTS.sans, color: 'var(--text-dim)' }}>{h.label}</span>
                    </span>
                  ))}
                  <span style={{ height: 1, background: 'var(--border-subtle)', margin: '3px 0 1px' }} />
                  <span style={{ fontSize: 'var(--font-2xs)', fontFamily: FONTS.sans, color: 'var(--text-faint)', lineHeight: 1.45 }}>
                    {canSteer
                      ? 'A task is running - messages steer it.'
                      : 'Auto - intent-driven: answers, plans, or builds automatically. Every message starts a fresh task with clean context.'}
                  </span>
                </motion.div>
              )}
            </AnimatePresence>
          </div>

          {/* Char count when long */}
          <AnimatePresence>
            {input.length > 200 && (
              <motion.span
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0 }}
                transition={snap}
                style={{
                  marginRight: 'auto',
                  paddingLeft: 2,
                  fontSize: 'var(--font-3xs)',
                  fontFamily: FONTS.mono,
                  color: input.length > 800 ? 'var(--error)' : 'var(--text-faint)',
                  letterSpacing: '0.02em',
                }}
              >
                {input.length}
              </motion.span>
            )}
          </AnimatePresence>

          <DictationButton dictation={dictation} />

          {/* Send / Stop */}
          <AnimatePresence mode="wait">
            {isAgentBusy ? (
              <motion.button
                key="stop"
                type="button"
                initial={{ opacity: 0, scale: 0.9 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.9 }}
                transition={spring}
                whileTap={{ scale: 0.95 }}
                onClick={() => { void handleStop(); }}
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  gap: 5,
                  height: 28,
                  padding: '0 10px 0 8px',
                  borderRadius: 'var(--radius-input)',
                  border: 'none',
                  background: 'color-mix(in srgb, var(--error) 8%, transparent)',
                  color: 'var(--error)',
                  cursor: 'pointer',
                  fontSize: 'var(--font-xs)',
                  fontWeight: 400,
                  fontFamily: FONTS.sans,
                  transition: 'background 0.15s ease',
                }}
                onMouseEnter={e => { e.currentTarget.style.background = 'color-mix(in srgb, var(--error) 14%, transparent)'; }}
                onMouseLeave={e => { e.currentTarget.style.background = 'color-mix(in srgb, var(--error) 8%, transparent)'; }}
              >
                <PhosphorIcon icon={Square01Icon} size={11} strokeWidth={1.6} color="currentColor" />
                <span>Stop</span>
              </motion.button>
            ) : (
              <motion.button
                key="send"
                type="button"
                initial={{ opacity: 0, scale: 0.9 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.9 }}
                transition={spring}
                whileHover={hasContent ? { scale: 1.03 } : undefined}
                whileTap={hasContent ? { scale: 0.96 } : undefined}
                onClick={() => { void handleSend(); }}
                disabled={!hasContent}
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  gap: 5,
                  height: 28,
                  padding: hasContent ? '0 11px 0 9px' : '0',
                  width: hasContent ? 'auto' : 28,
                  justifyContent: 'center',
                  borderRadius: 'var(--radius-input)',
                  border: 'none',
                  background: hasContent ? 'var(--accent-purple)' : 'var(--overlay-active)',
                  color: hasContent ? 'var(--text-main)' : 'var(--text-faint)',
                  cursor: hasContent ? 'pointer' : 'default',
                  fontSize: 'var(--font-xs)',
                  fontWeight: 500,
                  fontFamily: FONTS.sans,
                  boxShadow: 'none',
                  transition: 'background 0.18s, color 0.18s, box-shadow 0.18s, padding 0.18s, width 0.18s',
                }}
              >
                <PhosphorIcon icon={ArrowRight01Icon} size={13} strokeWidth={1.8} color="currentColor" />
                <AnimatePresence>
                  {hasContent && (
                    <motion.span
                      initial={{ opacity: 0, width: 0 }}
                      animate={{ opacity: 1, width: 'auto' }}
                      exit={{ opacity: 0, width: 0 }}
                      transition={snap}
                    >
                      Send
                    </motion.span>
                  )}
                </AnimatePresence>
              </motion.button>
            )}
          </AnimatePresence>
        </div>
      </div>
    </div>
  );
}
