import { describe, expect, it } from 'vitest';
import { buildLspAgentSetupPrompt } from '../agentSetup';

describe('buildLspAgentSetupPrompt', () => {
  it('writes a project-local config and never the global file', () => {
    const prompt = buildLspAgentSetupPrompt({
      label: 'Rust',
      languageId: 'rust',
      server: 'rust-analyzer',
      command: 'rust-analyzer',
      args: [],
      fileExtensions: ['rs'],
      installLine: 'rustup component add rust-analyzer',
    });

    expect(prompt).toContain('Set up the Rust language server');
    expect(prompt).toContain('`.haru/lsp.json`');
    expect(prompt).not.toContain('~/.haru/lsp.json');
    expect(prompt).toContain('"language_id": "rust"');
    expect(prompt).toContain('"file_extensions": [');
    expect(prompt).toContain('rustup component add rust-analyzer');
    expect(prompt).toContain('Reload & restart');
  });

  it('falls back to the Settings instruction when there is no command', () => {
    const prompt = buildLspAgentSetupPrompt({
      label: 'Go',
      languageId: 'go',
      server: 'gopls',
      command: 'gopls',
      args: [],
      fileExtensions: ['go'],
    });

    expect(prompt).toContain('Settings');
    expect(prompt).toContain('gopls --version');
    expect(prompt).toContain('"language_id": "go"');
  });
});
