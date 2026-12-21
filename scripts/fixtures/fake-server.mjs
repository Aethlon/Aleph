// Fake headless `haru-server` for `scripts/verify-cli.ps1`.
// Speaks /health, POST /v1/tasks, task SSE and task status.
import http from 'node:http';

const token = 'server-token';
const auth = (req) => req.headers.authorization === `Bearer ${token}`;
const json = (res, status, body) => {
  res.writeHead(status, { 'content-type': 'application/json' });
  res.end(JSON.stringify(body));
};

const server = http.createServer((req, res) => {
  if (req.url === '/health') {
    json(res, 200, { ok: true });
    return;
  }
  if (!auth(req)) {
    res.writeHead(401);
    res.end('missing or invalid bearer token');
    return;
  }
  if (req.url === '/v1/tasks' && req.method === 'POST') {
    let body = '';
    req.on('data', (chunk) => (body += chunk));
    req.on('end', () => {
      const parsed = JSON.parse(body || '{}');
      if (!parsed.goal || !parsed.dir) {
        json(res, 400, { error: 'goal and dir are required' });
        return;
      }
      json(res, 200, { id: 't1' });
    });
    return;
  }
  if (req.url === '/v1/tasks/t1/events') {
    res.writeHead(200, {
      'content-type': 'text/event-stream',
      'cache-control': 'no-cache',
      connection: 'keep-alive',
    });
    const emit = (data) => res.write(`data: ${JSON.stringify(data)}\n\n`);
    setTimeout(() => emit({ seq: 1, kind: 'turn', message: 'turn 1: model', at_ms: 1 }), 50);
    setTimeout(() => emit({ seq: 2, kind: 'tool', message: 'read_file ok', at_ms: 2 }), 100);
    setTimeout(
      () => emit({ seq: 3, kind: 'checkpoint', message: 'abc123 edit', at_ms: 3 }),
      150,
    );
    setTimeout(() => {
      emit({ seq: 4, kind: 'turn', message: 'finished', at_ms: 4 });
      res.end();
    }, 200);
    return;
  }
  if (req.url === '/v1/tasks/t1') {
    json(res, 200, {
      id: 't1',
      status: 'done',
      summary: 'remote agent finished',
      error: null,
      turns: 1,
      tool_calls: 1,
    });
    return;
  }
  if (req.url === '/v1/tasks/t1/cancel' && req.method === 'POST') {
    json(res, 200, { cancelled: true });
    return;
  }
  if (req.url === '/v1/telemetry' && req.method === 'POST') {
    json(res, 200, { received: true });
    return;
  }
  json(res, 404, { error: 'not found' });
});

server.listen(4398, '127.0.0.1', () => console.log('REMOTE_READY'));
