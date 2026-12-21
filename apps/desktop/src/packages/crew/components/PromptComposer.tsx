/**
 * Prompt composer: textarea + task kind + send, wired to `crew_send_task`.
 *
 * Enter sends with Ctrl/Cmd, plain Enter keeps a newline (a prompt is often
 * multi-line); the draft is only cleared after the backend accepted it.
 */

import { useState } from 'react';
import { PaperPlaneRightIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { COMPOSER_CONFIG } from '../config';
import { toCrewError, type CrewAgent, type CrewTaskDraft } from '../types';

export function PromptComposer({
  agent,
  onSend,
}: {
  agent: CrewAgent | null;
  onSend: (draft: CrewTaskDraft) => Promise<void>;
}) {
  const [prompt, setPrompt] = useState('');
  const [kind, setKind] = useState<string>(COMPOSER_CONFIG.defaultKind);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const canSend = Boolean(agent) && prompt.trim().length > 0 && !busy;

  const submit = async () => {
    if (!agent || !canSend) return;
    setBusy(true);
    setError(null);
    try {
      await onSend({ prompt: prompt.trim(), kind });
      setPrompt('');
    } catch (cause) {
      setError(toCrewError(cause).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="crew-composer">
      <label className="crew-form-label" htmlFor="crew-composer-input">
        Prompt
      </label>
      <textarea
        id="crew-composer-input"
        className="crew-input crew-textarea"
        rows={4}
        placeholder={COMPOSER_CONFIG.placeholder(agent)}
        value={prompt}
        disabled={!agent || busy}
        onChange={(event) => setPrompt(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
            event.preventDefault();
            void submit();
          }
        }}
      />
      {error ? (
        <p className="crew-inline-error" role="alert">
          <PhosphorIcon icon={WarningCircleIcon} size={12} strokeWidth={1.7} color="currentColor" />
          {error}
        </p>
      ) : null}
      <div className="crew-composer-foot">
        <label className="crew-kind">
          <span>Kind</span>
          <select
            className="crew-input crew-select"
            value={kind}
            disabled={!agent || busy}
            onChange={(event) => setKind(event.target.value)}
          >
            {COMPOSER_CONFIG.kinds.map((option) => (
              <option key={option} value={option}>
                {option}
              </option>
            ))}
          </select>
        </label>
        <span className="crew-hint crew-composer-hint">{COMPOSER_CONFIG.hint}</span>
        <button type="button" className="crew-btn crew-btn-primary" disabled={!canSend} onClick={() => void submit()}>
          {busy ? (
            <span className="crew-dots" aria-hidden="true">
              <span />
              <span />
              <span />
            </span>
          ) : (
            <PhosphorIcon icon={PaperPlaneRightIcon} size={13} strokeWidth={1.7} color="currentColor" />
          )}
          {busy ? 'Sending…' : COMPOSER_CONFIG.sendLabel}
        </button>
      </div>
    </div>
  );
}
