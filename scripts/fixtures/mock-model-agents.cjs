// Deterministic OpenAI-compatible mock for the multi-agent headless smoke test
// (scripts/smoke-headless-agents.ps1). It never calls a real model. The
// first completion per task is a harmless `read_file README.md` tool call
// and the second (after the tool result) is the plain-text marker answer:
// the runtime only observes cancellation before a turn / before a tool
// call, so a text-only first reply would complete instead of cancelling
// (same pattern as mock-model-slow.cjs). read_file performs no writes, so
// parallel alpha/beta tasks cannot race on the project tree.
//
// Behaviour is keyed off the wire model name so two "agents" with different
// models are distinguishable and have deterministic timing:
//   model containing "beta" or "slow" -> delayed by MOCK_BETA_DELAY_MS
//                                          (default 9000 ms, or MOCK_SLOW_DELAY_MS)
//   model containing "alpha"          -> delayed by MOCK_ALPHA_DELAY_MS (default 2500 ms)
//   anything else                      -> delayed by MOCK_DELAY_MS (default 150 ms)
//
// The reply echoes the model and a snippet of the goal, so the smoke test
// can assert that each agent's answer carries its own marker and not the
// other agent's. The goal snippet is taken from after "## Goal" when the
// harness wraps the prompt that way, else from the last user message.
const http = require('node:http');

const port = Number(process.env.MOCK_PORT || 18095);
const betaDelayMs = Number(
  process.env.MOCK_BETA_DELAY_MS || process.env.MOCK_SLOW_DELAY_MS || 9000,
);
const alphaDelayMs = Number(process.env.MOCK_ALPHA_DELAY_MS || 2500);
const defaultDelayMs = Number(process.env.MOCK_DELAY_MS || 150);

function delayForModel(model) {
  const name = String(model || '').toLowerCase();
  if (name.includes('beta') || name.includes('slow')) return betaDelayMs;
  if (name.includes('alpha')) return alphaDelayMs;
  return defaultDelayMs;
}

function goalSnippet(messages) {
  let text = '';
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const message = messages[i];
    if (message && message.role === 'user' && typeof message.content === 'string') {
      text = message.content;
      break;
    }
    if (message && typeof message.content === 'string' && !text) text = message.content;
  }
  const goalAt = text.indexOf('## Goal');
  if (goalAt >= 0) text = text.slice(goalAt + '## Goal'.length);
  const verifiedAt = text.indexOf('The harness will run');
  if (verifiedAt >= 0) text = text.slice(0, verifiedAt);
  const clean = text.replace(/\s+/g, ' ').trim();
  return clean.slice(0, 240);
}

const server = http.createServer(async (req, res) => {
  if (req.method === 'GET' && (req.url === '/page' || req.url === '/health')) {
    res.writeHead(200, { 'content-type': 'text/plain' });
    res.end('ok');
    return;
  }
  if (req.method !== 'POST' || !req.url.includes('/chat/completions')) {
    res.writeHead(404);
    res.end('not found');
    return;
  }
  let body = '';
  for await (const chunk of req) body += chunk;
  let input = {};
  try {
    input = JSON.parse(body);
  } catch {}
  const model = input.model || 'mock-agents';
  const messages = Array.isArray(input.messages) ? input.messages : [];
  const hasToolResult = messages.some((m) => m && m.role === 'tool');
  // Delay only the first (tool-call) completion: that is the window the
  // smoke test uses to observe alpha finishing while beta is in flight,
  // then cancel beta at the pre-tool-call boundary when it returns.
  const delayMs = hasToolResult ? 0 : delayForModel(model);
  if (delayMs > 0) {
    await new Promise((resolve) => setTimeout(resolve, delayMs));
  }
  const message = hasToolResult
    ? {
        role: 'assistant',
        content: `mock-agent ok model=${model} marker=${goalSnippet(messages)}`,
      }
    : {
        role: 'assistant',
        content: null,
        tool_calls: [
          {
            id: 'call_read_readme',
            type: 'function',
            function: {
              name: 'read_file',
              arguments: JSON.stringify({ path: 'README.md' }),
            },
          },
        ],
      };
  res.writeHead(200, { 'content-type': 'application/json' });
  res.end(
    JSON.stringify({
      id: 'mock-agents-chat',
      object: 'chat.completion',
      model,
      choices: [
        {
          index: 0,
          message,
          finish_reason: hasToolResult ? 'stop' : 'tool_calls',
        },
      ],
      usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 },
    }),
  );
});

server.listen(port, '127.0.0.1', () => console.log(`agents mock model on ${port}`));
