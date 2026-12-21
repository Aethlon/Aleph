/**
 * `@haru/settings` - the settings shell, its tab registry and the shared
 * settings control kit.
 *
 * Import it relatively (`../packages/settings`); there is no `@/` alias and no
 * separate npm package yet. The legacy `components/settings/*` paths are
 * re-export shims over this package.
 */

export { default as SettingsShell } from './SettingsShell';
export { default as SettingsSidebar } from './SettingsSidebar';
export { default as SettingsSearch } from './SettingsSearch';
export { default as SettingsPage } from './SettingsPage';

export * from './settingsNav';
export * from './shared';
export * from './settingsOwnership';
export * from './registry';
