import { describe, expect, it } from 'vitest';
import {
  countMarkers,
  groupTodoMatches,
  relativeTodoPath,
} from '../todoModel';
import type { GrepMatch } from '../../../store/haruStore';

function hit(path: string, line: number, text: string): GrepMatch {
  return { path, line_number: line, line: text };
}

describe('TODO model', () => {
  it('groups hits by file and counts each marker', () => {
    const groups = groupTodoMatches([
      hit('C:/proj/a.ts', 1, '// TODO: one'),
      hit('C:/proj/a.ts', 9, '// FIXME: two'),
      hit('C:/proj/b.ts', 3, '// HACK: three'),
    ]);
    expect(groups).toHaveLength(2);
    expect(groups[0].items).toHaveLength(2);
    expect(groups[0].counts).toMatchObject({ TODO: 1, FIXME: 1, HACK: 0, XXX: 0 });
    expect(groups[1].counts.HACK).toBe(1);
  });

  it('attributes a line to its own marker, not the first marker in the file', () => {
    const groups = groupTodoMatches([
      hit('C:/proj/a.ts', 1, '// TODO first'),
      hit('C:/proj/a.ts', 2, '// HACK second'),
    ]);
    expect(groups[0].items[1].marker).toBe('HACK');
  });

  it('counts markers across files', () => {
    const groups = groupTodoMatches([
      hit('C:/proj/a.ts', 1, '// TODO one'),
      hit('C:/proj/b.ts', 1, '// TODO two'),
      hit('C:/proj/b.ts', 2, '// XXX three'),
    ]);
    expect(countMarkers(groups)).toEqual({ TODO: 2, FIXME: 0, HACK: 0, XXX: 1 });
  });

  it('makes project paths compact without touching foreign paths', () => {
    expect(relativeTodoPath('C:\\proj\\src\\a.ts', 'C:\\proj')).toBe('src/a.ts');
    expect(relativeTodoPath('/other/a.ts', '/proj')).toBe('/other/a.ts');
  });
});
