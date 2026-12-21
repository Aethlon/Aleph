// Built-in tool surfaces that can be enabled per user.
//
// These are not plugin extensions: the Database and Docker panels ship with the
// app, but a user who never touches either should not have to keep their rail
// entries. The preference is a tiny localStorage record with a window event so
// Settings and the rail stay in sync without a second store.
import { useEffect, useState } from 'react';

export type BuiltinToolId = 'database' | 'docker';

type BuiltinTools = Record<BuiltinToolId, boolean>;

const KEY = 'haru:builtin-tools';
const EVENT = 'haru:builtin-tools-change';

const DEFAULTS: BuiltinTools = { database: true, docker: true };

export function readBuiltinTools(): BuiltinTools {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return { ...DEFAULTS };
    const parsed = JSON.parse(raw) as Partial<BuiltinTools>;
    return {
      database: parsed.database !== false,
      docker: parsed.docker !== false,
    };
  } catch {
    return { ...DEFAULTS };
  }
}

export function isBuiltinToolEnabled(id: BuiltinToolId): boolean {
  return readBuiltinTools()[id];
}

export function setBuiltinToolEnabled(id: BuiltinToolId, enabled: boolean): void {
  const next = { ...readBuiltinTools(), [id]: enabled };
  try {
    localStorage.setItem(KEY, JSON.stringify(next));
  } catch {
    /* preference is best-effort */
  }
  window.dispatchEvent(new CustomEvent<BuiltinTools>(EVENT, { detail: next }));
}

export function useBuiltinTool(id: BuiltinToolId): [boolean, (enabled: boolean) => void] {
  const [enabled, setEnabled] = useState(() => readBuiltinTools()[id]);

  useEffect(() => {
    const onChange = () => setEnabled(readBuiltinTools()[id]);
    window.addEventListener(EVENT, onChange);
    window.addEventListener('storage', onChange);
    return () => {
      window.removeEventListener(EVENT, onChange);
      window.removeEventListener('storage', onChange);
    };
  }, [id]);

  return [enabled, (next: boolean) => setBuiltinToolEnabled(id, next)];
}
