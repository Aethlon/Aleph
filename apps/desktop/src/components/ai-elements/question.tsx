import { useState } from 'react';

/**
 * A structured question the agent asks when a decision is genuinely blocking.
 *
 * The model emits one fenced `question` block. The modern shape holds several
 * questions; the original single-question shape is still accepted so older
 * threads keep rendering:
 *
 * ```question
 * {"header":"Release","questions":[{"question":"Which channel?","options":["Stable","Beta"]}]}
 * ```
 *
 * Several questions are asked one at a time, like a short questionnaire. A
 * question with `"multiSelect": true` accepts more than one option. The card is
 * options-only: free-text answers belong in the composer. In the agent window
 * the card floats above the composer instead of rendering in the transcript.
 */

export interface QuestionItem {
  question: string;
  options: string[];
  multiSelect: boolean;
}

export interface QuestionSpec {
  questions: QuestionItem[];
  header?: string;
}

const MAX_QUESTIONS = 4;
const MAX_OPTIONS = 6;

function questionItem(value: unknown): QuestionItem | null {
  if (!value || typeof value !== 'object') return null;
  const row = value as Record<string, unknown>;
  if (typeof row.question !== 'string' || !row.question.trim()) return null;
  const options = Array.isArray(row.options)
    ? row.options
        .filter((option): option is string => typeof option === 'string' && option.trim().length > 0)
        .map((option) => option.trim().slice(0, 160))
        .slice(0, MAX_OPTIONS)
    : [];
  return {
    question: row.question.trim().slice(0, 600),
    options,
    multiSelect:
      row.multiSelect === true || row.multi_select === true || row.multiple === true,
  };
}

export function parseQuestionSpec(raw: string): QuestionSpec | null {
  if (!raw.trim()) return null;
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!value || typeof value !== 'object') return null;
  const row = value as Record<string, unknown>;
  const rows = Array.isArray(row.questions) ? row.questions : [row];
  const questions = rows
    .map(questionItem)
    .filter((item): item is QuestionItem => item !== null)
    .slice(0, MAX_QUESTIONS);
  if (questions.length === 0) return null;
  const header =
    typeof row.header === 'string' && row.header.trim()
      ? row.header.trim().slice(0, 60)
      : undefined;
  return { questions, header };
}

/** The last closed question block in a markdown body, if any. */
export function extractQuestionSpec(markdown: string): QuestionSpec | null {
  const fence = /```question[^\n]*\r?\n([\s\S]*?)```/g;
  let last: string | null = null;
  for (const match of markdown.matchAll(fence)) last = match[1];
  return last ? parseQuestionSpec(last) : null;
}

function answerText(questions: QuestionItem[], picks: Record<number, string[]>): string {
  const lines = questions.map((item, index) => {
    const picked = (picks[index] ?? []).join(', ');
    return `${index + 1}. ${item.question}\n   ${picked}`;
  });
  return `Answers:\n${lines.join('\n')}`;
}

export function QuestionCard({
  spec,
  onAnswer,
  onDismiss,
  variant = 'inline',
}: {
  spec: QuestionSpec;
  onAnswer?: (answer: string) => void;
  onDismiss?: () => void;
  variant?: 'inline' | 'docked';
}) {
  const [step, setStep] = useState(0);
  const [picks, setPicks] = useState<Record<number, string[]>>({});
  const [answered, setAnswered] = useState<string | null>(null);
  const canAnswer = Boolean(onAnswer) && !answered;
  const multiple = spec.questions.length > 1;
  const currentIndex = Math.min(step, spec.questions.length - 1);
  const current = spec.questions[currentIndex];
  const selected = picks[currentIndex] ?? [];

  const answer = (value: string) => {
    const trimmed = value.trim();
    if (!trimmed || !onAnswer || answered) return;
    setAnswered(trimmed);
    onAnswer(trimmed);
  };

  const send = (overrides?: Record<number, string[]>) => {
    if (!onAnswer || answered) return;
    const finalPicks = overrides ?? picks;
    if (!spec.questions.every((_, index) => (finalPicks[index]?.length ?? 0) > 0)) return;
    // One question reads as a normal reply ("Postgres", "Lint, Tests"). Only a
    // questionnaire needs the numbered answer envelope.
    answer(
      spec.questions.length === 1
        ? (finalPicks[0] ?? []).join(', ')
        : answerText(spec.questions, finalPicks),
    );
  };

  const choose = (option: string) => {
    if (!canAnswer) return;
    if (current.multiSelect) {
      setPicks((previous) => {
        const existing = previous[currentIndex] ?? [];
        const next = existing.includes(option)
          ? existing.filter((value) => value !== option)
          : [...existing, option];
        return { ...previous, [currentIndex]: next };
      });
      return;
    }
    const nextPicks = { ...picks, [currentIndex]: [option] };
    setPicks(nextPicks);
    if (currentIndex < spec.questions.length - 1) {
      setStep(currentIndex + 1);
    } else {
      send(nextPicks);
    }
  };

  const next = () => {
    if (!canAnswer) return;
    if (!current.multiSelect) {
      if (currentIndex < spec.questions.length - 1) setStep(currentIndex + 1);
      return;
    }
    if (currentIndex < spec.questions.length - 1) {
      setStep(currentIndex + 1);
    } else {
      send();
    }
  };

  return (
    <div
      className="haru-question"
      data-variant={variant}
      role="group"
      aria-label="Agent question"
    >
      <div className="haru-question-head">
        <span className="haru-question-title">{spec.header ?? 'Aleph asks'}</span>
        {multiple && (
          <span className="haru-question-count">
            {currentIndex + 1} / {spec.questions.length}
          </span>
        )}
      </div>

      {multiple && (
        <div
          className="haru-question-dots"
          role="progressbar"
          aria-valuemin={1}
          aria-valuemax={spec.questions.length}
          aria-valuenow={currentIndex + 1}
          aria-label="Question progress"
        >
          {spec.questions.map((_, index) => (
            <span
              key={index}
              className="haru-question-dot"
              data-complete={index < currentIndex || undefined}
              data-active={index === currentIndex || undefined}
            />
          ))}
        </div>
      )}

      <section className="haru-question-item" aria-live="polite">
        <p className="haru-question-text">{current.question}</p>
        {current.options.length > 0 ? (
          <div
            className="haru-question-options"
            role="group"
            aria-label={current.question}
          >
            {current.options.map((option) => {
              const isSelected = selected.includes(option);
              return (
                <button
                  key={option}
                  type="button"
                  className="haru-question-option"
                  data-selected={isSelected || undefined}
                  data-multi={current.multiSelect || undefined}
                  aria-pressed={isSelected}
                  disabled={!canAnswer}
                  onClick={() => choose(option)}
                >
                  <span className="haru-question-option-label">{option}</span>
                  <span className="haru-question-mark" aria-hidden="true" />
                </button>
              );
            })}
          </div>
        ) : (
          <p className="haru-question-open">Reply in the composer to answer this one.</p>
        )}
      </section>

      <div className="haru-question-footer">
        <span className="haru-question-foot-hint">
          {current.multiSelect ? 'Select all that apply' : current.options.length > 0 ? 'Select one to continue' : 'Reply in the composer'}
        </span>
        <div className="haru-question-foot-actions">
          {currentIndex > 0 && (
            <button
              type="button"
              className="haru-question-back"
              disabled={!canAnswer}
              onClick={() => setStep(currentIndex - 1)}
            >
              Back
            </button>
          )}
          {variant === 'docked' && onDismiss && (
            <button
              type="button"
              className="haru-question-dismiss"
              disabled={!canAnswer}
              onClick={onDismiss}
            >
              Not now
            </button>
          )}
          {current.multiSelect && current.options.length > 0 && (
            <button
              type="button"
              className="haru-question-submit"
              disabled={!canAnswer || selected.length === 0}
              onClick={next}
            >
              {currentIndex < spec.questions.length - 1 ? 'Continue' : 'Send answers'}
            </button>
          )}
        </div>
      </div>

      {answered && (
        <div className="haru-question-answered">
          {multiple ? 'Answers sent' : `Answered: ${answered}`}
        </div>
      )}
      {!answered && variant === 'inline' && onAnswer && (
        <div className="haru-question-hint">Or type a different answer in the composer below.</div>
      )}
      {!onAnswer && <div className="haru-question-hint">Answer in the composer below.</div>}
    </div>
  );
}
