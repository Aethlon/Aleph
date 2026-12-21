/**
 * First-run Crew onboarding: welcome -> connect -> first bot.
 *
 * The step list is `ONBOARDING_STEPS` in `config.ts`; the completion record is
 * `onboarding.ts`. Every step is skippable, the heading takes focus when the
 * step changes, and the flow only closes after the outcome has been written.
 */

import { useEffect, useRef, useState } from 'react';
import { ArrowLeftIcon, ArrowRightIcon, CheckIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { CrewSettingsForm } from '../CrewSettingsForm';
import { ConfigForm } from './ConfigForm';
import { InlineNotice } from './Feedback';
import { MemberAvatar } from './MemberAvatar';
import { CREW_MEMBERS } from '../members';
import { NEW_AGENT_FIELDS, ONBOARDING_STEPS, type CrewOnboardingStepConfig } from '../config';
import { rememberOnboarding, type CrewOnboardingOutcome } from '../onboarding';
import { toCrewError } from '../types';

export function CrewOnboarding({
  onCreateBot,
  onFinish,
  steps = ONBOARDING_STEPS,
}: {
  onCreateBot: (values: Record<string, string>) => Promise<void>;
  onFinish: (outcome: CrewOnboardingOutcome) => void;
  steps?: readonly CrewOnboardingStepConfig[];
}) {
  const [index, setIndex] = useState(0);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const headingRef = useRef<HTMLHeadingElement | null>(null);

  const step = steps[Math.min(index, steps.length - 1)];
  const isLast = index >= steps.length - 1;

  useEffect(() => {
    headingRef.current?.focus();
  }, [index]);

  if (!step) return null;

  const finish = (outcome: CrewOnboardingOutcome) => {
    rememberOnboarding(outcome);
    onFinish(outcome);
  };

  const createBot = async (values: Record<string, string>) => {
    setCreating(true);
    setError(null);
    try {
      await onCreateBot(values);
      finish('completed');
    } catch (cause) {
      setError(toCrewError(cause).message);
    } finally {
      setCreating(false);
    }
  };

  return (
    <section className="crew-onboarding" aria-labelledby="crew-onboarding-title">
      <header className="crew-onboarding-top">
        <ol className="crew-onboarding-dots" aria-label="Onboarding steps">
          {steps.map((entry, entryIndex) => (
            <li
              key={entry.id}
              className="crew-onboarding-dot"
              data-state={entryIndex < index ? 'done' : entryIndex === index ? 'current' : 'todo'}
              aria-current={entryIndex === index ? 'step' : undefined}
            >
              {entryIndex < index ? (
                <PhosphorIcon icon={CheckIcon} size={10} strokeWidth={2.2} color="currentColor" />
              ) : (
                <span aria-hidden="true">{entryIndex + 1}</span>
              )}
              <span className="crew-sr-only">
                Step {entryIndex + 1} of {steps.length}: {entry.title}
              </span>
            </li>
          ))}
        </ol>
        <button type="button" className="crew-link" onClick={() => finish('skipped')}>
          Skip for now
        </button>
      </header>

      <div className="crew-onboarding-body">
        {step.id === 'welcome' ? (
          <div className="crew-onboarding-members" aria-hidden="true">
            {CREW_MEMBERS.map((member) => (
              <MemberAvatar key={member.id} member={member} size={96} className="crew-onboarding-member" />
            ))}
          </div>
        ) : null}

        <h2 id="crew-onboarding-title" className="crew-onboarding-title" tabIndex={-1} ref={headingRef}>
          {step.title}
        </h2>
        <p className="crew-onboarding-sentence">{step.sentence}</p>

        {step.id === 'connect' ? <CrewSettingsForm compact /> : null}

        {step.id === 'bot' ? (
          <>
            {error ? <InlineNotice tone="error" message={error} onDismiss={() => setError(null)} /> : null}
            <ConfigForm
              fields={NEW_AGENT_FIELDS}
              submitLabel={step.nextLabel}
              busyLabel="Creating…"
              busy={creating}
              onSubmit={createBot}
            />
          </>
        ) : null}
      </div>

      {!isLast ? (
        <footer className="crew-onboarding-foot">
          <button
            type="button"
            className="crew-btn"
            disabled={index === 0}
            onClick={() => setIndex((current) => Math.max(0, current - 1))}
          >
            <PhosphorIcon icon={ArrowLeftIcon} size={12} strokeWidth={1.8} color="currentColor" />
            Back
          </button>
          <button
            type="button"
            className="crew-btn crew-btn-primary"
            onClick={() => setIndex((current) => Math.min(steps.length - 1, current + 1))}
          >
            {step.nextLabel}
            <PhosphorIcon icon={ArrowRightIcon} size={12} strokeWidth={1.8} color="currentColor" />
          </button>
        </footer>
      ) : null}
    </section>
  );
}
