// Minimal page for the element-picker verification. It is not part of the app.
import http from 'node:http';

const page = `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Picker fixture</title>
  <style>
    body { font: 16px system-ui, sans-serif; margin: 40px; background: #101418; color: #e6e8eb; }
    h1 { font-size: 20px; }
    label { display: block; margin: 16px 0; }
    input { margin-left: 8px; padding: 6px 8px; }
    button { padding: 8px 14px; border-radius: 8px; border: 1px solid #3b82f6; background: #1d4ed8; color: white; cursor: pointer; }
    #out { color: #9ca3af; }
  </style>
</head>
<body>
  <h1>Picker fixture</h1>
  <label>Name <input id="name" value="Ada" /></label>
  <button id="save" onclick="document.getElementById('out').textContent='saved'">Save</button>
  <p id="out">idle</p>
</body>
</html>`;

http
  .createServer((req, res) => {
    if (req.url === '/health') {
      res.writeHead(200, { 'content-type': 'text/plain' });
      res.end('ok');
      return;
    }
    res.writeHead(200, { 'content-type': 'text/html' });
    res.end(page);
  })
  .listen(4397, '127.0.0.1', () => console.log('PICKER_PAGE_READY'));
