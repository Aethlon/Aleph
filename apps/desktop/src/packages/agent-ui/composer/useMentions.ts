import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { componentList } from '../../../lib/api/components';
import type { ComposerContext } from './types';

// --- Trigger detection ------------------------------------------------------

const SLASH_TRIGGER_RE = /(?:^|\s)\/([\w-]*)$/;
const AT_TRIGGER_RE = /(?:^|\s)@([\w./\\-]*)$/;
const HASH_TRIGGER_RE = /(?:^|\s)#([\w.-]*)$/;

export interface ComposerTriggers {
  /** Lowercased slash query or null. Non-null suppresses @ and #. */
  slash: string | null;
  /** Case-sensitive @ file query or null. */
  at: string | null;
  /** Component query after `#` or null. */
  hash: string | null;
}

export function detectComposerTriggers(text: string, caret: number): ComposerTriggers {
  const textBefore = text.slice(0, caret);
  const slashMatch = textBefore.match(SLASH_TRIGGER_RE);
  if (slashMatch) return { slash: slashMatch[1].toLowerCase(), at: null, hash: null };
  const hashMatch = textBefore.match(HASH_TRIGGER_RE);
  if (hashMatch) return { slash: null, at: null, hash: hashMatch[1] };
  const atMatch = textBefore.match(AT_TRIGGER_RE);
  return { slash: null, at: atMatch ? atMatch[1] : null, hash: null };
}

// --- Pills ------------------------------------------------------------------

export interface ContextPill {
  id: string;
  kind: 'file' | 'skill' | 'component';
  label: string;
  detail?: string;
}

// --- File & Component search ------------------------------------------------

export interface MentionFileResult {
  path: string;
  name: string;
}

export interface MentionComponentResult {
  id: string;
  name: string;
  fileCount: number;
}

function toRelativeDisplay(rawPath: string, projectRoot: string | null): string {
  const clean = rawPath.replace(/\\/g, '/');
  if (!projectRoot) return clean;
  const rootClean = projectRoot.replace(/\\/g, '/').replace(/\/+$/, '');
  if (clean.toLowerCase().startsWith(`${rootClean.toLowerCase()}/`)) {
    return clean.slice(rootClean.length + 1);
  }
  return clean;
}

const SEARCH_DEBOUNCE_MS = 100;

// --- Hook -------------------------------------------------------------------

export interface UseMentionsOptions extends ComposerContext {
  input: string;
  setInput: (val: string) => void;
  inputRef: { current: string };
  textareaRef: { current: HTMLTextAreaElement | null };
}

export function useMentions(options: UseMentionsOptions) {
  const optionsRef = useRef(options);
  optionsRef.current = options;

  // `@` file trigger
  const [query, setQuery] = useState<string | null>(null);
  const [results, setResults] = useState<MentionFileResult[]>([]);
  const [selectedIndex, setSelectedIndex] = useState(0);

  // `#` component trigger
  const [hashQuery, setHashQuery] = useState<string | null>(null);
  const [componentResults, setComponentResults] = useState<MentionComponentResult[]>([]);
  const [componentIndex, setComponentIndex] = useState(0);

  const [pills, setPills] = useState<ContextPill[]>([]);
  const pillsRef = useRef<ContextPill[]>([]);
  useEffect(() => {
    pillsRef.current = pills;
  }, [pills]);

  // Load matching workspace files when `@` is typed (agent_find_files -> agent_list_dir fallback).
  useEffect(() => {
    if (query === null) return;
    let cancelled = false;
    const timer = window.setTimeout(async () => {
      if (cancelled) return;
      const dir = optionsRef.current.projectRoot;
      if (!dir) {
        setResults([]);
        setSelectedIndex(0);
        return;
      }
      const q = query.trim().toLowerCase();
      try {
        const res = await invoke<{ files?: string[] }>('agent_find_files', {
          sandboxRoot: dir,
          pattern: q ? `*${q}*` : '*',
          maxResults: 60,
        });
        if (cancelled) return;
        let files = (res?.files || []).map((f) => {
          const rel = toRelativeDisplay(f, dir);
          const name = rel.split('/').pop() || rel;
          return { path: rel, name };
        });
        if (files.length === 0) {
          // Fallback if a stale backend or filtered query missed root entries
          const entries = await invoke<Array<{ name: string; path: string; is_dir: boolean }>>('agent_list_dir', {
            sandboxRoot: dir,
            path: '.',
          }).catch(() => []);
          files = entries
            .filter((e) => !e.is_dir)
            .map((e) => {
              const rel = toRelativeDisplay(e.path, dir);
              return { path: rel, name: e.name };
            });
        }
        const filtered = q
          ? files.filter(
              (f) =>
                f.name.toLowerCase().includes(q) ||
                f.path.toLowerCase().includes(q),
            )
          : files;
        setResults(filtered.slice(0, 12));
        setSelectedIndex(0);
      } catch {
        if (cancelled) return;
        setResults([]);
        setSelectedIndex(0);
      }
    }, SEARCH_DEBOUNCE_MS);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [query]);

  // Load saved components under `.haru/components/` when `#` is typed.
  useEffect(() => {
    if (hashQuery === null) return;
    let cancelled = false;
    const timer = window.setTimeout(async () => {
      if (cancelled) return;
      const dir = optionsRef.current.projectRoot;
      if (!dir) {
        setComponentResults([]);
        setComponentIndex(0);
        return;
      }
      try {
        const items = await componentList(dir);
        if (cancelled) return;
        const q = hashQuery.trim().toLowerCase();
        const mapped: MentionComponentResult[] = items
          .map((item) => ({
            id: item.id,
            name: item.name,
            fileCount: item.file_count,
          }))
          .filter(
            (c) =>
              !q ||
              c.name.toLowerCase().includes(q) ||
              c.id.toLowerCase().includes(q),
          );
        setComponentResults(mapped.slice(0, 12));
        setComponentIndex(0);
      } catch {
        if (cancelled) return;
        setComponentResults([]);
        setComponentIndex(0);
      }
    }, SEARCH_DEBOUNCE_MS);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [hashQuery]);

  const open = useCallback((q: string) => {
    setHashQuery(null);
    setQuery(q);
    setSelectedIndex(0);
  }, []);

  const close = useCallback(() => setQuery(null), []);

  const openHash = useCallback((q: string) => {
    setQuery(null);
    setHashQuery(q);
    setComponentIndex(0);
  }, []);

  const closeHash = useCallback(() => setHashQuery(null), []);

  const moveDown = useCallback(() => {
    setSelectedIndex((i) => (i + 1) % Math.max(1, results.length));
  }, [results.length]);

  const moveUp = useCallback(() => {
    setSelectedIndex((i) => (i - 1 + results.length) % Math.max(1, results.length));
  }, [results.length]);

  const moveHashDown = useCallback(() => {
    setComponentIndex((i) => (i + 1) % Math.max(1, componentResults.length));
  }, [componentResults.length]);

  const moveHashUp = useCallback(() => {
    setComponentIndex((i) => (i - 1 + componentResults.length) % Math.max(1, componentResults.length));
  }, [componentResults.length]);

  /** Pick a file result: rewrite the trailing `@query` token and add a pill. */
  const choose = useCallback((file: MentionFileResult) => {
    const { setInput: setInputFn, inputRef, textareaRef } = optionsRef.current;
    const val = inputRef.current;
    const cursorPos = textareaRef.current?.selectionStart || val.length;
    const textBefore = val.slice(0, cursorPos);
    const textAfter = val.slice(cursorPos);
    const newBefore = textBefore.replace(/@[\w./\\-]*$/, `@${file.path} `);
    const updated = newBefore + textAfter;
    setInputFn(updated);
    inputRef.current = updated;
    setQuery(null);
    setPills((prev) => {
      const exists = prev.some((p) => p.kind === 'file' && p.label === file.path);
      return exists ? prev : [...prev, { id: `file:${file.path}`, kind: 'file', label: file.path }];
    });
  }, []);

  /** Pick a component result: rewrite trailing `#query` and attach a component pill. */
  const chooseComponent = useCallback((component: MentionComponentResult) => {
    const { setInput: setInputFn, inputRef, textareaRef } = optionsRef.current;
    const val = inputRef.current;
    const cursorPos = textareaRef.current?.selectionStart || val.length;
    const textBefore = val.slice(0, cursorPos);
    const textAfter = val.slice(cursorPos);
    const newBefore = textBefore.replace(/#[\w.-]*$/, `#${component.name} `);
    const updated = newBefore + textAfter;
    setInputFn(updated);
    inputRef.current = updated;
    setHashQuery(null);
    setPills((prev) => {
      const exists = prev.some((p) => p.kind === 'component' && p.id === `component:${component.id}`);
      return exists
        ? prev
        : [
            ...prev,
            {
              id: `component:${component.id}`,
              kind: 'component',
              label: component.name,
              detail: `.haru/components/${component.id}/ (${component.fileCount} file${component.fileCount === 1 ? '' : 's'})`,
            },
          ];
    });
  }, []);

  /** Register a skill pill (invoked by the slash hook on `/skill:x` insert). */
  const addSkillPill = useCallback((name: string) => {
    setPills((prev) => {
      const exists = prev.some((p) => p.kind === 'skill' && p.label === name);
      return exists ? prev : [...prev, { id: `skill:${name}`, kind: 'skill', label: name, detail: 'skill' }];
    });
  }, []);

  const removePill = useCallback((id: string) => {
    setPills((prev) => prev.filter((p) => p.id !== id));
  }, []);

  const clearPills = useCallback(() => setPills([]), []);

  /** Skill labels for the submit meta payload (read via ref, send-safe). */
  const skillLabels = useCallback(
    () => pillsRef.current.filter((p) => p.kind === 'skill').map((p) => p.label),
    [],
  );

  /** Component path hints injected alongside the message so the agent knows exact component files. */
  const componentContextLines = useCallback(
    () =>
      pillsRef.current
        .filter((p) => p.kind === 'component')
        .map((p) => `Referenced component "${p.label}": ${p.detail ?? p.label}`),
    [],
  );

  return useMemo(
    () => ({
      query,
      isOpen: query !== null,
      results,
      selectedIndex,
      open,
      close,
      moveDown,
      moveUp,
      choose,
      hashQuery,
      isHashOpen: hashQuery !== null,
      componentResults,
      componentIndex,
      openHash,
      closeHash,
      moveHashDown,
      moveHashUp,
      chooseComponent,
      pills,
      addSkillPill,
      removePill,
      clearPills,
      skillLabels,
      componentContextLines,
    }),
    [
      query,
      results,
      selectedIndex,
      open,
      close,
      moveDown,
      moveUp,
      choose,
      hashQuery,
      componentResults,
      componentIndex,
      openHash,
      closeHash,
      moveHashDown,
      moveHashUp,
      chooseComponent,
      pills,
      addSkillPill,
      removePill,
      clearPills,
      skillLabels,
      componentContextLines,
    ],
  );
}

export type MentionsController = ReturnType<typeof useMentions>;
