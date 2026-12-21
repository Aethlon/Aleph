#!/usr/bin/env node
// HARU Code Mode runner.
//
// This file is embedded into the Rust binary (`include_str!`) and written to a
// per-run temp directory. It is not a module the application imports.
//
// The job is intentionally small: evaluate one JavaScript/TypeScript file with
// top-level await, expose a `haru` object whose methods forward JSON-lines RPC
// calls to the Rust host, and forward script output back as protocol messages.
// Tool execution, validation and permissions stay in Rust.
//
// Child -> host lines: "<token> {json}\n"
// Host -> child lines: "{json}\n" on stdin
//
// The run token is removed from process.env before the user script is loaded;
// user output is always wrapped in an `out` message so a stray write cannot
// corrupt the line framing.

import { pathToFileURL } from 'node:url';
import { createInterface } from 'node:readline';

const PROTOCOL_VERSION = 1;
const MAX_OUT_CHUNK = 64 * 1024;

const token = process.env.HARU_CODE_MODE_TOKEN || '';
delete process.env.HARU_CODE_MODE_TOKEN;

const scriptPath = process.env.HARU_CODE_MODE_SCRIPT || '';
delete process.env.HARU_CODE_MODE_SCRIPT;

const language = process.env.HARU_CODE_MODE_LANGUAGE || 'js';
delete process.env.HARU_CODE_MODE_LANGUAGE;

const realWrite = process.stdout.write.bind(process.stdout);

function send(message) {
  try {
    realWrite(token + ' ' + JSON.stringify(message) + '\n');
  } catch {
    // The host is gone; there is nobody left to report to.
    process.exit(1);
  }
}

function emit(stream, chunk) {
  let text;
  if (typeof chunk === 'string') {
    text = chunk;
  } else if (chunk instanceof Uint8Array) {
    text = Buffer.from(chunk).toString('utf8');
  } else {
    text = String(chunk);
  }
  for (let offset = 0; offset < text.length; offset += MAX_OUT_CHUNK) {
    send({ type: 'out', stream, text: text.slice(offset, offset + MAX_OUT_CHUNK) });
  }
}

// Console and every explicit process.stdout/write call go through here, so the
// host receives an ordered stream of output messages instead of raw bytes
// interleaved with RPC lines.
process.stdout.write = function (chunk, encoding, callback) {
  emit('stdout', chunk);
  if (typeof encoding === 'function') encoding();
  else if (typeof callback === 'function') callback();
  return true;
};

process.stderr.write = function (chunk, encoding, callback) {
  emit('stderr', chunk);
  if (typeof encoding === 'function') encoding();
  else if (typeof callback === 'function') callback();
  return true;
};

let nextId = 1;
const pending = new Map();
const MAX_CALL_ARGS_BYTES = 4 * 1024 * 1024;
// The host's JSON decoder refuses deeper documents; reject them here as a
// normal call error so the script can handle it instead of the whole run
// aborting with a protocol error.
const MAX_CALL_ARGS_DEPTH = 64;

function encodedDepthExceeds(text, limit) {
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let index = 0; index < text.length; index++) {
    const ch = text[index];
    if (inString) {
      if (escaped) escaped = false;
      else if (ch === '\\') escaped = true;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') inString = true;
    else if (ch === '{' || ch === '[') {
      depth += 1;
      if (depth > limit) return true;
    } else if (ch === '}' || ch === ']') depth -= 1;
  }
  return false;
}

function invoke(tool, args) {
  if (typeof tool !== 'string' || tool.length === 0) {
    return Promise.reject(new Error('haru: tool name must be a non-empty string'));
  }
  const callArgs = args && typeof args === 'object' && !Array.isArray(args) ? args : {};
  let encoded;
  try {
    encoded = JSON.stringify(callArgs);
  } catch {
    return Promise.reject(new Error('haru: tool arguments must be JSON-serializable'));
  }
  const size = Buffer.byteLength(encoded);
  if (size > MAX_CALL_ARGS_BYTES) {
    return Promise.reject(
      new Error(`haru: tool arguments are ${size} bytes; the limit is ${MAX_CALL_ARGS_BYTES}`)
    );
  }
  if (encodedDepthExceeds(encoded, MAX_CALL_ARGS_DEPTH)) {
    return Promise.reject(
      new Error(`haru: tool arguments are nested deeper than ${MAX_CALL_ARGS_DEPTH} levels`)
    );
  }
  const id = nextId++;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject, tool });
    send({ type: 'call', id, tool, args: callArgs });
  });
}

function optionObject(options) {
  return options && typeof options === 'object' && !Array.isArray(options) ? options : {};
}

/**
 * `list_dir` is a JSON tool: the host returns either the complete pretty JSON
 * array or, when the listing is too large, a JSON envelope
 * `{path, entries, total, returned, truncated, note}` truncated at entry
 * boundaries. `haru.list()` has always been documented as returning an array,
 * so parse it here instead of leaking the wire string to the script.
 *
 * Metadata is attached as non-enumerable properties so `items.map`,
 * `items.join`, `for...of` and `JSON.stringify(items)` keep working exactly as
 * an array should. A legacy/raw string that is not valid JSON is returned
 * untouched rather than thrown, so a host hiccup cannot turn a listing into a
 * script crash.
 */
function decorateListing(entries, meta = {}) {
  const define = (key, value) => {
    try {
      Object.defineProperty(entries, key, {
        value,
        enumerable: false,
        configurable: true,
      });
    } catch {
      // A frozen array is unusual; losing metadata is better than failing.
    }
  };
  define('total', Number.isFinite(meta.total) ? meta.total : entries.length);
  define('returned', entries.length);
  define('truncated', meta.truncated === true);
  if (meta.path !== undefined) define('path', meta.path);
  return entries;
}

function normalizeListResult(result, depth = 0) {
  if (Array.isArray(result)) {
    return decorateListing(result, { total: result.length, truncated: false });
  }
  if (result && typeof result === 'object' && Array.isArray(result.entries)) {
    return decorateListing(result.entries, {
      total: result.total,
      truncated: result.truncated,
      path: result.path,
    });
  }
  if (typeof result === 'string' && depth < 2) {
    const trimmed = result.trim();
    if (trimmed.startsWith('[') || trimmed.startsWith('{')) {
      try {
        return normalizeListResult(JSON.parse(trimmed), depth + 1);
      } catch {
        // A genuinely clipped or non-JSON payload: leave it readable as text.
      }
    }
  }
  return result;
}

function read(path, options = {}) {
  if (typeof path !== 'string' || path.length === 0) {
    return Promise.reject(new TypeError('haru.read(path, options?) requires a file path'));
  }
  return invoke('haru.read', { ...optionObject(options), path }).then((result) => {
    // `view_file` returns a FileReadResult. Scripts expect text from
    // `haru.read`, so unwrap the content here instead of making every script
    // remember `r.content || r`.
    if (
      result &&
      typeof result === 'object' &&
      !Array.isArray(result) &&
      typeof result.content === 'string'
    ) {
      return result.content;
    }
    return result;
  });
}

function search(query, options = {}) {
  if (typeof query !== 'string') {
    return Promise.reject(new TypeError('haru.search(query, options?) requires a query string'));
  }
  return invoke('haru.search', { ...optionObject(options), query });
}

function list(path = '.') {
  const args =
    path && typeof path === 'object' && !Array.isArray(path)
      ? { ...optionObject(path) }
      : { path: typeof path === 'string' && path ? path : '.' };
  return invoke('haru.list', args).then(normalizeListResult);
}

function write(path, content) {
  if (typeof path !== 'string' || path.length === 0) {
    return Promise.reject(new TypeError('haru.write(path, content) requires a file path'));
  }
  if (typeof content !== 'string') {
    return Promise.reject(new TypeError('haru.write(path, content) requires string content'));
  }
  return invoke('haru.write', { path, content });
}

function edit(path, oldText, newText, options = {}) {
  if (typeof path !== 'string' || path.length === 0) {
    return Promise.reject(new TypeError('haru.edit(path, oldText, newText) requires a file path'));
  }
  if (typeof oldText !== 'string' || typeof newText !== 'string') {
    return Promise.reject(new TypeError('haru.edit(path, oldText, newText) requires string text'));
  }
  return invoke('haru.edit', {
    ...optionObject(options),
    path,
    old_text: oldText,
    new_text: newText,
  });
}

/**
 * `run_command` answers with text: stdout/stderr followed by a trailing
 * "Command exited with code N." line. Every model that read it as an object
 * (`r.output`, `r.exit_code`) burned turns on `undefined`, so the runner
 * returns one explicit shape instead: { ok, exit_code, output }.
 */
function normalizeRunResult(result) {
  if (result && typeof result === 'object' && !Array.isArray(result)) return result;
  const text = typeof result === 'string' ? result : String(result ?? '');
  const trimmed = text.trim();
  if (trimmed.startsWith('{') && trimmed.endsWith('}')) {
    try {
      const parsed = JSON.parse(trimmed);
      if (parsed && parsed.background === true) {
        return { ...parsed, ok: true, exit_code: null, output: text };
      }
    } catch {
      // Not the background-job envelope; treat it as ordinary output.
    }
  }
  const match = text.match(/\n?Command exited with code (-?\d+|unknown)\.?\s*$/);
  const code =
    match && match[1] !== 'unknown' ? Number.parseInt(match[1], 10) : null;
  const output = (match ? text.slice(0, match.index) : text).trimEnd();
  return {
    ok: code === 0,
    exit_code: code,
    // Common aliases: models reach for `.code` / `.stdout` / `.text` even
    // when the shape is documented; answering all three avoids a retry loop.
    code,
    stdout: output,
    text: output,
    output,
    ...(match ? {} : { pending: /Job: .*\nPID: /i.test(text) }),
  };
}

async function run(command, options = {}) {
  if (typeof command !== 'string' || command.length === 0) {
    return Promise.reject(new TypeError('haru.run(command, options?) requires a command string'));
  }
  return normalizeRunResult(await invoke('haru.run', { ...optionObject(options), command }));
}

function diagnostics(path) {
  return invoke('haru.diagnostics', typeof path === 'string' && path ? { path } : {});
}

function lsp(op, args = {}) {
  if (typeof op !== 'string' || op.length === 0) {
    return Promise.reject(new TypeError("haru.lsp(op, args?) expects 'definition'|'references'|'hover'|'symbols'"));
  }
  return invoke('haru.lsp', { ...optionObject(args), op });
}

function env(opOrArgs = 'list', maybeKey) {
  const args =
    typeof opOrArgs === 'string'
      ? { op: opOrArgs, ...(maybeKey ? { key: maybeKey } : {}) }
      : optionObject(opOrArgs);
  return invoke('env', args);
}

env.list = function () {
  return invoke('env', { op: 'list' });
};

env.has = function (key) {
  if (typeof key !== 'string' || !key.trim()) {
    return Promise.reject(new TypeError('haru.env.has(key) requires a key name'));
  }
  return invoke('env', { op: 'has', key });
};

function git(op = 'status', options = {}) {
  if (op && typeof op === 'object' && !Array.isArray(op)) {
    options = op;
    op = typeof options.op === 'string' && options.op ? options.op : 'status';
  }
  if (typeof op !== 'string' || op.length === 0) {
    return Promise.reject(new TypeError("haru.git(op?) expects 'status' or 'diff'"));
  }
  return invoke('haru.git', { ...optionObject(options), op });
}

git.status = function (options = {}) {
  return invoke('haru.git', { ...optionObject(options), op: 'status' });
};

git.diff = function (options = {}) {
  return invoke('haru.git', { ...optionObject(options), op: 'diff' });
};

/**
 * Batch swarm scheduler. `haru.swarm({op, ...})` is the general form; the
 * methods are thin sugar that fill in `op` (and `key`) so a script does not
 * have to remember the exact argument names. The Rust host validates every
 * argument, persists keyed batches, and routes each item through supervised
 * `delegate_task` with the same permission gate and session as a direct call.
 */
function swarm(args = {}) {
  return invoke('haru.swarm', optionObject(args));
}

function swarmKeyed(op, key, extra) {
  if (key && typeof key === 'object' && !Array.isArray(key)) {
    return { ...optionObject(key), op };
  }
  const args = { ...optionObject(extra), op };
  if (key !== undefined && key !== null) args.key = key;
  return args;
}

swarm.submit = function (args = {}) {
  return invoke('haru.swarm', { ...optionObject(args), op: 'submit' });
};

swarm.status = function (key, extra = {}) {
  return invoke('haru.swarm', swarmKeyed('status', key, extra));
};

swarm.results = function (key, extra = {}) {
  return invoke('haru.swarm', swarmKeyed('results', key, extra));
};

swarm.retry = function (key, extra = {}) {
  return invoke('haru.swarm', swarmKeyed('retry', key, extra));
};

swarm.cancel = function (key, extra = {}) {
  return invoke('haru.swarm', swarmKeyed('cancel', key, extra));
};

/**
 * Wait inside the call until the batch is terminal or `timeout_ms` expires.
 * The host keeps reconciling and dispatching while it waits, so no script-side
 * polling or timers are needed; on timeout the response is the resumable state.
 */
swarm.drain = function (key, extra = {}) {
  return invoke('haru.swarm', swarmKeyed('drain', key, extra));
};

swarm.list = function (extra = {}) {
  return invoke('haru.swarm', { ...optionObject(extra), op: 'list' });
};

function normalizeResultFor(name, call) {
  if (name === 'run_command') return call.then(normalizeRunResult);
  // Direct `haru.tool('list_dir')`, `haru.list_dir(...)` and `haru.list(...)`
  // all return the same array contract; the host still sends JSON text so a
  // caller that JSON.parses it is not left with an invalid fragment.
  if (name === 'list_dir') return call.then(normalizeListResult);
  return call;
}

function tool(name, args = {}) {
  return normalizeResultFor(name, invoke(name, args));
}

const haruBase = {
  read,
  search,
  list,
  write,
  edit,
  run,
  git,
  diagnostics,
  lsp,
  env,
  swarm,
  tool,
};

// Every catalog tool is also reachable by its canonical name:
// `haru.save_memory_item({ key, value })`, `haru.memory_search({ query })`.
// The host validates the name and arguments against the catalog, so a typo
// comes back as a tool error instead of the TypeError a fixed object gave.
const HARU_NON_TOOL_PROPS = new Set([
  'then',
  'catch',
  'finally',
  'toJSON',
  'toString',
  'valueOf',
  'constructor',
  'inspect',
  'length',
  'name',
  'prototype',
  'hasOwnProperty',
  'isPrototypeOf',
  'propertyIsEnumerable',
  'toLocaleString',
  '__proto__',
]);

const haru = new Proxy(haruBase, {
  get(target, prop, receiver) {
    if (typeof prop !== 'string') return Reflect.get(target, prop, receiver);
    if (prop in target) return Reflect.get(target, prop, receiver);
    if (prop.startsWith('_') || HARU_NON_TOOL_PROPS.has(prop)) return undefined;
    return (args = {}) => normalizeResultFor(prop, invoke(prop, optionObject(args)));
  },
});

/**
 * Compact, structured error text for the host and the model.
 *
 * The first line is always `Name: message` (plus Node's `error.code` when it
 * has one), so the host can classify the failure without parsing a stack. Only
 * frames that point into the user's script are kept; the runner's own frames
 * and node internals are noise for whoever has to fix the script.
 */
function formatError(error) {
  try {
    return formatErrorInner(error);
  } catch {
    // A thrown object with hostile getters must not take the runner down
    // before it can report the failure.
    return 'Unknown error';
  }
}

function formatErrorInner(error) {
  if (!error) return 'Unknown error';
  if (typeof error !== 'object') {
    try {
      return String(error);
    } catch {
      return 'Unknown error';
    }
  }
  const name = typeof error.name === 'string' && error.name ? error.name : 'Error';
  let message = '';
  try {
    message = typeof error.message === 'string' ? error.message : '';
  } catch {
    message = '';
  }
  const code = typeof error.code === 'string' && error.code ? error.code : '';
  const head = message
    ? message.startsWith(name + ':')
      ? message
      : name + ': ' + message
    : name;
  const lines = [code ? head + ' [' + code + ']' : head];

  const stack = typeof error.stack === 'string' ? error.stack : '';
  const frames = stack
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.startsWith('at '));
  const scriptUrl = scriptPath ? pathToFileURL(scriptPath).href : '';
  const inScript = frames.filter((frame) => scriptUrl && frame.includes(scriptUrl));
  const relevant = inScript.length
    ? inScript
    : frames.filter(
        (frame) =>
          !frame.includes('node:internal') && !frame.includes('code_mode_runner')
      );
  for (const frame of relevant.slice(0, 3)) lines.push('  ' + frame);
  return lines.join('\n');
}

function finish(code) {
  let exited = false;
  const exit = () => {
    if (exited) return;
    exited = true;
    process.exit(code);
  };
  const flushAndExit = () => {
    // Give the protocol line a chance to reach the host; the timer is the
    // fallback for a pipe that never invokes the write callback.
    try {
      realWrite('', exit);
    } catch {
      exit();
    }
    setTimeout(exit, 300);
  };
  // A tool result still in flight must be delivered before the process goes
  // away: the host records a call only after it answered it, and exiting early
  // used to discard the whole run (including its mutation accounting) with a
  // broken pipe. The stdin 'close' handler rejects pending calls, so this
  // cannot outlive the host channel.
  const waitForPending = () => {
    if (pending.size === 0) {
      flushAndExit();
      return;
    }
    setTimeout(waitForPending, 5);
  };
  waitForPending();
}

async function main() {
  const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
  lines.on('line', (line) => {
    if (!line.trim()) return;
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    if (!message || message.type !== 'result' || typeof message.id !== 'number') return;
    const call = pending.get(message.id);
    if (!call) return;
    pending.delete(message.id);
    if (message.ok) {
      call.resolve(message.value);
      return;
    }
    const error = new Error(
      typeof message.error === 'string' ? message.error : 'Code Mode tool call failed'
    );
    error.tool = call.tool;
    call.reject(error);
  });

  lines.on('close', () => {
    if (pending.size === 0) return;
    for (const call of pending.values()) {
      call.reject(new Error('Code Mode host closed the tool channel'));
    }
    pending.clear();
  });

  send({ type: 'ready', version: PROTOCOL_VERSION });
  globalThis.haru = haru;

  try {
    await import(pathToFileURL(scriptPath).href);
    send({ type: 'done', ok: true });
    finish(0);
  } catch (error) {
    send({ type: 'done', ok: false, error: formatError(error) });
    finish(1);
  }
}

main().catch((error) => {
  send({ type: 'done', ok: false, error: formatError(error) });
  finish(1);
});
