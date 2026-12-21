// Local-only analytics - no Supabase
interface AnalyticsEvent {
  feature: string;
  action: string;
  metadata?: Record<string, unknown>;
  timestamp: number;
}

const eventQueue: AnalyticsEvent[] = [];

export function initAnalytics(_cfg: { appVersion: string; platform: string }): void {
  trackEvent('app', 'session_start');
}

export function stopAnalytics(): void {
  trackEvent('app', 'session_end');
}

export function setUserId(_userId: string): void {}

export function trackEvent(feature: string, action: string, metadata?: Record<string, unknown>): void {
  eventQueue.push({ feature, action, metadata, timestamp: Date.now() });
}

export function trackFeatureOpen(feature: string): void {
  trackEvent(feature, 'open');
}

export function trackCommand(feature: string, command: string): void {
  trackEvent(feature, 'command', { command });
}

export function trackError(feature: string, error: string): void {
  trackEvent(feature, 'error', { error: error.slice(0, 200) });
}

export function trackTabOpen(): void {
  trackEvent('app', 'tab_open');
}
