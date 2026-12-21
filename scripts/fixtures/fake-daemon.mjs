// Fake desktop daemon for `scripts/verify-cli.ps1`.
// Speaks the same endpoints the CLI uses: health, start run, session SSE, run
// status, abort. No model, no filesystem, no harness.
import http from 'node:http';

const token = 'haru_remote_test';
const auth = (req) => req.headers.authorization === `Bearer ${token}`;
const json = (res, status, body) => {
  res.writeHead(status, { 'content-type': 'application/json' });
  res.end(JSON.stringify(body));
};

const server = http.createServer((req, res) => {
  if (!auth(req)) {
    res.writeHead(401);
    res.end('missing or invalid bearer token');
    return;
  }
  if (req.url === '/api/v1/status') {
    json(res, 200, { ok: true, runs: 1 });
    return;
  }
  if (req.url === '/api/v1/runs' && req.method === 'POST') {
    let body = '';
    req.on('data', (chunk) => (body += chunk));
    req.on('end', () => {
      const parsed = JSON.parse(body || '{}');
      if (!parsed.prompt) {
        json(res, 400, { error: 'prompt required' });
        return;
      }
      json(res, 200, { session_id: 's1' });
    });
    return;
  }
  if (req.url === '/api/v1/sessions/s1/events') {
    res.writeHead(200, {
      'content-type': 'text/event-stream',
      'cache-control': 'no-cache',
      connection: 'keep-alive',
    });
    const emit = (name, data) =>
      res.write(`event: ${name}\ndata: ${JSON.stringify(data)}\n\n`);
    setTimeout(() => emit('session.text.delta', { text: 'Hello from ' }), 50);
    setTimeout(() => emit('session.text.delta', { text: 'the fake daemon.' }), 100);
    setTimeout(
      () => emit('session.tool.started', { name: 'read_file', input: { path: 'src/main.rs' } }),
      150,
    );
    setTimeout(() => emit('session.tool.success', { name: 'read_file', output: 'ok' }), 200);
    setTimeout(() => emit('session.verification.passed', { cycles: 1 }), 230);
    setTimeout(() => emit('session.step.ended', { tokens: 1234, tool_calls: 1 }), 250);
    setTimeout(() => {
      emit('session.finish', { summary: 'fake run complete' });
      res.end();
    }, 300);
    return;
  }
  if (req.url === '/api/v1/runs/s1') {
    json(res, 200, { status: 'completed', error: null });
    return;
  }
  if (req.url === '/api/v1/runs/s1/abort' && req.method === 'POST') {
    json(res, 200, { aborted: true });
    return;
  }
  json(res, 404, { error: 'not found' });
});

server.listen(4399, '127.0.0.1', () => console.log('FAKE_READY'));
