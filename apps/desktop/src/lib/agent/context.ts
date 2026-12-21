import { invoke } from '../transport';
import { useStore } from '../../store';
import { memoryApi } from '../api/memory';
import { fetchWithTimeout, AGENT_ENDPOINT, AGENT_API_KEY, effectiveProviders, isRetryableError } from './llm';
import type { TaggedFile, MemoryCommand, ProviderConfig } from './types';
import type { AppConfig } from '../../store/types';

// ── @mention resolution ───────────────────────────────────────────────────────
// Parses `@path/to/file` or `@./relative` mentions from the prompt text.
// Returns a map of mention → file content snippet for the AI context.

export async function resolveAtMentions(
  promptText: string,
  sandboxRoot: string
): Promise<TaggedFile[]> {
  // Match @path tokens — supports spaces escaped as `@"path with spaces"`
  // or plain @word/path.ext
  const raw = [...promptText.matchAll(/@(?:"([^"]+)"|(\S+))/g)];
  if (!raw.length) return [];

  const results: TaggedFile[] = [];
  const seen = new Set<string>();

  for (const match of raw) {
    const mention = match[0];
    const rawPath = (match[1] || match[2]).trim();
    if (seen.has(rawPath)) continue;
    seen.add(rawPath);

    try {
      // Resolve relative paths against sandbox root
      const fullPath = rawPath.startsWith('.') || !rawPath.includes('/')
        ? `${sandboxRoot}/${rawPath}`.replace(/\\/g, '/')
        : rawPath;

      const result = await invoke<{
        path: string; content: string; total_lines: number; truncated: boolean; size_bytes: number;
      }>('agent_read_file', {
        sandboxRoot,
        path: fullPath,
        maxLines: 400,
      });

      results.push({
        mention,
        path: result.path,
        content: result.content,
        lines: result.total_lines,
        truncated: result.truncated,
      });
    } catch (e) {
      // Mention points to a dir or doesn't exist — skip silently
      console.warn(`@mention ${mention} could not be read:`, e);
    }
  }

  return results;
}

// ── Memory command detection ──────────────────────────────────────────────────
// The agent can issue haru-memory commands as plain text. These are intercepted
// before the AI call and handled locally.

export function parseMemoryCommand(text: string): MemoryCommand | null {
  const t = text.trim();
  // haru-memory set <key> <value> or haru-memory set <key> <value>
  const setM = t.match(/^(?:haru-memory|haru-memory)\s+set\s+(\S+)\s+(.+)$/i);
  if (setM) return { op: 'set', key: setM[1], value: setM[2].replace(/^["']|["']$/g, '') };

  // haru-memory delete <key>
  const delM = t.match(/^(?:haru-memory|haru-memory)\s+(?:delete|del|remove)\s+(\S+)$/i);
  if (delM) return { op: 'delete', key: delM[1] };

  // haru-memory list
  if (/^(?:haru-memory|haru-memory)\s+list$/i.test(t)) return { op: 'list' };

  // haru-memory search <query>
  const srchM = t.match(/^(?:haru-memory|haru-memory)\s+search\s+(.+)$/i);
  if (srchM) return { op: 'search', query: srchM[1] };

  return null;
}

// ─── Commit message generation ────────────────────────────────────────────────

async function fetchBYOKWithFailoverForCommit(diff: string): Promise<string> {
  const profile = useStore.getState().profile;
  const config = useStore.getState().config;
  const autoProvider = useStore.getState().autoProvider;
  const addNotification = useStore.getState().addNotification;

  const currentApiKey = profile?.aiEditApiKey || '';
  const currentProvider = currentApiKey ? (profile?.aiEditApiProvider || 'openai') : '';

  const allProviders = (await effectiveProviders()).filter(p => p.connected && p.apiKey);
  const currentIdx = allProviders.findIndex(p => p.providerType === currentProvider && p.apiKey === currentApiKey);
  const ordered = currentIdx >= 0
    ? [allProviders[currentIdx], ...allProviders.filter((_, i) => i !== currentIdx)]
    : allProviders;

  if (ordered.length === 0) {
    // Use hosted endpoint
    return generateCommitMessageFromHosted(diff);
  }

  // When auto-provider is off, only use the current provider
  if (!autoProvider && ordered.length > 0) {
    try {
      return await generateCommitMessageWithProvider(ordered[0], diff, config);
    } catch {
      return generateCommitMessageFromHosted(diff);
    }
  }

  let lastError: unknown = null;
  for (const prov of ordered) {
    try {
      const result = await generateCommitMessageWithProvider(prov, diff, config);
      if (prov.providerType !== currentProvider || prov.apiKey !== currentApiKey) {
        addNotification(`Fallback to ${prov.name} for commit message`, 'info');
      }
      return result;
    } catch (err: unknown) {
      lastError = err;
      if (!isRetryableError(err)) throw err;
      continue;
    }
  }
  throw lastError || new Error('No AI providers available. Check your setup in Settings → Providers.');
}

async function generateCommitMessageWithProvider(prov: ProviderConfig, diff: string, config: AppConfig | null): Promise<string> {
  const systemPrompt = `You are an expert developer.
Write a concise, conventional git commit message for the following staged diff.
Respond ONLY with the raw text of the commit message. Do not wrap it in quotes or markdown.`;

  let url = '';
  const headers: Record<string, string> = { 'Content-Type': 'application/json' };
  let body: Record<string, unknown> = {};

  if (
    prov.providerType === 'openai' ||
    prov.providerType === 'opencode' ||
    prov.providerType === 'commandcode' ||
    prov.providerType === 'kimi-code' ||
    prov.providerType === 'fireworks' ||
    prov.providerType === 'glm-coding' ||
    prov.providerType === 'github-copilot'
  ) {
    const fallback = prov.providerType === 'opencode'
      ? 'https://api.opencode.ai/chat/completions'
      : prov.providerType === 'commandcode'
        ? 'https://api.commandcode.ai/provider/v1/chat/completions'
        : prov.providerType === 'kimi-code'
          ? 'https://api.kimi.com/coding/v1/chat/completions'
          : prov.providerType === 'fireworks'
            ? 'https://api.fireworks.ai/inference/v1/chat/completions'
            : prov.providerType === 'glm-coding'
              ? 'https://api.z.ai/api/coding/paas/v4/chat/completions'
              : prov.providerType === 'github-copilot'
                ? 'https://api.githubcopilot.com/chat/completions'
                : 'https://api.openai.com/v1/chat/completions';
    url = prov.baseUrl || config?.custom_base_url || fallback;
    if (!url.endsWith('/chat/completions')) {
      url = `${url.replace(/\/$/, '')}/chat/completions`;
    }
    headers['Authorization'] = `Bearer ${prov.apiKey}`;
    body = { model: prov.activeModel || config?.custom_model || (prov.providerType === 'opencode' ? 'gpt-5.1-codex-mini' : prov.providerType === 'fireworks' ? 'auto' : 'gpt-4o'), messages: [{ role: 'system', content: systemPrompt }, { role: 'user', content: diff }] };
  } else if (prov.providerType === 'anthropic') {
    url = prov.baseUrl || config?.custom_base_url || 'https://api.anthropic.com/v1/messages';
    headers['x-api-key'] = prov.apiKey;
    headers['anthropic-version'] = '2023-06-01';
    body = { model: prov.activeModel || config?.custom_model || 'claude-3-5-sonnet-latest', system: systemPrompt, max_tokens: 1000, messages: [{ role: 'user', content: diff }] };
  } else if (prov.providerType === 'deepseek') {
    url = prov.baseUrl || config?.custom_base_url || 'https://api.deepseek.com/chat/completions';
    headers['Authorization'] = `Bearer ${prov.apiKey}`;
    body = { model: prov.activeModel || config?.custom_model || 'deepseek-chat', messages: [{ role: 'system', content: systemPrompt }, { role: 'user', content: diff }] };
  } else if (prov.providerType === 'gemini') {
    const model = prov.activeModel || config?.custom_model || 'gemini-1.5-flash';
    url = prov.baseUrl || config?.custom_base_url || `https://generativelanguage.googleapis.com/v1beta/models/${model}:generateContent?key=${prov.apiKey}`;
    body = { contents: [{ role: 'user', parts: [{ text: systemPrompt }] }, { role: 'model', parts: [{ text: 'Understood.' }] }, { role: 'user', parts: [{ text: diff }] }] };
  }

  const response = await fetchWithTimeout(url, {
    method: 'POST',
    headers,
    body: JSON.stringify(body),
    // Copilot credentials must not follow a cross-origin redirect.
    redirect: prov.providerType === 'github-copilot' ? 'error' : 'follow',
  });
  if (!response.ok) throw new Error(`Provider ${prov.name} returned ${response.status}`);
  const resData = await response.json();

  let msg = '';
  if (
    prov.providerType === 'openai' ||
    prov.providerType === 'deepseek' ||
    prov.providerType === 'opencode' ||
    prov.providerType === 'commandcode' ||
    prov.providerType === 'kimi-code' ||
    prov.providerType === 'fireworks' ||
    prov.providerType === 'glm-coding' ||
    prov.providerType === 'github-copilot'
  ) msg = resData.choices?.[0]?.message?.content || '';
  else if (prov.providerType === 'anthropic') msg = resData.content?.[0]?.text || '';
  else if (prov.providerType === 'gemini') msg = resData.candidates?.[0]?.content?.parts?.[0]?.text || '';
  return msg.replace(/^```\w*\n|```$/g, '').trim();
}

async function generateCommitMessageFromHosted(diff: string): Promise<string> {
  const reqSystemPrompt = `You are an AI commit message generator. Return a JSON object with {"command": "", "explanation": "your commit message", "requires_confirmation": false}.`;
  const model = (import.meta.env.VITE_TERMINAL_AGENT_MODEL as string | undefined)?.trim() || 'deepseek-chat';
  const speedMode = useStore.getState().speedMode;
  const multiplier = speedMode === 'fast' ? 2 : 1;

  const resp = await fetchWithTimeout(`${AGENT_ENDPOINT}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...(AGENT_API_KEY ? { 'Authorization': `Bearer ${AGENT_API_KEY}` } : {}) },
    body: JSON.stringify({ prompt: `Write a conventional commit message. Return it inside the 'explanation' field of the JSON. Diff:\n${diff.slice(0, 8000)}`, system_prompt: reqSystemPrompt, context: { cwd: '', shell: '' }, model, history: [], credits_to_deduct: 1 * multiplier }),
  });
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok) throw new Error('Hosted endpoint unavailable.');
  return data.explanation || '';
}

function heuristicCommitMessage(_diff: string, stagedFiles?: { path: string }[]): string {
  const files = stagedFiles?.map(f => f.path) || [];
  if (files.length === 0) return 'chore: update project files';

  const firstFile = files[0];
  const dirName = firstFile.includes('/') ? firstFile.split('/')[0] : (firstFile.includes('\\') ? firstFile.split('\\')[0] : '');

  let type = 'chore';
  if (files.some(f => f.includes('test') || f.includes('spec'))) type = 'test';
  else if (files.some(f => f.includes('doc') || f.endsWith('.md'))) type = 'docs';
  else if (files.some(f => f.endsWith('.css') || f.endsWith('.scss'))) type = 'style';
  else if (files.some(f => f.endsWith('.ts') || f.endsWith('.tsx') || f.endsWith('.js') || f.endsWith('.jsx') || f.endsWith('.rs') || f.endsWith('.py'))) type = 'feat';

  const scope = dirName ? `(${dirName})` : '';
  const fileBasenames = files.slice(0, 3).map(f => f.split(/[/\\]/).pop()).join(', ');
  const suffix = files.length > 3 ? ` and ${files.length - 3} other files` : '';

  return `${type}${scope}: update ${fileBasenames}${suffix}`;
}

export async function generateCommitMessage(diff: string, stagedFiles?: { path: string }[]): Promise<string> {
  try {
    const msg = await fetchBYOKWithFailoverForCommit(diff);
    if (msg && msg.trim()) return msg.trim();
  } catch { /* best-effort */ }

  try {
    const hostedMsg = await generateCommitMessageFromHosted(diff);
    if (hostedMsg && hostedMsg.trim()) return hostedMsg.trim();
  } catch { /* best-effort */ }

  return heuristicCommitMessage(diff, stagedFiles);
}

// ── Knowledge Graph Context ──────────────────────────────────────────────────
// Builds a compact graph topology summary from the memory engine so the AI
// has structural awareness of file relationships, symbol dependencies,
// connected knowledge facts, and prior plans/decisions — without needing
// to re-derive context from scratch each turn.

interface GraphContextCache {
  dir: string;
  context: string;
  timestamp: number;
}

let _graphCache: GraphContextCache | null = null;
const GRAPH_CACHE_TTL = 30_000; // 30 seconds

export async function buildGraphContext(dir: string): Promise<string> {
  // Return cached context if still fresh
  if (_graphCache && _graphCache.dir === dir && Date.now() - _graphCache.timestamp < GRAPH_CACHE_TTL) {
    return _graphCache.context;
  }

  try {
    const graph = await memoryApi.getGraph(dir, undefined, 2, 'summary', 'directory');
    if (!graph || graph.nodes.length === 0) {
      const empty = '';
      _graphCache = { dir, context: empty, timestamp: Date.now() };
      return empty;
    }

    const parts: string[] = [];

    // Count by type
    const typeCounts: Record<string, number> = {};
    for (const n of graph.nodes) {
      typeCounts[n.node_type] = (typeCounts[n.node_type] || 0) + 1;
    }

    parts.push(`**Knowledge Graph**: ${graph.nodes.length} nodes, ${graph.edges.length} edges, ${graph.groups.length} groups`);
    if (Object.keys(typeCounts).length > 0) {
      parts.push(`  Types: ${Object.entries(typeCounts).map(([t, c]) => `${c} ${t}${c > 1 ? 's' : ''}`).join(', ')}`);
    }

    // Group membership summary
    if (graph.groups.length > 0) {
      const groupLines = graph.groups.slice(0, 6).map(g => {
        const members = graph.nodes.filter(n => g.member_ids.includes(n.id)).slice(0, 5).map(n => n.label).join(', ');
        const more = g.member_ids.length > 5 ? ` +${g.member_ids.length - 5} more` : '';
        return `  • ${g.group_type}: "${g.label}" → ${members}${more}`;
      });
      if (groupLines.length > 0) parts.push(`Groups:\n${groupLines.join('\n')}`);
    }

    // Top connected files
    const fileNodes = graph.nodes.filter(n => n.node_type === 'file').slice(0, 10);
    if (fileNodes.length > 0) {
      parts.push(`Key files: ${fileNodes.map(f => f.label).join(', ')}`);
    }

    // Key symbols
    const symNodes = graph.nodes.filter(n => n.node_type === 'symbol').slice(0, 8);
    if (symNodes.length > 0) {
      parts.push(`Key symbols: ${symNodes.map(s => s.label).join(', ')}`);
    }

    // Knowledge facts
    const knowNodes = graph.nodes.filter(n => n.node_type === 'knowledge' || n.node_type === 'plan' || n.node_type === 'decision');
    if (knowNodes.length > 0) {
      const topFacts = knowNodes.slice(0, 5).map(n => `${n.node_type}: ${n.label}`);
      parts.push(`Relevant memory: ${topFacts.join(' | ')}`);
    }

    const context = parts.join('\n');
    _graphCache = { dir, context, timestamp: Date.now() };
    return context;
  } catch {
    return '';
  }
}

export function clearGraphCache() {
  _graphCache = null;
}
