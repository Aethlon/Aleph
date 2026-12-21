import { describe, expect, it } from 'vitest';
import {
  POSTGRES_DEFAULT_SQL,
  SQLITE_DEFAULT_SQL,
  blankPostgresProfile,
  defaultSqlFor,
  isDefaultSql,
  profileLocation,
  schemaNodeId,
  schemaToDiagramDocument,
  tableReference,
} from '../databaseModel';
import type { DatabaseSchema } from '../../../lib/api/database';

const SCHEMA: DatabaseSchema = {
  profileId: 'p1',
  kind: 'postgres',
  location: 'db.internal:5432/app',
  readOnly: true,
  tables: [
    {
      name: 'users',
      schema: 'public',
      kind: 'table',
      indexes: ['users_pkey', 'users_email_unique'],
      columns: [
        { name: 'id', declType: 'uuid' },
        { name: 'email', declType: 'text' },
      ],
      foreignKeys: [],
    },
    {
      name: 'posts',
      schema: 'public',
      kind: 'table',
      indexes: ['posts_pkey'],
      columns: [
        { name: 'id', declType: 'uuid' },
        { name: 'author_id', declType: 'uuid' },
      ],
      foreignKeys: [{ table: 'users', from: 'author_id', to: 'id' }],
    },
  ],
};

describe('database model', () => {
  it('picks the template for the driver', () => {
    expect(defaultSqlFor('postgres')).toBe(POSTGRES_DEFAULT_SQL);
    expect(defaultSqlFor('sqlite')).toBe(SQLITE_DEFAULT_SQL);
    expect(defaultSqlFor(undefined)).toBe(SQLITE_DEFAULT_SQL);
  });

  it('recognises an untouched template but not user SQL', () => {
    expect(isDefaultSql(SQLITE_DEFAULT_SQL)).toBe(true);
    expect(isDefaultSql(`\n${POSTGRES_DEFAULT_SQL}\n`)).toBe(true);
    expect(isDefaultSql('SELECT * FROM users;')).toBe(false);
  });

  it('qualifies a table only when it lives outside the public schema', () => {
    expect(tableReference({ name: 'users' })).toBe('"users"');
    expect(tableReference({ name: 'users', schema: 'public' })).toBe('"public"."users"');
    expect(tableReference({ name: 'events', schema: 'audit' })).toBe('"audit"."events"');
  });

  it('escapes embedded quotes in identifiers', () => {
    expect(tableReference({ name: 'we"ird' })).toBe('"we""ird"');
  });

  it('describes where a profile points without exposing a password', () => {
    const postgres = { ...blankPostgresProfile(), host: 'db.internal', port: 5433, database: 'app' };
    expect(profileLocation(postgres)).toBe('db.internal:5433/app');
    expect(JSON.stringify(postgres)).not.toContain('password_enc');
    expect(profileLocation({ ...postgres, kind: 'sqlite', path: 'C:/tmp/app.db' })).toBe('C:/tmp/app.db');
  });

  it('starts a new PostgreSQL draft read-only with the default port', () => {
    const profile = blankPostgresProfile();
    expect(profile.kind).toBe('postgres');
    expect(profile.port).toBe(5432);
    expect(profile.sslMode).toBe('prefer');
    expect(profile.sslInsecure).toBe(false);
    expect(profile.readOnly).toBe(true);
  });
});

describe('schema diagram document', () => {
  it('turns tables into nodes, columns into badge items and FKs into edges', () => {
    const document = schemaToDiagramDocument(SCHEMA);
    expect(document.kind).toBe('database');
    expect(document.title).toBe('Database · app');
    expect(document.source).toBe('db.internal:5432/app');
    expect(document.nodes).toHaveLength(2);
    expect(document.edges).toEqual([
      { from: 'table:users', to: 'table:posts', label: '1:N' },
    ]);

    const users = document.nodes.find((node) => node.label === 'users');
    expect(users?.id).toBe('table:users');
    const id = users?.items.find((item) => item.label === 'id');
    expect(id?.badges).toContain('PK');
    const email = users?.items.find((item) => item.label === 'email');
    expect(email?.badges).toContain('UQ');

    const posts = document.nodes.find((node) => node.label === 'posts');
    const author = posts?.items.find((item) => item.label === 'author_id');
    expect(author?.badges).toContain('FK');
    expect(author?.meta).toBe('uuid → users.id');
  });

  it('keeps same-named tables in different schemas distinct', () => {
    const document = schemaToDiagramDocument({
      ...SCHEMA,
      tables: [
        { ...SCHEMA.tables[0], name: 'events', schema: 'public' },
        { ...SCHEMA.tables[0], name: 'events', schema: 'audit' },
      ],
    });
    const ids = document.nodes.map((node) => node.id);
    expect(ids).toEqual(['table:events', 'table:audit.events']);
    expect(new Set(ids).size).toBe(2);
  });

  it('names node ids like the Rust diagram tool', () => {
    expect(schemaNodeId({ name: 'users' })).toBe('table:users');
    expect(schemaNodeId({ name: 'users', schema: 'public' })).toBe('table:users');
    expect(schemaNodeId({ name: 'events', schema: 'audit' })).toBe('table:audit.events');
  });
});
