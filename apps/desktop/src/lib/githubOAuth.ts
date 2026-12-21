/** User-facing messages for GitHub OAuth device-flow failures. */
export function describeGithubOAuthError(cause: unknown): string {
  const raw = cause instanceof Error ? cause.message : String(cause ?? '');
  if (/device_flow_disabled|Device Flow must be explicitly enabled/i.test(raw)) {
    return 'GitHub Device Flow is disabled for the Aleph OAuth app. Enable Device Flow in the GitHub App settings, then retry.';
  }
  if (/not configured/i.test(raw)) {
    return 'GitHub OAuth is not configured on the Aleph backend yet. Add an OAuth Client ID in Settings → Source Control, then retry.';
  }
  if (/broker unreachable|error sending request|connection refused/i.test(raw)) {
    return 'Could not reach the Aleph dashboard to start GitHub sign-in. Check your connection and retry.';
  }
  return raw || 'GitHub sign-in failed. Please retry.';
}
