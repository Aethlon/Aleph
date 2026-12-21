/**
 * Structured agent results.
 *
 * The harness prompt asks models for a JSON envelope
 * (`explanation`, `summary`, `findings`, `done`) because it keeps tool routing
 * reliable. Providers with native tool calls sometimes leave that envelope in
 * the visible text — or a sub-agent's report is pasted into a thread — so the
 * transcript has to recognise it instead of printing escaped JSON. The parser
 * is deliberately conservative: a random JSON object is not a report.
 */

export interface AgentFinding {
  description: string;
  file?: string;
  type?: string;
  details?: string;
}

export interface AgentEnvelope {
  explanation: string;
  summary?: string;
  findings: AgentFinding[];
  done?: boolean;
  /** Markdown that followed the envelope (for example a `question` fence). */
  rest: string;
}

export interface EnvelopeSplit {
  envelope: AgentEnvelope | null;
  /** True when the text begins like an envelope but the JSON is still open. */
  partial: boolean;
}

const ENVELOPE_HINT = /^\s*(?:```(?:json)?\s*)?\{\s*"(?:explanation|summary|findings|done)"\s*:/s;

/** Decode JSON string escapes without requiring the whole enclosure to parse. */
function decodeLenient(raw: string): string {
  return raw
    .replace(/\\r\\n/g, '\n')
    .replace(/\\n/g, '\n')
    .replace(/\\r/g, '')
    .replace(/\\t/g, '\t')
    .replace(/\\"/g, '"')
    .replace(/\\\\/g, '\\');
}

/**
 * Read a string field by locating its opening quote and stopping at the next
 * top-level field marker. Unlike a strict JSON parse, an unescaped quote inside
 * `explanation` does not discard the rest of the report.
 */
function salvageField(json: string, key: string, markers: string[]): string {
  const marker = `"${key}"`;
  const at = json.indexOf(marker);
  if (at < 0) return '';
  const colon = json.indexOf(':', at + marker.length);
  if (colon < 0) return '';
  const quote = json.indexOf('"', colon + 1);
  if (quote < 0) return '';
  let end = json.length;
  for (const next of markers) {
    const index = json.indexOf(next, quote + 1);
    if (index >= 0 && index < end) end = index;
  }
  return decodeLenient(json.slice(quote + 1, end)).trim();
}

function salvageFindings(json: string): AgentFinding[] {
  const at = json.indexOf('"findings"');
  if (at < 0) return [];
  const open = json.indexOf('[', at);
  if (open < 0) return [];
  let depth = 0;
  let inString = false;
  let escaped = false;
  let close = -1;
  for (let i = open; i < json.length; i += 1) {
    const char = json[i];
    if (inString) {
      if (escaped) escaped = false;
      else if (char === '\\') escaped = true;
      else if (char === '"') inString = false;
      continue;
    }
    if (char === '"') inString = true;
    else if (char === '[') depth += 1;
    else if (char === ']') {
      depth -= 1;
      if (depth === 0) {
        close = i;
        break;
      }
    }
  }
  if (close < 0) return [];
  const body = json.slice(open + 1, close);
  const descriptions = [...body.matchAll(/"description"\s*:\s*"((?:[^"\\]|\\.)*)"/g)].map(
    (match) => decodeLenient(match[1]).trim(),
  );
  if (descriptions.length > 0) {
    return descriptions.filter(Boolean).map((description) => ({ description }));
  }
  return [...body.matchAll(/"((?:[^"\\]|\\.)*)"/g)]
    .map((match) => decodeLenient(match[1]).trim())
    .filter((value) => value && !['description', 'file', 'type', 'details'].includes(value))
    .map((description) => ({ description }));
}

/** Recover a report from a malformed-but-recognisable envelope. */
function salvageEnvelope(json: string): Omit<AgentEnvelope, 'rest'> | null {
  const explanation = salvageField(json, 'explanation', [
    '","summary"',
    '","findings"',
    '","done"',
    '"}',
  ]);
  const summary = salvageField(json, 'summary', ['","findings"', '","done"', '"}"']);
  const findings = salvageFindings(json);
  const doneMatch = /"done"\s*:\s*(true|false)/.exec(json);
  const done = doneMatch ? doneMatch[1] === 'true' : undefined;
  if (!explanation && !summary && findings.length === 0) return null;
  return {
    explanation,
    summary: summary || undefined,
    findings,
    done,
  };
}

function asFinding(value: unknown): AgentFinding | null {
  if (typeof value === 'string') {
    const description = value.trim();
    return description ? { description } : null;
  }
  if (!value || typeof value !== 'object') return null;
  const row = value as Record<string, unknown>;
  const description =
    typeof row.description === 'string'
      ? row.description.trim()
      : typeof row.text === 'string'
        ? row.text.trim()
        : typeof row.message === 'string'
          ? row.message.trim()
          : '';
  if (!description) return null;
  return {
    description,
    file: typeof row.file === 'string' && row.file.trim() ? row.file.trim() : undefined,
    type: typeof row.type === 'string' && row.type.trim() ? row.type.trim() : undefined,
    details: typeof row.details === 'string' && row.details.trim() ? row.details.trim() : undefined,
  };
}

/**
 * Find the first complete top-level JSON object, respecting strings and
 * escapes. Returns the raw slice and the text after it.
 */
function extractObject(text: string): { json: string; rest: string } | null {
  let depth = 0;
  let start = -1;
  let inString = false;
  let escaped = false;
  for (let i = 0; i < text.length; i += 1) {
    const char = text[i];
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (char === '\\') {
        escaped = true;
      } else if (char === '"') {
        inString = false;
      }
      continue;
    }
    if (char === '"') {
      inString = true;
      continue;
    }
    if (char === '{') {
      if (depth === 0) start = i;
      depth += 1;
      continue;
    }
    if (char === '}') {
      if (depth === 0) continue;
      depth -= 1;
      if (depth === 0 && start >= 0) {
        return { json: text.slice(start, i + 1), rest: text.slice(i + 1) };
      }
    }
  }
  return null;
}

/** Drop the code fence a provider may use around the envelope. */
function unfence(text: string): { body: string; after: string; fenced: boolean; closed: boolean } {
  const trimmed = text.trim();
  if (!trimmed.startsWith('```')) return { body: trimmed, after: '', fenced: false, closed: true };
  const firstBreak = trimmed.indexOf('\n');
  if (firstBreak < 0) return { body: '', after: '', fenced: true, closed: false };
  const closing = trimmed.indexOf('```', firstBreak + 1);
  if (closing < 0) {
    return { body: trimmed.slice(firstBreak + 1), after: '', fenced: true, closed: false };
  }
  return {
    body: trimmed.slice(firstBreak + 1, closing),
    after: trimmed.slice(closing + 3),
    fenced: true,
    closed: true,
  };
}

export function parseAgentEnvelope(raw: string): EnvelopeSplit {
  const text = raw.trimStart();
  if (!text.startsWith('{') && !text.startsWith('```')) {
    return { envelope: null, partial: false };
  }
  if (!ENVELOPE_HINT.test(text)) {
    return { envelope: null, partial: false };
  }

  const fenced = unfence(text);
  const found = extractObject(fenced.body);
  if (!found) {
    // The model is still streaming the JSON. Showing the raw fragment as
    // escaped text is what makes the transcript look broken, so callers can
    // render a quiet pending state instead.
    return { envelope: null, partial: true };
  }

  let value: unknown;
  try {
    value = JSON.parse(found.json);
  } catch {
    // A model occasionally emits almost-JSON: an unescaped quote inside the
    // explanation ends the string early, and the whole envelope becomes invalid
    // JSON. Recover the fields by their top-level boundaries instead of
    // printing 5 KB of escaped JSON into the transcript.
    const salvaged = salvageEnvelope(found.json);
    if (salvaged) {
      return {
        envelope: {
          ...salvaged,
          rest: [found.rest, fenced.after].join('\n').trim(),
        },
        partial: !fenced.closed,
      };
    }
    return { envelope: null, partial: false };
  }
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    return { envelope: null, partial: false };
  }

  const row = value as Record<string, unknown>;
  const explanation = typeof row.explanation === 'string' ? row.explanation.trim() : '';
  const summary = typeof row.summary === 'string' ? row.summary.trim() : '';
  const findings = Array.isArray(row.findings)
    ? row.findings.map(asFinding).filter((finding): finding is AgentFinding => Boolean(finding))
    : [];
  const done = typeof row.done === 'boolean' ? row.done : undefined;

  // A plain data object (API payload, schema, config) is not a report. Require
  // the envelope's own prose or findings before taking over the rendering.
  if (!explanation && !summary && findings.length === 0) {
    return { envelope: null, partial: false };
  }

  const rest = [found.rest, fenced.after].join('\n').trim();

  return {
    envelope: {
      explanation,
      summary: summary || undefined,
      findings,
      done,
      rest,
    },
    partial: !fenced.closed,
  };
}

/** A compact plain-text form used for titles, clipboard and search. */
export function envelopePlainText(envelope: AgentEnvelope): string {
  return [
    envelope.explanation,
    envelope.findings.map((finding) => `- ${finding.description}`).join('\n'),
    envelope.summary ? `Summary: ${envelope.summary}` : '',
    envelope.rest,
  ]
    .filter(Boolean)
    .join('\n\n');
}

/**
 * Models sometimes write the tool call itself into the visible text:
 * `{"id":"chatcmpl-tool-…","name":"run_command","arguments":{…}}`. The harness
 * executes it, and the ToolTrace row already shows the call, so printing the
 * escaped JSON underneath is noise. Only complete, single-line objects at the
 * top level are removed; fenced examples and ordinary prose are untouched.
 */
export function stripToolCallObjects(raw: string): string {
  if (!raw.includes('"arguments"') && !raw.includes('"input"')) return raw;
  const kept: string[] = [];
  let removed = false;
  for (const line of raw.split('\n')) {
    const trimmed = line.trim();
    if (
      trimmed.startsWith('{') &&
      trimmed.endsWith('}') &&
      (trimmed.includes('"arguments"') || trimmed.includes('"input"'))
    ) {
      try {
        const value: unknown = JSON.parse(trimmed);
        if (value && typeof value === 'object' && !Array.isArray(value)) {
          const row = value as Record<string, unknown>;
          const looksLikeCall =
            typeof row.name === 'string' &&
            row.name.trim().length > 0 &&
            (row.arguments !== undefined || row.input !== undefined);
          if (looksLikeCall) {
            removed = true;
            continue;
          }
        }
      } catch {
        /* not a complete object; keep the line */
      }
    }
    kept.push(line);
  }
  return removed ? kept.join('\n').replace(/\n{3,}/g, '\n\n').trim() : raw;
}
