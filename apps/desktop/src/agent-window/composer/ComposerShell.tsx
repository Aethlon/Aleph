import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  CaretDownIcon as ArrowDown01Icon,
  CaretUpIcon as ArrowUp01Icon,
  PaperclipIcon as Attachment01Icon,
  XIcon as Cancel01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  DesktopIcon as ComputerIcon,
  FolderIcon as Folder01Icon,
  GitBranchIcon,
  ImageIcon as Image01Icon,
  FilePdfIcon,
  PaintBrushIcon as PaintBoardIcon,
  PauseIcon,
  PuzzlePieceIcon as PuzzleIcon,
  LightningIcon as FlashIcon,
} from '@phosphor-icons/react';
import { FONTS } from '../../components/agentic/constants';
import { getActiveSurface } from '../../lib/surface';
import { continueMarkdownList, indentMarkdownListLine } from './markdownList';
import { ModelPicker, detectComposerTriggers, useMentions, useSlashActions } from '../../components/composer';
import ImageModelWarning from '../../packages/agent-ui/composer/ImageModelWarning';
import { shouldWarnVision } from '../../packages/agent-ui/composer/vision';
import ThinkingPicker from '../../components/composer/ThinkingPicker';
import type { ComposerAction, ContextPill } from '../../components/composer';
import {
  Attachment,
  AttachmentInfo,
  AttachmentPreview,
  AttachmentRemove,
  Attachments,
  formatAttachmentPrompt,
  mediaTypeForFile,
  type AttachmentData,
} from '../../components/ai-elements/attachments';
import ProjectChip from '../canvas/ProjectChip';
import { useAgentPrefs } from '../prefs';
import { useStore } from '../../store';
import { harnessThreadMarkerAdd } from '../../lib/api/markers';
import { harnessThreadGoalGet, harnessThreadGoalSet } from '../../lib/api/goals';
import { harnessAttachmentImportBytes, harnessAttachmentPreview, harnessContextReport } from '../../lib/api/harness';
import { formatScheduleLabel, parseScheduleSlashCommand, scheduledTasksCreate } from '../../lib/api/scheduledTasks';
import { runSubAgent } from '../../lib/api/swarm';
import { useAgentWindowStore } from '../agentStore';
import { contextBriefing } from './contextBriefing';
import { buildQuoteBlock, shouldHoldQuoteOnly, type ComposerQuote } from './quotes';
import { shouldFocusComposerForSlash, slashShortcutIntent } from './slashShortcut';
import { DictationButton, DictationStatusBar } from '../../components/dictation/DictationControls';
import { DictationGhost } from '../../components/dictation/DictationGhost';
import { useDictation } from '../../components/dictation/useDictation';
import { dictationKeyAction } from '../../components/dictation/dictationCore';

/** Chunked base64 so a 5 MB clipboard image cannot blow the argument stack. */
function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  const chunk = 0x8000;
  for (let index = 0; index < bytes.length; index += chunk) {
    binary += String.fromCharCode(...bytes.subarray(index, index + chunk));
  }
  return btoa(binary);
}

/**
 * ComposerShell - the agent window's composer.
 *
 * One control surface: the context selectors (target project, provider/model,
 * execution scope) sit in a single toolbar under the textarea, separated from
 * the status dot and the send button by one flexible gap. Nothing floats on its
 * own any more - the folder chip, the model id and the scope label all used to
 * render outside the box they belong to.
 *
 * The shared @mentions + slash-action cores are reused verbatim, so
 * harnessStartTask still receives the same `{ skills }` payload shape.
 */

export interface ComposerSubmitMeta {
  skills?: string[];
  /** Files attached to this prompt. Images also go to the provider as vision. */
  attachments?: AttachmentData[];
}

export interface ComposerShellProps {
  projectRoot: string | null;
  onSubmit: (text: string, meta: ComposerSubmitMeta | undefined) => void | Promise<void>;
  /** Text selected from an assistant reply; each nonce appends one quote block. */
  quote?: { text: string; nonce: number } | null;
  /** Seed the draft from a suggestion; each nonce replaces the text. */
  seed?: { text: string; nonce: number } | null;
  /** Streaming state morphs the send button into a stop square. */
  streaming: boolean;
  sendDisabled?: boolean;
  /** Hide when the parent already shows run status. */
  showStreamingStatus?: boolean;
  onStop?: () => void;
  /**
   * While a run is live, the composer can either fold the message into the
   * active turn (`steer`) or queue it as the next run (`queue`). Omit either
   * handler to hide that half of the mode switch.
   */
  onSteer?: (text: string, meta: ComposerSubmitMeta | undefined) => void | Promise<void>;
  onQueue?: (text: string, meta: ComposerSubmitMeta | undefined) => void | Promise<void>;
  placeholder?: string;
  /** Bump to steal keyboard focus (Ctrl+N / xw new-conversation). */
  focusTick?: number;
  compact?: boolean;
  /**
   * Whether the send button becomes a pause control while the run streams.
   * Clicking it calls `onStop`; follow-up text still sends with Enter.
   */
  allowStop?: boolean;
  /**
   * Target project chip. A conversation thread's project is fixed and already
   * shown in its header, so only the home composer passes a handler.
   */
  onProjectChange?: (path: string) => void;
  /** Omitted where no project has been resolved yet. */
  scopeLabel?: string;
  /** Home moves the project/worktree selector below the composer. */
  hideContext?: boolean;
  /**
   * New-task isolation. The toggle lives in the composer's context row, above
   * the text, so the choice that changes where every tool writes is visible
   * before the instruction is sent.
   */
  worktreeEnabled?: boolean;
  onToggleWorktree?: () => void;
  /** General chat uses its own mode contract; hide the Code task Plan/Work switch. */
  hideExecutionMode?: boolean;
  /** Thread branch, shown read-only on follow-ups. */
  branchLabel?: string | null;
  /**
   * Persistence bucket for unsent text. Home passes `home:<project>`, a thread
   * passes its thread id, so switching views (or restarting) never loses a
   * half-written prompt.
   */
  draftKey?: string;
  /** Durable thread id; used to persist model/thinking checkpoint markers. */
  threadId?: string;
  contextSessionId?: string;
}

const snap = { type: 'tween' as const, ease: [0.4, 0, 0.2, 1] as [number, number, number, number], duration: 0.15 };
const smooth = { type: 'tween' as const, ease: [0.16, 1, 0.3, 1] as [number, number, number, number], duration: 0.24 };

function BranchScopeControl({
  branchLabel,
  worktreeEnabled,
  onToggleWorktree,
}: {
  branchLabel?: string | null;
  worktreeEnabled: boolean;
  onToggleWorktree?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const close = (event: MouseEvent) => {
      if (ref.current && !ref.current.contains(event.target as Node)) setOpen(false);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', close);
    document.addEventListener('keydown', escape);
    return () => {
      document.removeEventListener('mousedown', close);
      document.removeEventListener('keydown', escape);
    };
  }, [open]);

  if (!onToggleWorktree) {
    if (!branchLabel) return null;
    return (
      <span className="haw-branch-scope haw-static" title={branchLabel}>
        <PhosphorIcon icon={GitBranchIcon} size={12} strokeWidth={1.7} color="currentColor" />
        <span className="haw-branch-scope-label">{branchLabel}</span>
      </span>
    );
  }

  return (
    <div ref={ref} style={{ position: 'relative', minWidth: 0 }}>
      <button
        type="button"
        className="haw-branch-scope"
        data-active={worktreeEnabled}
        aria-haspopup="menu"
        aria-expanded={open}
        title={
          worktreeEnabled
            ? 'Each task gets an isolated branch and checkout'
            : 'Tasks run in the current project checkout'
        }
        onClick={() => setOpen((value) => !value)}
      >
        <PhosphorIcon icon={GitBranchIcon} size={12} strokeWidth={1.7} color="currentColor" />
        <span className="haw-branch-scope-label">
          {worktreeEnabled ? 'New worktree' : branchLabel || 'Current checkout'}
        </span>
        <PhosphorIcon
          icon={ArrowDown01Icon}
          size={11}
          strokeWidth={1.8}
          color="currentColor"
          style={{ opacity: 0.65, transform: open ? 'rotate(180deg)' : 'none', transition: 'transform 0.15s ease' }}
        />
      </button>
      <AnimatePresence>
        {open && (
          <motion.div
            role="menu"
            initial={{ opacity: 0, y: 6, scale: 0.98 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 4, scale: 0.985 }}
            transition={smooth}
            className="haw-branch-scope-menu"
          >
            <div className="haw-branch-scope-head">Where should this task run?</div>
            {[
              {
                active: !worktreeEnabled,
                title: 'Current checkout',
                detail: branchLabel ? `Directly on ${branchLabel}` : 'Work in the project folder',
              },
              {
                active: worktreeEnabled,
                title: 'New worktree',
                detail: 'Isolated branch and checkout for this task',
              },
            ].map((option) => (
              <button
                key={option.title}
                type="button"
                role="menuitemradio"
                aria-checked={option.active}
                className="haw-branch-scope-option"
                data-active={option.active}
                onClick={() => {
                  if (!option.active) onToggleWorktree();
                  setOpen(false);
                }}
              >
                <span className="haw-branch-scope-option-text">
                  <span>{option.title}</span>
                  <span>{option.detail}</span>
                </span>
                {option.active && (
                  <PhosphorIcon icon={CheckmarkCircle01Icon} size={13} strokeWidth={1.8} color="var(--accent)" />
                )}
              </button>
            ))}
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

export default function ComposerShell({
  projectRoot,
  onSubmit,
  quote,
  seed,
  streaming,
  sendDisabled = false,
  onStop,
  onSteer,
  onQueue,
  placeholder = 'Ask anything. @ files · # components · / actions',
  focusTick = 0,
  compact = false,
  allowStop = true,
  showStreamingStatus = true,
  onProjectChange,
  scopeLabel,
  hideContext = false,
  worktreeEnabled = false,
  onToggleWorktree,
  hideExecutionMode = false,
  branchLabel,
  draftKey: draftKeyProp,
  threadId,
  contextSessionId,
}: ComposerShellProps) {
  const [input, setInput] = useState('');
  const [attachments, setAttachments] = useState<AttachmentData[]>([]);
  const [quoteDrafts, setQuoteDrafts] = useState<ComposerQuote[]>([]);
  const [savedQuoteId, setSavedQuoteId] = useState<string | null>(null);
  const [attachError, setAttachError] = useState<string | null>(null);
  const [commandNote, setCommandNote] = useState<string | null>(null);
  const [dragActive, setDragActive] = useState(false);
  const followUpMode = useAgentPrefs((s) => s.followUpDelivery);
  const [attachMenuOpen, setAttachMenuOpen] = useState(false);
  const attachMenuRef = useRef<HTMLDivElement | null>(null);
  const [pickerSignal, setPickerSignal] = useState(0);
  const inputRef = useRef<string>('');
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const draftKey = draftKeyProp ?? (projectRoot ? `project:${projectRoot}` : 'home');
  const draftKeyRef = useRef(draftKey);
  const draftTimerRef = useRef<number | null>(null);
  const setDraft = useAgentPrefs((s) => s.setDraft);
  const executionMode = useAgentPrefs((s) => s.executionMode);
  const setExecutionMode = useAgentPrefs((s) => s.setExecutionMode);
  const profile = useStore((s) => s.profile);
  const profileMarkerRef = useRef<{
    model: string;
    provider: string;
    thinkingMode: string;
    thinkingLevel: string;
  } | null>(null);
  const pendingProfileRef = useRef<{
    before: { model: string; provider: string; thinkingMode: string; thinkingLevel: string };
    current: { model: string; provider: string; thinkingMode: string; thinkingLevel: string };
  } | null>(null);
  const markerThreadRef = useRef<string | undefined>(threadId);

  // A model/thinking change is only a real thread transition once the next
  // message is sent. Until then it is pending: the picker updates, but no
  // checkpoint lands in the transcript.
  useEffect(() => {
    const current = {
      model: profile?.aiModel ?? '',
      provider: profile?.aiEditApiProvider ?? '',
      thinkingMode: profile?.aiThinkingMode ?? 'off',
      thinkingLevel: profile?.aiThinkingLevel ?? '',
    };
    if (markerThreadRef.current !== threadId) {
      markerThreadRef.current = threadId;
      profileMarkerRef.current = current;
      pendingProfileRef.current = null;
      return;
    }
    const before = profileMarkerRef.current;
    if (!before) {
      profileMarkerRef.current = current;
      return;
    }
    const changed =
      before.model !== current.model ||
      before.provider !== current.provider ||
      before.thinkingMode !== current.thinkingMode ||
      before.thinkingLevel !== current.thinkingLevel;
    if (!changed) {
      pendingProfileRef.current = null;
      return;
    }
    if (!threadId || !before.model || !current.model) {
      profileMarkerRef.current = current;
      pendingProfileRef.current = null;
      return;
    }
    const pendingBefore = pendingProfileRef.current?.before ?? before;
    const reverted =
      pendingBefore.model === current.model &&
      pendingBefore.provider === current.provider &&
      pendingBefore.thinkingMode === current.thinkingMode &&
      pendingBefore.thinkingLevel === current.thinkingLevel;
    pendingProfileRef.current = reverted ? null : { before: pendingBefore, current };
  }, [profile?.aiEditApiProvider, profile?.aiModel, profile?.aiThinkingLevel, profile?.aiThinkingMode, threadId]);

  const commitPendingProfileMarker = useCallback(async () => {
    const pending = pendingProfileRef.current;
    pendingProfileRef.current = null;
    if (!pending || !threadId) {
      profileMarkerRef.current = {
        model: profile?.aiModel ?? '',
        provider: profile?.aiEditApiProvider ?? '',
        thinkingMode: profile?.aiThinkingMode ?? 'off',
        thinkingLevel: profile?.aiThinkingLevel ?? '',
      };
      return;
    }
    profileMarkerRef.current = pending.current;
    try {
      await harnessThreadMarkerAdd({
        threadId,
        kind: 'profile',
        payload: {
          from_model: pending.before.model,
          to_model: pending.current.model,
          from_provider: pending.before.provider,
          to_provider: pending.current.provider,
          from_thinking: pending.before.thinkingLevel || pending.before.thinkingMode,
          to_thinking: pending.current.thinkingLevel || pending.current.thinkingMode,
        },
      });
      window.dispatchEvent(new Event('haru:thread-marker'));
    } catch {
      // A marker is cosmetic; never block the send on it.
    }
  }, [profile?.aiEditApiProvider, profile?.aiModel, profile?.aiThinkingLevel, profile?.aiThinkingMode, threadId]);

  const setInputBoth = useCallback((val: string) => {
    inputRef.current = val;
    setInput(val);
  }, []);

  const persistDraft = useCallback(
    (value: string, immediate = false) => {
      if (draftTimerRef.current !== null) {
        window.clearTimeout(draftTimerRef.current);
        draftTimerRef.current = null;
      }
      if (immediate) {
        setDraft(draftKeyRef.current, value);
        return;
      }
      // localStorage is written by zustand's persist middleware on every set;
      // debouncing keeps a fast typist from serialising the whole prefs blob
      // once per keystroke.
      draftTimerRef.current = window.setTimeout(() => {
        draftTimerRef.current = null;
        setDraft(draftKeyRef.current, inputRef.current);
      }, 350);
    },
    [setDraft],
  );

  const resizeComposer = useCallback(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, compact ? 220 : 280)}px`;
  }, [compact]);

  /**
   * Dictation inserts at the caret through the same draft state as typing, so
   * persistence, slash/mention parsing and the Send button all keep working.
   * Nothing is submitted until the user presses Enter.
   */
  const applyDictationText = useCallback(
    (value: string) => {
      setInputBoth(value);
      persistDraft(value, true);
    },
    [persistDraft, setInputBoth],
  );

  const dictation = useDictation({
    rootRef,
    textareaRef,
    getValue: () => inputRef.current,
    setValue: applyDictationText,
    onInserted: resizeComposer,
  });
  // Stable members for the keyboard handler's dependency list.
  const dictationPhase = dictation.phase;
  const stopDictation = dictation.stop;

  // Load the bucket when the view changes, and put the caret at the end.
  useEffect(() => {
    draftKeyRef.current = draftKey;
    const saved = useAgentPrefs.getState().drafts[draftKey] ?? '';
    setInputBoth(saved);
    const el = textareaRef.current;
    if (el) {
      el.style.height = 'auto';
      el.style.height = `${Math.min(el.scrollHeight, compact ? 190 : 280)}px`;
    }
  }, [draftKey, compact, setInputBoth]);

  // Unmount (window close, view swap): flush whatever is current.
  useEffect(
    () => () => {
      if (draftTimerRef.current !== null) {
        window.clearTimeout(draftTimerRef.current);
        draftTimerRef.current = null;
      }
      setDraft(draftKeyRef.current, inputRef.current);
    },
    [setDraft],
  );

  const mentions = useMentions({
    projectRoot,
    input,
    setInput: setInputBoth,
    inputRef,
    textareaRef,
  });
  const slash = useSlashActions({
    projectRoot,
    inputRef,
    textareaRef,
    setInput: setInputBoth,
    onSkillPill: mentions.addSkillPill,
  });
  // Stable callbacks: `slash` itself is a fresh object every render, so using its
  // members directly would re-subscribe the keyboard listener on each keystroke.
  const openSlash = slash.open;
  const closeSlash = slash.close;

  useEffect(() => {
    if (focusTick > 0) {
      textareaRef.current?.focus();
    }
  }, [focusTick]);

  /**
   * `/` is the keyboard door into slash commands. It only takes the key when
   * the current focus is not already a text field and no menu/dialog is open,
   * so typing a literal slash (and every search/editor input) is untouched.
   */
  useEffect(() => {
    const onSlashShortcut = (event: KeyboardEvent) => {
      if (getActiveSurface() !== 'agent') return;
      if (!shouldFocusComposerForSlash(event, document)) return;
      const field = textareaRef.current;
      if (!field) return;

      event.preventDefault();
      const intent = slashShortcutIntent(inputRef.current);
      field.focus();

      if (intent.value !== inputRef.current) {
        setInputBoth(intent.value);
        persistDraft(intent.value, true);
      }

      window.requestAnimationFrame(() => {
        const latest = textareaRef.current;
        if (!latest) return;
        latest.style.height = 'auto';
        latest.style.height = `${Math.min(latest.scrollHeight, compact ? 220 : 280)}px`;
        latest.setSelectionRange(intent.caret, intent.caret);
        if (intent.query !== null) openSlash(intent.query);
        else closeSlash();
      });
    };
    window.addEventListener('keydown', onSlashShortcut);
    return () => window.removeEventListener('keydown', onSlashShortcut);
  }, [compact, persistDraft, setInputBoth, closeSlash, openSlash]);

  // Clicking anywhere outside the composer abandons the slash list, which also
  // clears the outer highlight instead of leaving it armed.
  useEffect(() => {
    if (!slash.isOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) closeSlash();
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    return () => document.removeEventListener('pointerdown', onPointerDown, true);
  }, [closeSlash, slash.isOpen]);

  // A quote arrives as a structured draft, not raw Markdown. The card stays in
  // the composer with its own comment field; the Markdown block is assembled
  // only when the prompt is sent.
  useEffect(() => {
    if (!quote || !quote.text.trim()) return;
    setQuoteDrafts((current) => [...current, { id: `quote-${quote.nonce}`, text: quote.text.trim(), comment: '' }]);
    setSavedQuoteId(null);
    window.requestAnimationFrame(() => {
      const commentInputs = document.querySelectorAll<HTMLInputElement>('.haw-composer-quote-comment');
      const latest = commentInputs[commentInputs.length - 1];
      if (latest) latest.focus();
      else textareaRef.current?.focus();
    });
    // `nonce` is the trigger: the same excerpt quoted twice inserts twice.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [quote?.nonce]);

  useEffect(() => {
    if (!seed || !seed.text.trim()) return;
    setInputBoth(seed.text);
    persistDraft(seed.text, true);
    useAgentWindowStore.getState().clearComposerSeed(seed.nonce);
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (!el) return;
      el.focus();
      el.style.height = 'auto';
      el.style.height = `${Math.min(el.scrollHeight, compact ? 190 : 280)}px`;
      const end = el.value.length;
      el.setSelectionRange(end, end);
      // The dashboard's `/` shortcut seeds exactly one slash; open the command
      // list alongside it so the next key continues a real slash command.
      if (seed.text === '/') openSlash('');
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [seed?.nonce]);

  /**
   * Commit the quote without sending. Enter in the comment field used to call
   * the normal send path, so a quote with no instruction became its own
   * message. Saving keeps the card in place and moves the caret into the
   * composer, where the instruction belongs.
   */
  const saveQuote = useCallback((id: string) => {
    setSavedQuoteId(id);
    setCommandNote('Quote saved — add your instruction below, then press Enter.');
    window.setTimeout(() => setCommandNote(null), 2600);
    const el = textareaRef.current;
    if (!el) return;
    el.focus();
    const end = el.value.length;
    el.setSelectionRange(end, end);
  }, []);

  const submit = useCallback(async () => {
    if (sendDisabled) return;
    const text = inputRef.current.trim();
    if (shouldHoldQuoteOnly(text, attachments.length, quoteDrafts.length)) {
      // A quote alone is context, not a prompt: keep it in the composer and
      // let the user add the instruction before sending.
      textareaRef.current?.focus();
      setCommandNote('Quote saved — add your instruction below, then press Enter.');
      window.setTimeout(() => setCommandNote(null), 2600);
      return;
    }
    if (!text && attachments.length === 0 && quoteDrafts.length === 0) return;

    const flash = (message: string, ms = 4500) => {
      setCommandNote(message);
      window.setTimeout(() => setCommandNote(null), ms);
    };

    // /goal sets durable thread state and starts the task; /btw is a side note,
    // never a new objective. Both are handled before the normal send path so
    // they never become accidental prompts.
    if (/^\/goal(?:\s|$)/i.test(text)) {
      const goalText = text.replace(/^\/goal\s*/i, '').trim();
      if (!threadId) {
        setAttachError('Open a thread before setting a goal.');
        return;
      }
      if (!goalText) {
        setAttachError('Usage: /goal <what should be true when this is done>');
        return;
      }
      try {
        const existing = await harnessThreadGoalGet(threadId).catch(() => null);
        await harnessThreadGoalSet({
          threadId,
          goal: goalText,
          definitionOfDone: [goalText],
          constraints: existing?.constraints ?? [],
          sideNotes: existing?.side_notes ?? [],
        });
        setInputBoth('');
        persistDraft('', true);
        setAttachError(null);
        flash('Goal set for this thread.');
        if (streaming) await onSteer?.(`Goal updated: ${goalText}`, undefined);
        else await onSubmit(goalText, undefined);
      } catch (e) {
        setAttachError(`Could not set the goal: ${e instanceof Error ? e.message : String(e)}`);
      }
      return;
    }

    if (/^\/context(?:\s|$)/i.test(text)) {
      if (!projectRoot) {
        setAttachError('Open a project before inspecting context.');
        return;
      }
      try {
        const report = await harnessContextReport(
          projectRoot,
          threadId,
          profile?.aiModel || undefined,
          contextSessionId,
          profile?.aiEditApiProvider || undefined,
        );
        setInputBoth('');
        persistDraft('', true);
        setAttachError(null);
        flash(contextBriefing(report), 15_000);
      } catch (e) {
        setAttachError(`Could not read context: ${e instanceof Error ? e.message : String(e)}`);
      }
      return;
    }

    if (/^\/btw(?:\s|$)/i.test(text)) {
      const note = text.replace(/^\/btw\s*/i, '').trim();
      if (!threadId) {
        setAttachError('Open a thread before adding a side note.');
        return;
      }
      if (!note) {
        setAttachError('Usage: /btw <side note>');
        return;
      }
      try {
        const existing = await harnessThreadGoalGet(threadId);
        await harnessThreadGoalSet({
          threadId,
          goal: existing?.goal ?? '',
          definitionOfDone: existing?.definition_of_done ?? [],
          constraints: existing?.constraints ?? [],
          sideNotes: [...(existing?.side_notes ?? []), note],
        });
        setInputBoth('');
        persistDraft('', true);
        setAttachError(null);
        flash('Side note saved — it will not change the goal.');
        if (streaming) await onSteer?.(`BTW (not a new objective): ${note}`, undefined);
      } catch (e) {
        setAttachError(`Could not save the side note: ${e instanceof Error ? e.message : String(e)}`);
      }
      return;
    }

    const specialist = /^\/(pr|bug)(?:\s|$)/i.exec(text);
    if (specialist) {
      const kind = specialist[1].toLowerCase() as 'pr' | 'bug';
      const goal = text.replace(/^\/(pr|bug)\s*/i, '').trim();
      if (!projectRoot) {
        setAttachError('Open a project before starting a background agent.');
        return;
      }
      if (!goal) {
        setAttachError(`Usage: /${kind} <what to review or fix>`);
        return;
      }
      try {
        const profile = useStore.getState().profile;
        const task = await runSubAgent({
          dir: projectRoot,
          parentSessionId: threadId ?? `background-${Date.now()}`,
          goal,
          kind,
          provider: profile?.aiEditApiProvider,
          model: profile?.aiModel,
          maxTurns: 12,
          buildContext: true,
        });
        setInputBoth('');
        persistDraft('', true);
        setAttachError(null);
        flash(
          kind === 'pr'
            ? `PR agent started (${task.sub_agent_id}). It reviews in the background.`
            : `Bug hunter started (${task.sub_agent_id}). It reproduces and fixes in the background.`,
        );
      } catch (e) {
        setAttachError(`Could not start the ${kind} agent: ${e instanceof Error ? e.message : String(e)}`);
      }
      return;
    }

    const schedCmd = parseScheduleSlashCommand(text);
    if (schedCmd) {
      if (schedCmd.kind === 'open_tasks') {
        setInputBoth('');
        persistDraft('', true);
        if (textareaRef.current) textareaRef.current.style.height = 'auto';
        useAgentWindowStore.getState().setView('inbox');
        return;
      }
      if (!projectRoot) {
        setAttachError('Select a project before scheduling a task.');
        return;
      }
      const profile = useStore.getState().profile;
      try {
        const created = await scheduledTasksCreate({
          dir: projectRoot,
          prompt: schedCmd.prompt,
          trigger: schedCmd.trigger,
          interval_minutes: schedCmd.interval_minutes,
          daily_time: schedCmd.daily_time,
          chat_pattern: schedCmd.chat_pattern,
          provider: profile?.aiEditApiProvider || undefined,
          model: profile?.aiModel || undefined,
          enabled: true,
        });
        setInputBoth('');
        persistDraft('', true);
        if (textareaRef.current) textareaRef.current.style.height = 'auto';
        setAttachError(`Automation "${created.name}" (${formatScheduleLabel(created)}) saved. Open Automation to view its node canvas.`);
      } catch (e) {
        setAttachError(`Could not schedule task: ${e instanceof Error ? e.message : String(e)}`);
      }
      return;
    }

    const live = Boolean(streaming);
    // While live, the mode switch picks the destination; otherwise a normal
    // send starts the next run.
    if (live && followUpMode === 'steer' && !onSteer) return;
    if (live && followUpMode === 'queue' && !onQueue) return;
    const skills = mentions.skillLabels();
    const componentHints = mentions.componentContextLines();
    mentions.clearPills();
    const quoteBlock = buildQuoteBlock(quoteDrafts);
    const withComponents = componentHints.length > 0
      ? `[Referenced components]\n${componentHints.join('\n')}\n\n${text}`.trim()
      : text;
    const composed = quoteBlock ? `${quoteBlock}\n\n${withComponents}`.trim() : withComponents;
    const payload = formatAttachmentPrompt(attachments, composed);
    const meta: ComposerSubmitMeta | undefined =
      skills.length > 0 || attachments.length > 0
        ? {
            ...(skills.length > 0 ? { skills } : {}),
            ...(attachments.length > 0 ? { attachments } : {}),
          }
        : undefined;
    setInputBoth('');
    setAttachments([]);
    setQuoteDrafts([]);
    setSavedQuoteId(null);
    setAttachError(null);
    persistDraft('', true);
    if (textareaRef.current) textareaRef.current.style.height = 'auto';
    await commitPendingProfileMarker();
    if (live) {
      if (followUpMode === 'queue') await onQueue?.(payload, meta);
      else await onSteer?.(payload, meta);
      return;
    }
    await onSubmit(payload, meta);
  }, [
    attachments,
    quoteDrafts,
    mentions,
    onSubmit,
    onSteer,
    onQueue,
    commitPendingProfileMarker,
    setInputBoth,
    persistDraft,
    streaming,
    sendDisabled,
    followUpMode,
    threadId,
    contextSessionId,
    projectRoot,
    profile?.aiModel,
    profile?.aiEditApiProvider,
  ]);

  const removeAttachment = useCallback((id: string) => {
    setAttachments((prev) => prev.filter((file) => file.id !== id));
  }, []);

  /** Pick files from disk; the agent receives their paths and reads them itself. */
  const addAttachmentPaths = useCallback(
    async (paths: string[]) => {
      if (!projectRoot) {
        setAttachError('Open a project before attaching files.');
        return;
      }
      let skipped = 0;
      const accepted: { stored: string; filename: string; mediaType: string }[] = [];
      for (const rawPath of paths) {
        try {
          const stored = await invoke<string>('harness_attachment_import', {
            dir: projectRoot,
            path: rawPath,
          });
          const filename = rawPath.split(/[\\/]/).pop() || stored.split(/[\\/]/).pop() || stored;
          accepted.push({
            stored,
            filename,
            mediaType: mediaTypeForFile(filename),
          });
        } catch {
          skipped += 1;
        }
      }
      const previews = new Map<string, string>();
      await Promise.all(
        accepted
          .filter((file) => file.mediaType.startsWith('image/'))
          .map(async (file) => {
            try {
              previews.set(file.stored, await harnessAttachmentPreview(projectRoot, file.stored));
            } catch {
              /* a large/unsupported image keeps its icon chip */
            }
          }),
      );
      setAttachments((prev) => {
        const seen = new Set(prev.map((file) => file.path));
        const next = [...prev];
        for (const file of accepted) {
          if (seen.has(file.stored)) continue;
          seen.add(file.stored);
          next.push({
            id: file.stored,
            path: file.stored,
            filename: file.filename,
            mediaType: file.mediaType,
            previewUrl: previews.get(file.stored),
            state: 'done',
          });
        }
        return next;
      });
      setAttachError(
        skipped > 0
          ? `${skipped} file${skipped === 1 ? ' could' : 's could'} not be attached. Files are copied into .haru/attachments when they are outside the project.`
          : null,
      );
    },
    [projectRoot],
  );

  const attachFiles = useCallback(async (kind: 'images' | 'documents' | 'all' = 'all') => {
    try {
      const filters =
        kind === 'images'
          ? [{ name: 'Images', extensions: ['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'svg'] }]
          : kind === 'documents'
            ? [{ name: 'PDF and documents', extensions: ['pdf', 'txt', 'md', 'doc', 'docx', 'csv', 'json'] }]
            : undefined;
      const selected = await openDialog({
        multiple: true,
        directory: false,
        title:
          kind === 'images'
            ? 'Attach images'
            : kind === 'documents'
              ? 'Attach PDF or document'
              : 'Attach files for this task',
        defaultPath: projectRoot ?? undefined,
        ...(filters ? { filters } : {}),
      });
      if (!selected) return;
      const paths = Array.isArray(selected) ? selected : [selected];
      await addAttachmentPaths(paths);
    } catch (e) {
      console.warn('[haru-agent] attach failed', e);
      setAttachError('Could not open the file picker.');
    }
  }, [addAttachmentPaths, projectRoot]);

  useEffect(() => {
    if (!attachMenuOpen) return;
    const onDown = (event: PointerEvent) => {
      if (!attachMenuRef.current?.contains(event.target as Node)) setAttachMenuOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setAttachMenuOpen(false);
    };
    document.addEventListener('pointerdown', onDown, true);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('pointerdown', onDown, true);
      document.removeEventListener('keydown', onKey);
    };
  }, [attachMenuOpen]);

  // Native file drops arrive as absolute paths from the webview, not as DOM
  // File objects. Import them through the backend so an outside file is copied
  // into .haru/attachments and the agent can read it inside the checkout.
  useEffect(() => {
    if (!projectRoot) return;
    let alive = true;
    let unlisten: (() => void) | undefined;
    try {
      void getCurrentWebview()
        .onDragDropEvent((event) => {
          if (event.payload.type === 'over') {
            setDragActive(true);
            return;
          }
          if (event.payload.type === 'drop') {
            setDragActive(false);
            if (event.payload.paths.length > 0) {
              void addAttachmentPaths(event.payload.paths);
            }
            return;
          }
          setDragActive(false);
        })
        .then((fn) => {
          if (alive) unlisten = fn;
          else fn();
        })
        .catch(() => {
          // DOM drop still works on platforms where the native event is absent.
        });
    } catch {
      // Tests and non-Tauri webviews have no current webview.
    }
    return () => {
      alive = false;
      unlisten?.();
    };
  }, [addAttachmentPaths, projectRoot]);

  useEffect(() => {
    const onAttach = (event: Event) => {
      const detail = (event as CustomEvent<{ paths?: string[] }>).detail;
      if (!detail?.paths || detail.paths.length === 0) return;
      void addAttachmentPaths(detail.paths);
    };
    window.addEventListener('haru:composer-attach', onAttach);
    return () => window.removeEventListener('haru:composer-attach', onAttach);
  }, [addAttachmentPaths]);

  // Clipboard images/files have bytes, not a path, so they cannot go through
  // the normal drag/drop import. Persist them under .haru/attachments and show
  // the same chip/thumbnail the picker uses.
  const importPastedFiles = useCallback(
    async (files: File[]) => {
      if (!projectRoot) {
        setAttachError('Open a project before pasting files.');
        return;
      }
      let added = 0;
      let failed = 0;
      for (const file of files.slice(0, 4)) {
        if (file.size <= 0 || file.size > 50 * 1024 * 1024) {
          failed += 1;
          continue;
        }
        try {
          const bytes = new Uint8Array(await file.arrayBuffer());
          const extension = file.type.split('/')[1]?.replace('jpeg', 'jpg') || file.name.split('.').pop() || 'bin';
          const stamp = new Date().toISOString().replace(/[:.]/g, '-');
          const filename = `pasted-${stamp}.${extension}`;
          const mediaType = file.type || mediaTypeForFile(filename);
          const imported = await harnessAttachmentImportBytes(projectRoot, filename, mediaType, bytesToBase64(bytes));
          let previewUrl: string | undefined;
          if (imported.media_type.startsWith('image/')) {
            try {
              previewUrl = await harnessAttachmentPreview(projectRoot, imported.path);
            } catch {
              /* keep the icon chip when a thumbnail is too large */
            }
          }
          setAttachments((prev) =>
            prev.some((item) => item.path === imported.path)
              ? prev
              : [
                  ...prev,
                  {
                    id: imported.path,
                    path: imported.path,
                    filename: imported.filename,
                    mediaType: imported.media_type,
                    sizeBytes: imported.size_bytes,
                    previewUrl,
                    state: 'done',
                  },
                ],
          );
          added += 1;
        } catch {
          failed += 1;
        }
      }
      setAttachError(
        failed > 0
          ? `${failed} pasted file${failed === 1 ? ' could' : 's could'} not be attached.`
          : added > 0
            ? null
            : 'Nothing was pasted.',
      );
    },
    [projectRoot],
  );

  // A pasted wall of text is context, not a prompt. Put it on disk and attach
  // it, so the composer stays readable and the model can read the full file.
  const handlePaste = useCallback(
    async (event: React.ClipboardEvent<HTMLTextAreaElement>) => {
      const clipboardFiles = Array.from(event.clipboardData?.items ?? [])
        .filter((item) => item.kind === 'file')
        .map((item) => item.getAsFile())
        .filter((file): file is File => Boolean(file));
      if (clipboardFiles.length > 0) {
        event.preventDefault();
        await importPastedFiles(clipboardFiles);
        return;
      }
      const text = event.clipboardData?.getData('text/plain') ?? '';
      const lines = text.split('\n').length;
      if (!projectRoot || (text.length < 4000 && lines < 60)) return;
      event.preventDefault();
      const stamp = new Date().toISOString().replace(/[:.]/g, '-');
      const relative = `.haru/attachments/pasted-${stamp}.txt`;
      try {
        await invoke('fs_write_file', {
          path: relative,
          content: text,
          sandboxRoot: projectRoot,
        });
        setAttachments((prev) => {
          if (prev.some((file) => file.path === relative)) return prev;
          return [
            ...prev,
            {
              id: relative,
              path: relative,
              filename: relative.split('/').pop() || 'pasted.txt',
              mediaType: 'text/plain',
              state: 'done',
            },
          ];
        });
        setAttachError(null);
      } catch (e) {
        setAttachError(`Could not attach the pasted text: ${e instanceof Error ? e.message : String(e)}`);
      }
    },
    [importPastedFiles, projectRoot],
  );

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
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
      if (mentions.isHashOpen && mentions.componentResults.length > 0) {
        if (e.key === 'ArrowDown') {
          e.preventDefault();
          mentions.moveHashDown();
          return;
        }
        if (e.key === 'ArrowUp') {
          e.preventDefault();
          mentions.moveHashUp();
          return;
        }
        if (e.key === 'Enter' || e.key === 'Tab') {
          e.preventDefault();
          mentions.chooseComponent(mentions.componentResults[mentions.componentIndex]);
          return;
        }
        if (e.key === 'Escape') {
          mentions.closeHash();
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
      if (e.key === 'Tab') {
        const el = e.currentTarget;
        const result = indentMarkdownListLine(el.value, el.selectionStart, el.selectionEnd, e.shiftKey);
        if (result) {
          e.preventDefault();
          setInputBoth(result.value);
          persistDraft(result.value);
          window.requestAnimationFrame(() => {
            if (!textareaRef.current) return;
            textareaRef.current.setSelectionRange(result.caret, result.caret);
          });
          return;
        }
      }
      if (e.key === 'Enter' && e.shiftKey) {
        const el = e.currentTarget;
        const result = continueMarkdownList(el.value, el.selectionStart, el.selectionEnd);
        if (result) {
          e.preventDefault();
          setInputBoth(result.value);
          persistDraft(result.value);
          window.requestAnimationFrame(() => {
            if (!textareaRef.current) return;
            textareaRef.current.style.height = 'auto';
            textareaRef.current.style.height = `${Math.min(textareaRef.current.scrollHeight, compact ? 220 : 280)}px`;
            textareaRef.current.setSelectionRange(result.caret, result.caret);
          });
          return;
        }
      }
      if (e.key === 'Enter' && !e.shiftKey) {
        // While dictating, Enter commits the take instead of sending a
        // half-written message; Esc (handled by the dictation hook) cancels.
        if (dictationKeyAction(e.nativeEvent, dictationPhase) === 'commit') {
          e.preventDefault();
          stopDictation();
          return;
        }
        e.preventDefault();
        void submit();
        return;
      }
      if (e.key === 'Escape') {
        setInputBoth('');
        if (textareaRef.current) textareaRef.current.style.height = 'auto';
      }
    },
    [slash, mentions, submit, setInputBoth, persistDraft, compact, dictationPhase, stopDictation],
  );

  const renderPillIcon = (pill: ContextPill) => {
    if (pill.kind === 'component') {
      return <PhosphorIcon icon={PaintBoardIcon} size={15} strokeWidth={1.6} color="var(--accent)" />;
    }
    if (pill.kind === 'file') {
      return <PhosphorIcon icon={Folder01Icon} size={15} strokeWidth={1.5} color="var(--warning)" />;
    }
    return <PhosphorIcon icon={CommentAdd01Icon} size={15} strokeWidth={1.5} color="var(--accent)" />;
  };

  const popupChrome: React.CSSProperties = {
    position: 'absolute',
    left: 6,
    right: 6,
    bottom: 'calc(100% + 8px)',
    maxHeight: 240,
    overflowY: 'auto',
    zIndex: 9999,
    borderRadius: 8,
    background: 'var(--bg-panel)',
    boxShadow: 'var(--dock-shadow)',
    padding: 4,
  };

  const popupHeading: React.CSSProperties = {
    padding: '4px 8px 6px',
    fontSize: 'var(--font-xs)',
    fontFamily: FONTS.sans,
    fontWeight: 600,
    letterSpacing: '0.1em',
    textTransform: 'uppercase',
    color: 'var(--text-faint)',
  };

  // Preflight, not a gate: an image with a catalogued text-only model gets one
  // quiet line and a shortcut to the picker; sending stays possible.
  const showVisionWarning = shouldWarnVision(
    profile?.aiModel,
    attachments.map((file) => file.mediaType),
  );

  return (
    <div
      ref={rootRef}
      className={`haw-composer${compact ? ' haw-composer-compact' : ''}${dragActive ? ' is-drag-over' : ''}`}
      data-mode={executionMode}
      data-slash-active={slash.isOpen ? 'true' : undefined}
      onDragOver={(event) => {
        event.preventDefault();
        setDragActive(true);
      }}
      onDragLeave={() => setDragActive(false)}
      onDrop={(event) => {
        event.preventDefault();
        setDragActive(false);
        const paths = Array.from(event.dataTransfer.files)
          .map((file) => (file as File & { path?: string }).path)
          .filter((path): path is string => Boolean(path));
        if (paths.length > 0) void addAttachmentPaths(paths);
      }}
    >
      {dragActive && (
        <div className="haw-composer-drop" role="status">
          <PhosphorIcon icon={Attachment01Icon} size={18} strokeWidth={1.8} color="currentColor" />
          <span>Drop files to attach</span>
        </div>
      )}
      {/* Slash actions popup */}
      <AnimatePresence>
        {slash.isOpen && (
          <motion.div
            initial={{ opacity: 0, y: 6, scale: 0.97 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 4, scale: 0.97 }}
            transition={smooth}
            style={popupChrome}
          >
            <div style={popupHeading}>{slash.hasExactMatch ? 'Commands' : `No command matching /${slash.query}`}</div>
            {slash.filtered.map((c: ComposerAction, idx: number) => {
              const active = idx === slash.selectedIndex;
              const displayLabel =
                c.source === 'skill' ? `/skill:${c.title}` : c.title.startsWith('/') ? c.title : `/${c.title}`;
              return (
                <button
                  key={c.id}
                  type="button"
                  onClick={() => slash.select(c)}
                  style={{
                    width: '100%',
                    display: 'flex',
                    alignItems: 'center',
                    gap: 8,
                    padding: '5px 8px',
                    borderRadius: 5,
                    border: 'none',
                    background: active ? 'var(--overlay-active)' : 'transparent',
                    color: active ? 'var(--text-main)' : 'var(--text-muted)',
                    cursor: 'pointer',
                    fontSize: 'var(--font-sm)',
                    fontFamily: FONTS.sans,
                    textAlign: 'left',
                  }}
                >
                  {c.source === 'skill' && (
                    <PhosphorIcon icon={CommentAdd01Icon} size={12} strokeWidth={1.6} color="var(--accent)" />
                  )}
                  {c.source === 'mcp' && (
                    <PhosphorIcon icon={PuzzleIcon} size={12} strokeWidth={1.6} color="var(--warning)" />
                  )}
                  {c.source === 'builtin' && (
                    <PhosphorIcon icon={FlashIcon} size={12} strokeWidth={1.6} color="var(--accent)" />
                  )}
                  <span
                    style={{
                      fontFamily: FONTS.mono,
                      fontSize: 'var(--font-xs)',
                      color: 'var(--text-main)',
                      minWidth: 0,
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                    }}
                  >
                    {displayLabel}
                  </span>
                  <span
                    style={{
                      fontSize: 'var(--font-sm)',
                      color: 'var(--text-dim)',
                      flex: 1,
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                    }}
                  >
                    {c.description}
                  </span>
                </button>
              );
            })}
          </motion.div>
        )}
      </AnimatePresence>

      {/* @ mentions popup */}
      <AnimatePresence>
          {mentions.isOpen && (
          <motion.div
            initial={{ opacity: 0, y: 6, scale: 0.97 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 4, scale: 0.97 }}
            transition={smooth}
            style={popupChrome}
          >
            <div style={{ ...popupHeading, color: 'var(--warning)' }}>Mention a file</div>
            {mentions.results.length === 0 ? (
              <div style={{ padding: '6px 10px', fontSize: 'var(--font-xs)', color: 'var(--text-dim)' }}>
                No matching files in this workspace.
              </div>
            ) : (
              mentions.results.map((file, idx) => {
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
                      padding: '5px 8px',
                      borderRadius: 5,
                      border: 'none',
                      background: active ? 'var(--overlay-active)' : 'transparent',
                      color: active ? 'var(--text-main)' : 'var(--text-muted)',
                      cursor: 'pointer',
                      fontSize: 'var(--font-sm)',
                      fontFamily: FONTS.sans,
                      textAlign: 'left',
                    }}
                  >
                    <PhosphorIcon
                      icon={Folder01Icon}
                      size={12}
                      strokeWidth={1.5}
                      color="var(--warning)"
                      style={{ flexShrink: 0, opacity: 0.85 }}
                    />
                    <span style={{ fontWeight: 500 }}>{file.name}</span>
                    <span
                      style={{
                        fontSize: 'var(--font-xs)',
                        fontFamily: FONTS.mono,
                        color: 'var(--text-dim)',
                        marginLeft: 'auto',
                        maxWidth: 220,
                        overflow: 'hidden',
                        textOverflow: 'ellipsis',
                        whiteSpace: 'nowrap',
                      }}
                    >
                      {file.path}
                    </span>
                  </button>
                );
              })
            )}
          </motion.div>
        )}
      </AnimatePresence>

      {/* # component mentions popup */}
      <AnimatePresence>
        {mentions.isHashOpen && (
          <motion.div
            initial={{ opacity: 0, y: 6, scale: 0.97 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 4, scale: 0.97 }}
            transition={smooth}
            style={popupChrome}
          >
            <div style={{ ...popupHeading, color: 'var(--accent)' }}>Tag a component</div>
            {mentions.componentResults.length === 0 ? (
              <div style={{ padding: '6px 10px', fontSize: 'var(--font-xs)', color: 'var(--text-dim)' }}>
                No components under .haru/components/ yet.
              </div>
            ) : (
              mentions.componentResults.map((comp, idx) => {
                const active = idx === mentions.componentIndex;
                return (
                  <button
                    key={comp.id}
                    type="button"
                    onClick={() => mentions.chooseComponent(comp)}
                    style={{
                      width: '100%',
                      display: 'flex',
                      alignItems: 'center',
                      gap: 8,
                      padding: '5px 8px',
                      borderRadius: 5,
                      border: 'none',
                      background: active ? 'var(--overlay-active)' : 'transparent',
                      color: active ? 'var(--text-main)' : 'var(--text-muted)',
                      cursor: 'pointer',
                      fontSize: 'var(--font-sm)',
                      fontFamily: FONTS.sans,
                      textAlign: 'left',
                    }}
                  >
                    <PhosphorIcon
                      icon={PaintBoardIcon}
                      size={12}
                      strokeWidth={1.6}
                      color="var(--accent)"
                      style={{ flexShrink: 0 }}
                    />
                    <span style={{ fontWeight: 500 }}>{comp.name}</span>
                    <span
                      style={{
                        fontSize: 'var(--font-xs)',
                        fontFamily: FONTS.mono,
                        color: 'var(--text-dim)',
                        marginLeft: 'auto',
                        maxWidth: 210,
                        overflow: 'hidden',
                        textOverflow: 'ellipsis',
                        whiteSpace: 'nowrap',
                      }}
                    >
                      .haru/components/{comp.id}/
                    </span>
                  </button>
                );
              })
            )}
          </motion.div>
        )}
      </AnimatePresence>

      {/* Context before the instruction: target project and, on a thread, the
          branch the run writes to. */}
      {!hideContext && (onProjectChange || branchLabel || onToggleWorktree) && (
        <div className="haw-composer-context">
          {onProjectChange && <ProjectChip value={projectRoot} onChange={onProjectChange} readOnly={false} />}
          {onProjectChange && (branchLabel || onToggleWorktree) && (
            <span className="haw-composer-context-sep" aria-hidden />
          )}
          {onToggleWorktree ? (
            <BranchScopeControl
              branchLabel={branchLabel}
              worktreeEnabled={worktreeEnabled}
              onToggleWorktree={onToggleWorktree}
            />
          ) : branchLabel ? (
            <BranchScopeControl branchLabel={branchLabel} worktreeEnabled={false} />
          ) : null}
        </div>
      )}

      {/* Pills */}
      {mentions.pills.length > 0 && (
        <div className="haw-composer-pills">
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
                  gap: 6,
                  height: 28,
                  padding: '0 5px 0 9px',
                  borderRadius: 5,
                  background: 'var(--bg-hover)',
                  color: 'var(--text-muted)',
                  fontSize: 'var(--font-sm)',
                  fontFamily: FONTS.sans,
                }}
              >
                {renderPillIcon(pill)}
                <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', maxWidth: 180 }}>
                  {pill.label}
                </span>
                <button
                  type="button"
                  aria-label={`Remove ${pill.kind} ${pill.label}`}
                  onClick={() => mentions.removePill(pill.id)}
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'center',
                    width: 20,
                    height: 20,
                    borderRadius: 5,
                    border: 'none',
                    background: 'transparent',
                    color: 'var(--text-faint)',
                    cursor: 'pointer',
                    padding: 0,
                  }}
                >
                  <PhosphorIcon icon={Cancel01Icon} size={14} strokeWidth={1.8} color="currentColor" />
                </button>
              </motion.span>
            ))}
          </AnimatePresence>
        </div>
      )}

      {/* Structured quotes: selection arrives here, with its own comment field. */}
      {quoteDrafts.length > 0 && (
        <div className="haw-composer-quotes">
          {quoteDrafts.map((draft) => (
            <div className="haw-composer-quote" key={draft.id} data-saved={savedQuoteId === draft.id || undefined}>
              <div className="haw-composer-quote-main">
                <div className="haw-composer-quote-text" title={draft.text}>
                  {draft.text}
                </div>
                <div className="haw-composer-quote-commentrow">
                  <input
                    className="haw-composer-quote-comment"
                    value={draft.comment}
                    placeholder="Add a comment (optional)…"
                    aria-label="Comment on quoted text"
                    autoFocus={draft.id === quoteDrafts[quoteDrafts.length - 1]?.id}
                    onChange={(event) => {
                      setSavedQuoteId(null);
                      setQuoteDrafts((current) =>
                        current.map((item) => (item.id === draft.id ? { ...item, comment: event.target.value } : item)),
                      );
                    }}
                    onKeyDown={(event) => {
                      if (event.key === 'Enter' && !event.shiftKey) {
                        event.preventDefault();
                        event.currentTarget.blur();
                        saveQuote(draft.id);
                      } else if (event.key === 'Escape') {
                        event.preventDefault();
                        textareaRef.current?.focus();
                      }
                    }}
                  />
                  <span className="haw-composer-quote-savehint" aria-hidden="true">
                    {savedQuoteId === draft.id ? 'Saved' : 'Enter saves'}
                  </span>
                </div>
              </div>
              <button
                type="button"
                className="haw-composer-quote-remove"
                title="Remove quote"
                aria-label="Remove quote"
                onClick={() => {
                  setSavedQuoteId(null);
                  setQuoteDrafts((current) => current.filter((item) => item.id !== draft.id));
                }}
              >
                <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.8} color="currentColor" />
              </button>
            </div>
          ))}
        </div>
      )}

      {/* Attachments */}
      {commandNote && (
        <div className="haw-composer-command-note" role="status">
          {commandNote}
        </div>
      )}

      {(attachments.length > 0 || attachError) && (
        <div className="haw-composer-attachments">
          {attachError && (
            <div className="haw-composer-attach-error" role="alert">
              {attachError}
            </div>
          )}
          {attachments.length > 0 && (
            <>
              {!attachments.every((file) => file.mediaType?.startsWith('image/')) && (
                <div className="haw-composer-attachments-head">
                  Attached files
                  <span>{attachments.length}</span>
                </div>
              )}
              <Attachments variant="inline">
                {attachments.map((file) =>
                  file.mediaType?.startsWith('image/') ? (
                    <div className="haw-composer-image" key={file.id} title={file.path}>
                      {file.previewUrl ? (
                        <img src={file.previewUrl} alt="Attached image" draggable={false} />
                      ) : (
                        <span className="haw-composer-image-fallback">
                          <PhosphorIcon icon={Image01Icon} size={18} strokeWidth={1.7} color="currentColor" />
                        </span>
                      )}
                      <button
                        type="button"
                        className="haw-composer-image-remove"
                        aria-label="Remove image"
                        title="Remove image"
                        onClick={() => removeAttachment(file.id)}
                      >
                        <PhosphorIcon icon={Cancel01Icon} size={10} strokeWidth={2.2} color="currentColor" />
                      </button>
                    </div>
                  ) : (
                    <Attachment key={file.id} data={file} onRemove={() => removeAttachment(file.id)} title={file.path}>
                      <AttachmentPreview src={file.previewUrl} />
                      <AttachmentInfo />
                      <AttachmentRemove />
                    </Attachment>
                  ),
                )}
              </Attachments>
            </>
          )}
        </div>
      )}

      {showVisionWarning && (
        <ImageModelWarning
          modelId={profile?.aiModel}
          onChooseModel={() => setPickerSignal((value) => value + 1)}
        />
      )}

      <DictationStatusBar dictation={dictation} />

      {/* Textarea */}
      <div className="haw-composer-input-wrap">
        <div className="haru-dictation-ghost-host">
          <textarea
            ref={textareaRef}
            className="haw-composer-textarea"
          aria-label="Message Aleph"
          value={input}
          onChange={(e) => {
            const val = e.target.value;
            setInputBoth(val);
            persistDraft(val);
            const el = e.target;
            el.style.height = 'auto';
            el.style.height = `${Math.min(el.scrollHeight, compact ? 220 : 280)}px`;
            const cursorPos = el.selectionStart || val.length;
            const triggers = detectComposerTriggers(val, cursorPos);
            if (triggers.slash !== null) {
              slash.open(triggers.slash);
              mentions.close();
              mentions.closeHash();
              return;
            }
            slash.close();
            if (triggers.hash !== null) {
              mentions.openHash(triggers.hash);
              return;
            }
            mentions.closeHash();
            if (triggers.at !== null) {
              mentions.open(triggers.at);
            } else {
              mentions.close();
            }
          }}
          onKeyDown={handleKeyDown}
          onPaste={(event) => void handlePaste(event)}
          onFocus={() => slash.refreshSkills()}
          placeholder={
            !hideExecutionMode && executionMode === 'plan'
              ? 'Describe what you want planned - read-only, no edits'
              : placeholder
          }
          spellCheck={false}
        />
          <DictationGhost
            textareaRef={textareaRef}
            value={input}
            ghost={dictation.status?.ghost_text_enabled === false ? '' : dictation.partial}
          />
        </div>
      </div>

      {/* Toolbar: context selectors | spacer | status | send */}
      <div className="haw-composer-footer">
        <div className="haw-composer-group">
          <div className="haw-attach-wrap" ref={attachMenuRef}>
            <button
              type="button"
              className="haw-icon-btn"
              title="Add files"
              aria-label="Attach files"
              aria-haspopup="menu"
              aria-expanded={attachMenuOpen}
              onClick={() => setAttachMenuOpen((open) => !open)}
            >
              <PhosphorIcon icon={Add01Icon} size={17} strokeWidth={2} color="currentColor" />
            </button>
            {attachMenuOpen && (
              <div className="haw-attach-menu" role="menu" aria-label="Add files">
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setAttachMenuOpen(false);
                    void attachFiles('images');
                  }}
                >
                  <PhosphorIcon icon={Image01Icon} size={14} strokeWidth={1.7} color="currentColor" />
                  Image
                </button>
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setAttachMenuOpen(false);
                    void attachFiles('documents');
                  }}
                >
                  <PhosphorIcon icon={FilePdfIcon} size={14} strokeWidth={1.7} color="currentColor" />
                  PDF / document
                </button>
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setAttachMenuOpen(false);
                    void attachFiles('all');
                  }}
                >
                  <PhosphorIcon icon={Attachment01Icon} size={14} strokeWidth={1.7} color="currentColor" />
                  Any file
                </button>
              </div>
            )}
          </div>

          <span className="haw-chip-sep" aria-hidden />

          <span className="haw-model-group">
            <ModelPicker compact hideProviderLabel openSignal={pickerSignal} />
          </span>

          <span className="haw-chip-sep" aria-hidden />
          <ThinkingPicker compact />

          {!hideExecutionMode && (
            <>
              <span className="haw-chip-sep" aria-hidden />
              <div className="haw-mode-switch" role="group" aria-label="Execution mode">
                <button
                  type="button"
                  className={executionMode === 'plan' ? 'haw-active' : undefined}
                  aria-pressed={executionMode === 'plan'}
                  data-mode="plan"
                  title="Plan mode: read-only research and tailored planning without editing files"
                  onClick={() => setExecutionMode('plan')}
                >
                  Plan
                </button>
                <button
                  type="button"
                  className={executionMode === 'work' ? 'haw-active' : undefined}
                  aria-pressed={executionMode === 'work'}
                  data-mode="work"
                  title="Work mode: edit files, build components, and run checks directly"
                  onClick={() => setExecutionMode('work')}
                >
                  Work
                </button>
              </div>
            </>
          )}

          {scopeLabel && (
            <>
              <span className="haw-chip-sep" aria-hidden />
              <span className="haw-chip" style={{ cursor: 'default' }} title="Tasks run on this machine">
                <PhosphorIcon
                  icon={ComputerIcon}
                  size={16}
                  strokeWidth={1.7}
                  color="currentColor"
                  style={{ opacity: 0.7 }}
                />
                <span className="haw-chip-label">{scopeLabel}</span>
              </span>
            </>
          )}
        </div>

        <div className="haw-composer-spacer" />

        <DictationButton dictation={dictation} />

        {streaming && allowStop ? (
          <motion.button
            type="button"
            className="haw-send-btn is-pause"
            onClick={() => onStop?.()}
            whileHover={{ scale: 1.04 }}
            whileTap={{ scale: 0.94 }}
            transition={{ duration: 0.14, ease: [0.16, 1, 0.3, 1] }}
            title="Pause run"
            aria-label="Pause run"
          >
            <PhosphorIcon icon={PauseIcon} size={16} strokeWidth={2.2} color="currentColor" />
          </motion.button>
        ) : (
          <motion.button
            type="button"
            className="haw-send-btn"
            disabled={sendDisabled || (input.trim().length === 0 && attachments.length === 0 && quoteDrafts.length === 0)}
            onClick={() => void submit()}
            whileHover={input.trim().length > 0 ? { scale: 1.04 } : undefined}
            whileTap={{ scale: 0.94 }}
            transition={{ duration: 0.14, ease: [0.16, 1, 0.3, 1] }}
            title="Send (Enter)"
            aria-label="Send"
          >
            <motion.span
              initial={{ scale: 0.6, opacity: 0 }}
              animate={{ scale: 1, opacity: 1 }}
              transition={{ duration: 0.15 }}
              style={{ display: 'flex' }}
            >
              <PhosphorIcon icon={ArrowUp01Icon} size={16} strokeWidth={2.2} color="currentColor" />
            </motion.span>
          </motion.button>
        )}
      </div>

      {/* Streaming indicator line */}
      {streaming && showStreamingStatus && (
        <div className="haw-composer-streaming">
          <span className="haw-shimmer-text">agent working</span>
        </div>
      )}
    </div>
  );
}

