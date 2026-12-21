/**
 * Generic form over `CrewFormFieldConfig[]`.
 *
 * A text input, a textarea, a select or a provider selector per field - no
 * per-form component. The parent decides what the values mean
 * (`agentDraftFromForm`, ...). A `fieldType: 'provider'` field renders the
 * shared HARU provider selector: a glyph, a dropdown of every provider
 * HARU supports, and a free-text custom entry; a field with `dependsOn`
 * pointing at it follows the selected provider's model placeholder/hint.
 */

import { useState } from 'react';
import {
  HARU_PROVIDER_OPTIONS,
  ProviderGlyph,
  haruProviderOption,
} from '../../../components/settings/providerGlyphs';
import {
  CREW_CUSTOM_PROVIDER_VALUE,
  crewCustomProviderKey,
  type CrewFormFieldConfig,
} from '../config';

function initialValues(fields: readonly CrewFormFieldConfig[]): Record<string, string> {
  const values: Record<string, string> = {};
  for (const field of fields) {
    values[field.id] = field.options?.[0]?.value ?? '';
  }
  return values;
}

/** The provider id a `dependsOn` field should follow right now. */
function followedProvider(values: Record<string, string>, field: CrewFormFieldConfig): string {
  if (!field.dependsOn) return '';
  const raw = (values[field.dependsOn] ?? '').trim();
  if (raw === CREW_CUSTOM_PROVIDER_VALUE) {
    return (values[crewCustomProviderKey(field.dependsOn)] ?? '').trim();
  }
  return raw;
}

export function ConfigForm({
  fields,
  submitLabel,
  busyLabel,
  busy = false,
  onSubmit,
  onCancel,
  submitDisabled = false,
}: {
  fields: readonly CrewFormFieldConfig[];
  submitLabel: string;
  busyLabel?: string;
  busy?: boolean;
  onSubmit: (values: Record<string, string>) => void | Promise<void>;
  onCancel?: () => void;
  submitDisabled?: boolean;
}) {
  const [values, setValues] = useState<Record<string, string>>(() => initialValues(fields));
  const set = (id: string, value: string) => setValues((previous) => ({ ...previous, [id]: value }));
  const missingRequired = fields.some((field) => field.required && !(values[field.id] ?? '').trim());

  return (
    <form
      className="crew-form"
      onSubmit={(event) => {
        event.preventDefault();
        if (busy || missingRequired) return;
        void onSubmit(values);
      }}
    >
      {fields.map((field) => {
        const id = `crew-form-${field.id}`;
        const followed = followedProvider(values, field);
        const followedOption = field.dependsOn ? haruProviderOption(followed) : undefined;
        const dependentHint = field.dependsOn
          ? followedOption
            ? followedOption.modelHint
            : followed
              ? 'Enter the model id this provider serves.'
              : 'Pick a provider to see its model id format.'
          : undefined;
        const hintParts = [field.hint, dependentHint].filter(Boolean);
        return (
          <label key={field.id} className="crew-form-field" htmlFor={id}>
            <span className="crew-form-label">
              {field.label}
              {field.required ? <span className="crew-dim"> *</span> : null}
            </span>
            {field.fieldType === 'provider' ? (
              <ProviderField
                id={id}
                disabled={busy}
                value={values[field.id] ?? ''}
                customValue={values[crewCustomProviderKey(field.id)] ?? ''}
                onChange={(value) => set(field.id, value)}
                onCustomChange={(value) => set(crewCustomProviderKey(field.id), value)}
              />
            ) : field.options ? (
              <select
                id={id}
                className="crew-input"
                value={values[field.id] ?? field.options[0]?.value ?? ''}
                disabled={busy}
                onChange={(event) => set(field.id, event.target.value)}
              >
                {field.options.map((option) => (
                  <option key={option.value} value={option.value}>
                    {option.label}
                  </option>
                ))}
              </select>
            ) : field.multiline ? (
              <textarea
                id={id}
                className="crew-input crew-textarea"
                rows={4}
                placeholder={field.placeholder}
                value={values[field.id] ?? ''}
                disabled={busy}
                onChange={(event) => set(field.id, event.target.value)}
              />
            ) : (
              <input
                id={id}
                className="crew-input"
                type="text"
                placeholder={followedOption?.modelPlaceholder ?? field.placeholder}
                value={values[field.id] ?? ''}
                disabled={busy}
                onChange={(event) => set(field.id, event.target.value)}
              />
            )}
            {hintParts.length > 0 ? (
              <span className="crew-form-hint">{hintParts.join(' ')}</span>
            ) : null}
          </label>
        );
      })}
      <div className="crew-form-actions">
        {onCancel ? (
          <button type="button" className="crew-btn" disabled={busy} onClick={onCancel}>
            Cancel
          </button>
        ) : null}
        <button type="submit" className="crew-btn crew-btn-primary" disabled={busy || missingRequired || submitDisabled}>
          {busy ? (busyLabel ?? 'Saving…') : submitLabel}
        </button>
      </div>
    </form>
  );
}

/**
 * Compact HARU provider selector: the selected provider's glyph beside a
 * dropdown of every provider HARU supports. Choosing the custom entry
 * swaps in a free-text provider id input, so no provider is lost.
 */
function ProviderField({
  id,
  disabled,
  value,
  customValue,
  onChange,
  onCustomChange,
}: {
  id: string;
  disabled: boolean;
  value: string;
  customValue: string;
  onChange: (value: string) => void;
  onCustomChange: (value: string) => void;
}) {
  const isCustom = value === CREW_CUSTOM_PROVIDER_VALUE;
  const glyphProvider = isCustom ? customValue.trim() || 'custom' : value;
  return (
    <>
      <div className="crew-provider-select">
        <ProviderGlyph provider={glyphProvider} size={16} />
        <select
          id={id}
          className="crew-input crew-provider-select-input"
          value={value}
          disabled={disabled}
          onChange={(event) => onChange(event.target.value)}
        >
          <option value="">Server default</option>
          {HARU_PROVIDER_OPTIONS.map((option) => (
            <option key={option.id} value={option.id}>
              {option.label}
            </option>
          ))}
          <option value={CREW_CUSTOM_PROVIDER_VALUE}>Custom provider id…</option>
        </select>
      </div>
      {isCustom ? (
        <input
          id={`${id}-custom`}
          className="crew-input"
          type="text"
          placeholder="Provider id, e.g. my-endpoint"
          aria-label="Custom provider id"
          value={customValue}
          disabled={disabled}
          onChange={(event) => onCustomChange(event.target.value)}
        />
      ) : null}
    </>
  );
}
