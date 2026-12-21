/**
 * Dynamic language server registry.
 * Maps file extensions to LSP language server configurations.
 * This is fully extensible - users can add new entries at runtime.
 */

export interface LspServerConfig {
  name: string;
  language_id: string;
  command: string;
  args: string[];
  file_extensions: string[];
  initialization_options?: Record<string, unknown>;
  enabled: boolean;
}

export interface LspCapabilities {
  completion?: boolean;
  hover?: boolean;
  definition?: boolean;
  references?: boolean;
  documentSymbol?: boolean;
  codeAction?: boolean;
  diagnostics?: boolean;
  formatting?: boolean;
  rename?: boolean;
  signatureHelp?: boolean;
}

/**
 * The language registry - a dynamic map of file extension -> LSP config.
 */
export class LanguageRegistry {
  private configs: Map<string, LspServerConfig> = new Map();
  private extensionToConfig: Map<string, string> = new Map();

  constructor(configs: LspServerConfig[] = []) {
    for (const cfg of configs) {
      this.register(cfg);
    }
  }

  register(config: LspServerConfig): void {
    if (!config.enabled) return;
    this.configs.set(config.language_id, config);
    for (const ext of config.file_extensions) {
      this.extensionToConfig.set(ext, config.language_id);
    }
  }

  unregister(languageId: string): void {
    const config = this.configs.get(languageId);
    if (config) {
      for (const ext of config.file_extensions) {
        this.extensionToConfig.delete(ext);
      }
      this.configs.delete(languageId);
    }
  }

  getConfigForExtension(ext: string): LspServerConfig | undefined {
    const langId = this.extensionToConfig.get(ext.toLowerCase());
    return langId ? this.configs.get(langId) : undefined;
  }

  getConfig(languageId: string): LspServerConfig | undefined {
    return this.configs.get(languageId);
  }

  getAllConfigs(): LspServerConfig[] {
    return Array.from(this.configs.values());
  }

  getSupportedExtensions(): string[] {
    return Array.from(this.extensionToConfig.keys());
  }

  hasServerForExtension(ext: string): boolean {
    return this.extensionToConfig.has(ext.toLowerCase());
  }
}

let _instance: LanguageRegistry | null = null;

export function getLanguageRegistry(): LanguageRegistry {
  if (!_instance) {
    _instance = new LanguageRegistry();
  }
  return _instance;
}

export function setLanguageRegistry(registry: LanguageRegistry): void {
  _instance = registry;
}
