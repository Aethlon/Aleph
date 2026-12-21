import { describe, expect, it } from 'vitest';
import { buildCardScene, normalizeDiagramDocument } from '../cardDiagram';

const SCHEMA = {
  kind: 'database',
  title: 'Haru database',
  nodes: [
    {
      id: 'table:users',
      label: 'users',
      items: [
        { label: 'id', meta: 'INTEGER', badges: ['PK'] },
        { label: 'org_id', meta: 'INTEGER', badges: ['FK'] },
      ],
    },
    {
      id: 'table:orgs',
      label: 'orgs',
      items: [{ label: 'id', meta: 'INTEGER', badges: ['PK'] }],
    },
  ],
  edges: [{ from: 'orgs', to: 'users', label: '1:N' }],
};

describe('card diagram layout', () => {
  it('normalizes tables/relations aliases into one document', () => {
    const doc = normalizeDiagramDocument({
      tables: [{ name: 'sessions', columns: ['id', { name: 'title', type: 'TEXT' }] }],
      relations: [{ from_table: 'sessions', to_table: 'messages' }],
    });
    expect(doc?.nodes[0]).toMatchObject({ id: 'sessions', label: 'sessions' });
    expect(doc?.nodes[0].items?.map((item) => item.label)).toEqual(['id', 'title']);
    expect(doc?.edges[0]).toEqual({ from: 'sessions', to: 'messages' });
  });

  it('draws one card per node, a title and a routed arrow per resolved edge', () => {
    const scene = buildCardScene(SCHEMA);
    const types = scene.elements.map((element) => `${element.type}:${element.customData?.role ?? ''}`);
    expect(types.filter((entry) => entry === 'rectangle:card')).toHaveLength(2);
    expect(types.filter((entry) => entry === 'rectangle:card-head')).toHaveLength(2);
    expect(types.filter((entry) => entry === 'arrow:edge')).toHaveLength(1);
    expect(types).toContain('text:edge-label');
    expect(scene.width).toBeGreaterThan(0);
    expect(scene.height).toBeGreaterThan(0);
  });

  it('is deterministic: the same document draws the same ids and geometry', () => {
    const first = buildCardScene(SCHEMA);
    const second = buildCardScene(JSON.stringify(SCHEMA));
    expect(second.elements.map((element) => element.id)).toEqual(first.elements.map((element) => element.id));
    expect(second.elements.map((element) => element.x)).toEqual(first.elements.map((element) => element.x));
  });

  it('wraps cards into rows instead of overflowing a narrow chat', () => {
    const wide = buildCardScene({
      nodes: Array.from({ length: 6 }, (_, index) => ({
        id: `t${index}`,
        label: `table_${index}`,
        items: [{ label: 'id' }],
      })),
    }, { maxWidth: 1080 });
    const narrow = buildCardScene({
      nodes: Array.from({ length: 6 }, (_, index) => ({
        id: `t${index}`,
        label: `table_${index}`,
        items: [{ label: 'id' }],
      })),
    }, { maxWidth: 460 });
    expect(narrow.height).toBeGreaterThan(wide.height);
  });

    it('rejects an empty document instead of drawing an empty frame', () => {
      expect(buildCardScene({ nodes: [] }).elements).toHaveLength(0);
      expect(buildCardScene({}).elements).toHaveLength(0);
      expect(normalizeDiagramDocument('not json')).toBeNull();
    });
  });
