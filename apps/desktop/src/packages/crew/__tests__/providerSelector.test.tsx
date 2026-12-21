import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import {
  CREW_CUSTOM_PROVIDER_VALUE,
  NEW_AGENT_FIELDS,
  agentDraftFromForm,
  providerValueFromForm,
} from '../config';
import { ConfigForm } from '../components/ConfigForm';

function renderForm(onSubmit = vi.fn(async () => undefined)) {
  render(
    <ConfigForm fields={NEW_AGENT_FIELDS} submitLabel="Create bot" onSubmit={onSubmit} />,
  );
  return onSubmit;
}

const byId = (id: string): HTMLElement => {
  const el = document.getElementById(id);
  if (!el) throw new Error(`#${id} not rendered`);
  return el;
};
const nameInput = () => byId('crew-form-name');
const providerSelect = () => byId('crew-form-provider') as HTMLSelectElement;
const modelInput = () => byId('crew-form-model');

describe('crew provider selector', () => {
  it('lists the providers HARU supports plus a custom entry', () => {
    renderForm();
    const select = providerSelect();
    const values = [...select.options].map((option) => option.value);
    expect(values[0]).toBe('');
    expect(screen.getByRole('option', { name: 'Server default' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: 'Anthropic' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: 'Grok (xAI)' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: 'OpenCode Go' })).toBeInTheDocument();
    expect(values).toContain(CREW_CUSTOM_PROVIDER_VALUE);
    expect(values).toContain('anthropic');
    expect(values).toContain('grok');
    expect(values.length).toBeGreaterThan(25);
  });

  it('follows the selected provider in the model placeholder and hint', () => {
    const { container } = render(
      <ConfigForm fields={NEW_AGENT_FIELDS} submitLabel="Create bot" onSubmit={vi.fn()} />,
    );
    fireEvent.change(providerSelect(), { target: { value: 'anthropic' } });
    expect(modelInput()).toHaveAttribute('placeholder', 'claude-sonnet-5');
    expect(screen.getByText(/Claude model id/)).toBeInTheDocument();
    expect(container.querySelector('[data-provider-glyph="anthropic"]')).not.toBeNull();

    fireEvent.change(providerSelect(), { target: { value: 'bedrock' } });
    expect(modelInput()).toHaveAttribute(
      'placeholder',
      'anthropic.claude-sonnet-5-v1:0',
    );
    expect(screen.getByText(/full Bedrock model id/)).toBeInTheDocument();
  });

  it('offers a free-text custom entry and persists it through the form save', async () => {
    const onSubmit = renderForm();
    fireEvent.change(nameInput(), { target: { value: 'Inbox' } });
    fireEvent.change(providerSelect(), {
      target: { value: CREW_CUSTOM_PROVIDER_VALUE },
    });
    const custom = screen.getByLabelText('Custom provider id');
    fireEvent.change(custom, { target: { value: 'my-endpoint' } });
    fireEvent.change(modelInput(), { target: { value: 'my-model-1' } });
    fireEvent.click(screen.getByRole('button', { name: 'Create bot' }));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    const values = (onSubmit as ReturnType<typeof vi.fn>).mock.calls[0][0] as Record<string, string>;
    expect(agentDraftFromForm(values)).toMatchObject({
      name: 'Inbox',
      provider: 'my-endpoint',
      model: 'my-model-1',
    });
  });

  it('persists a known provider selection and its model', () => {
    const onSubmit = renderForm();
    fireEvent.change(nameInput(), { target: { value: 'Groq bot' } });
    fireEvent.change(providerSelect(), { target: { value: 'groq' } });
    fireEvent.change(modelInput(), {
      target: { value: 'llama-3.3-70b-versatile' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Create bot' }));

    const values = (onSubmit as ReturnType<typeof vi.fn>).mock.calls[0][0] as Record<string, string>;
    expect(agentDraftFromForm(values).provider).toBe('groq');
    expect(agentDraftFromForm(values).model).toBe('llama-3.3-70b-versatile');
  });

  it('keeps the server default when nothing is picked', () => {
    expect(providerValueFromForm({ provider: '' })).toBeUndefined();
    expect(providerValueFromForm({})).toBeUndefined();
    expect(providerValueFromForm({ provider: CREW_CUSTOM_PROVIDER_VALUE })).toBeUndefined();
    expect(
      providerValueFromForm({
        provider: CREW_CUSTOM_PROVIDER_VALUE,
        provider_custom: '  my-endpoint  ',
      }),
    ).toBe('my-endpoint');
    expect(providerValueFromForm({ provider: ' anthropic ' })).toBe('anthropic');
  });
});
