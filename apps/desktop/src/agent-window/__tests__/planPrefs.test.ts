import { beforeEach, describe, expect, it } from 'vitest';
import { useAgentPrefs } from '../prefs';

const STORAGE_KEY = 'haru-agent-storage';

beforeEach(() => {
  localStorage.clear();
  useAgentPrefs.setState({ autoApprovePlans: false });
});

describe('Always approve plans preference', () => {
  it('defaults off and persists both values under the agent storage key', () => {
    expect(useAgentPrefs.getState().autoApprovePlans).toBe(false);

    useAgentPrefs.getState().setAutoApprovePlans(true);
    expect(useAgentPrefs.getState().autoApprovePlans).toBe(true);
    const enabled = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? '{}');
    expect(enabled.state.autoApprovePlans).toBe(true);

    useAgentPrefs.getState().setAutoApprovePlans(false);
    expect(useAgentPrefs.getState().autoApprovePlans).toBe(false);
    const disabled = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? '{}');
    expect(disabled.state.autoApprovePlans).toBe(false);
  });
});
