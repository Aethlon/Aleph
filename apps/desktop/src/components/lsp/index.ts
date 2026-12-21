// LSP status surfaces: the status-strip indicator and the missing-server
// explanation. Exported from one place so a caller imports the components and
// the model together and cannot get them out of step.

export {
  default as LspStatusIndicator,
  LspStatusStripItem,
  deriveIndicator,
  type LspStatusIndicatorProps,
} from './LspStatusIndicator';
export { default as LspErrorPanel, type LspErrorPanelProps } from './LspErrorPanel';
export { default as LspServerLogView, type LspServerLogViewProps } from './LspServerLogView';
export { default as LspAutoInstallSetting } from './LspAutoInstallSetting';
