import { memo, useEffect, useMemo, useState, Component, type ReactNode } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { BotAvatar } from '../../../components/BotAvatar';
import {
  CopyIcon as Copy01Icon,
  WarningCircleIcon as AlertCircleIcon,
  ImageIcon as Image01Icon,
} from '@phosphor-icons/react';
import { Markdown } from '../../../components/chat/render-markdown';
import { harnessAttachmentPreview } from '../../../lib/api/harness';
import ChangedFiles, { type ChangedFileStats } from '../ChangedFiles';
import InlineComponentPreview from '../../right/InlineComponentPreview';
import { Reasoning } from '../../../components/ai-elements/reasoning';
import { isShellTool, ToolTrace, toolDisplayStatus, toolOutputText } from '../../../components/ai-elements/tool-trace';
import { TraceCollapsible, TraceCollapsibleContent, TraceCollapsibleTrigger } from '../../../packages/ui/primitives/trace';
import { copyText } from '../../../components/chat/copy';
import { SourceList, collectSources, type SourceItem } from '../../../components/ai-elements/sources';
import {
  Attachments,
  Attachment,
  AttachmentInfo,
  AttachmentPreview,
  isVisionMediaType,
  type AttachmentData,
} from '../../../components/ai-elements/attachments';
import type { RunStatusRow } from '../runLifecycle';
import { backgroundUpdateLabel, isBackgroundUpdate } from '../backgroundContinuation';
import { extractAttachmentDisplay } from '../attachmentDisplay';
import { FONTS } from '../../../components/agentic/constants';
import ChatCheckpoint from '../ChatCheckpoint';
import AgentStatePill from '../../chrome/AgentStatePill';
import DelegationGroup from './DelegationGroup';
import { isDelegationSourceTool } from '../../../components/ai-elements/delegation';
import { chatNotices, useRuntimeEvents } from '../../../packages/agent-ui/trace/RuntimeTimeline';
import { RecoveryCountdown } from '../../../packages/agent-ui/trace/RunStatus';
import MarkerLine from '../../../packages/agent-ui/transcript/MarkerLine';
import { isCompactMarker } from '../../../packages/agent-ui/transcript/markerFormat';
import SystemNoticeLine from '../../../packages/agent-ui/transcript/SystemNoticeLine';
import SystemPromptBlock, { looksLikeSystemPrompt } from '../../../packages/agent-ui/message/SystemPromptBlock';
import { useAgentWindowStore } from '../../agentStore';
import type { ThreadCheckpoint } from '../../../lib/api/checkpoints';
import type { ConversationItem } from '../../conversations/useConversations';
import type { RunReconcilePhase } from '../../conversations/runReconciliation';
import type { ActivityRun } from '../../conversations/activityGrouping';
import type { ComposerSubmitMeta } from '../../composer/ComposerShell';
import type { RunOutcome } from '../runLifecycle';
import type { RunRecovery } from '../RunStatus';
import {
  asArray,
  asRecord,
  asText,
  messageAnswerText,
  sameAttachments,
  sameEvents,
  sameFiles,
  sameSources,
  sameTools,
  visibleAnswerText,
  type ThreadFile,
  type ThreadEvent,
  type ThreadMessage,
  type ThreadTool,
  type TimelineBlock,
} from './conversationModel';

// --- tool activity -----------------------------------------------------------
//
// Render every call in exact chronological execution order, inline with the
// rest of the turn rather than grouping calls into a post-turn summary list.

export function ToolActivity({ tools, reasoning, onFindFile, onOpenFile }: {
  tools: ThreadTool[];
  reasoning?: string;
  onFindFile?: (path: string) => void;
  onOpenFile?: (path: string, line?: number) => void;
}) {
  return (
    <div className="haw-tool-activity-list">
      <TraceRows events={burstEvents({ tools, reasoning })} onFindFile={onFindFile} onOpenFile={onOpenFile} />
    </div>
  );
}

// Thoughts travel with adjacent commands, but never fold prose or other tools.
// Consecutive delegations fold into one minimal disclosure with accurate counts
// so a swarm of twenty-plus workers stays a single quiet line.
function groupTraces(
  events: ThreadEvent[],
  rows: ReactNode[],
  baseDir?: string | null,
  onOpenFile?: (path: string, line?: number) => void,
) {
  const result: ReactNode[] = [];
  let start = 0;
  let count = 0;
  let failed = 0;
  let running = false;
  let delegates: ThreadTool[] = [];
  let delegateStart = 0;
  function flush(end: number) {
    const children = rows.slice(start, end);
    if (!count) result.push(...children);
    else result.push(
      <TraceCollapsible key={`commands:${start}`} defaultOpen className="haru-tool-group">
        <TraceCollapsibleTrigger className="haru-command-summary">
          <span>{running ? 'Running' : 'Ran'} {count} {count === 1 ? 'command' : 'commands'}</span>
          {failed > 0 && <span className="haru-tool-failed-badge">{failed} failed</span>}
        </TraceCollapsibleTrigger>
        <TraceCollapsibleContent className="haru-command-rows haru-tool-group-body">
          {children}
        </TraceCollapsibleContent>
      </TraceCollapsible>,
    );
    count = failed = 0;
    running = false;
  }
  function flushDelegates() {
    if (delegates.length === 0) return;
    result.push(
      <DelegationGroup
        key={`delegates:${delegateStart}`}
        tools={delegates}
        baseDir={baseDir}
        onOpenFile={onOpenFile}
      />,
    );
    delegates = [];
  }
  events.forEach((event, i) => {
    if (event?.kind === 'reasoning') {
      if (delegates.length > 0) {
        flushDelegates();
        result.push(rows[i]);
        start = i + 1;
      }
      return;
    }
    if (event?.kind === 'tool' && event.tool && isDelegationSourceTool(event.tool)) {
      flush(i);
      if (delegates.length === 0) delegateStart = i;
      delegates.push(event.tool);
      start = i + 1;
      return;
    }
    if (event?.kind === 'tool' && event.tool && isShellTool(event.tool.name)) {
      flushDelegates();
      count++;
      const status = toolDisplayStatus(event.tool);
      if (status === 'error') failed++;
      if (status === 'running') running = true;
      return;
    }
    flush(i);
    flushDelegates();
    result.push(rows[i]);
    start = i + 1;
  });
  flush(events.length);
  flushDelegates();
  return result;
}

function burstEvents(message: Partial<ThreadMessage>): ThreadEvent[] {
  if (asArray(message.events).length) return asArray(message.events);
  const events: ThreadEvent[] = [];
  if (asText(message.reasoning).trim()) events.push({ kind: 'reasoning', text: asText(message.reasoning) });
  for (const tool of asArray(message.tools)) {
    if (tool && typeof tool.name === 'string') events.push({ kind: 'tool', tool });
  }
  if (asText(message.content).trim()) events.push({ kind: 'message', text: asText(message.content) });
  return events;
}

export function WorkBurst({
  messages,
  status,
  baseDir,
  onAnswer,
  hideQuestion,
  onFindFile,
  onOpenFile,
}: {
  messages: ThreadMessage[];
  status?: ReactNode;
  baseDir: string;
  onAnswer?: (text: string) => void;
  hideQuestion?: boolean;
  onFindFile?: (path: string) => void;
  onOpenFile?: (path: string, line?: number) => void;
}) {
  const events = messages.flatMap(burstEvents);
  return (
    <div className="haw-work-burst-messages">
      {status && <div className="haw-work-burst-message">{status}</div>}
      <div className="haw-work-burst-message">
        <TraceRows events={events} baseDir={baseDir} onAnswer={onAnswer} hideQuestion={hideQuestion}
          onFindFile={onFindFile} onOpenFile={onOpenFile} />
      </div>
    </div>
  );
}

function TraceRows({ events, baseDir, onAnswer, hideQuestion, onFindFile, onOpenFile }: {
  events: ThreadEvent[];
  baseDir?: string | null;
  onAnswer?: (text: string) => void;
  hideQuestion?: boolean;
  onFindFile?: (path: string) => void;
  onOpenFile?: (path: string, line?: number) => void;
}) {
  const rows = events.map((event, index) => {
    if (!event) return null;
    if (event.kind === 'reasoning') {
      return <Reasoning key={`thought:${index}`} text={event.text}
        durationSec={typeof event.duration_ms === 'number' ? Math.max(1, Math.round(event.duration_ms / 1000)) : undefined} />;
    }
    if (event.kind === 'commentary' || event.kind === 'message') {
      return asText(event.text).trim() ? (
        <Markdown key={`text:${index}`} variant="chat" baseDir={baseDir} onAnswer={onAnswer} hideQuestion={hideQuestion}>
          {asText(event.text)}
        </Markdown>
      ) : null;
    }
    if (!event.tool) return null;
    return <ToolTrace key={event.tool.id ?? `${event.tool.name}:${index}`} tool={event.tool}
      onFindFile={onFindFile} onOpenFile={onOpenFile} />;
  });
  return groupTraces(events, rows, baseDir, onOpenFile);
}

/**
 * The quiet reply toolbar (shadcn MessageActions shape): copy the reply, or
 * seed the composer with it as a blockquote. Hidden until the turn is hovered
 * or focused, but always occupying its row so nothing jumps.
 */
export function MessageActions({ text }: { text: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="haw-msg-actions">
      <button
        type="button"
        title="Copy reply"
        onClick={() => {
          void copyText(text).then((ok) => {
            if (ok) {
              setCopied(true);
              window.setTimeout(() => setCopied(false), 1400);
            }
          });
        }}
      >
        <PhosphorIcon icon={Copy01Icon} size={13} strokeWidth={1.8} color="currentColor" />
        {copied ? 'Copied' : 'Copy'}
      </button>
    </div>
  );
}

export function UserContent({ content }: { content: string }) {
  // A quote inserted by the reply action arrives as markdown blockquote lines.
  // Rendering those as a real quote (instead of a literal `>`) makes it clear
  // which words came from the assistant and which are the new instruction.
  const segments: { quote: boolean; text: string }[] = [];
  for (const line of content.split('\n')) {
    const match = line.match(/^>\s?(.*)$/);
    const quote = Boolean(match);
    const text = match ? match[1] : line;
    const previous = segments[segments.length - 1];
    if (previous && previous.quote === quote) previous.text += `\n${text}`;
    else segments.push({ quote, text });
  }
  if (segments.every((segment) => !segment.quote)) return <>{content}</>;
  return (
    <>
      {segments.map((segment, index) =>
        segment.quote ? (
          <blockquote key={index} className="haw-user-quote">
            {segment.text}
          </blockquote>
        ) : (
          <span key={index}>{segment.text}</span>
        ),
      )}
    </>
  );
}

/**
 * A sent attachment. Image chips load a small data-URL thumbnail through the
 * backend, which re-checks that the path is inside the checkout; a failed or
 * oversized preview silently keeps the icon.
 */
const thumbnailCache = new Map<string, string | null>();
const THUMBNAIL_CACHE_LIMIT = 24;

function cacheThumbnail(key: string, value: string | null) {
  if (!thumbnailCache.has(key) && thumbnailCache.size >= THUMBNAIL_CACHE_LIMIT) {
    const oldest = thumbnailCache.keys().next().value;
    if (oldest !== undefined) thumbnailCache.delete(oldest);
  }
  thumbnailCache.set(key, value);
}

export function UserAttachmentChip({
  file,
  root,
  fallbackRoot,
}: {
  file: AttachmentData;
  root?: string | null;
  fallbackRoot?: string | null;
}) {
  const key = `${fallbackRoot ?? root ?? ''}\u0000${file.path}`;
  const [thumb, setThumb] = useState<string | null | undefined>(() => file.previewUrl ?? thumbnailCache.get(key));
  const [expanded, setExpanded] = useState(false);
  const isImage = isVisionMediaType(file.mediaType);

  useEffect(() => {
    if (!isImage) return;
    if (file.previewUrl) {
      setThumb(file.previewUrl);
      cacheThumbnail(key, file.previewUrl);
      return;
    }
    const cached = thumbnailCache.get(key);
    if (cached !== undefined && cached !== null) {
      setThumb(cached);
      return;
    }
    const candidates = [root, fallbackRoot].filter((dir, i, arr): dir is string => Boolean(dir) && arr.indexOf(dir) === i);
    if (candidates.length === 0) return;

    let alive = true;
    (async () => {
      for (const candidateDir of candidates) {
        try {
          const value = await harnessAttachmentPreview(candidateDir, file.path);
          if (value) {
            cacheThumbnail(key, value);
            if (alive) setThumb(value);
            return;
          }
        } catch {
          // Try next root (e.g. main project dir when worktree does not have .haru/attachments).
        }
      }
      if (alive) setThumb(null);
    })();
    return () => {
      alive = false;
    };
  }, [key, root, fallbackRoot, isImage, file.path, file.previewUrl]);

  return isImage ? (
    <>
      <button
        type="button"
        className="haw-chat-image"
        title={file.filename || file.path}
        onClick={() => thumb && setExpanded(true)}
        style={{ padding: 0, cursor: thumb ? 'zoom-in' : 'default' }}
      >
        {thumb ? (
          <img src={thumb} alt={file.filename || 'Attached image'} loading="lazy" draggable={false} />
        ) : (
          <span className="haw-chat-image-fallback">
            <PhosphorIcon icon={Image01Icon} size={18} strokeWidth={1.7} color="currentColor" />
          </span>
        )}
      </button>
      {expanded && thumb && (
        <div
          className="haru-image-lightbox"
          role="dialog"
          aria-label={file.filename || 'Attached image preview'}
          onClick={() => setExpanded(false)}
          style={{
            position: 'fixed',
            inset: 0,
            zIndex: 10000,
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'center',
            padding: 24,
            background: 'color-mix(in srgb, var(--bg-deep) 84%, transparent)',
            backdropFilter: 'blur(6px)',
          }}
        >
          <img
            src={thumb}
            alt={file.filename || 'Attached image'}
            style={{
              maxWidth: '90vw',
              maxHeight: '86vh',
              borderRadius: 12,
              border: '1px solid var(--border)',
              boxShadow: 'var(--dock-shadow)',
              background: 'var(--bg-panel)',
            }}
          />
        </div>
      )}
    </>
  ) : (
    <Attachment data={file}>
      <AttachmentPreview src={thumb} />
      <AttachmentInfo showMediaType />
    </Attachment>
  );
}

export interface CaptainIdentity {
  id: string;
  name: string;
  avatar?: string;
}

export function formatRunDuration(ms: number): string {
  if (ms < 1000) return `${Math.max(1, Math.round(ms))}ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
  const minutes = Math.floor(seconds / 60);
  return `${minutes}m ${Math.round(seconds % 60)}s`;
}

/** Quiet end-of-run line: elapsed time, throughput and total tokens. */
export function MessageStats({ summary }: { summary: NonNullable<ThreadMessage['runSummary']> }) {
  const parts: string[] = [];
  if (summary.durationMs) parts.push(formatRunDuration(summary.durationMs));
  if (summary.tokPerSec) {
    const speed = summary.tokPerSec >= 100 ? Math.round(summary.tokPerSec) : summary.tokPerSec.toFixed(1);
    parts.push(`${speed} tok/s`);
  }
  if (summary.tokens) parts.push(`${summary.tokens.toLocaleString()} tokens`);
  if (parts.length === 0) return null;
  return (
    <div className="haw-msg-stats" aria-label="Run stats">
      {parts.map((part) => (
        <span key={part}>{part}</span>
      ))}
    </div>
  );
}

export const Bubble = memo(
  function Bubble({
    message,
    baseDir,
    onOpenReview,
    onAnswer,
    hideQuestion,
    fileStats,
    project,
    onOpenComponent,
    onFindFile,
    onOpenRead,
  }: {
    message: ThreadMessage;
    baseDir?: string | null;
    onOpenReview?: () => void;
    onAnswer?: (answer: string) => void;
    hideQuestion?: boolean;
    fileStats?: Record<string, ChangedFileStats>;
    /** Fallback root for attachment thumbnails when the worktree lacks them. */
    project?: string;
    /** Open the Canvas tab on a component folder written by this turn. */
    onOpenComponent?: (id: string) => void;
    onFindFile?: (path: string) => void;
    onOpenRead?: (messageKey: string, path: string, line?: number) => void;
  }) {
    const reasoningText = asText(message.reasoning);
    const hasTraces = message.role === 'assistant' && (Boolean(reasoningText) || asArray(message.tools).length > 0);
    const tools = asArray(message.tools).filter(
      (tool): tool is ThreadTool => Boolean(tool) && typeof tool.name === 'string',
    );
    const events = asArray(message.events);
    const files = asArray(message.files).filter(
      (file): file is ThreadFile => Boolean(file) && typeof file.path === 'string',
    );
    const attachments = Array.isArray(message.attachments)
      ? message.attachments.filter((file) => Boolean(file) && typeof file.path === 'string')
      : undefined;
    const sources = useMemo(() => {
      const modelSources = asArray(message.sources).filter(
        (source): source is SourceItem => Boolean(source) && typeof source.url === 'string',
      );
      if (modelSources.length > 0) return modelSources;
      return collectSources(
        tools
          .filter((tool) => /search|fetch|browse|web/i.test(tool.name))
          .map((tool) => tool.output ?? ''),
      );
    }, [message.sources, tools]);

    const componentIds = useMemo(() => {
      const ids = new Set<string>();
      const pending = new Set<string>();
      for (const tool of tools) {
        if (tool.name !== 'component_save' || !tool.output) continue;
        try {
          const result = asRecord(JSON.parse(toolOutputText(tool.output)));
          if (result?.saved !== true || typeof result.id !== 'string') continue;
          if (result.visible === true) ids.add(result.id);
          else pending.add(result.id);
        } catch {
          // Older runs can still resolve a component from changed files.
        }
      }
      for (const file of files) {
        const match = /(?:^|[\\/])(?:\.haru[\\/])?components[\\/]([^\\/]+)[\\/]/.exec(file.path);
        if (match && !pending.has(match[1])) ids.add(match[1]);
      }
      return [...ids];
    }, [files, tools]);

    const orderedEvents = events.length > 0 ? events : null;
    const backgroundUpdate = message.role === 'user' && isBackgroundUpdate(asText(message.content));
    // The active question is docked above the composer. Do not leave an empty
    // bubble (or a Copy action for raw JSON) where the fence used to be.
    // Questionnaires never render in the transcript. Strip the fence for the
    // visible text as well, so a question-only reply does not leave an empty
    // bubble (with a Copy action for raw JSON) behind the docked card.
    const visibleContent = visibleAnswerText(asText(message.content));
    const hasVisibleContent = visibleContent.length > 0;
    // The answer may live in `content` or only in the turn's message events.
    // Actions and stats follow the answer, not the storage shape.
    const answerForActions = hasVisibleContent ? visibleContent : messageAnswerText(message);
    const eventAnswerText = orderedEvents
      ? orderedEvents
          .flatMap((event) =>
            event && (event.kind === 'message' || event.kind === 'commentary')
              ? [asText(event.text)]
              : [],
          )
          .join('\n\n')
          .trim()
      : '';
    const contentAlreadyInEvents =
      hasVisibleContent &&
      eventAnswerText.replace(/\s+/g, ' ').includes(visibleContent.replace(/\s+/g, ' '));

    return (
      <div
        className={`haw-bubble haw-bubble-${message.role}${backgroundUpdate ? ' haw-bubble-background' : ''}`}
      >
        {message.role === 'assistant' ? (
          <>
            {message.draft && <small className="haw-background-detail">Draft · Not finalized</small>}
            {orderedEvents ? (
              <>
                <div className="haw-conv-traces">
                  <TraceRows events={orderedEvents} baseDir={baseDir} onAnswer={onAnswer} hideQuestion={hideQuestion}
                    onFindFile={onFindFile}
                    onOpenFile={onOpenRead ? (path, line) => onOpenRead(message.key, path, line) : undefined} />
                </div>
                {/* A turn can carry events (reasoning/tools) and still store its
                    answer only in `content`. Rendering the events branch alone
                    silently dropped that answer. */}
                {hasVisibleContent && !contentAlreadyInEvents && (
                  <Markdown variant="chat" baseDir={baseDir} onAnswer={onAnswer} hideQuestion={hideQuestion} sources={sources}>
                    {visibleContent}
                  </Markdown>
                )}
              </>
            ) : (
              <>
                {hasTraces && (
                  <div className="haw-conv-traces">
                    <ToolActivity tools={tools} reasoning={reasoningText} onFindFile={onFindFile}
                      onOpenFile={onOpenRead ? (path, line) => onOpenRead(message.key, path, line) : undefined} />
                  </div>
                )}
                {hasVisibleContent && (
                  <Markdown variant="chat" baseDir={baseDir} onAnswer={onAnswer} hideQuestion={hideQuestion} sources={sources}>
                    {visibleContent}
                  </Markdown>
                )}
              </>
            )}
            <SourceList sources={sources} />
            {message.runSummary && <MessageStats summary={message.runSummary} />}
            {answerForActions && message.showActions !== false && <MessageActions text={answerForActions} />}
          </>
        ) : backgroundUpdate ? (
          <div className="haw-background-notice" title={message.content}>
            <span className="haw-background-dot" aria-hidden="true" />
            <span className="haw-background-label">Background work finished</span>
            <span className="haw-background-detail">{backgroundUpdateLabel(message.content)}</span>
          </div>
        ) : (
          (() => {
            const display = extractAttachmentDisplay(asText(message.content), attachments);
            return (
              <>
                {display.attachments.length > 0 && (
                  <Attachments className="haw-bubble-attachments">
                    {display.attachments.map((file) => (
                      <UserAttachmentChip
                        key={file.id}
                        file={file}
                        root={baseDir}
                        fallbackRoot={project}
                      />
                    ))}
                  </Attachments>
                )}
                {display.text && <UserContent content={display.text} />}
              </>
            );
          })()
        )}
        <ChangedFiles files={files} stats={fileStats} onOpenReview={onOpenReview} />
        {componentIds.map((componentId) => (
          <div key={componentId} style={{ marginTop: 14 }}>
            {baseDir && (
              <InlineComponentPreview
                key={`${baseDir}:${componentId}`}
                root={baseDir}
                id={componentId}
                onOpenComponent={onOpenComponent}
                onRequestChange={onAnswer}
              />
            )}
          </div>
        ))}
      </div>
    );
  },
  (prev, next) =>
    prev.message.key === next.message.key &&
    prev.message.draft === next.message.draft &&
    prev.message.role === next.message.role &&
    prev.message.content === next.message.content &&
    prev.message.reasoning === next.message.reasoning &&
    prev.message.usage === next.message.usage &&
    prev.message.runSummary === next.message.runSummary &&
    prev.message.showActions === next.message.showActions &&
    prev.project === next.project &&
    sameTools(prev.message.tools, next.message.tools) &&
    sameEvents(prev.message.events, next.message.events) &&
    sameFiles(prev.message.files, next.message.files) &&
    sameSources(prev.message.sources, next.message.sources) &&
    sameAttachments(prev.message.attachments, next.message.attachments) &&
    prev.baseDir === next.baseDir &&
    prev.fileStats === next.fileStats &&
    prev.onOpenReview === next.onOpenReview &&
    prev.onOpenComponent === next.onOpenComponent &&
    prev.onFindFile === next.onFindFile &&
    prev.onOpenRead === next.onOpenRead &&
    prev.onAnswer === next.onAnswer &&
    prev.hideQuestion === next.hideQuestion,
);

/** The quiet activity word that opens the live turn (no mascot, no rule). */
export function LiveActivityLine({ label, shimmer }: { label: string; shimmer: boolean }) {
  return (
    <div className="haw-live-activity">
      <span className={`haw-live-activity-text${shimmer ? ' is-shimmer' : ''}`}>{label}</span>
    </div>
  );
}

export const EASE_SNAPPY: [number, number, number, number] = [0.16, 1, 0.3, 1];

/**
 * One malformed message must not erase the whole thread. The rich renderer is
 * isolated per row; the fallback keeps the role and raw text readable and says
 * only that the rich view is unavailable (no private content is logged).
 */
export class MessageBoundary extends Component<
  { children: ReactNode; role: string; content: string; label?: string },
  { error: boolean }
> {
  state = { error: false };
  static getDerivedStateFromError() {
    return { error: true };
  }
  render() {
    if (!this.state.error) return this.props.children;
    const role = this.props.role === 'user' ? 'You' : this.props.role === 'assistant' ? 'Aleph' : 'System';
    const text = (typeof this.props.content === 'string' ? this.props.content : '').trim() || 'No text in this message.';
    return (
      <div className="haw-message-fallback" data-role={this.props.role}>
        <span className="haw-message-fallback-role">{role}</span>
        <div className="haw-message-fallback-text">{text}</div>
        <span className="haw-message-fallback-note">
          Rich view unavailable{this.props.label ? ` · ${this.props.label}` : ''}
        </span>
      </div>
    );
  }
}

export interface TranscriptProps {
  conversation: ConversationItem;
  /** Ordered activity runs; the row list is derived from them. */
  rows: ActivityRun<TimelineBlock>[];
  messages: ThreadMessage[];
  userMessages: ThreadMessage[];
  loadError: string | null;
  onRetryLoad: () => void;
  starting: boolean;
  historyLoading: boolean;
  heldReply: { text: string; outcome: RunOutcome | null } | null;
  localEchoes: { id: string; text: string; attachments?: AttachmentData[] }[];
  steerEchoes: { id: string; text: string }[];
  pendingPlan: string | null;
  pendingReasoning: string[];
  liveReasoning: string;
  liveText: string;
  unmatchedTools: ThreadTool[];
  liveStoredWork: ThreadMessage[];
  stalled: boolean;
  recovery: RunRecovery | null;
  currentTool: string | null;
  failure: string | null;
  streaming: boolean;
  reconcilePhase: RunReconcilePhase;
  hint?: string | null;
  configFailure: boolean;
  visionFailure: boolean;
  canResendVision: boolean;
  lastUserMessage?: ThreadMessage;
  threadChangedFiles: { path: string; action: string }[];
  errorCopied: boolean;
  onErrorCopied: (ok: boolean) => void;
  onSubmit: (text: string, meta?: ComposerSubmitMeta) => void;
  onAnswer: (answer: string) => void;
  activeWorktree: string | null;
  fileStats: Record<string, ChangedFileStats>;
  onFindFile: (path: string) => void;
  onOpenRead: (messageKey: string, path: string, line?: number) => void;
  onOpenComponent: (id: string) => void;
  onOpenReview: () => void;
  onRestoreCheckpoint: (checkpoint: ThreadCheckpoint) => void;
  rowInitial: boolean | { opacity: number; y: number };
  terminalNoReply: boolean;
  lastRunRow?: RunStatusRow;
  captain?: CaptainIdentity | null;
}

/**
 * The message/row list: the durable timeline, the resting live rows, and the
 * failure banner. It owns no state; every value and handler comes from the
 * conversation controller.
 */
export function Transcript({
  conversation,
  rows,
  messages,
  userMessages,
  loadError,
  onRetryLoad,
  starting,
  historyLoading,
  heldReply,
  localEchoes,
  steerEchoes,
  pendingPlan,
  pendingReasoning,
  liveReasoning,
  liveText,
  unmatchedTools,
  liveStoredWork,
  stalled,
  recovery,
  currentTool,
  failure,
  streaming,
  reconcilePhase,
  hint,
  configFailure,
  visionFailure,
  canResendVision,
  lastUserMessage,
  threadChangedFiles,
  errorCopied,
  onErrorCopied,
  onSubmit,
  onAnswer,
  activeWorktree,
  fileStats,
  onFindFile,
  onOpenRead,
  onOpenComponent,
  onOpenReview,
  onRestoreCheckpoint,
  rowInitial,
  captain,
  // terminalNoReply / lastRunRow stay on the props for the caller, but the
  // lifecycle line is no longer printed in the transcript (see the run item
  // branch below): its data lives in Review → Runs and the runtime Details.
}: TranscriptProps) {
  const captainHead = captain ? (
    <div className="haw-captain-msg-head">
      <BotAvatar id={captain.id} avatar={captain.avatar} size={22} />
      <span>{captain.name}</span>
    </div>
  ) : null;
  const renderTimelineBlock = (block: TimelineBlock) => {
    if (block.kind === 'work') {
      const first = block.messages[0];
      if (!first) return null;
      const fallbackText = block.messages
        .map((message) => asText(message.content))
        .filter(Boolean)
        .join('\n\n');
      return (
        <motion.div
          key={block.key}
          className={`haw-conv-item haw-conv-item-work${captain ? ' haw-conv-item-captain' : ''}`}
          data-thread-key={first.key}
          initial={rowInitial}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.18, ease: EASE_SNAPPY }}
        >
          {captainHead}
          <div className="haw-bubble haw-bubble-assistant haw-work-burst">
            <MessageBoundary role="assistant" content={fallbackText} label="tool activity">
              <WorkBurst
                messages={block.messages}
                baseDir={activeWorktree ?? conversation.dir}
                onAnswer={onAnswer}
                hideQuestion
                onFindFile={onFindFile}
                onOpenFile={(path, line) => onOpenRead(conversation.sessionId, path, line)}
              />
            </MessageBoundary>
          </div>
        </motion.div>
      );
    }
    const item = block.item;
    // Lifecycle rows ("Run completed", "Run failed") stay out of the chat by
    // default. The durable outcome is still in Review → Runs and the runtime
    // Details row; a real failure keeps its banner below.
    if (item.kind === 'run') return null;
    const systemDetail =
      item.kind === 'message' && item.message.role === 'system'
        ? asText(item.message.notice?.detail ?? item.message.content)
        : '';
    return (
      <motion.div
        key={block.key}
        className={`haw-conv-item${captain && item.kind === 'message' && item.message.role === 'assistant' ? ' haw-conv-item-captain' : ''}`}
        data-thread-key={item.kind === 'message' ? item.message.key : item.key}
        initial={rowInitial}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.18, ease: EASE_SNAPPY }}
      >
        {captain && item.kind === 'message' && item.message.role === 'assistant' && captainHead}
        {item.kind === 'message' && item.message.role === 'system' ? (
          <MessageBoundary role="system" content={systemDetail} label="system notice">
            {looksLikeSystemPrompt(item.message.notice?.title, systemDetail) ? (
              <SystemPromptBlock text={systemDetail} />
            ) : (
              <SystemNoticeLine
                title={item.message.notice?.title ?? 'Background activity'}
                detail={systemDetail}
              />
            )}
          </MessageBoundary>
        ) : item.kind === 'message' ? (
          <MessageBoundary
            role={item.message.role}
            content={asText(item.message.content)}
            label="message"
          >
            <Bubble
              message={item.message}
              baseDir={activeWorktree ?? conversation.dir}
              onOpenReview={onOpenReview}
              onAnswer={onAnswer}
              hideQuestion
              fileStats={fileStats}
              project={conversation.dir}
              onOpenComponent={onOpenComponent}
              onFindFile={onFindFile}
              onOpenRead={onOpenRead}
            />
          </MessageBoundary>
        ) : item.kind === 'workspace' ? (
          <MessageBoundary role="system" content="Workspace checkpoint" label="checkpoint">
            <ChatCheckpoint
              marker={{
                id: `ckpt-${item.checkpoint.id}`,
                thread_id: conversation.threadId,
                session_id: item.checkpoint.session_id,
                kind: 'workspace',
                payload: {},
                created_at_ms: item.checkpoint.created_at_ms,
              }}
              baseDir={activeWorktree ?? conversation.dir}
              workspaceCheckpoint={item.checkpoint}
              onRestoreWorkspace={(checkpoint) => void onRestoreCheckpoint(checkpoint)}
              onOpenDiff={onOpenReview}
            />
          </MessageBoundary>
        ) : isCompactMarker(item.marker) ? (
          <MessageBoundary role="system" content={item.marker.kind} label="thread marker">
            <MarkerLine marker={item.marker} />
          </MessageBoundary>
        ) : (
          <MessageBoundary role="system" content="Thread checkpoint" label="checkpoint">
            <ChatCheckpoint
              marker={item.marker}
              baseDir={activeWorktree ?? conversation.dir}
              onOpenDiff={onOpenReview}
            />
          </MessageBoundary>
        )}
      </motion.div>
    );
  };

  // Built after every callback it closes over (onAnswer is declared late),
  // so rendering the rows can never hit a temporal-dead-zone binding.
  // Activity entries render inline, one line per action: no summary wrapper,
  // no count header. The run order still comes from the controller, so the
  // answer stays ahead of the trace it explains.
  const runtimeEvents = useRuntimeEvents({ project: conversation.dir, threadId: conversation.threadId, surface: 'agent' });
  const blocks = useMemo(() => rows.flatMap((run) => run.kind === 'plain' ? [run.entry] : run.entries), [rows]);
  const notices = useMemo(() => chatNotices(runtimeEvents, blocks.map((block) =>
    block.kind === 'item' ? block.item.ts : block.messages[0]?.ts ?? 0)), [runtimeEvents, blocks]);
  const transcriptRows = blocks.flatMap((block, index) => {
    const row = renderTimelineBlock(block);
    return row ? [...notices(index), row] : notices(index);
  });
  transcriptRows.push(...notices(blocks.length));

  // The live row used to open with a robot mascot, an "Agent" heading and a
  // vertical rule. A single quiet shimmering activity word says the same thing
  // without the chrome; it falls back to static text under reduced motion.
  const liveActivityLabel = pendingPlan
    ? 'Waiting for plan approval'
    : stalled
      ? 'Stalled'
      : starting
        ? 'Starting'
        : recovery
          ? 'Recovering'
          : unmatchedTools.length > 0 || liveStoredWork.length > 0
            ? 'Working'
            : liveReasoning.trim().length > 0 || pendingReasoning.some((text) => text.trim())
              ? 'Thinking'
              : 'Working';
  const liveActivityShimmer = !stalled && !pendingPlan;

  return (
    <div className="haw-conv-column">
      {loadError && messages.length === 0 && (
        <div className="haw-conv-empty">
          <span className="haw-conv-empty-title" style={{ color: 'var(--error)' }}>
            Could not load this thread
          </span>
          <span className="haw-conv-empty-sub" style={{ wordBreak: 'break-word' }}>
            {loadError}
          </span>
          <button
            type="button"
            onClick={onRetryLoad}
            style={{
              marginTop: 6,
              display: 'flex',
              alignItems: 'center',
              gap: 5,
              padding: '3px 10px',
              borderRadius: 6,
              border: 'none',
              background: 'var(--overlay-hover)',
              color: 'var(--text-muted)',
              fontSize: 10.5,
              fontFamily: FONTS.mono,
              cursor: 'pointer',
            }}
          >
            Retry
          </button>
        </div>
      )}
      {userMessages.length === 0 && conversation.running && localEchoes.length === 0 && (
        <div className="haw-conv-item haw-conv-item-echo">
          <MessageBoundary role="user" content={conversation.title} label="opening prompt">
            <Bubble message={{ key: 'opening-prompt', role: 'user', content: conversation.title, ts: conversation.startedAtMs }} />
          </MessageBoundary>
        </div>
      )}
      {messages.length === 0 && !conversation.running && !starting && !loadError && historyLoading && (
        <div className="haw-conv-empty" role="status">
          <span className="haw-conv-empty-title">Loading conversation</span>
        </div>
      )}
      {messages.length === 0 && !conversation.running && !starting && !loadError && !historyLoading && (
        <div className="haw-conv-empty">
          <span className="haw-conv-empty-title">No messages yet</span>
          <span className="haw-conv-empty-sub">Send a follow-up below to continue this thread.</span>
        </div>
      )}
      <AnimatePresence initial={false}>
        {transcriptRows}
      </AnimatePresence>
      {heldReply && (
        <div className="haw-conv-item haw-conv-item-live haw-conv-item-held">
          <MessageBoundary role="assistant" content={heldReply.text} label="final reply">
            <div className="haru-held-reply" data-outcome={heldReply.outcome ?? 'completed'}>
              <span className="haru-held-reply-label">
                {heldReply.outcome === 'stopped'
                  ? 'Stopped · partial reply'
                  : heldReply.outcome === 'failed'
                    ? 'Failed · partial reply'
                    : heldReply.outcome === 'interrupted'
                      ? 'Interrupted · partial reply'
                      : 'Final reply'}
              </span>
              <Bubble
                message={{
                  key: 'held-reply',
                  role: 'assistant',
                  content: heldReply.text,
                  ts: Date.now(),
                  showActions: false,
                }}
                baseDir={activeWorktree ?? conversation.dir}
                hideQuestion
                onAnswer={onAnswer}
              />
            </div>
          </MessageBoundary>
        </div>
      )}
      {localEchoes.map((echo) => (
        <div key={echo.id} className="haw-conv-item haw-conv-item-echo">
          <MessageBoundary role="user" content={asText(echo.text)} label="sending">
            <Bubble
              message={{
                key: echo.id,
                role: 'user',
                content: echo.text,
                attachments: echo.attachments,
                ts: Date.now(),
              }}
              baseDir={activeWorktree ?? conversation.dir}
              project={conversation.dir}
            />
          </MessageBoundary>
        </div>
      ))}
      {(starting || pendingPlan || conversation.running || pendingReasoning.some((reasoning) => reasoning.trim()) || liveReasoning.trim().length > 0 || unmatchedTools.length > 0) && (
        <div className="haw-conv-item haw-conv-item-live">
          <MessageBoundary role="assistant" content={liveText || 'Working…'} label="live activity">
            <div className="haw-bubble haw-bubble-assistant haw-work-burst">
              <LiveActivityLine label={liveActivityLabel} shimmer={liveActivityShimmer} />
              <WorkBurst
                messages={[...liveStoredWork, {
                  key: 'live-work',
                  role: 'assistant',
                  content: '',
                  reasoning: [...pendingReasoning, liveReasoning]
                    .filter((text) => text.trim())
                    .join('\n\n'),
                  tools: unmatchedTools,
                  ts: Date.now(),
                }]}
                status={starting || pendingPlan || stalled || recovery ? (
                  <div className="haw-conv-waiting">
                    <AgentStatePill
                      running={conversation.running}
                      starting={starting}
                      pendingPlan={Boolean(pendingPlan)}
                      thinking={liveReasoning.trim().length > 0}
                      tool={currentTool}
                      recovery={recovery}
                      stalled={stalled}
                      showMascot={false}
                    />
                    <RecoveryCountdown recovery={recovery} />
                    {pendingPlan && (
                      <span className="haw-conv-waiting-hint">
                        Review the plan above the composer, then approve or revise to continue.
                      </span>
                    )}
                  </div>
                ) : liveStoredWork.length === 0 && unmatchedTools.length === 0 &&
                  !liveReasoning.trim() && !pendingReasoning.some((text) => text.trim())
                  ? <span className="haru-tool-group-explanation">Waiting for the first step…</span>
                  : undefined}
                baseDir={activeWorktree ?? conversation.dir}
                onFindFile={onFindFile}
                onOpenFile={(path, line) => onOpenRead(conversation.sessionId, path, line)}
              />
            </div>
          </MessageBoundary>
        </div>
      )}
      {liveText.trim().length > 0 && (
        <div className="haw-conv-item haw-conv-item-live haw-conv-item-draft">
          <MessageBoundary role="assistant" content={liveText} label="streaming reply">
            <Bubble
              message={{ key: 'live', role: 'assistant', content: liveText, ts: Date.now(), showActions: false }}
              baseDir={activeWorktree ?? conversation.dir}
              hideQuestion
            />
          </MessageBoundary>
        </div>
      )}
      {steerEchoes.map((echo) => (
        <div key={echo.id} className="haw-conv-item haw-conv-item-steer">
          <MessageBoundary role="user" content={asText(echo.text)} label="steer">
            <Bubble message={{ key: echo.id, role: 'user', content: echo.text, ts: Date.now() }} />
          </MessageBoundary>
        </div>
      ))}
      {failure && (!streaming || visionFailure || reconcilePhase === 'stale') && (
        <div className="haw-conv-failure" role="alert">
          <div className="haw-conv-failure-head">
            <PhosphorIcon icon={AlertCircleIcon} size={14} strokeWidth={1.8} color="currentColor" />
            <span>{failure.startsWith('Verification failed') ? 'Checks failed' : 'Run stopped'}</span>
          </div>
          <p className="haw-conv-failure-msg">{failure.split('\n', 1)[0]}</p>
          {failure.includes('\n') && (
            <details className="haw-conv-failure-details">
              <summary>View details</summary>
              <pre>{failure.slice(failure.indexOf('\n') + 1).trim()}</pre>
            </details>
          )}
          {hint && <p className="haw-conv-failure-hint">{hint}</p>}
          {visionFailure && (
            <p className="haw-conv-failure-hint">
              {canResendVision
                ? 'Images are not carried into follow-up turns. Resending attaches them explicitly to this new run.'
                : 'Images only travel with the opening turn. Attach the image again to include it in a new run.'}
            </p>
          )}
          <div className="haw-conv-failure-actions">
            {visionFailure && lastUserMessage && canResendVision && (
              <button
                type="button"
                className="haw-mini-btn haw-primary"
                onClick={() => onSubmit(lastUserMessage.content, { attachments: lastUserMessage.attachments })}
              >
                Resend image with this model
              </button>
            )}
            {!visionFailure && !configFailure && lastUserMessage && (
              <button
                type="button"
                className="haw-mini-btn haw-primary"
                onClick={() => onSubmit(lastUserMessage.content, { attachments: lastUserMessage.attachments })}
              >
                Try again
              </button>
            )}
            {(configFailure || hint) && (
              <button
                type="button"
                className={configFailure ? 'haw-mini-btn haw-primary' : 'haw-mini-btn'}
                onClick={() => useAgentWindowStore.getState().setSettingsOpen(true)}
              >
                Provider settings
              </button>
            )}
            {threadChangedFiles.length > 0 && (
              <button type="button" className="haw-mini-btn" onClick={onOpenReview}>
                Review changes
              </button>
            )}
            <button
              type="button"
              className="haw-mini-btn"
              onClick={() => {
                void copyText(failure).then((ok) => onErrorCopied(ok));
              }}
            >
              {errorCopied ? 'Copied' : 'Copy error'}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

