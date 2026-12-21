import { describe, expect, it } from 'vitest';
import {
  SETTINGS_PACKAGE_REGISTRY,
  SETTINGS_TABS,
  settingsRegistryEntry,
  settingsTab,
  visibleSettingsTabs,
} from '../registry';
import {
  HIDDEN_SETTINGS_TABS,
  SETTINGS_TAB_GROUPS,
  SETTINGS_TAB_IDS,
  SETTINGS_TAB_KEYWORDS,
} from '../settingsNav';
import { isCompleteOwnership } from '../settingsOwnership';

describe('settings tab registry', () => {
  it('registers every tab id exactly once', () => {
    const ids = SETTINGS_TABS.map((tab) => tab.id);
    expect(new Set(ids).size, 'duplicate tab id').toBe(ids.length);
    expect([...ids].sort()).toEqual([...SETTINGS_TAB_IDS].sort());
  });

  it('makes every existing tab reachable by id', () => {
    for (const id of SETTINGS_TAB_IDS) {
      const tab = settingsTab(id);
      expect(tab.id).toBe(id);
      expect(tab.render, `${id} has no body renderer`).toBeTypeOf('function');
      expect(tab.label.length, `${id} has no label`).toBeGreaterThan(0);
    }
  });

  it('keeps labels unique', () => {
    const labels = SETTINGS_TABS.map((tab) => tab.label);
    expect(new Set(labels).size).toBe(labels.length);
  });

  it('registers the connectors tab with its keywords in the AI group', () => {
    const tab = settingsTab('connectors');
    expect(tab.label).toBe('Connectors');
    expect(tab.group).toBe('ai');
    expect(tab.hidden).toBe(false);
    expect(tab.file).toBe('components/settings/tabs/ConnectorsTab.tsx');
    for (const keyword of ['connector', 'integration', 'github', 'linear', 'notion', 'slack', 'email', 'sms', 'webhook', 'composio', 'http']) {
      expect(tab.keywords).toContain(keyword);
    }
    expect(visibleSettingsTabs().some((entry) => entry.id === 'connectors')).toBe(true);
  });

  it('places every tab in the same group as the nav model', () => {
    for (const tab of SETTINGS_TABS) {
      const group = SETTINGS_TAB_GROUPS.find((candidate) => candidate.tabs.includes(tab.id));
      expect(group, `${tab.id} is not in a nav group`).toBeTruthy();
      expect(tab.group).toBe(group?.id);
    }
  });

  it('mirrors the hidden set and the search keywords', () => {
    for (const tab of SETTINGS_TABS) {
      expect(tab.hidden).toBe(HIDDEN_SETTINGS_TABS.has(tab.id));
      expect(tab.keywords).toEqual(SETTINGS_TAB_KEYWORDS[tab.id]);
    }
    expect(visibleSettingsTabs().some((tab) => tab.id === 'extensions')).toBe(false);
  });

  it('declares a scope and a persistence owner for every section', () => {
    for (const tab of SETTINGS_TABS) {
      expect(
        isCompleteOwnership(tab.ownership),
        `${tab.id} has no ownership contract`,
      ).toBe(true);
      if (tab.ownership.keys) {
        expect(tab.ownership.keys.length).toBeGreaterThan(0);
      }
    }
  });

  it('maps every canonical package entry to a file and a status', () => {
    const names = SETTINGS_PACKAGE_REGISTRY.map((entry) => entry.name);
    expect(new Set(names).size).toBe(names.length);
    for (const entry of SETTINGS_PACKAGE_REGISTRY) {
      expect(entry.file.length, `${entry.name} has no file`).toBeGreaterThan(0);
      expect(['moved', 'stays', 'shim', 'missing']).toContain(entry.status);
      expect(settingsRegistryEntry(entry.name)).toBe(entry);
    }
  });
});
