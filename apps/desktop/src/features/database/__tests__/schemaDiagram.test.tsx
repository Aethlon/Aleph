import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import SchemaDiagram from '../SchemaDiagram';
import type { DatabaseSchema } from '../../../lib/api/database';

const SCHEMA: DatabaseSchema = {
  profileId: 'p1',
  kind: 'sqlite',
  location: 'C:/tmp/app.db',
  readOnly: true,
  tables: [
    {
      name: 'users',
      kind: 'table',
      indexes: ['users_pkey'],
      columns: [
        { name: 'id', declType: 'INTEGER' },
        { name: 'email', declType: 'TEXT' },
      ],
      foreignKeys: [],
    },
  ],
};

describe('SchemaDiagram', () => {
  it('offers the diagram artifact action', async () => {
    const user = userEvent.setup();
    const onSaveDiagram = vi.fn();
    render(<SchemaDiagram schema={SCHEMA} onSaveDiagram={onSaveDiagram} />);
    await user.click(screen.getByRole('button', { name: /Save as diagram/ }));
    expect(onSaveDiagram).toHaveBeenCalledTimes(1);
  });

  it('disables the action while saving and reports the artifact', () => {
    const { rerender } = render(<SchemaDiagram schema={SCHEMA} savingDiagram onSaveDiagram={() => {}} />);
    expect(screen.getByRole('button', { name: /Saving/ })).toBeDisabled();

    rerender(
      <SchemaDiagram
        schema={SCHEMA}
        onSaveDiagram={() => {}}
        diagramStatus={{ tone: 'ok', text: 'Saved “Database · app” to Artifacts', artifactId: 'art-1' }}
      />,
    );
    const status = screen.getByRole('status');
    expect(status).toHaveTextContent('Saved “Database · app” to Artifacts');
    expect(status).toHaveTextContent('art-1');

    rerender(
      <SchemaDiagram
        schema={SCHEMA}
        onSaveDiagram={() => {}}
        diagramStatus={{ tone: 'error', text: 'The artifact backend is unavailable.' }}
      />,
    );
    expect(screen.getByRole('alert')).toHaveTextContent('The artifact backend is unavailable.');
  });
});
