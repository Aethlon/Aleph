import { invoke } from '../transport';

export interface PermissionRule {
  action: string;
  resource: string;
  effect: string;
}

export function savePermissionRule(action: string, resource: string, effect: string): Promise<void> {
  return invoke('permission_save_rule', { action, resource, effect });
}

export async function listPermissionRules(): Promise<PermissionRule[]> {
  return (await invoke<PermissionRule[] | null>('permission_list_rules')) ?? [];
}

export function removePermissionRule(action: string, resource: string): Promise<void> {
  return invoke('permission_remove_rule', { action, resource });
}

/**
 * Whether `Confirm`-class tools wait for a person.
 *
 * Off by default: HARU runs autonomously. The preference lives in the webview
 * (shared by the IDE and the agent window) and is mirrored into the Rust gate
 * on boot and on every change, because the tool call is blocked in Rust and
 * cannot read localStorage.
 */
const REQUIRE_APPROVAL_KEY = 'haru:require-tool-approval';

export function readRequireToolApproval(): boolean {
  try {
    return localStorage.getItem(REQUIRE_APPROVAL_KEY) === '1';
  } catch {
    return false;
  }
}

export function setRequireToolApproval(required: boolean): Promise<void> {
  try {
    localStorage.setItem(REQUIRE_APPROVAL_KEY, required ? '1' : '0');
  } catch {
    // A locked-down webview still gets the backend policy below.
  }
  return invoke('permission_set_require_approval', { required });
}

export function syncRequireToolApproval(): Promise<void> {
  return invoke('permission_set_require_approval', {
    required: readRequireToolApproval(),
  });
}
