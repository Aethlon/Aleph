/**
 * The bot's right-hand panel: memory, permissions, routines, model and usage.
 *
 * Which sections exist (and in what order) is `AGENT_PANEL_SECTIONS` in
 * `config.ts`; this file only maps a section `kind` to its body. A new section
 * is a config entry, a new *kind* is the only reason to touch this switch.
 */

import { useState } from 'react';
import { LightningIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  AGENT_MEMORY_FIELDS,
  AGENT_MODEL_FIELDS,
  AGENT_PANEL_SECTIONS,
  AGENT_PERMISSION_FIELDS,
  USAGE_FIELDS,
  summarizeUsage,
  type CrewActionContext,
  type CrewPanelSectionConfig,
} from '../config';
import { isLocalAgent } from '../local';
import type { CrewAgent, CrewError, CrewTask, CrewTrigger } from '../types';
import { FieldList } from './FieldList';
import { StatePanel } from './Feedback';
import { TriggerSection } from './TriggerSection';

export function BotPanel({
  agent,
  tasks,
  triggers,
  triggersLoading = false,
  triggersError = null,
  triggersMissing = false,
  context,
  onTriggersChanged,
  sections = AGENT_PANEL_SECTIONS,
}: {
  agent: CrewAgent;
  tasks: readonly CrewTask[];
  triggers: readonly CrewTrigger[];
  triggersLoading?: boolean;
  triggersError?: CrewError | null;
  triggersMissing?: boolean;
  context: CrewActionContext;
  onTriggersChanged?: () => void | Promise<void>;
  /** Overridable so a test (or a future surface) can prove the renderer is config-driven. */
  sections?: readonly CrewPanelSectionConfig[];
}) {
  const [activeId, setActiveId] = useState<string | null>(sections[0]?.id ?? null);
  if (sections.length === 0) return null;

  const active = sections.find((section) => section.id === activeId) ?? sections[0];
  const tabId = (id: string) => `crew-panel-tab-${agent.id}-${id}`;
  const bodyId = `crew-panel-body-${agent.id}`;

  return (
    <section className="crew-panel" aria-label={`${agent.name} details`}>
      <div className="crew-panel-tabs" role="tablist" aria-label="Bot sections">
        {sections.map((section) => {
          const selected = section.id === active.id;
          return (
            <button
              key={section.id}
              id={tabId(section.id)}
              type="button"
              role="tab"
              className="crew-panel-tab"
              aria-selected={selected}
              aria-controls={bodyId}
              tabIndex={selected ? 0 : -1}
              onClick={() => setActiveId(section.id)}
              onKeyDown={(event) => {
                if (event.key !== 'ArrowRight' && event.key !== 'ArrowLeft') return;
                event.preventDefault();
                const index = sections.findIndex((entry) => entry.id === section.id);
                const delta = event.key === 'ArrowRight' ? 1 : -1;
                const next = sections[(index + delta + sections.length) % sections.length];
                setActiveId(next.id);
                document.getElementById(tabId(next.id))?.focus();
              }}
            >
              <PhosphorIcon icon={section.icon} size={13} strokeWidth={1.7} color="currentColor" />
              {section.label}
            </button>
          );
        })}
      </div>

      <div
        id={bodyId}
        className="crew-panel-body"
        role="tabpanel"
        aria-labelledby={tabId(active.id)}
        tabIndex={0}
      >
        <header className="crew-panel-head">
          <h3>{active.title}</h3>
          {active.intro ? <p className="crew-hint">{active.intro}</p> : null}
        </header>

        {active.kind === 'memory' ? (
          <>
            <FieldList entity={agent} fields={AGENT_MEMORY_FIELDS} />
            {agent.system_prompt ? (
              <pre className="crew-code crew-prompt">{agent.system_prompt}</pre>
            ) : (
              <p className="crew-hint">
                {isLocalAgent(agent)
                  ? 'No persona set - this local bot runs without extra instructions.'
                  : 'No system prompt set - this bot runs with the server default.'}
              </p>
            )}
          </>
        ) : null}

        {active.kind === 'permissions' ? (
          <>
            <FieldList entity={agent} fields={AGENT_PERMISSION_FIELDS} />
            <p className="crew-hint">
              {isLocalAgent(agent)
                ? 'Local profiles run on this device with the harness permission gate.'
                : "Tool approvals use Aleph's permission gate. Saved allow and deny rules live in Settings > Agent."}
            </p>
          </>
        ) : null}

        {active.kind === 'routines' ? (
          isLocalAgent(agent) ? (
            <StatePanel
              icon={<LightningIcon size={20} />}
              sentence="Server routines do not apply to local device profiles."
              hint="Send work on demand from the composer, or use Automations for scheduled local runs."
            />
          ) : (
            <TriggerSection
              agentId={agent.id}
              triggers={triggers}
              loading={triggersLoading}
              error={triggersError}
              missing={triggersMissing}
              context={context}
              onCreated={async () => {
                await onTriggersChanged?.();
              }}
            />
          )
        ) : null}

        {active.kind === 'model' ? <FieldList entity={agent} fields={AGENT_MODEL_FIELDS} /> : null}

        {active.kind === 'usage' ? <UsageSection tasks={tasks} /> : null}
      </div>
    </section>
  );
}

function UsageSection({ tasks }: { tasks: readonly CrewTask[] }) {
  const usage = summarizeUsage(tasks);
  return (
    <>
      <FieldList entity={usage} fields={USAGE_FIELDS} now={0} />
      {usage.runs === 0 ? (
        <p className="crew-hint">No runs loaded yet - send a prompt and the totals fill in.</p>
      ) : null}
    </>
  );
}
