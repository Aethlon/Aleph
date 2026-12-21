import { describe, expect, it } from 'vitest';
import * as packageNav from '../settingsNav';
import * as packageShared from '../shared';
import SettingsShell from '../SettingsShell';
import * as legacyNav from '../../../components/settings/settingsNav';
import * as legacyShared from '../../../components/settings/shared';
import LegacySettingsOverlay from '../../../components/settings/SettingsOverlay';

describe('settings re-export shims', () => {
  it('keeps the old nav path pointing at the package', () => {
    expect(legacyNav.filterSettingsTabs).toBe(packageNav.filterSettingsTabs);
    expect(legacyNav.requestSettingsTab).toBe(packageNav.requestSettingsTab);
    expect(legacyNav.SETTINGS_TAB_GROUPS).toBe(packageNav.SETTINGS_TAB_GROUPS);
  });

  it('keeps the old shared kit pointing at the package', () => {
    expect(legacyShared.Section).toBe(packageShared.Section);
    expect(legacyShared.SettingRow).toBe(packageShared.SettingRow);
    expect(legacyShared.Switch).toBe(packageShared.Switch);
  });

  it('keeps the old overlay path pointing at the shell', () => {
    expect(LegacySettingsOverlay).toBe(SettingsShell);
  });
});
