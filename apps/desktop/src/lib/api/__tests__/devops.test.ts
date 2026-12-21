import { describe, expect, it } from 'vitest';
import { sshTerminalCommand, type SshHost } from '../devops';

function host(over: Partial<SshHost> = {}): SshHost {
  return { label: 'server', host: 'example.com', port: 22, user: 'deploy', ...over };
}

describe('sshTerminalCommand', () => {
  it('builds a normal ssh command', () => {
    expect(sshTerminalCommand(host())).toBe('ssh -p 22 deploy@example.com');
  });

  it('quotes an identity file and keeps the custom port', () => {
    expect(sshTerminalCommand(host({ port: 2222, identityFile: 'C:\\keys\\id_ed25519' })))
      .toBe('ssh -i "C:\\keys\\id_ed25519" -p 2222 deploy@example.com');
  });
});
