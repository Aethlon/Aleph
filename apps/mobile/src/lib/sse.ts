export interface SseMessage {
  id?: string;
  event: string;
  data: unknown;
}

export interface SseClientOptions {
  url: string;
  token: string;
  lastEventId?: string;
  onOpen?: () => void;
  onEvent: (msg: SseMessage) => void;
  onError?: (status: number) => void;
}

/**
 * Cross-platform SSE stream over XMLHttpRequest incremental reads so it works
 * identically on iOS, Android, and Web while passing `Authorization: Bearer`.
 */
export function openSseStream(opts: SseClientOptions): () => void {
  let closed = false;
  let xhr: XMLHttpRequest | null = null;
  let offset = 0;
  let buffer = '';
  let currentId = opts.lastEventId;
  let currentEvent = 'message';
  let dataLines: string[] = [];

  const flushBlock = () => {
    if (dataLines.length === 0) {
      currentEvent = 'message';
      return;
    }
    const raw = dataLines.join('\n');
    dataLines = [];
    let parsed: unknown = raw;
    try {
      parsed = JSON.parse(raw);
    } catch {
      // keep raw string
    }
    const evtName = currentEvent || 'message';
    currentEvent = 'message';
    opts.onEvent({ id: currentId, event: evtName, data: parsed });
  };

  const processChunk = (chunk: string) => {
    buffer += chunk;
    let idx = buffer.indexOf('\n');
    while (idx >= 0) {
      let line = buffer.slice(0, idx);
      buffer = buffer.slice(idx + 1);
      if (line.endsWith('\r')) line = line.slice(0, -1);

      if (line === '') {
        flushBlock();
      } else if (line.startsWith(':')) {
        // comment / keepalive
      } else {
        const colon = line.indexOf(':');
        const field = colon === -1 ? line : line.slice(0, colon);
        let value = colon === -1 ? '' : line.slice(colon + 1);
        if (value.startsWith(' ')) value = value.slice(1);
        if (field === 'id') currentId = value;
        else if (field === 'event') currentEvent = value;
        else if (field === 'data') dataLines.push(value);
      }
      idx = buffer.indexOf('\n');
    }
  };

  const req = new XMLHttpRequest();
  xhr = req;
  req.open('GET', opts.url, true);
  req.setRequestHeader('Authorization', `Bearer ${opts.token}`);
  req.setRequestHeader('Accept', 'text/event-stream');
  req.setRequestHeader('Cache-Control', 'no-cache');
  if (opts.lastEventId) {
    req.setRequestHeader('Last-Event-ID', opts.lastEventId);
  }

  let opened = false;
  req.onreadystatechange = () => {
    if (closed) return;
    if (req.readyState >= 2 && !opened && req.status >= 200 && req.status < 300) {
      opened = true;
      opts.onOpen?.();
    }
    if (req.readyState === 4 && !closed) {
      opts.onError?.(req.status || 0);
    }
  };

  req.onprogress = () => {
    if (closed) return;
    const text = req.responseText || '';
    if (text.length > offset) {
      const delta = text.slice(offset);
      offset = text.length;
      processChunk(delta);
    }
  };

  req.onerror = () => {
    if (!closed) opts.onError?.(req.status || 0);
  };

  req.send();

  return () => {
    closed = true;
    try {
      xhr?.abort();
    } catch {
      // ignore
    }
    xhr = null;
  };
}
