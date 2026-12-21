import { describe, expect, it } from 'vitest';
import {
  formatSftpSize,
  isRemoteRoot,
  isSafeEntryName,
  joinRemotePath,
  normalizeRemotePath,
  parentRemotePath,
  remoteBreadcrumbs,
} from '../sftpPath';

describe('normalizeRemotePath', () => {
  it('keeps the home and root sentinels stable', () => {
    expect(normalizeRemotePath('')).toBe('.');
    expect(normalizeRemotePath('   ')).toBe('.');
    expect(normalizeRemotePath('.')).toBe('.');
    expect(normalizeRemotePath('./')).toBe('.');
    expect(normalizeRemotePath('/')).toBe('/');
  });

  it('collapses duplicate and trailing separators without losing the root', () => {
    expect(normalizeRemotePath('/home//deploy/')).toBe('/home/deploy');
    expect(normalizeRemotePath('./releases//')).toBe('./releases');
    expect(normalizeRemotePath('//')).toBe('/');
  });
});

describe('navigation helpers', () => {
  it('walks up an absolute path to root and stops there', () => {
    expect(parentRemotePath('/home/deploy/app')).toBe('/home/deploy');
    expect(parentRemotePath('/home')).toBe('/');
    expect(parentRemotePath('/')).toBeNull();
  });

  it('walks out of the home-relative tree back to "."', () => {
    expect(parentRemotePath('./logs')).toBe('.');
    expect(parentRemotePath('.')).toBeNull();
    expect(isRemoteRoot('.')).toBe(true);
    expect(isRemoteRoot('/')).toBe(true);
  });

  it('joins file names without doubling separators', () => {
    expect(joinRemotePath('/', 'etc')).toBe('/etc');
    expect(joinRemotePath('.', 'app.log')).toBe('./app.log');
    expect(joinRemotePath('/var/log/', 'app.log')).toBe('/var/log/app.log');
  });
});

describe('remoteBreadcrumbs', () => {
  it('anchors home and root paths', () => {
    expect(remoteBreadcrumbs('.')).toEqual([{ label: 'Home', path: '.' }]);
    expect(remoteBreadcrumbs('/')).toEqual([{ label: 'Root', path: '/' }]);
  });

  it('builds clickable absolute and relative trails', () => {
    expect(remoteBreadcrumbs('/home/deploy/app')).toEqual([
      { label: 'Root', path: '/' },
      { label: 'home', path: '/home' },
      { label: 'deploy', path: '/home/deploy' },
      { label: 'app', path: '/home/deploy/app' },
    ]);
    expect(remoteBreadcrumbs('./releases/2026')).toEqual([
      { label: 'Home', path: '.' },
      { label: 'releases', path: './releases' },
      { label: '2026', path: './releases/2026' },
    ]);
  });
});

describe('new-folder validation', () => {
  it('accepts one ordinary folder name', () => {
    expect(isSafeEntryName('releases')).toBe(true);
    expect(isSafeEntryName('build artifacts')).toBe(true);
  });

  it('rejects separators, traversal and empty names', () => {
    expect(isSafeEntryName('')).toBe(false);
    expect(isSafeEntryName('   ')).toBe(false);
    expect(isSafeEntryName('.')).toBe(false);
    expect(isSafeEntryName('..')).toBe(false);
    expect(isSafeEntryName('logs/2026')).toBe(false);
    expect(isSafeEntryName('logs\\2026')).toBe(false);
    expect(isSafeEntryName('bad\u0000name')).toBe(false);
  });
});

describe('formatSftpSize', () => {
  it('formats bytes, kilobytes and megabytes with a stable suffix', () => {
    expect(formatSftpSize(0)).toBe('0 B');
    expect(formatSftpSize(999)).toBe('999 B');
    expect(formatSftpSize(1024)).toBe('1.0 KB');
    expect(formatSftpSize(10 * 1024)).toBe('10 KB');
    expect(formatSftpSize(2.5 * 1024 * 1024)).toBe('2.5 MB');
    expect(formatSftpSize(Number.NaN)).toBe('—');
  });
});
