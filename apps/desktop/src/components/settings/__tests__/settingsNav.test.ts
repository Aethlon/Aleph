/**
 * The settings filter has to be honest about where a setting lives.
 *
 * It is tab-level, not a full-text search over every control, so the risk it
 * carries is the reverse of a search engine's: promising a tab holds something
 * it does not. Both directions are pinned - a known keyword finds its tab, and a
 * nonsense query matches nothing rather than falling back to "show everything".
 */
import { describe, it, expect } from 'vitest';
import {
  filterSettingsTabs,
  HIDDEN_SETTINGS_TABS,
  SETTINGS_TAB_GROUPS,
  SETTINGS_TAB_KEYWORDS,
} from '../settingsNav';
import type { SettingsTabId } from '../settingsNav';

const TABS: { id: SettingsTabId; label: string }[] = [
  { id: 'profile', label: 'Profile' },
  { id: 'general', label: 'General' },
  { id: 'providers', label: 'Providers' },
  { id: 'appearance', label: 'Appearance' },
  { id: 'editor', label: 'Editor' },
  { id: 'keyboard', label: 'Keyboard' },
  { id: 'skills', label: 'Skills' },
  { id: 'extensions', label: 'Extensions' },
  { id: 'mcp', label: 'MCP' },
  { id: 'connectors', label: 'Connectors' },
  { id: 'secrets', label: 'Servers & Secrets' },
  { id: 'env', label: 'Environment' },
  { id: 'scm', label: 'Source Control' },
  { id: 'lsp', label: 'Language Servers' },
  { id: 'agent', label: 'Agent' },
  { id: 'crew', label: 'Crew' },
  { id: 'remote', label: 'Remote' },
  { id: 'project', label: 'Project Settings' },
  { id: 'storage', label: 'Storage' },
  { id: 'diagnostics', label: 'Diagnostics' },
];

const ids = (q: string) => filterSettingsTabs(TABS, q).map((t) => t.id);

describe('filterSettingsTabs', () => {
  it('returns every tab for an empty query', () => {
    expect(filterSettingsTabs(TABS, '')).toHaveLength(TABS.length);
    expect(filterSettingsTabs(TABS, '   ')).toHaveLength(TABS.length);
  });

  it('finds a tab by its label, case-insensitively', () => {
    expect(ids('editor')).toContain('editor');
    expect(ids('LANGUAGE')).toContain('lsp');
  });

it('finds a setting by the word a user would use for it', () => {
    expect(ids('font')).toEqual(expect.arrayContaining(['appearance', 'editor']));
    expect(ids('minimap')).toEqual(['editor']);
    expect(ids('blame')).toEqual(['editor']);
    expect(ids('permission')).toEqual(['agent']);
    expect(ids('pair')).toEqual(['remote']);
    expect(ids('tunnel')).toEqual(['remote']);
    expect(ids('api key')).toContain('providers');
    expect(ids('password')).toContain('secrets');
    expect(ids('storage')).toEqual(['storage']);
    expect(ids('cleanup')).toEqual(['storage']);
    expect(ids('retention')).toEqual(['storage']);
    // "plugin" and "addon" are what a user reaches for before they know the
    // feature is called extensions.
    expect(ids('plugin')).toEqual(['extensions']);
    expect(ids('addon')).toEqual(['extensions']);
    // Connectors answer to the service names people search for.
    expect(ids('connector')).toEqual(['connectors']);
    expect(ids('integration')).toEqual(['connectors']);
    expect(ids('composio')).toEqual(['connectors']);
    expect(ids('webhook')).toEqual(['connectors']);
    expect(ids('slack')).toEqual(['connectors']);
    expect(ids('notion')).toEqual(['connectors']);
    expect(ids('linear')).toEqual(['connectors']);
    expect(ids('email')).toEqual(['connectors']);
    expect(ids('sms')).toEqual(['connectors']);
    expect(ids('github')).toContain('connectors');
    expect(ids('http')).toContain('connectors');
  });

  it('returns nothing for a query it cannot place, rather than everything', () => {
    expect(ids('quantum tunnelling')).toEqual([]);
  });

  it('places every section in exactly one task group', () => {
    const grouped = SETTINGS_TAB_GROUPS.flatMap((group) => group.tabs);
    expect(new Set(grouped).size, 'a tab is listed twice').toBe(grouped.length);
    for (const tab of TABS) {
      expect(grouped, `${tab.id} is missing from the nav groups`).toContain(tab.id);
    }
  });

  it('keeps hidden sections registered but out of the visible nav set', () => {
    expect(HIDDEN_SETTINGS_TABS.has('extensions')).toBe(true);
    // The body/keywords remain so a direct request still resolves.
    expect(SETTINGS_TAB_KEYWORDS.extensions.length).toBeGreaterThan(0);
    expect(SETTINGS_TAB_GROUPS.flatMap((group) => group.tabs)).toContain('extensions');
  });

  it('every keyword belongs to a real tab id', () => {
    const known = new Set(TABS.map((t) => t.id));
    for (const [tab, keywords] of Object.entries(SETTINGS_TAB_KEYWORDS)) {
      expect(known.has(tab as SettingsTabId), `unknown tab in index: ${tab}`).toBe(true);
      expect(keywords.length, `no keywords for ${tab}`).toBeGreaterThan(0);
    }
  });
});