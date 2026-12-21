// Inline AI assistant overlay for the editor.
//
// The request is captured by MonacoEditor (selection + language + path); this
// component owns the prompt, the loading/error state and the result preview.
// It never mutates the buffer itself - Apply calls back into the editor.
import { useEffect, useRef, useState } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  CopyIcon as Copy01Icon,
  MagicWandIcon as MagicWand01Icon,
  TextTIcon as TextIcon,
  TestTubeIcon as TestTube01Icon,
  BookOpenIcon as BookOpen01Icon,
  CodeIcon,
} from '@phosphor-icons/react';
import type { EditorAiKind } from '../../lib/api/editorAi';
import { Loader } from '../../packages/motion';
import './inline-assistant.css';

export interface InlineAssistantProps {
  kind: EditorAiKind;
  path: string;
  language: string;
  running: boolean;
  result: string | null;
  error: string | null;
  model: string | null;
  onRun: (prompt: string) => void;
  onApply: (mode: 'replace' | 'insert') => void;
  onClose: () => void;
}

const KIND_META: Record<EditorAiKind, { title: string; icon: typeof MagicWand01Icon; prompt: string; apply: 'replace' | 'insert' | 'none' }> = {
  explain: { title: 'Explain code', icon: BookOpen01Icon, prompt: 'Explain this code for a working developer.', apply: 'none' },
  refactor: { title: 'Refactor selection', icon: CodeIcon, prompt: 'Refactor this code without changing behavior.', apply: 'replace' },
  tests: { title: 'Generate tests', icon: TestTube01Icon, prompt: 'Generate a test file for this code.', apply: 'insert' },
  docs: { title: 'Generate documentation', icon: TextIcon, prompt: 'Add documentation to this code.', apply: 'replace' },
  completion: { title: 'Complete at cursor', icon: MagicWand01Icon, prompt: 'Continue the code at the cursor.', apply: 'insert' },
  inline: { title: 'Edit with AI', icon: MagicWand01Icon, prompt: '', apply: 'replace' },
};

export default function InlineAssistant({
  kind, path, language, running, result, error, model, onRun, onApply, onClose,
}: InlineAssistantProps) {
  const meta = KIND_META[kind];
  const [prompt, setPrompt] = useState(meta.prompt);
  const promptRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    // The request can change kind while the overlay stays mounted.
    setPrompt(KIND_META[kind].prompt);
    requestAnimationFrame(() => promptRef.current?.focus());
  }, [kind]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !running) onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose, running]);

  const copy = () => {
    if (result) void navigator.clipboard.writeText(result).catch(() => {});
  };

  return (
    <motion.div
      className="haru-ai-inline"
      role="dialog"
      aria-label={meta.title}
      initial={{ opacity: 0, y: 8, scale: 0.98 }}
      animate={{ opacity: 1, y: 0, scale: 1 }}
      exit={{ opacity: 0, y: 6, scale: 0.98 }}
      transition={{ duration: 0.16, ease: [0.16, 1, 0.3, 1] }}
    >
      <header className="haru-ai-inline-head">
        <span className="haru-ai-inline-title">
          <PhosphorIcon icon={meta.icon} size={14} strokeWidth={1.7} color="var(--accent)" />
          {meta.title}
        </span>
        <span className="haru-ai-inline-path" title={path}>
          {path.split(/[\\/]/).pop()} · {language}
        </span>
        <button className="haru-ai-inline-close" onClick={onClose} disabled={running} title="Close">
          <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.6} />
        </button>
      </header>

      <div className="haru-ai-inline-body">
        <textarea
          ref={promptRef}
          className="haru-ai-inline-prompt"
          value={prompt}
          onChange={(e) => setPrompt(e.target.value)}
          placeholder={kind === 'inline' ? 'Describe the change…' : 'Instruction (optional)'}
          spellCheck={false}
          rows={kind === 'inline' ? 3 : 2}
          onKeyDown={(e) => {
            if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
              e.preventDefault();
              if (!running && !(kind === 'inline' && !prompt.trim())) onRun(prompt);
            }
          }}
        />
        <div className="haru-ai-inline-actions">
          <button className="haru-ai-inline-run" onClick={() => onRun(prompt)} disabled={running || (kind === 'inline' && !prompt.trim())} title="Run (Ctrl+Enter)">
            {running ? <Loader size={3} gap={2} /> : <PhosphorIcon icon={MagicWand01Icon} size={12} strokeWidth={1.8} />}
            {running ? 'Thinking' : 'Run'}
          </button>
          <span className="haru-ai-inline-hint">Ctrl+Enter</span>
          <span className="haru-ai-inline-spacer" />
          {model && <span className="haru-ai-inline-model" title={model}>{model}</span>}
        </div>

        {error && <div className="haru-ai-inline-error" role="alert">{error}</div>}

        {result && (
          <pre className="haru-ai-inline-result">{result}</pre>
        )}

        {result && (
          <div className="haru-ai-inline-footer">
            {meta.apply !== 'none' && (
              <button className="haru-ai-inline-apply" onClick={() => onApply(meta.apply as 'replace' | 'insert')} title="Apply result">
                <PhosphorIcon icon={CheckmarkCircle01Icon} size={12} strokeWidth={1.8} />
                {meta.apply === 'replace' ? 'Replace selection' : 'Insert at cursor'}
              </button>
            )}
            <button className="haru-ai-inline-copy" onClick={copy} title="Copy result">
              <PhosphorIcon icon={Copy01Icon} size={12} strokeWidth={1.6} />
              Copy
            </button>
          </div>
        )}
      </div>
    </motion.div>
  );
}
