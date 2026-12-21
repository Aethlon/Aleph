import { createRoot } from 'react-dom/client';
import ProvidersTab from '../src/components/settings/tabs/ProvidersTab';
import { setTransport } from '../src/lib/transport';
import '../src/styles/base.css';
import '../src/packages/ui/tokens/index.css';
import '../src/components/settings/settings.css';
import '../src/components/settings/tabs/providers.css';

const rows = [
  {
    provider: 'openai',
    name: 'OpenAI',
    has_key: true,
    base_url: 'https://api.openai.com/v1',
    model: 'gpt-5.6-sol',
    availability: 'available',
  },
  {
    provider: 'commandcode',
    name: 'Command Code',
    has_key: true,
    base_url: 'https://api.commandcode.ai/provider/v1',
    model: 'deepseek/deepseek-v4.1-flash',
    availability: 'models_unavailable',
    availability_reason: 'plan_upgrade_required',
    availability_checked_at: Date.now(),
  },
  {
    provider: 'kimi-code',
    name: 'Kimi Code',
    has_key: true,
    base_url: 'https://api.kimi.com/coding',
    model: 'kimi-k2.7-code',
    availability: 'invalid_credential',
    availability_reason: 'credential_rejected',
    availability_checked_at: Date.now(),
  },
  {
    provider: 'custom',
    name: 'Local gateway',
    has_key: true,
    base_url: 'http://127.0.0.1:1234/v1',
    model: 'qwen2.5-coder-32b-instruct',
    availability: 'network_unavailable',
    availability_reason: 'network_error',
    availability_checked_at: Date.now(),
  },
];

declare global {
  interface Window {
    __haruProviderFixture?: {
      setRows: (next: typeof rows) => void;
    };
  }
}

window.__haruProviderFixture = {
  setRows(next) {
    rows.length = 0;
    rows.push(...next);
  },
};

const fixtureTransport = {
  id: 'mock',
  capabilities: {
    windowControl: false,
    windowCreation: false,
    dialog: false,
    pluginPassthrough: true,
  },
  isAvailable: () => true,
  async invoke(command: string, args: Record<string, unknown> = {}) {
    if (command === 'provider_list') return rows;
    if (command === 'provider_get') {
      return rows.find((row) => row.provider === args.provider) ?? null;
    }
    if (command === 'provider_test') {
      return {
        ok: false,
        latency_ms: 12,
        error: 'Provider API access is not included in this plan. Add credits or upgrade to GOAT.',
        model_count: 52,
        availability: 'models_unavailable',
        availability_reason: 'plan_upgrade_required',
      };
    }
    if (command === 'provider_auth_status') {
      const provider = String(args.provider ?? '');
      const helpUrl =
        provider === 'commandcode'
          ? 'https://commandcode.ai/settings/keys'
          : provider === 'kimi-code'
            ? 'https://www.kimi.com/code'
            : null;
      const cancelled =
        provider === 'opencode' && new URLSearchParams(location.search).get('auth') === 'cancelled';
      return {
        instance_id: provider,
        phase: cancelled ? 'cancelled' : 'idle',
        flow_id: cancelled ? 'fixture-cancelled' : null,
        authorization_url: null,
        message: cancelled ? 'stale provider detail that should not be shown' : null,
        methods: [
          {
            id: 'api-key',
            name: 'API key',
            description: 'Paste a key to connect this provider.',
            kind: 'api_key',
            fields: [{ name: 'api_key', label: 'API key', secret: true }],
            can_remove: true,
            account_email: null,
            help_url: helpUrl,
          },
        ],
        interaction: null,
        account: null,
      };
    }
    if (command === 'provider_auth_logout' || command === 'provider_clear') return null;
    return null;
  },
  async listen() {
    return () => {};
  },
  async emitTo() {},
};

setTransport(fixtureTransport as never);

const params = new URLSearchParams(location.search);
const theme = params.get('theme') === 'light' ? 'theme-light' : 'theme-dark';
document.documentElement.className = theme;
document.documentElement.style.colorScheme = theme === 'theme-light' ? 'light' : 'dark';

createRoot(document.getElementById('root')!).render(
  <div className="haru-settings-screen">
    <main className="haru-settings-detail">
      <header className="haru-settings-pagebar">
        <div className="haru-settings-pagebar-inner">
          <div className="haru-settings-heading">
            <span className="haru-settings-heading-root">Settings</span>
            <span className="haru-settings-heading-sep" aria-hidden="true">/</span>
            <h1 className="haru-settings-page-title">Providers</h1>
          </div>
        </div>
      </header>
      <div className="haru-settings-detail-inner">
        <ProvidersTab setProfile={() => {}} />
      </div>
    </main>
  </div>,
);
