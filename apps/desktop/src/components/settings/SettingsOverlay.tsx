// Re-export shim: the settings shell now lives in `packages/settings`.
//
// `components/SettingsOverlay.tsx` and every existing importer keep using this
// path; the implementation is `packages/settings/SettingsShell.tsx`.
export { default } from '../../packages/settings/SettingsShell';
