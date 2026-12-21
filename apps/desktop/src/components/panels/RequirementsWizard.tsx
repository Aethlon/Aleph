import React, { useEffect, useState, useCallback } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  CheckCircleIcon as CheckmarkCircle02Icon,
} from '@phosphor-icons/react';
import {
  createInterview,
  answerQuestion,
  getCurrentQuestion,
  getProgress,
  generateBrief,
} from '../../lib/agent/interview';
import type { InterviewState } from '../../lib/agent/interview';
import { useStore } from '../../store';

interface RequirementsWizardProps {
  dir: string;
  onComplete: (brief: string) => void;
  onSkip?: () => void;
}

export function RequirementsWizard({ dir, onComplete, onSkip }: RequirementsWizardProps) {
  const [state, setState] = useState<InterviewState | null>(null);
  const [customAnswer, setCustomAnswer] = useState('');
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [showBrief, setShowBrief] = useState(false);

  useEffect(() => {
    createInterview(dir).then(setState);
  }, [dir]);

  const handleAnswer = useCallback(async (option: string) => {
    if (!state) return;
    setIsSubmitting(true);
    const question = getCurrentQuestion(state);
    if (!question) return;

    const nextState = await answerQuestion(dir, state, question.id, option);
    setState(nextState);
    setCustomAnswer('');
    setIsSubmitting(false);

    if (nextState.isComplete) {
      const brief = generateBrief(nextState);
      setShowBrief(true);
      onComplete(brief);
      const store = useStore.getState();
      store.setRequirementsBrief(brief);
    }
  }, [state, dir, onComplete]);

  const handleCustomSubmit = useCallback(async () => {
    if (!state || !customAnswer.trim()) return;
    await handleAnswer(customAnswer.trim());
  }, [state, customAnswer, handleAnswer]);

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      handleCustomSubmit();
    }
  };

  if (!state) {
    return <div className="wizard-loading" role="status">Preparing questions…</div>;
  }

  if (showBrief) {
    return (
      <div className="wizard-complete" role="status" aria-live="polite">
        <h3>
          <PhosphorIcon
            icon={CheckmarkCircle02Icon}
            size={15}
            strokeWidth={1.75}
            color="var(--success)"
            style={{ verticalAlign: '-2px', marginRight: 6 }}
          />
          Requirements collected
        </h3>
        <pre className="wizard-brief">{generateBrief(state)}</pre>
        <div className="wizard-complete-actions">
          {onSkip && (
            <button className="wizard-btn-secondary" onClick={onSkip} type="button">
              Continue anyway
            </button>
          )}
        </div>
      </div>
    );
  }

  const progress = getProgress(state);
  const question = getCurrentQuestion(state);

  if (!question) {
    return <div className="wizard-loading" role="status">All questions answered!</div>;
  }

  return (
    <div className="requirements-wizard">
      <div className="wizard-header">
        <h3>Project Requirements</h3>
        <span className="wizard-progress-text">
          {progress.answered}/{progress.total}
        </span>
      </div>

      <div className="wizard-progress-bar">
        <div
          className="wizard-progress-fill"
          style={{ width: `${progress.percent}%` }}
        />
      </div>

      <div className="wizard-question">
        <div className="wizard-question-category">{question.category}</div>
        <p className="wizard-question-text">{question.question}</p>
      </div>

      <div className="wizard-options">
        {question.options?.map((option) => (
          <button
            key={option}
            className="wizard-option-btn"
            onClick={() => handleAnswer(option)}
            disabled={isSubmitting}
            type="button"
          >
            {option}
          </button>
        ))}
      </div>

      <div className="wizard-custom-input">
        <input
          type="text"
          placeholder={question.placeholder || 'Type your answer...'}
          value={customAnswer}
          onChange={(e) => setCustomAnswer(e.target.value)}
          onKeyDown={handleKeyDown}
          disabled={isSubmitting}
        />
        <button
          className="wizard-submit-btn"
          onClick={handleCustomSubmit}
          disabled={!customAnswer.trim() || isSubmitting}
          type="button"
        >
          Submit
        </button>
      </div>

      {onSkip && (
        <button className="wizard-skip-btn" onClick={onSkip} type="button">
          Skip wizard
        </button>
      )}
    </div>
  );
}
