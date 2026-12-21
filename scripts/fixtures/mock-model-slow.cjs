// Slow deterministic OpenAI-compatible mock for the production smoke test
// (scripts/smoke-headless-production.ps1). The first chat completion
// waits MOCK_DELAY_MS before answering with a read_file tool call, which
// gives the smoke test a deterministic window to observe `running` and
// cancel the task at a turn boundary. It never calls a real model.
const http = require('node:http');

const port = Number(process.env.MOCK_PORT || 18093);
const delayMs = Number(process.env.MOCK_DELAY_MS || 6000);

const server = http.createServer(async (req, res) => {
  if (req.method === 'GET' && req.url === '/page') {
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
  try { input = JSON.parse(body); } catch {}
  const messages = Array.isArray(input.messages) ? input.messages : [];
  const hasToolResult = messages.some((m) => m && m.role === 'tool');
  if (!hasToolResult) {
    await new Promise((resolve) => setTimeout(resolve, delayMs));
  }
  const message = hasToolResult
    ? { role: 'assistant', content: 'Slow mock finished.' }
    : {
        role: 'assistant',
        content: null,
        tool_calls: [{
          id: 'call_read_readme',
          type: 'function',
          function: {
            name: 'read_file',
            arguments: JSON.stringify({ path: 'README.md' }),
          },
        }],
      };
  res.writeHead(200, { 'content-type': 'application/json' });
  res.end(JSON.stringify({
    id: 'mock-slow-chat',
    object: 'chat.completion',
    model: input.model || 'mock-slow',
    choices: [{ index: 0, message, finish_reason: hasToolResult ? 'stop' : 'tool_calls' }],
    usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 },
  }));
});

server.listen(port, '127.0.0.1', () => console.log(`slow mock model on ${port}`));
