/**
 * "Ask the agent to configure this server" — the bridge between a missing LSP
 * and the one file that can fix it.
 *
 * The runbook is deliberately narrow: install the binary, write a project-local
 * `.haru/lsp.json`, then reload. It never asks the agent to edit the global
 * `~/.haru/lsp.json`, because a project override is the scope the user asked
 * for and the file travels with the repository.
 */

export interface LspAgentSetup {
  label: string;
  languageId: string;
  /** Binary HARU will spawn, e.g. `rust-analyzer`. */
  server: string;
  command: string;
  args: readonly string[];
  fileExtensions: readonly string[];
  /** Copy-paste install line, when the manifest has one. */
  installLine?: string;
}

export function buildLspAgentSetupPrompt(setup: LspAgentSetup): string {
  const config = {
    servers: [
      {
        name: setup.label,
        language_id: setup.languageId,
        command: setup.command,
        args: [...setup.args],
        file_extensions: [...setup.fileExtensions],
        enabled: true,
      },
    ],
  };
  const install = setup.installLine?.trim()
    ? `   Run: \`${setup.installLine.trim()}\`\n   Then verify with \`${setup.server} --version\`.`
    : `   Use the install command shown in Settings → Language servers, then verify with \`${setup.server} --version\`.`;

  return [
    `Set up the ${setup.label} language server in this project.`,
    '',
    `Aleph cannot start \`${setup.server}\`, so ${setup.label} files currently open without language intelligence.`,
    '',
    '1. Install the server if it is not already available:',
    install,
    '2. Create or update `.haru/lsp.json` at the project root. Keep every existing entry and merge this one into `servers`:',
    '',
    '```json',
    JSON.stringify(config, null, 2),
    '```',
    '',
    'If the binary is not on PATH, put its absolute path in `command` instead.',
    '3. Tell me to press "Reload & restart" in the Language servers panel.',
    '',
    'Do not start a dev server or change any other files.',
  ].join('\n');
}

/** One click from the missing-server row into a real agent run. */
export function requestLspAgentSetup(setup: LspAgentSetup): void {
  window.dispatchEvent(
    new CustomEvent('haru:canonical-agent-send', {
      detail: { prompt: buildLspAgentSetupPrompt(setup), send: true },
    }),
  );
}
