// Lezer-based syntax highlighting for chat / artifact code blocks.
// Covers the TIOBE top-100 languages: JS/TS dialects use the correct
// parser (js vs jsx vs ts vs tsx), everything else maps to a CodeMirror
// language or a legacy-mode stream parser (all zero-dependency extras).
import type { Language, StreamParser } from "@codemirror/language";
import { classHighlighter, highlightTree } from "@lezer/highlight";

export type HighlightedNode =
  | { kind: "text"; value: string; cls: string }
  | { kind: "break" };

function stream(mod: Promise<unknown>, exportName: string): Promise<Language> {
  return Promise.all([import("@codemirror/language"), mod]).then(([lang, m]) =>
    lang.StreamLanguage.define((m as Record<string, StreamParser<unknown>>)[exportName]),
  );
}

const jsMod = () => import("@codemirror/lang-javascript");

const loaders: Record<string, () => Promise<Language>> = {
  // -- JavaScript / TypeScript family (correct dialect per language) --
  js: () => jsMod().then((m) => m.javascriptLanguage),
  jsx: () => jsMod().then((m) => m.jsxLanguage),
  ts: () => jsMod().then((m) => m.typescriptLanguage),
  tsx: () => jsMod().then((m) => m.tsxLanguage),

  // -- Dedicated CodeMirror packages (already installed) --
  css: () => import("@codemirror/lang-css").then((m) => m.cssLanguage),
  html: () => import("@codemirror/lang-html").then((m) => m.htmlLanguage),
  json: () => import("@codemirror/lang-json").then((m) => m.jsonLanguage),
  rust: () => import("@codemirror/lang-rust").then((m) => m.rustLanguage),
  python: () => import("@codemirror/lang-python").then((m) => m.pythonLanguage),
  markdown: () => import("@codemirror/lang-markdown").then((m) => m.markdownLanguage),
  sql: () => import("@codemirror/lang-sql").then((m) => m.sql().language),
  yaml: () => import("@codemirror/lang-yaml").then((m) => m.yamlLanguage),

  // -- C-family via clike --
  java: () => stream(import("@codemirror/legacy-modes/mode/clike"), "java"),
  c: () => stream(import("@codemirror/legacy-modes/mode/clike"), "c"),
  cpp: () => stream(import("@codemirror/legacy-modes/mode/clike"), "cpp"),
  cs: () => stream(import("@codemirror/legacy-modes/mode/clike"), "csharp"),
  objc: () => stream(import("@codemirror/legacy-modes/mode/clike"), "objectiveC"),
  kotlin: () => stream(import("@codemirror/legacy-modes/mode/clike"), "kotlin"),
  scala: () => stream(import("@codemirror/legacy-modes/mode/clike"), "scala"),
  dart: () => stream(import("@codemirror/legacy-modes/mode/clike"), "dart"),
  shader: () => stream(import("@codemirror/legacy-modes/mode/clike"), "shader"),

  // -- Legacy-mode stream parsers (top-100 coverage) --
  go: () => stream(import("@codemirror/legacy-modes/mode/go"), "go"),
  shell: () => stream(import("@codemirror/legacy-modes/mode/shell"), "shell"),
  groovy: () => stream(import("@codemirror/legacy-modes/mode/groovy"), "groovy"),
  scss: () => stream(import("@codemirror/legacy-modes/mode/css"), "scss"),
  less: () => stream(import("@codemirror/legacy-modes/mode/css"), "less"),
  toml: () => stream(import("@codemirror/legacy-modes/mode/toml"), "toml"),
  ruby: () => stream(import("@codemirror/legacy-modes/mode/ruby"), "ruby"),
  php: () => import("@codemirror/lang-php").then((m) => m.phpLanguage),
  swift: () => stream(import("@codemirror/legacy-modes/mode/swift"), "swift"),
  dockerfile: () => stream(import("@codemirror/legacy-modes/mode/dockerfile"), "dockerfile"),
  xml: () => stream(import("@codemirror/legacy-modes/mode/xml"), "xml"),
  powershell: () => stream(import("@codemirror/legacy-modes/mode/powershell"), "powershell"),
  perl: () => stream(import("@codemirror/legacy-modes/mode/perl"), "perl"),
  r: () => stream(import("@codemirror/legacy-modes/mode/r"), "r"),
  julia: () => stream(import("@codemirror/legacy-modes/mode/julia"), "julia"),
  haskell: () => stream(import("@codemirror/legacy-modes/mode/haskell"), "haskell"),
  lua: () => stream(import("@codemirror/legacy-modes/mode/lua"), "lua"),
  clojure: () => stream(import("@codemirror/legacy-modes/mode/clojure"), "clojure"),
  erlang: () => stream(import("@codemirror/legacy-modes/mode/erlang"), "erlang"),
  cmake: () => stream(import("@codemirror/legacy-modes/mode/cmake"), "cmake"),
  protobuf: () => stream(import("@codemirror/legacy-modes/mode/protobuf"), "protobuf"),
  diff: () => stream(import("@codemirror/legacy-modes/mode/diff"), "diff"),
  gherkin: () => stream(import("@codemirror/legacy-modes/mode/gherkin"), "gherkin"),
  jinja2: () => stream(import("@codemirror/legacy-modes/mode/jinja2"), "jinja2"),
  pug: () => stream(import("@codemirror/legacy-modes/mode/pug"), "pug"),
  vb: () => stream(import("@codemirror/legacy-modes/mode/vb"), "vb"),
  vbscript: () => stream(import("@codemirror/legacy-modes/mode/vbscript"), "vbscript"),
  verilog: () => stream(import("@codemirror/legacy-modes/mode/verilog"), "verilog"),
  vhdl: () => stream(import("@codemirror/legacy-modes/mode/vhdl"), "vhdl"),
  fortran: () => stream(import("@codemirror/legacy-modes/mode/fortran"), "fortran"),
  sas: () => stream(import("@codemirror/legacy-modes/mode/sas"), "sas"),
  ocaml: () => stream(import("@codemirror/legacy-modes/mode/mllike"), "oCaml"),
  fsharp: () => stream(import("@codemirror/legacy-modes/mode/mllike"), "fSharp"),
  sml: () => stream(import("@codemirror/legacy-modes/mode/mllike"), "sml"),
  smalltalk: () => stream(import("@codemirror/legacy-modes/mode/smalltalk"), "smalltalk"),
  q: () => stream(import("@codemirror/legacy-modes/mode/q"), "q"),
  commonlisp: () => stream(import("@codemirror/legacy-modes/mode/commonlisp"), "commonlisp"),
  scheme: () => stream(import("@codemirror/legacy-modes/mode/scheme"), "scheme"),
  tcl: () => stream(import("@codemirror/legacy-modes/mode/tcl"), "tcl"),
  apl: () => stream(import("@codemirror/legacy-modes/mode/apl"), "apl"),
  stylus: () => stream(import("@codemirror/legacy-modes/mode/stylus"), "stylus"),
  sass: () => stream(import("@codemirror/legacy-modes/mode/sass"), "sass"),
  properties: () => stream(import("@codemirror/legacy-modes/mode/properties"), "properties"),
  octave: () => stream(import("@codemirror/legacy-modes/mode/octave"), "octave"),
  cypher: () => stream(import("@codemirror/legacy-modes/mode/cypher"), "cypher"),
  cobol: () => stream(import("@codemirror/legacy-modes/mode/cobol"), "cobol"),
  d: () => stream(import("@codemirror/legacy-modes/mode/d"), "d"),
  eiffel: () => stream(import("@codemirror/legacy-modes/mode/eiffel"), "eiffel"),
  elm: () => stream(import("@codemirror/legacy-modes/mode/elm"), "elm"),
  gas: () => stream(import("@codemirror/legacy-modes/mode/gas"), "gas"),
  haxe: () => stream(import("@codemirror/legacy-modes/mode/haxe"), "haxe"),
  http: () => stream(import("@codemirror/legacy-modes/mode/http"), "http"),
  mumps: () => stream(import("@codemirror/legacy-modes/mode/mumps"), "mumps"),
  nginx: () => stream(import("@codemirror/legacy-modes/mode/nginx"), "nginx"),
  oz: () => stream(import("@codemirror/legacy-modes/mode/oz"), "oz"),
  pascal: () => stream(import("@codemirror/legacy-modes/mode/pascal"), "pascal"),
  solr: () => stream(import("@codemirror/legacy-modes/mode/solr"), "solr"),
  sparql: () => stream(import("@codemirror/legacy-modes/mode/sparql"), "sparql"),
  stex: () => stream(import("@codemirror/legacy-modes/mode/stex"), "stex"),
  tiddlywiki: () => stream(import("@codemirror/legacy-modes/mode/tiddlywiki"), "tiddlywiki"),
  velocity: () => stream(import("@codemirror/legacy-modes/mode/velocity"), "velocity"),
  webidl: () => stream(import("@codemirror/legacy-modes/mode/webidl"), "webidl"),
  xquery: () => stream(import("@codemirror/legacy-modes/mode/xquery"), "xquery"),
  yacas: () => stream(import("@codemirror/legacy-modes/mode/yacas"), "yacas"),
  z80: () => stream(import("@codemirror/legacy-modes/mode/z80"), "z80"),
  brainfuck: () => stream(import("@codemirror/legacy-modes/mode/brainfuck"), "brainfuck"),
  crystal: () => stream(import("@codemirror/legacy-modes/mode/crystal"), "crystal"),
  coffeescript: () => stream(import("@codemirror/legacy-modes/mode/coffeescript"), "coffeescript"),
  mbox: () => stream(import("@codemirror/legacy-modes/mode/mbox"), "mbox"),
};

// Common fenced-code aliases ? canonical loader key. Chosen so that
// AI-generated ```ts, ```rs, ```py, ```toml, ```gradle etc. highlight.
const ALIASES: Record<string, string> = {
  javascript: 'js', node: 'js', mjs: 'js', cjs: 'js', ecmascript: 'js', jscript: 'js', actionscript: 'js',
  typescript: 'ts',
  rust: 'rust', rs: 'rust',
  python: 'python', py: 'python', py3: 'python',
  ruby: 'ruby', rb: 'ruby',
  shell: 'shell', bash: 'shell', sh: 'shell', zsh: 'shell', csh: 'shell', ksh: 'shell',
  yml: 'yaml',
  jsonc: 'json', json5: 'json',
  md: 'markdown', mdx: 'markdown',
  golang: 'go',
  csharp: 'cs', 'c#': 'cs',
  'c++': 'cpp', cc: 'cpp', cxx: 'cpp', hpp: 'cpp', hxx: 'cpp',
  'objective-c': 'objc', objc: 'objc',
  'objective-cpp': 'objc',
  kt: 'kotlin', kts: 'kotlin',
  gradle: 'groovy', groovy: 'groovy', gvy: 'groovy',
  conf: 'properties', ini: 'properties', env: 'properties',
  xsl: 'xml', xslt: 'xml', svg: 'xml', plist: 'xml',
  proto: 'protobuf',
  docker: 'dockerfile',
  ps1: 'powershell', pwsh: 'powershell', psd1: 'powershell', psm1: 'powershell',
  pl: 'perl', pm: 'perl',
  jl: 'julia',
  hs: 'haskell', lhs: 'haskell',
  clj: 'clojure', cljs: 'clojure', edn: 'clojure',
  erl: 'erlang', hrl: 'erlang',
  elixir: 'erlang',
  'f#': 'fsharp', fs: 'fsharp', fsx: 'fsharp',
  ml: 'ocaml', mli: 'ocaml',
  feature: 'gherkin',
  j2: 'jinja2', jinja: 'jinja2',
  jade: 'pug',
  vbnet: 'vb', vb6: 'vb',
  vbs: 'vbscript',
  systemverilog: 'verilog', sv: 'verilog',
  vhd: 'vhdl',
  f90: 'fortran', f95: 'fortran', f: 'fortran',
  glsl: 'shader', shader: 'shader', hlsl: 'shader',
  cuda: 'cpp', cu: 'cpp', cuh: 'cpp',
  apex: 'java',
  solidity: 'js', sol: 'js',
  matlab: 'octave',
  racket: 'scheme', scm: 'scheme',
  lisp: 'commonlisp', cl: 'commonlisp',
  st: 'smalltalk',
  cob: 'cobol',
  pas: 'pascal', delphi: 'pascal',
  xq: 'xquery',
  coffee: 'coffeescript',
  htm: 'html', vue: 'html', svelte: 'html', nunjucks: 'html',
  mysql: 'sql', pgsql: 'sql', postgresql: 'sql', postgres: 'sql', sqlite: 'sql', plsql: 'sql', tsql: 'sql', mssql: 'sql', duckdb: 'sql', redshift: 'sql', clickhouse: 'sql', bigquery: 'sql', snowflake: 'sql',
};

// Caches the in-flight promise, not the resolved value. A resolved-value cache
// lets every token of a streaming message start a fresh import() and discards
// all but the last result, so the block stays plain until the stream pauses.
const cache = new Map<string, Promise<Language | null>>();
const reported = new Set<string>();

/** Past these limits a code block is rendered as plain text instead of parsed. */
export const HIGHLIGHT_CHAR_LIMIT = 300_000;
export const HIGHLIGHT_LINE_LIMIT = 4_000;

function plainTextNodes(code: string): HighlightedNode[] {
  const nodes: HighlightedNode[] = [];
  const lines = code.split('\n');
  for (let i = 0; i < lines.length; i++) {
    if (i > 0) nodes.push({ kind: 'break' });
    if (lines[i] !== '') nodes.push({ kind: 'text', value: lines[i], cls: '' });
  }
  return nodes;
}

/** Whether a block is too big to highlight. Cheap: length first, lines only then. */
export function exceedsHighlightLimit(code: string): boolean {
  if (code.length > HIGHLIGHT_CHAR_LIMIT) return true;
  let lines = 1;
  for (let i = 0; i < code.length; i++) {
    if (code.charCodeAt(i) === 10 && ++lines > HIGHLIGHT_LINE_LIMIT) return true;
  }
  return false;
}

function reportFailure(lang: string, detail: unknown): null {
  if (!reported.has(lang)) {
    reported.add(lang);
    console.error("[lezer] no parser for", lang, detail);
  }
  globalThis.dispatchEvent(
    new CustomEvent("haru:lezer-error", { detail: { lang, error: String(detail) } })
  );
  return null;
}

export function getLanguage(lang: string): Promise<Language | null> {
  const normalized = (lang ?? "").toLowerCase().trim();
  if (!normalized) return Promise.resolve(null);

  const cached = cache.get(normalized);
  if (cached) return cached;

  const promise = (async (): Promise<Language | null> => {
    const key = ALIASES[normalized] ?? normalized;
    const loader = loaders[key];
    if (!loader) return reportFailure(lang, "unsupported language");
    try {
      return await loader();
    } catch (e) {
      return reportFailure(lang, e);
    }
  })();

  cache.set(normalized, promise);
  return promise;
}

export function highlightText(code: string, language: Language): HighlightedNode[] {
  // A chat block can be a pasted log or a generated bundle. Parsing it fully
  // blocks the UI thread for every streaming chunk, and the colour is not worth
  // it, so oversized blocks render as plain text with their line breaks intact.
  if (exceedsHighlightLimit(code)) return plainTextNodes(code);
  const tree = language.parser.parse(code);
  const finalNodes: HighlightedNode[] = [];

  // Split a slice on newlines so the caller gets real line boundaries. Plain
  // text between highlighted ranges (whitespace, newlines) is emitted too:
  // `highlightCode` discarded it, which collapsed every multi-line block onto
  // a single line.
  const pushText = (text: string, cls: string) => {
    if (!text) return;
    const parts = text.split("\n");
    for (let i = 0; i < parts.length; i++) {
      if (i > 0) finalNodes.push({ kind: "break" });
      if (parts[i] !== "") {
        finalNodes.push({ kind: "text", value: parts[i], cls });
      }
    }
  };

  let pos = 0;
  highlightTree(tree, classHighlighter, (from, to, classes) => {
    if (from > pos) pushText(code.slice(pos, from), "");
    pushText(code.slice(from, to), classes);
    pos = to;
  });
  if (pos < code.length) pushText(code.slice(pos), "");

  return finalNodes;
}
