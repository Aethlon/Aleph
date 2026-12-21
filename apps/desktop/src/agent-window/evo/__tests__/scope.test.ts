import { describe, expect, it } from 'vitest';
import { resolveEvoScopeDir, shortEvoScope } from '../scope';

describe('EVO scope resolution', () => {
  const conversations = [
    { threadId: 't1', dir: 'C:/work/alpha' },
    { threadId: 't2', dir: 'C:/work/beta' },
  ];

  it('prefers the open conversation project directory', () => {
    expect(
      resolveEvoScopeDir({
        conversations,
        openConversationId: 't2',
        selectedProjectPath: 'C:/selected',
        currentProjectPath: 'C:/current',
        lastProjectPath: 'C:/last',
      }),
    ).toBe('C:/work/beta');
  });

  it('falls back through selected, current, last project and then dot', () => {
    expect(
      resolveEvoScopeDir({
        conversations,
        openConversationId: null,
        selectedProjectPath: 'C:/selected',
        currentProjectPath: 'C:/current',
        lastProjectPath: 'C:/last',
      }),
    ).toBe('C:/selected');
    expect(
      resolveEvoScopeDir({
        conversations,
        currentProjectPath: 'C:/current',
        lastProjectPath: 'C:/last',
      }),
    ).toBe('C:/current');
    expect(resolveEvoScopeDir({ conversations, lastProjectPath: 'C:/last' })).toBe('C:/last');
    expect(resolveEvoScopeDir({ conversations })).toBe('.');
  });

  it('shortens scope paths for toast labels', () => {
    expect(shortEvoScope('C:/work/HARU/')).toBe('HARU');
    expect(shortEvoScope('/home/me/project')).toBe('project');
    expect(shortEvoScope('.')).toBe('');
    expect(shortEvoScope(null)).toBe('');
  });
});
