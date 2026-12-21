import React, { useState, useCallback } from 'react';
import { PhosphorIcon } from './PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  FileCodeIcon,
} from '@phosphor-icons/react';
import type { ExecutionPlan, PlanStep } from '../lib/agent/plan-store';
import { getStepLabel } from '../lib/agent/plan-store';

interface PlanReviewProps {
  plan: ExecutionPlan;
  onApprove: (plan: ExecutionPlan) => void;
  onRevise: () => void;
  onCancel: () => void;
  onStepReorder?: (steps: PlanStep[]) => void;
  /** Agent-window editor: inline titles/requirements and add-step. */
  editable?: boolean;
}

export function PlanReview({ plan, onApprove, onRevise, onCancel, onStepReorder, editable = false }: PlanReviewProps) {
  const [steps, setSteps] = useState<PlanStep[]>(plan?.steps || []);
  const [selectedStep, setSelectedStep] = useState<number | null>(null);
  const [dragIndex, setDragIndex] = useState<number | null>(null);

  const commit = useCallback((next: PlanStep[]) => {
    setSteps(next);
    onStepReorder?.(next);
  }, [onStepReorder]);

  const changeStep = useCallback((index: number, patch: Partial<PlanStep>) => {
    commit(steps.map((step, i) => (i === index ? { ...step, ...patch } : step)));
  }, [commit, steps]);

  const canApprove = (steps || []).length > 0 && (steps || []).every(
    (s) => s.description && s.description.trim().length > 0,
  );

  const handleRemoveStep = useCallback((index: number) => {
    const updated = (steps || []).filter((_, i) => i !== index).map((s, i) => ({
      ...s,
      step_index: i,
    }));
    setSteps(updated);
    onStepReorder?.(updated);
  }, [steps, onStepReorder]);

  const handleDragStart = (index: number) => setDragIndex(index);
  const handleDragOver = (e: React.DragEvent, index: number) => {
    e.preventDefault();
    if (dragIndex === null || dragIndex === index) return;
    const updated = [...(steps || [])];
    const [moved] = updated.splice(dragIndex, 1);
    updated.splice(index, 0, moved);
    const reindexed = updated.map((s, i) => ({ ...s, step_index: i }));
    setSteps(reindexed);
    setDragIndex(index);
  };
  const handleDragEnd = () => {
    setDragIndex(null);
    onStepReorder?.(steps || []);
  };

  const addStep = () => {
    commit([
      ...steps,
      {
        step_index: steps.length,
        description: 'New step',
        kind: 'Task',
        status: 'pending',
        dependencies: [],
        requirements: '',
      },
    ]);
  };

  return (
    <div className="plan-review-overlay" role="dialog" aria-modal="true" aria-label="Execution Plan">
      <div className="plan-review-modal">
        <div className="plan-review-header">
          <h2>{editable ? 'Edit Plan' : 'Execution Plan'}</h2>
          <p className="plan-review-goal">{plan?.goal || 'Execution Plan'}</p>
          <span className="plan-review-steps">{(steps || []).length} steps</span>
        </div>

        <div className="plan-review-steps-list">
          {(steps || []).map((step, index) => (
            <div
              key={step.step_index ?? index}
              className={`plan-step-card ${selectedStep === index ? 'selected' : ''} ${dragIndex === index ? 'dragging' : ''}`}
              draggable
              onDragStart={() => handleDragStart(index)}
              onDragOver={(e) => handleDragOver(e, index)}
              onDragEnd={handleDragEnd}
              onClick={() => setSelectedStep(index)}
            >
              <div className="plan-step-index">{(step.step_index ?? index) + 1}</div>
              <div className="plan-step-content">
                {editable ? (
                  <>
                    <div className="plan-step-kind">{step.kind}</div>
                    <input
                      className="plan-step-edit"
                      value={step.description}
                      aria-label={`Step ${index + 1} title`}
                      onClick={(e) => e.stopPropagation()}
                      onChange={(e) => changeStep(index, { description: e.target.value })}
                    />
                    <textarea
                      className="plan-step-edit plan-step-requirements"
                      value={step.requirements ?? ''}
                      placeholder="Requirements"
                      aria-label={`Step ${index + 1} requirements`}
                      rows={2}
                      onClick={(e) => e.stopPropagation()}
                      onChange={(e) => changeStep(index, { requirements: e.target.value })}
                    />
                  </>
                ) : (
                  <>
                    <div className="plan-step-kind">{getStepLabel(step)}</div>
                    <div className="plan-step-desc">{step.description}</div>
                  </>
                )}
                {step.target_file && (
                  <div className="plan-step-file">
                    <PhosphorIcon icon={FileCodeIcon} size={11} strokeWidth={1.5} color="currentColor" />
                    {step.target_file}
                  </div>
                )}
                {step.dependencies && step.dependencies.length > 0 && (
                  <div className="plan-step-deps">
                    Depends on: step(s) {step.dependencies.join(', ')}
                  </div>
                )}
              </div>
              <button
                className="plan-step-remove"
                onClick={(e) => { e.stopPropagation(); handleRemoveStep(index); }}
                title="Remove step"
                aria-label={`Remove step ${(step.step_index ?? index) + 1}`}
                type="button"
              >
                <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.75} color="currentColor" />
              </button>
            </div>
          ))}
          {editable && (
            <button type="button" className="plan-step-add" onClick={addStep}>
              + Add step
            </button>
          )}
        </div>

        <div className="plan-review-footer">
          <button className="plan-btn plan-btn-secondary" onClick={onRevise} type="button">
            {editable ? 'Revise with Haru' : 'Revise Requirements'}
          </button>
          <button className="plan-btn plan-btn-cancel" onClick={onCancel} type="button">
            Cancel
          </button>
          <button
            className="plan-btn plan-btn-primary"
            onClick={() => onApprove({ ...plan, steps })}
            disabled={!canApprove}
            type="button"
          >
            {editable ? 'Save & Approve' : 'Approve & Execute'}
          </button>
        </div>
      </div>
    </div>
  );
}
