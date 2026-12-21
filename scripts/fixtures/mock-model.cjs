// Deterministic OpenAI-compatible mock used by the headless smoke test.
// It never calls a real model: it asks for one write_file call, then answers.
const http = require('node:http');

const server = http.createServer(async (req, res) => {
  if (req.method === 'GET' && req.url === '/page') {
    res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
    res.end(
      '<html><body><h1>HARU search evidence</h1><script>ignored()</script><p>Fetched &amp; readable.</p></body></html>',
    );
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
  const messages = Array.isArray(input.messages) ? input.messages : [];
  const hasToolResult = messages.some((message) => message && message.role === 'tool');
  if (input.model === 'runtime-mock' && req.headers.authorization !== 'Bearer runtime-key') {
    res.writeHead(401, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ error: { message: 'runtime-mock requires its registered key' } }));
    return;
  }
  const message = hasToolResult
    ? { role: 'assistant', content: 'Created hello.md with one line.' }
    : {
        role: 'assistant',
        content: null,
        tool_calls: [
          {
            id: 'call_write_hello',
            type: 'function',
            function: {
              name: 'write_file',
              arguments: JSON.stringify({ path: 'hello.md', content: 'HARU headless works\n' }),
            },
          },
        ],
      };
  res.writeHead(200, { 'content-type': 'application/json' });
  res.end(
    JSON.stringify({
      id: 'mock-chat',
      object: 'chat.completion',
      model: input.model || 'mock',
      choices: [{ index: 0, message, finish_reason: hasToolResult ? 'stop' : 'tool_calls' }],
      usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 },
    }),
  );
});

server.listen(18081, '0.0.0.0', () => console.log('mock model on 18081'));
