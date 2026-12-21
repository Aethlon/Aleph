import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { ArrowUpIcon, HashIcon, XIcon } from '@phosphor-icons/react';
import ModelPicker from '../../components/composer/ModelPicker';
import { harnessStartTask } from '../../lib/api/harness';
import { emitToAgentWindow, XW_EVENTS } from '../../lib/windowAgent';
import { useHaruStore } from '../../store/haruStore';
import { useStore } from '../../store';
import { useAgentWindowStore } from '../agentStore';
import { useAgentPrefs } from '../prefs';
import {
  findTagToken,
  insertProjectTag,
  projectSlug,
  projectTag,
  removeProjectTag,
  taggedProjects,
  type TagProject,
  type TagToken,
} from './orchestratorTags';
import './orchestrator.css';

type Strategy = 'auto' | 'solo' | 'team';

const STRATEGY_LABEL: Record<Strategy, string> = {
  auto: 'Auto',
  solo: 'Solo',
  team: 'Team',
};

const STRATEGY_PROMPT: Record<Strategy, string> = {
  auto: 'Decide whether to work directly or delegate. Use `delegate_task` for independent work.',
  solo: 'Work directly. Do not delegate; keep the run focused and finish it yourself.',
  team: 'Plan first, then dispatch specialist sub-agents with `delegate_task`, verify their work, and report once.',
};

function fallbackThreadId(): string {
  if (typeof crypto !== 'undefined' && 'randomUUID' in crypto) return crypto.randomUUID();
  return `thread-${Date.now().toString(36)}`;
}

export default function MelView() {
  const projects = useHaruStore((s) => s.projects);
  const lastProjectPath = useAgentPrefs((s) => s.lastProjectPath);
  const strategy = useAgentPrefs((s) => s.melStrategy);
  const maxWorkers = useAgentPrefs((s) => s.melMaxWorkers);
  const setStrategy = useAgentPrefs((s) => s.setMelStrategy);
  const setMaxWorkers = useAgentPrefs((s) => s.setMelMaxWorkers);
  const addPending = useAgentWindowStore((s) => s.addPending);
  const openConversation = useAgentWindowStore((s) => s.openConversation);
  const showSyncNote = useAgentWindowStore((s) => s.showSyncNote);

  const [text, setText] = useState('');
  const [caret, setCaret] = useState(0);
  const [token, setToken] = useState<TagToken | null>(null);
  const [activeIndex, setActiveIndex] = useState(0);
  const [sending, setSending] = useState(false);
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  const tagged = useMemo(
    () => taggedProjects(text, projects as TagProject[]),
    [projects, text],
  );
  const suggestions = useMemo(() => {
    if (!token) return [];
    const query = token.query.toLowerCase();
    return (projects as TagProject[])
      .filter((project) => {
        if (!query) return true;
        const slug = projectSlug(project.name).toLowerCase();
        return slug.includes(query) || project.name.toLowerCase().includes(query);
      })
      .slice(0, 6);
  }, [projects, token]);

  useEffect(() => {
    setActiveIndex(0);
  }, [token?.query, token?.start]);

  const syncCaret = useCallback((element: HTMLTextAreaElement) => {
    setCaret(element.selectionStart);
    setToken(findTagToken(element.value, element.selectionStart));
  }, []);

  const applyTag = useCallback(
    (project: TagProject) => {
      const next = insertProjectTag(text, caret, project.name);
      setText(next.text);
      setToken(null);
      window.requestAnimationFrame(() => {
        const element = textareaRef.current;
        if (!element) return;
        element.focus();
        element.setSelectionRange(next.caret, next.caret);
        setCaret(next.caret);
      });
    },
    [caret, text],
  );

  const removeTag = useCallback(
    (project: TagProject) => {
      const next = removeProjectTag(text, project.name);
      setText(next);
      setToken(null);
      window.requestAnimationFrame(() => {
        const element = textareaRef.current;
        if (!element) return;
        const at = next.length;
        element.focus();
        element.setSelectionRange(at, at);
        setCaret(at);
      });
    },
    [text],
  );

  const submit = useCallback(async () => {
    const trimmed = text.trim();
    if (!trimmed || sending) return;
    const scope = tagged.length
      ? tagged
      : (() => {
          const last = projects.find((project) => project.path === lastProjectPath);
          const fallback = [...projects].sort((a, b) => b.last_opened_at - a.last_opened_at)[0];
          const project = last ?? fallback;
          return project
            ? [
                {
                  id: project.id,
                  name: project.name,
                  path: project.path,
                  trusted: project.trusted,
                } satisfies TagProject,
              ]
            : [];
        })();
    const primary = scope[0];
    if (!primary) {
      showSyncNote('Add a project first so Mel has somewhere to work.');
      return;
    }
    if (primary.trusted === false) {
      showSyncNote('This workspace is untrusted. Trust it once before Mel can start.');
      return;
    }

    const prompt = [
      '## Mel request',
      trimmed,
      '',
      '## Tagged projects',
      ...scope.map((project) => `- ${projectTag(project.name)} - ${project.path}`),
      '',
      '## How to work',
      STRATEGY_PROMPT[strategy],
      strategy === 'solo'
        ? 'You are working alone on this request.'
        : `You may run up to ${maxWorkers} specialist worker(s) in parallel.`,
      '',
      'You are Mel, the user\'s personal assistant. Handle the whole request: inspect, plan, execute, verify, and report once. Do not ask the user to do work you can do yourself.',
    ].join('\n');

    const profile = useStore.getState().profile;
    const threadId = fallbackThreadId();
    const placeholderId = `pending-${threadId}`;
    const ts = Date.now();
    addPending({ sessionId: placeholderId, threadId, dir: primary.path, prompt, ts });
    openConversation(threadId);
    setSending(true);
    try {
      const sessionId = await harnessStartTask({
        dir: primary.path,
        thread_id: threadId,
        prompt,
        mode: useAgentPrefs.getState().executionMode,
        provider: profile?.aiEditApiProvider || undefined,
        model: profile?.aiModel || undefined,
        thinking_mode: profile?.aiThinkingMode || undefined,
        thinking_level: profile?.aiThinkingLevel || undefined,
        fresh: true,
        auto_approve_plan: useAgentPrefs.getState().autoApprovePlans || undefined,
      });
      addPending({ sessionId, threadId, dir: primary.path, prompt, ts });
      useAgentWindowStore.getState().dropPending(placeholderId);
      if (!sessionId.startsWith('queued-')) {
        void emitToAgentWindow(XW_EVENTS.sessionStarted, {
          sessionId,
          projectId: primary.path,
        });
      }
      setText('');
      setToken(null);
    } catch (cause) {
      useAgentWindowStore.getState().dropPending(placeholderId);
      if (useAgentWindowStore.getState().openConversationId === threadId) {
        useAgentWindowStore.getState().closeConversation();
      }
      showSyncNote(
        `Mel could not start: ${cause instanceof Error ? cause.message : String(cause)}`,
      );
    } finally {
      setSending(false);
    }
  }, [
    addPending,
    lastProjectPath,
    maxWorkers,
    openConversation,
    projects,
    sending,
    showSyncNote,
    strategy,
    tagged,
    text,
  ]);

  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (token && suggestions.length > 0) {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        setActiveIndex((index) => (index + 1) % suggestions.length);
        return;
      }
      if (event.key === 'ArrowUp') {
        event.preventDefault();
        setActiveIndex((index) => (index - 1 + suggestions.length) % suggestions.length);
        return;
      }
      if (event.key === 'Enter' || event.key === 'Tab') {
        event.preventDefault();
        applyTag(suggestions[activeIndex] ?? suggestions[0]);
        return;
      }
      if (event.key === 'Escape') {
        event.preventDefault();
        setToken(null);
        return;
      }
    }
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      void submit();
    }
  };

  return (
    <div className="mel-view">
      <header className="mel-head">
        <span className="mel-avatar" aria-hidden="true">
          M
        </span>
        <div className="mel-head-copy">
          <h2>Mel</h2>
          <p>Your personal assistant. Tell me what you need and I'll handle the rest.</p>
        </div>
      </header>

      <div className="mel-thread" role="log" aria-label="Mel conversation">
        <div className="mel-message">
          <span className="mel-avatar mel-avatar--small" aria-hidden="true">
            M
          </span>
          <div className="mel-bubble">
            Hi, I'm Mel, your personal assistant. Tell me what you need and I'll choose
            the model, decide whether to work solo or bring in specialists, and report
            back. Tag projects with <code>#</code> so I know where to work.
          </div>
        </div>
      </div>

      <div className="mel-composer-wrap">
        <div className="mel-composer">
          {tagged.length > 0 && (
            <div className="mel-tags" aria-label="Tagged projects">
              {tagged.map((project) => (
                <span key={project.path} className="mel-tag">
                  <PhosphorIcon icon={HashIcon} size={11} aria-hidden="true" />
                  {project.name}
                  <button
                    type="button"
                    aria-label={`Remove ${project.name}`}
                    onClick={() => removeTag(project)}
                  >
                    <PhosphorIcon icon={XIcon} size={10} aria-hidden="true" />
                  </button>
                </span>
              ))}
            </div>
          )}

          <textarea
            ref={textareaRef}
            value={text}
            rows={3}
            placeholder="Ask Mel anything. Type # to tag a project…"
            aria-label="Message Mel"
            onChange={(event) => {
              setText(event.target.value);
              syncCaret(event.target);
            }}
            onClick={(event) => syncCaret(event.currentTarget)}
            onKeyUp={(event) => {
              if (event.key.startsWith('Arrow') || event.key === 'Home' || event.key === 'End') {
                syncCaret(event.currentTarget);
              }
            }}
            onKeyDown={onKeyDown}
          />

          {token && suggestions.length > 0 && (
            <div className="mel-tag-menu" role="listbox" aria-label="Projects">
              {suggestions.map((project, index) => (
                <button
                  key={project.path}
                  type="button"
                  role="option"
                  aria-selected={index === activeIndex}
                  className={index === activeIndex ? 'is-active' : undefined}
                  onMouseDown={(event) => {
                    event.preventDefault();
                    applyTag(project);
                  }}
                >
                  <span className="mel-tag-menu-name">{project.name}</span>
                  <span className="mel-tag-menu-path">{project.path}</span>
                </button>
              ))}
            </div>
          )}

          <div className="mel-controls">
            <ModelPicker compact />
            <label className="mel-select">
              <span>Mode</span>
              <select
                aria-label="How Mel works"
                value={strategy}
                onChange={(event) => setStrategy(event.target.value as Strategy)}
              >
                {(['auto', 'solo', 'team'] as Strategy[]).map((value) => (
                  <option key={value} value={value}>
                    {STRATEGY_LABEL[value]}
                  </option>
                ))}
              </select>
            </label>
            {strategy !== 'solo' && (
              <label className="mel-select">
                <span>Workers</span>
                <select
                  aria-label="Maximum parallel workers"
                  value={maxWorkers}
                  onChange={(event) => setMaxWorkers(Number(event.target.value))}
                >
                  {[1, 2, 3, 4].map((count) => (
                    <option key={count} value={count}>
                      {count}
                    </option>
                  ))}
                </select>
              </label>
            )}
            <button
              type="button"
              className="mel-send"
              disabled={!text.trim() || sending}
              onClick={() => void submit()}
              aria-label="Send to Mel"
            >
              {sending ? 'Starting…' : 'Send'}
              {!sending && <PhosphorIcon icon={ArrowUpIcon} size={13} aria-hidden="true" />}
            </button>
          </div>
        </div>
        <p className="mel-hint">
          <PhosphorIcon icon={HashIcon} size={11} aria-hidden="true" /> tags a project ·
          Enter to start · Shift+Enter for a new line
        </p>
      </div>
    </div>
  );
}
