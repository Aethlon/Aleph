/**
 * Minimal sandboxed JavaScript runner for notebook code cells.
 *
 * The code executes inside an iframe whose sandbox is exactly
 * `allow-scripts` — never `allow-same-origin` — so it has an opaque origin and
 * no access to the host document, storage or credentials. Results come back
 * through `postMessage`. When scripts cannot run (for example in jsdom) the
 * timeout returns an honest fallback instead of hanging the cell.
 */

export const SANDBOX_RUNNER_FALLBACK = 'Sandbox execution is available in preview.';

let runnerCounter = 0;

function runnerDocument(id: string): string {
  const idLiteral = JSON.stringify(id);
  return [
    '<!doctype html><html><body><script>',
    '(function () {',
    '  window.addEventListener("message", function (event) {',
    '    var data = event.data || {};',
    `    if (data.type !== "haru-notebook-run" || data.id !== ${idLiteral}) return;`,
    '    var lines = [];',
    '    function stringify(value) {',
    '      try { return typeof value === "string" ? value : JSON.stringify(value); }',
    '      catch (e) { return String(value); }',
    '    }',
    '    var console = {',
    '      log: function () { lines.push(Array.prototype.map.call(arguments, stringify).join(" ")); },',
    '      error: function () { lines.push(Array.prototype.map.call(arguments, stringify).join(" ")); }',
    '    };',
    '    function finish(ok, value) {',
    '      var out = lines.slice();',
    '      if (value !== undefined) out.push(stringify(value));',
    '      if (!ok) out.push("Error: " + (value && value.message ? value.message : String(value)));',
    '      parent.postMessage({ type: "haru-notebook-result", id: data.id, output: out.join("\\n") || "(no output)" }, "*");',
    '    }',
    '    try {',
    '      var result = (new Function("console", data.code))(console);',
    '      if (result && typeof result.then === "function") {',
    '        result.then(function (value) { finish(true, value); }, function (err) { finish(false, err); });',
    '      } else { finish(true, result); }',
    '    } catch (err) { finish(false, err); }',
    '  });',
    '})();',
    '</script></body></html>',
  ].join('\n');
}

export function runNotebookCode(code: string, timeoutMs = 1200): Promise<string> {
  if (typeof document === 'undefined') return Promise.resolve(SANDBOX_RUNNER_FALLBACK);
  return new Promise((resolve) => {
    const id = `haru-nb-${Date.now().toString(36)}-${++runnerCounter}`;
    const iframe = document.createElement('iframe');
    iframe.setAttribute('sandbox', 'allow-scripts');
    iframe.setAttribute('aria-hidden', 'true');
    iframe.tabIndex = -1;
    iframe.style.display = 'none';

    let settled = false;
    let timer = 0;

    const cleanup = () => {
      window.clearTimeout(timer);
      window.removeEventListener('message', onMessage);
      iframe.remove();
    };
    const finish = (output: string) => {
      if (settled) return;
      settled = true;
      cleanup();
      resolve(output);
    };
    const onMessage = (event: MessageEvent) => {
      if (event.source !== iframe.contentWindow) return;
      const data = event.data as { type?: unknown; id?: unknown; output?: unknown } | null;
      if (!data || data.type !== 'haru-notebook-result' || data.id !== id) return;
      finish(typeof data.output === 'string' ? data.output : '');
    };

    timer = window.setTimeout(() => finish(SANDBOX_RUNNER_FALLBACK), timeoutMs);
    window.addEventListener('message', onMessage);
    iframe.addEventListener('load', () => {
      try {
        iframe.contentWindow?.postMessage({ type: 'haru-notebook-run', id, code }, '*');
      } catch {
        finish(SANDBOX_RUNNER_FALLBACK);
      }
    });
    iframe.srcdoc = runnerDocument(id);
    document.body.appendChild(iframe);
  });
}
