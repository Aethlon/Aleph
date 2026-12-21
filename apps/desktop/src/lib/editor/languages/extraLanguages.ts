// Top-100 language coverage: languages the monaco bundle does not ship are
// registered here via wordlist Monarch tokenizers (wordlistMonarch.ts).
// Each entry is a small keyword list - enough for solid syntax highlighting
// (keywords, types, builtins, constants, strings, numbers, comments).
import { defineWordlistLanguage } from './wordlistMonarch';

export function registerExtraLanguages(): void {
  defineWordlistLanguage({
    id: 'fortran',
    extensions: ['.f90', '.f95', '.f03', '.f08', '.f', '.for'],
    caseInsensitive: true,
    commentLine: '!',
    strings: ['double', 'single'],
    keywords: ['program', 'subroutine', 'function', 'end', 'if', 'then', 'else', 'elseif', 'endif', 'do', 'enddo', 'while', 'select', 'case', 'call', 'return', 'stop', 'continue', 'goto', 'module', 'use', 'implicit', 'none', 'parameter', 'save', 'allocatable', 'allocate', 'deallocate', 'common', 'data', 'equivalence', 'external', 'intent', 'optional', 'public', 'private', 'interface', 'contains', 'where', 'forall', 'block', 'associate', 'pure', 'elemental', 'recursive', 'procedure', 'abstract', 'enum', 'print', 'write', 'read', 'open', 'close', 'format', 'inquiry', 'action', 'status', 'then', 'exit', 'cycle', 'in', 'out', 'inout', 'sync'],
    types: ['integer', 'real', 'complex', 'logical', 'character', 'double', 'precision', 'kind', 'type'],
    builtins: ['sqrt', 'abs', 'mod', 'min', 'max', 'sum', 'product', 'dot_product', 'matmul', 'len', 'trim', 'index', 'size', 'shape', 'allocate', 'deallocate', 'present', 'associated', 'epsilon', 'huge', 'tiny'],
  });

  defineWordlistLanguage({
    id: 'assembly',
    extensions: ['.asm', '.inc'],
    caseInsensitive: true,
    commentLine: ';',
    commentBlock: { start: '/*', end: '*/' },
    strings: ['double', 'single'],
    keywords: ['section', 'global', 'globl', 'data', 'text', 'bss', 'align', 'equ', 'db', 'dw', 'dd', 'dq', 'end', 'macro', 'endm', 'org', 'segment', 'ends', 'proc', 'endp', 'model', 'stack', 'code', 'assume', 'mov', 'add', 'sub', 'mul', 'div', 'imul', 'idiv', 'jmp', 'call', 'ret', 'push', 'pop', 'cmp', 'test', 'je', 'jne', 'jz', 'jnz', 'jg', 'jl', 'jge', 'jle', 'ja', 'jb', 'jae', 'jbe', 'jecxz', 'loop', 'int', 'lea', 'inc', 'dec', 'and', 'or', 'xor', 'not', 'shl', 'shr', 'sar', 'sal', 'rol', 'ror', 'xchg', 'nop', 'hlt', 'cli', 'sti', 'cld', 'std', 'cmov', 'sete', 'setne', 'setg', 'setl', 'seta', 'setb', 'db', 'movzx', 'movsx', 'cdqe', 'cqo', 'imul'],
    types: ['eax', 'ebx', 'ecx', 'edx', 'esi', 'edi', 'ebp', 'esp', 'eip', 'rax', 'rbx', 'rcx', 'rdx', 'rsi', 'rdi', 'rbp', 'rsp', 'rip', 'r8', 'r9', 'r10', 'r11', 'r12', 'r13', 'r14', 'r15', 'ax', 'bx', 'cx', 'dx', 'si', 'di', 'bp', 'sp', 'al', 'ah', 'bl', 'bh', 'cl', 'ch', 'dl', 'dh', 'xmm0', 'xmm1', 'xmm2', 'xmm3', 'xmm4', 'xmm5', 'xmm6', 'xmm7', 'xmm8', 'xmm9', 'xmm10', 'xmm11', 'xmm12', 'xmm13', 'xmm14', 'xmm15', 'st0', 'st1', 'cs', 'ds', 'es', 'fs', 'gs', 'ss', 'flags', 'eflags'],
    constants: ['null', 'NULL', 'crlf', 'dollar', 'true', 'false', 'max', 'min', 'abs'],
  });

  defineWordlistLanguage({
    id: 'ada',
    extensions: ['.adb', '.ads'],
    caseInsensitive: true,
    commentLine: '--',
    strings: ['double', 'single'],
    keywords: ['abort', 'abs', 'abstract', 'accept', 'access', 'aliased', 'all', 'and', 'array', 'at', 'begin', 'body', 'case', 'constant', 'declare', 'delay', 'delta', 'digits', 'do', 'else', 'elsif', 'end', 'entry', 'exception', 'exit', 'for', 'function', 'generic', 'goto', 'if', 'in', 'interface', 'is', 'limited', 'loop', 'mod', 'new', 'not', 'null', 'of', 'or', 'others', 'out', 'overriding', 'package', 'pragma', 'private', 'procedure', 'protected', 'raise', 'range', 'record', 'rem', 'renames', 'requeue', 'return', 'reverse', 'select', 'separate', 'subtype', 'synchronized', 'tagged', 'task', 'terminate', 'then', 'type', 'until', 'use', 'when', 'while', 'with', 'xor', 'implementation', 'pure', 'preelaborate', 'elaborate', 'inline', 'unchecked', 'import', 'export'],
    types: ['integer', 'float', 'boolean', 'character', 'string', 'duration', 'natural', 'positive', 'long_integer', 'long_float', 'wide_string', 'wide_character', 'boolean', 'address', 'storage_offset'],
    builtins: ['put', 'put_line', 'get', 'get_line', 'new', 'exp', 'log', 'sqrt', 'abs', 'min', 'max', 'float', 'integer', 'integer', 'random'],
  });

  defineWordlistLanguage({
    id: 'sas',
    extensions: ['.sas'],
    caseInsensitive: true,
    commentLine: '*',
    commentBlock: { start: '/*', end: '*/' },
    strings: ['double', 'single'],
    keywords: ['data', 'proc', 'run', 'quit', 'set', 'merge', 'modify', 'update', 'input', 'infile', 'file', 'output', 'put', 'if', 'then', 'else', 'do', 'end', 'by', 'where', 'keep', 'drop', 'rename', 'label', 'format', 'informat', 'retain', 'array', 'length', 'libname', 'filename', 'options', 'title', 'footnote', 'macro', 'mend', 'let', 'do', 'while', 'until', 'select', 'otherwise', 'when', 'call', 'symput', 'mput', 'goto', 'return', 'stop', 'delete', 'transpose', 'sort', 'summary', 'means', 'freq', 'reg', 'sql', 'print', 'contents', 'import', 'export', 'append', 'rank', 'score', 'transpose', 'univariate', 'tabulate', 'report', 'catalog', 'datasets', 'sessions'],
    types: ['numeric', 'character', 'date', 'datetime', 'num', 'char'],
    builtins: ['sum', 'mean', 'min', 'max', 'n', 'nmiss', 'std', 'var', 'lag', 'mdy', 'today', 'intnx', 'intck', 'put', 'input', 'scan', 'substr', 'length', 'index', 'compress', 'left', 'right', 'trim', 'upcase', 'lowcase', 'propcase', 'round', 'ceil', 'floor', 'int', 'mod', 'log', 'exp', 'sqrt', 'abs', 'sign'],
  });

  defineWordlistLanguage({
    id: 'ocaml',
    extensions: ['.ml', '.mli', '.mll'],
    commentBlock: { start: '(*', end: '*)' },
    nestedComments: true,
    strings: ['double', 'single'],
    keywords: ['and', 'as', 'assert', 'begin', 'class', 'constraint', 'do', 'done', 'downto', 'else', 'end', 'exception', 'external', 'false', 'for', 'fun', 'function', 'functor', 'if', 'in', 'include', 'inherit', 'initializer', 'lazy', 'let', 'match', 'method', 'module', 'mutable', 'new', 'nonrec', 'object', 'of', 'open', 'or', 'private', 'rec', 'sig', 'struct', 'then', 'to', 'true', 'try', 'type', 'val', 'virtual', 'when', 'while', 'with', 'land', 'lor', 'lxor', 'mod', 'lsl', 'lsr', 'asr', 'and', 'or', 'not', 'begin', 'end'],
    types: ['int', 'float', 'string', 'char', 'bool', 'unit', 'option', 'list', 'array', 'exn', 'bytes', 'int32', 'int64', 'nativeint', 'hashtbl', 'queue', 'stack', 'lazy_t'],
    builtins: ['print_string', 'print_int', 'print_endline', 'printf', 'format', 'failwith', 'invalid_arg', 'raise', 'ignore', 'fst', 'snd', 'hd', 'tl', 'length', 'map', 'fold_left', 'fold_right', 'iter', 'compare', 'min', 'max', 'succ', 'pred', 'abs', 'sqrt', 'sin', 'cos', 'exp', 'log', 'float_of_int', 'int_of_float', 'string_of_int', 'int_of_string', 'marshal', 'input', 'output', 'open_in', 'open_out', 'close_in', 'close_out'],
  });

  defineWordlistLanguage({
    id: 'prolog',
    extensions: ['.pro', '.plg', '.prolog'],
    commentLine: '%',
    commentBlock: { start: '/*', end: '*/' },
    strings: ['double', 'single'],
    keywords: ['if', 'then', 'else', 'true', 'fail', 'not', 'is', 'mod', 'div', 'catch', 'throw', 'assert', 'asserta', 'assertz', 'retract', 'retractall', 'clause', 'call', 'findall', 'bagof', 'setof', 'forall', 'member', 'append', 'length', 'write', 'writeln', 'read', 'nl', 'tab', 'halt', 'abolish', 'op', 'dynamic', 'multifile', 'discontiguous', 'initialization', 'ensure_loaded', 'use_module', 'module', 'export', 'meta_predicate', 'include', 'atomic', 'var', 'nonvar', 'ground', 'between', 'forall', 'once', 'repeat', 'msort', 'sort', 'keysort', 'atom', 'atom_concat', 'sub_atom', 'term_to_atom', 'atom_to_term'],
    types: ['atom', 'integer', 'float', 'var', 'list', 'string', 'compound'],
    constants: ['true', 'false', 'fail', 'nil', 'end_of_file'],
  });

  defineWordlistLanguage({
    id: 'zig',
    extensions: ['.zig'],
    commentLine: '//',
    commentBlock: { start: '/*', end: '*/' },
    strings: ['double'],
    keywords: ['const', 'var', 'fn', 'extern', 'export', 'pub', 'comptime', 'inline', 'noalias', 'callconv', 'align', 'linksection', 'threadlocal', 'allowzero', 'volatile', 'usingnamespace', 'defer', 'errdefer', 'test', 'if', 'else', 'switch', 'while', 'for', 'break', 'continue', 'return', 'try', 'catch', 'async', 'await', 'suspend', 'resume', 'opaque', 'struct', 'enum', 'union', 'error', 'type', 'anytype', 'orelse', 'and', 'or', 'not', 'addressof', 'nosuspend', 'error', 'unreachable', 'undefined', 'null', 'true', 'false', 'while', 'for'],
    types: ['void', 'bool', 'u8', 'u16', 'u32', 'u64', 'u128', 'i8', 'i16', 'i32', 'i64', 'i128', 'f16', 'f32', 'f64', 'f128', 'usize', 'isize', 'c_int', 'c_long', 'c_char', 'c_void', 'comptime_float', 'comptime_int', 'noreturn', 'anyopaque'],
    builtins: ['@import', '@cImport', '@sizeOf', '@alignOf', '@typeOf', '@as', '@intCast', '@floatCast', '@truncate', '@intFromFloat', '@floatFromInt', '@intFromEnum', '@enumFromInt', '@ptrCast', '@constCast', '@volatileCast', '@alignCast', '@field', '@hasField', '@typeName', '@typeInfo', '@errorName', '@errorReturnTrace', '@panic', '@compileError', '@compileLog', '@embedFile', '@src', '@call', '@bitCast', '@bitOffsetOf', '@offsetOf', '@mod', '@divExact', '@divTrunc', '@divFloor', '@rem', '@min', '@max', '@abs', '@sqrt', '@sin', '@cos', '@exp', '@log', '@floor', '@ceil', '@round', '@trunc'],
    constants: ['undefined', 'null', 'true', 'false', 'unreachable'],
  });

  defineWordlistLanguage({
    id: 'vbscript',
    extensions: ['.vbs'],
    caseInsensitive: true,
    commentLine: "'",
    strings: ['double'],
    doubleEscape: true,
    keywords: ['dim', 'set', 'call', 'sub', 'function', 'end', 'if', 'then', 'else', 'elseif', 'endIf', 'for', 'each', 'next', 'while', 'wend', 'do', 'loop', 'until', 'select', 'case', 'on', 'error', 'resume', 'exit', 'redim', 'preserve', 'const', 'public', 'private', 'class', 'with', 'and', 'or', 'not', 'xor', 'mod', 'step', 'to', 'byref', 'byval', 'option', 'explicit', 'new', 'nothing', 'true', 'false', 'empty', 'null', 'in', 'is'],
    types: ['string', 'integer', 'long', 'double', 'single', 'boolean', 'byte', 'currency', 'date', 'object', 'variant', 'array', 'error'],
    builtins: ['msgbox', 'inputbox', 'len', 'mid', 'left', 'right', 'instr', 'instrrev', 'replace', 'trim', 'ltrim', 'rtrim', 'ucase', 'lcase', 'split', 'join', 'cstr', 'cint', 'clng', 'cdbl', 'cbool', 'cdate', 'isempty', 'isnull', 'isnumeric', 'isdate', 'isobject', 'abs', 'sgn', 'int', 'fix', 'round', 'sqr', 'rnd', 'now', 'date', 'time', 'year', 'month', 'day', 'hour', 'minute', 'second', 'weekday', 'formatdatetime', 'array', 'ubound', 'lbound', 'createobject', 'getobject', 'typename', 'varType', 'eval', 'execute', 'rnd'],
  });

  defineWordlistLanguage({
    id: 'd',
    extensions: ['.d'],
    commentLine: '//',
    commentBlock: { start: '/*', end: '*/' },
    nestedComments: true,
    strings: ['double', 'single'],
    keywords: ['abstract', 'alias', 'align', 'asm', 'assert', 'auto', 'body', 'bool', 'break', 'byte', 'case', 'cast', 'catch', 'class', 'const', 'continue', 'dchar', 'debug', 'default', 'delegate', 'delete', 'deprecated', 'do', 'double', 'else', 'enum', 'export', 'extern', 'false', 'final', 'finally', 'float', 'for', 'foreach', 'foreach_reverse', 'function', 'goto', 'idouble', 'if', 'ifloat', 'immutable', 'import', 'in', 'inout', 'int', 'interface', 'invariant', 'ireal', 'is', 'lazy', 'long', 'macro', 'mixin', 'module', 'new', 'nothrow', 'null', 'out', 'override', 'package', 'pragma', 'private', 'protected', 'public', 'pure', 'real', 'ref', 'return', 'scope', 'shared', 'short', 'static', 'struct', 'super', 'switch', 'synchronized', 'template', 'this', 'throw', 'true', 'try', 'typedef', 'typeid', 'typeof', 'ubyte', 'ucent', 'uint', 'ulong', 'union', 'unittest', 'ushort', 'version', 'void', 'volatile', 'wchar', 'while', 'with', 'gshared', 'string'],
    types: ['void', 'bool', 'byte', 'ubyte', 'short', 'ushort', 'int', 'uint', 'long', 'ulong', 'cent', 'ucent', 'char', 'wchar', 'dchar', 'float', 'double', 'real', 'ifloat', 'idouble', 'ireal', 'cfloat', 'cdouble', 'creal', 'string', 'wstring', 'dstring', 'size_t', 'ptrdiff_t', 'hash_t'],
    builtins: ['writeln', 'writefln', 'write', 'readln', 'assert', 'cast', 'typeof', 'typeid', 'format', 'min', 'max', 'abs', 'to', 'size', 'length', 'split', 'join', 'replace', 'substring', 'printf'],
  });

  defineWordlistLanguage({
    id: 'haskell',
    extensions: ['.hs', '.lhs'],
    commentLine: '--',
    commentBlock: { start: '{-', end: '-}' },
    nestedComments: true,
    strings: ['double'],
    keywords: ['case', 'class', 'data', 'default', 'deriving', 'do', 'else', 'foreign', 'if', 'import', 'in', 'infix', 'infixl', 'infixr', 'instance', 'let', 'module', 'newtype', 'of', 'then', 'type', 'where', 'qualified', 'hiding', 'as', 'forall', 'mdo', 'family', 'role', 'pattern', 'static'],
    types: ['int', 'integer', 'float', 'double', 'rational', 'char', 'string', 'bool', 'word', 'maybe', 'either', 'order', 'io', 'filepath', 'show', 'read', 'foldable', 'functor', 'monad', 'applicative', 'semigroup', 'monoid', 'traversable', 'enum', 'bounded', 'num', 'integral', 'fractional', 'floating', 'real', 'realfloat', 'realfrac', 'ord', 'eq'],
    builtins: ['map', 'filter', 'foldl', 'foldr', 'foldl1', 'foldr1', 'zip', 'zipWith', 'concat', 'concatMap', 'head', 'tail', 'init', 'last', 'length', 'null', 'reverse', 'take', 'drop', 'splitAt', 'takeWhile', 'dropWhile', 'elem', 'notElem', 'lookup', 'sum', 'product', 'maximum', 'minimum', 'replicate', 'cycle', 'repeat', 'iterate', 'unfoldr', 'print', 'putStr', 'putStrLn', 'getLine', 'read', 'show', 'reads', 'readFile', 'writeFile', 'appendFile', 'readLn', 'seq', 'error', 'undefined', 'fromIntegral', 'toInteger', 'toRational', 'fromInteger', 'fromRational', 'succ', 'pred', 'compare', 'min', 'max', 'div', 'mod', 'divMod', 'quot', 'rem', 'quotRem', 'negate', 'abs', 'signum', 'sqrt', 'exp', 'log', 'sin', 'cos', 'tan', 'atan', 'pi', 'ceiling', 'floor', 'round', 'truncate', 'odd', 'even', 'gcd', 'lcm', 'id', 'const', 'flip', 'curry', 'uncurry', 'fst', 'snd', 'until', 'otherwise'],
    operators: '$&',
  });

  defineWordlistLanguage({
    id: 'erlang',
    extensions: ['.erl', '.hrl'],
    commentLine: '%',
    strings: ['double', 'single'],
    keywords: ['after', 'begin', 'case', 'catch', 'cond', 'end', 'fun', 'if', 'let', 'of', 'query', 'receive', 'try', 'when', 'bif', 'and', 'andalso', 'band', 'bnot', 'bor', 'bsl', 'bsr', 'bxor', 'div', 'not', 'or', 'orelse', 'rem', 'xor', 'spec', 'type', 'callback', 'export', 'import', 'module', 'record', 'define', 'include', 'include_lib', 'behaviour', 'behaviours', 'file', 'compile', 'author', 'vsn', 'on_load', 'dialyzer', 'export_type', 'optional_callbacks', 'opaque', 'deprecated', 'nowarn', 'info', 'sensitive', 'features', 'future_type', 'maps', 'show_errors'],
    types: ['integer', 'float', 'atom', 'string', 'binary', 'bitstring', 'boolean', 'list', 'tuple', 'map', 'fun', 'pid', 'port', 'reference', 'term', 'char', 'byte', 'arity', 'module', 'node', 'timeout', 'datetime', 'io_device', 'stacktrace', 'reason', 'badarg', 'badarith', 'badmatch', 'function_clause', 'case_clause', 'if_clause', 'undef', 'system_limit', 'timeout_value'],
    builtins: ['self', 'send', 'receive', 'spawn', 'spawn_link', 'spawn_monitor', 'monitor', 'demonitor', 'link', 'unlink', 'exit', 'register', 'unregister', 'registered', 'whereis', 'apply', 'fun', 'tuple_to_list', 'list_to_tuple', 'atom_to_list', 'list_to_atom', 'binary_to_list', 'list_to_binary', 'integer_to_list', 'list_to_integer', 'float_to_list', 'list_to_float', 'atom_to_binary', 'binary_to_atom', 'length', 'hd', 'tl', 'last', 'append', 'reverse', 'nth', 'sublist', 'map', 'foreach', 'foldl', 'foldr', 'filter', 'member', 'delete', 'sort', 'lists', 'io', 'io_lib', 'string', 'timer', 'calendar', 'erlang', 'put', 'get', 'erase', 'bump_reductions', 'garbage_collect', 'process_flag', 'process_info', 'system_time', 'monotonic_time', 'unique_integer', 'make_ref', 'round', 'trunc', 'abs', 'min', 'max', 'math', 'rand', 'crypto', 'file', 'gen_server', 'gen_event', 'gen_fsm', 'gen_statem', 'supervisor', 'application'],
  });

  defineWordlistLanguage({
    id: 'groovy',
    extensions: ['.groovy', '.gvy'],
    commentLine: '//',
    commentBlock: { start: '/*', end: '*/' },
    strings: ['double', 'single', 'triple-double', 'triple-single'],
    keywords: ['abstract', 'as', 'assert', 'break', 'case', 'catch', 'class', 'const', 'continue', 'def', 'default', 'do', 'else', 'enum', 'extends', 'false', 'finally', 'final', 'for', 'goto', 'if', 'implements', 'import', 'in', 'instanceof', 'interface', 'new', 'null', 'package', 'return', 'super', 'switch', 'synchronized', 'this', 'throw', 'throws', 'trait', 'true', 'try', 'while', 'yield', 'native', 'static', 'volatile', 'transient', 'strictfp', 'private', 'protected', 'public', 'final', 'abstract', 'def'],
    types: ['void', 'boolean', 'byte', 'char', 'short', 'int', 'long', 'float', 'double', 'string', 'object', 'bigdecimal', 'biginteger', 'closure', 'class', 'gstring', 'range', 'regex', 'uri', 'url', 'list', 'map', 'set', 'tree', 'queue', 'stack', 'linkedlist', 'arraylist', 'hashmap', 'hashtable', 'vector', 'stringbuilder', 'stringbuffer', 'date', 'calendar', 'java'],
    builtins: ['println', 'print', 'printf', 'sleep', 'findAll', 'find', 'collect', 'each', 'eachWithIndex', 'any', 'every', 'grep', 'inject', 'max', 'min', 'sum', 'sort', 'reverse', 'flatten', 'join', 'unique', 'count', 'groupBy', 'take', 'drop', 'collate', 'transpose', 'intersect', 'disjoint', 'sum', 'with', 'withTimeout', 'synchronized', 'finally', 'metaClass', 'property', 'methods', 'respondsTo', 'hasProperty', 'getMetaClass', 'dump', 'inspect', 'toList', 'toSet', 'toMap', 'asType', 'sprintf', 'format'],
    operators: '$',
  });

  defineWordlistLanguage({
    id: 'verilog',
    extensions: ['.v', '.vh'],
    caseInsensitive: true,
    commentLine: '//',
    commentBlock: { start: '/*', end: '*/' },
    strings: ['double'],
    keywords: ['module', 'endmodule', 'input', 'output', 'inout', 'wire', 'reg', 'logic', 'integer', 'real', 'parameter', 'localparam', 'generate', 'endgenerate', 'genvar', 'begin', 'end', 'if', 'else', 'case', 'casex', 'casez', 'endcase', 'for', 'while', 'repeat', 'forever', 'function', 'endfunction', 'task', 'endtask', 'always', 'initial', 'assign', 'posedge', 'negedge', 'or', 'and', 'not', 'nand', 'nor', 'xor', 'xnor', 'buf', 'buffifo', 'ifnone', 'primitive', 'endprimitive', 'table', 'endtable', 'specify', 'endspecify', 'defparam', 'signed', 'unsigned', 'integer', 'time', 'event', 'tri', 'tri0', 'tri1', 'wand', 'wor', 'trireg', 'supply0', 'supply1', 'pullup', 'pulldown', 'force', 'release', 'wait', 'disable', 'fork', 'join', 'forkjoin', 'posedge', 'negedge', 'edge', 'strength', 'default', 'disable', 'inside', 'intersect', 'local', 'matches', 'restrict', 'sequence', 'extends', 'implements', 'interface', 'endinterface', 'modport', 'clocking', 'endclocking', 'property', 'endproperty', 'assert', 'assume', 'cover', 'expect', 'randomize', 'constraint', 'soft', 'solve', 'dist', 'unique', 'priority', 'pure', 'static', 'automatic', 'protected', 'signed', 'unsigned', 'break', 'continue', 'return', 'void', 'new', 'this', 'super', 'null', 'typedef', 'enum', 'struct', 'union', 'packed', 'class', 'endclass', 'virtual', 'extern', 'ref', 'const'],
    types: ['wire', 'reg', 'logic', 'integer', 'real', 'time', 'bit', 'byte', 'shortint', 'int', 'longint', 'shortreal', 'event', 'tri', 'wand', 'wor', 'supply0', 'supply1'],
    constants: ['highz0', 'highz1', 'small', 'medium', 'large', 'pull1', 'pull0', 'strong0', 'strong1', 'weak0', 'weak1', 'x', 'z', 'logic_0', 'logic_1'],
    operators: '$',
  });

  defineWordlistLanguage({
    id: 'vhdl',
    extensions: ['.vhd', '.vhdl'],
    caseInsensitive: true,
    commentLine: '--',
    strings: ['double'],
    keywords: ['architecture', 'begin', 'block', 'body', 'case', 'component', 'configuration', 'constant', 'context', 'downto', 'else', 'elsif', 'end', 'entity', 'exit', 'file', 'for', 'function', 'generate', 'generic', 'guarded', 'if', 'impure', 'in', 'inertial', 'inout', 'is', 'label', 'library', 'linkage', 'loop', 'map', 'new', 'next', 'null', 'of', 'on', 'open', 'others', 'out', 'package', 'port', 'postponed', 'procedure', 'process', 'pure', 'range', 'record', 'register', 'reject', 'report', 'return', 'select', 'severity', 'signal', 'shared', 'subtype', 'then', 'to', 'transport', 'type', 'unaffected', 'units', 'until', 'use', 'variable', 'wait', 'when', 'while', 'with', 'access', 'after', 'alias', 'all', 'and', 'assert', 'attribute', 'bus', 'disconnect', 'elseif', 'exit'],
    types: ['bit', 'bit_vector', 'boolean', 'character', 'integer', 'natural', 'positive', 'real', 'severity_level', 'std_logic', 'std_logic_vector', 'signed', 'unsigned', 'time', 'string', 'file_open_kind', 'file_open_status', 'line', 'text'],
    constants: ['true', 'false', 'high', 'low', 'left', 'right', 'note', 'warning', 'error', 'failure', 'std_logic_1164', 'numeric_std', 'textio', 'std', 'work', 'ieee', 'null'],
  });

  defineWordlistLanguage({
    id: 'nix',
    extensions: ['.nix'],
    commentLine: '#',
    commentBlock: { start: '/*', end: '*/' },
    strings: ['double', 'single'],
    keywords: ['with', 'let', 'in', 'if', 'then', 'else', 'assert', 'rec', 'inherit', 'import', 'builtins', 'true', 'false', 'or', 'null', 'args', 'attrset', 'function', 'lambda', 'derivation', 'mkDerivation', 'stdenv', 'fetchurl', 'fetchgit', 'fetchFromGitHub', 'callPackage', 'writeScript', 'writeText', 'lib', 'pkgs', 'nixpkgs', 'builtins'],
    types: ['string', 'path', 'int', 'float', 'bool', 'null', 'list', 'attrset', 'function', 'lambda', 'derivation', 'package', 'drvPath', 'outPath'],
    builtins: ['import', 'builtins', 'map', 'filter', 'foldl', 'foldr', 'concatMap', 'head', 'tail', 'length', 'elem', 'lookup', 'split', 'join', 'readDir', 'readFile', 'pathExists', 'toString', 'toPath', 'fromJSON', 'toJSON', 'getAttr', 'hasAttr', 'attrNames', 'attrValues', 'removeAttrs', 'listToAttrs', 'mapAttrs', 'match', 'split', 'replaceStrings', 'elemAt', 'genList', 'range', 'sort', 'groupBy', 'zipAttrsWith', 'intersectAttrs', 'isAttrs', 'isList', 'isFunction', 'isString', 'isInt', 'isFloat', 'isBool', 'isNull', 'isPath', 'throw', 'abort', 'trace', 'seq', 'deepSeq', 'evalModules', 'all', 'any'],
    constants: ['true', 'false', 'null'],
  });

  defineWordlistLanguage({
    id: 'cmake',
    extensions: ['.cmake'],
    caseInsensitive: true,
    commentLine: '#',
    strings: ['double'],
    keywords: ['add_library', 'add_subdirectory', 'add_test', 'add_executable', 'add_custom_target', 'add_custom_command', 'add_definitions', 'add_dependencies', 'add_compile_options', 'aux_source_directory', 'build_command', 'build_test', 'cmake_parse_arguments', 'configure_file', 'create_test_sourcelist', 'define_property', 'enable_testing', 'enable_language', 'endfunction', 'endmacro', 'endforeach', 'endwhile', 'endfor', 'endif', 'export', 'find_file', 'find_library', 'find_package', 'find_path', 'find_program', 'fltk_wrap_ui', 'foreach', 'function', 'get_cmake_property', 'get_directory_property', 'get_filename_component', 'get_property', 'get_source_file_property', 'get_target_property', 'get_test_property', 'if', 'include', 'include_directories', 'include_external_msproject', 'include_guard', 'include_regular_expression', 'install', 'link_directories', 'link_libraries', 'list', 'load_cache', 'load_command', 'macro', 'mark_as_advanced', 'math', 'message', 'option', 'project', 'qt_wrap_cpp', 'qt_wrap_ui', 'remove_definitions', 'return', 'separate_arguments', 'set', 'set_directory_properties', 'set_property', 'set_source_files_properties', 'set_target_properties', 'set_tests_properties', 'site_name', 'source_group', 'string', 'target_compile_definitions', 'target_compile_features', 'target_compile_options', 'target_include_directories', 'target_link_directories', 'target_link_libraries', 'target_link_options', 'target_precompile_headers', 'target_sources', 'try_compile', 'try_run', 'unset', 'variable_watch', 'while', 'else', 'elseif', 'end', 'cmake_minimum_required', 'cmake_policy', 'cmake_path'],
    types: ['static', 'shared', 'module', 'object', 'interface', 'imported', 'exclude_from_all', 'unit', 'check', 'gloabally_visible'],
    constants: ['yes', 'no', 'on', 'off', 'true', 'false', 'integer', 'filepath', 'directory', 'bool', 'unquoted', 'utf8', 'curl', 'ssl'],
    operators: '$',
  });

  defineWordlistLanguage({
    id: 'gherkin',
    extensions: ['.feature'],
    caseInsensitive: true,
    commentLine: '#',
    strings: ['double', 'single'],
    keywords: ['feature', 'background', 'scenario', 'scenario_outline', 'examples', 'given', 'when', 'then', 'and', 'but', 'rule', 'example', 'scenario_template', 'more', 'abstract', 'story', 'as', 'i', 'want', 'so', 'that', 'ability', 'business', 'need', 'framework', 'language', 'tags', 'describe', 'specification', 'requirement'],
    types: ['feature', 'scenario', 'background', 'rule', 'example', 'examples'],
    constants: ['pending', 'todo', 'wip', 'skip', 'broken', 'manual'],
  });

  defineWordlistLanguage({
    id: 'jinja2',
    extensions: ['.j2', '.jinja', '.jinja2', '.j2e', '.j2t'],
    commentBlock: { start: '{#', end: '#}' },
    strings: ['double', 'single'],
    keywords: ['block', 'endblock', 'if', 'elif', 'else', 'endif', 'for', 'endfor', 'macro', 'endmacro', 'set', 'endset', 'extends', 'include', 'import', 'from', 'as', 'with', 'without', 'context', 'autoescape', 'endautoescape', 'filter', 'endfilter', 'call', 'endcall', 'raw', 'endraw', 'trans', 'endtrans', 'blocktrans', 'endblocktrans', 'break', 'continue', 'do', 'cache', 'ignore', 'missing', 'with', 'and', 'or', 'not', 'in', 'is', 'defined', 'undefined', 'sameas', 'divisibleby', 'true', 'false', 'none'],
    types: ['string', 'int', 'float', 'bool', 'list', 'dict', 'tuple', 'set', 'object', 'filter', 'test', 'callable'],
    builtins: ['loop', 'cycler', 'joiner', 'namespace', 'range', 'dict', 'lipsum', 'urlencode', 'groupby', 'select', 'reject', 'selectattr', 'rejectattr', 'map', 'sum', 'sort', 'list', 'first', 'last', 'length', 'count', 'default', 'capitalize', 'center', 'escape', 'e', 'filesizeformat', 'first', 'float', 'forceescape', 'format', 'indent', 'int', 'join', 'last', 'length', 'lower', 'nl2br', 'pprint', 'random', 'replace', 'reverse', 'round', 'safe', 'slice', 'string', 'striptags', 'sum', 'title', 'trim', 'truncate', 'upper', 'urlencode', 'urlize', 'wordcount', 'wordwrap', 'min', 'max', 'abs', 'attr', 'batch', 'column', 'default', 'dictsort', 'escape', 'first', 'groupby', 'indent', 'join', 'last', 'length', 'list', 'lower', 'map', 'min', 'max', 'random', 'reject', 'replace', 'reverse', 'round', 'safe', 'select', 'slice', 'sort', 'string', 'striptags', 'sum', 'title', 'tojson', 'trim', 'truncate', 'unique', 'upper', 'urlencode', 'urlize', 'wordcount'],
    operators: '$+-',
  });

  defineWordlistLanguage({
    id: 'cuda',
    extensions: ['.cu', '.cuh'],
    commentLine: '//',
    commentBlock: { start: '/*', end: '*/' },
    strings: ['double', 'single'],
    keywords: ['__global__', '__device__', '__host__', '__shared__', '__constant__', '__managed__', '__inline__', '__forceinline__', '__restrict__', '__launch_bounds__', '__align__', '__noinline__', '__device_builtin__', '__typeof__', 'extern', 'static', 'const', 'volatile', 'register', 'auto', 'signed', 'unsigned', 'short', 'long', 'char', 'int', 'float', 'double', 'bool', 'void', 'struct', 'union', 'enum', 'typedef', 'sizeof', 'if', 'else', 'for', 'while', 'do', 'switch', 'case', 'default', 'break', 'continue', 'return', 'goto', 'new', 'delete', 'class', 'template', 'typename', 'namespace', 'using', 'public', 'private', 'protected', 'virtual', 'inline', 'friend', 'operator', 'this', 'true', 'false', 'nullptr', 'throw', 'try', 'catch', 'asynchronous', 'assert', 'decltype', 'constexpr', 'const_cast', 'dynamic_cast', 'explicit', 'export', 'mutable', 'reinterpret_cast', 'static_cast', 'thread', 'alignas', 'alignof', 'noexcept', 'override', 'final'],
    types: ['int', 'float', 'double', 'char', 'bool', 'void', 'short', 'long', 'long long', 'unsigned', 'size_t', 'ptrdiff_t', 'dim3', 'uchar', 'ushort', 'uint', 'ulong', 'ulonglong', 'uchar2', 'uchar3', 'uchar4', 'char2', 'char3', 'char4', 'short2', 'short3', 'short4', 'ushort2', 'ushort3', 'ushort4', 'int2', 'int3', 'int4', 'uint2', 'uint3', 'uint4', 'long2', 'long3', 'long4', 'ulong2', 'ulong3', 'ulong4', 'float2', 'float3', 'float4', 'double2', 'double3', 'double4', 'cudaError_t', 'cudaEvent_t', 'cudaStream_t', 'texture', 'surface', 'cudaTextureObject_t', 'cudaSurfaceObject_t'],
    builtins: ['__syncthreads', '__syncwarp', '__threadfence', '__threadfence_block', '__threadfence_system', 'threadIdx', 'blockIdx', 'blockDim', 'gridDim', 'warpSize', 'atomicAdd', 'atomicSub', 'atomicExch', 'atomicMin', 'atomicMax', 'atomicInc', 'atomicDec', 'atomicCAS', 'atomicAnd', 'atomicOr', 'atomicXor', 'cudaMalloc', 'cudaFree', 'cudaMemcpy', 'cudaMemcpyToSymbol', 'cudaMemcpyFromSymbol', 'cudaMemcpyAsync', 'cudaDeviceSynchronize', 'cudaGetDevice', 'cudaSetDevice', 'cudaGetErrorString', 'cudaGetLastError', 'cudaEventCreate', 'cudaEventRecord', 'cudaEventSynchronize', 'cudaEventElapsedTime', 'cudaLaunchKernel', 'cudaOccupancyMaxActiveBlocksPerMultiprocessor'],
  });

  defineWordlistLanguage({
    id: 'glsl',
    extensions: ['.glsl', '.vert', '.frag', '.geom', '.comp', '.tesc', '.tese', '.rgen', '.rchit', '.rmiss'],
    commentLine: '//',
    commentBlock: { start: '/*', end: '*/' },
    strings: ['double'],
    keywords: ['attribute', 'varying', 'uniform', 'in', 'out', 'inout', 'const', 'layout', 'location', 'binding', 'smooth', 'flat', 'noperspective', 'centroid', 'invariant', 'precise', 'highp', 'mediump', 'lowp', 'precision', 'discard', 'return', 'if', 'else', 'for', 'while', 'do', 'break', 'continue', 'struct', 'switch', 'case', 'default', 'subroutine', 'sizeof', 'void', 'true', 'false', 'branch', 'flatten', 'donothing', 'sample', 'patch', 'local_size_x', 'local_size_y', 'local_size_z', 'workgroup_size', 'push_constant', 'shared', 'buffer', 'restrict', 'coherent', 'volatile', 'readonly', 'writeonly', 'storage', 'image2D', 'sample1D', 'multisample', 'compute', 'vertex', 'fragment', 'geometry', 'tessellation', 'control', 'evaluation'],
    types: ['void', 'bool', 'int', 'uint', 'float', 'double', 'vec2', 'vec3', 'vec4', 'ivec2', 'ivec3', 'ivec4', 'uvec2', 'uvec3', 'uvec4', 'bvec2', 'bvec3', 'bvec4', 'dvec2', 'dvec3', 'dvec4', 'mat2', 'mat3', 'mat4', 'mat2x3', 'mat2x4', 'mat3x2', 'mat3x4', 'mat4x2', 'mat4x3', 'dmat2', 'dmat3', 'dmat4', 'sampler1D', 'sampler2D', 'sampler3D', 'samplerCube', 'sampler1DArray', 'sampler2DArray', 'samplerCubeArray', 'sampler2DShadow', 'sampler2DArrayShadow', 'samplerCubeShadow', 'samplerCubeArrayShadow', 'isampler2D', 'usampler2D', 'samplerBuffer', 'isamplerBuffer', 'usamplerBuffer', 'sampler2DRect', 'sampler2DRectShadow', 'image2D', 'iimage2D', 'uimage2D', 'atomic_uint', 'texture2D', 'texture3D', 'textureCube', 'texture1D'],
    builtins: ['gl_Position', 'gl_PointSize', 'gl_FragCoord', 'gl_FragDepth', 'gl_FragColor', 'gl_FragData', 'gl_VertexID', 'gl_InstanceID', 'gl_PrimitiveID', 'gl_Layer', 'gl_ViewportIndex', 'gl_GlobalInvocationID', 'gl_LocalInvocationID', 'gl_LocalInvocationIndex', 'gl_WorkGroupID', 'gl_WorkGroupSize', 'gl_NumWorkGroups', 'gl_SubgroupID', 'gl_SubgroupSize', 'gl_NumSubgroups', 'gl_TessCoord', 'gl_TessLevelOuter', 'gl_TessLevelInner', 'gl_ClipDistance', 'gl_CullDistance', 'gl_HelperInvocation', 'gl_SampleID', 'gl_SamplePosition', 'gl_SampleMask', 'texture', 'textureLod', 'textureProj', 'textureSize', 'textureQueryLod', 'textureGrad', 'textureGather', 'texelFetch', 'texelFetchOffset', 'imageLoad', 'imageStore', 'imageAtomicAdd', 'imageSize', 'atomicAdd', 'atomicCompSwap', 'atomicMin', 'atomicMax', 'atomicAnd', 'atomicOr', 'atomicXor', 'barrier', 'memoryBarrier', 'memoryBarrierBuffer', 'memoryBarrierShared', 'memoryBarrierImage', 'groupMemoryBarrier', 'mix', 'clamp', 'min', 'max', 'smoothstep', 'step', 'normalize', 'dot', 'cross', 'length', 'distance', 'reflect', 'refract', 'pow', 'exp', 'log', 'exp2', 'log2', 'sqrt', 'inversesqrt', 'abs', 'sign', 'floor', 'ceil', 'fract', 'mod', 'modf', 'trunc', 'round', 'roundEven', 'sin', 'cos', 'tan', 'asin', 'acos', 'atan', 'sinh', 'cosh', 'tanh', 'radians', 'degrees'],
    operators: '$',
  });

  defineWordlistLanguage({
    id: 'hlsl',
    extensions: ['.hlsl', '.fx', '.fxh', '.hlsli'],
    commentLine: '//',
    commentBlock: { start: '/*', end: '*/' },
    strings: ['double', 'single'],
    keywords: ['cbuffer', 'tbuffer', 'sampler', 'sampler_state', 'texture', 'struct', 'static', 'const', 'register', 'packoffset', 'row_major', 'column_major', 'groupshared', 'uniform', 'in', 'out', 'inout', 'if', 'else', 'for', 'while', 'do', 'break', 'continue', 'return', 'discard', 'switch', 'case', 'default', 'namespace', 'class', 'interface', 'enum', 'typedef', 'template', 'using', 'static_assert', 'macro', 'define', 'undef', 'ifdef', 'ifndef', 'endif', 'include', 'pragma', 'line', 'true', 'false', 'void', 'null', 'this', 'new', 'delete', 'friend', 'virtual', 'override', 'sealed', 'export', 'extern', 'asm', 'inline', 'inline', 'volatile', 'unsigned', 'signed', 'short', 'long', 'abstract', 'any', 'bool', 'break', 'bvec', 'case', 'catch', 'class', 'const', 'continue', 'default', 'do', 'double', 'else', 'enum', 'extern', 'false', 'float', 'for', 'goto', 'half', 'if', 'in', 'inline', 'int', 'interface', 'long', 'matrix', 'namespace', 'nointerpolation', 'noperspective', 'out', 'packoffset', 'pass', 'pixelshader', 'point', 'register', 'return', 'sampler', 'shared', 'static', 'string', 'struct', 'switch', 'technique', 'texture', 'this', 'true', 'typedef', 'uint', 'uniform', 'vector', 'vertexshader', 'void', 'volatile', 'while'],
    types: ['bool', 'int', 'uint', 'float', 'half', 'double', 'string', 'void', 'vector', 'matrix', 'float1', 'float2', 'float3', 'float4', 'float1x1', 'float2x2', 'float3x3', 'float4x4', 'int1', 'int2', 'int3', 'int4', 'uint1', 'uint2', 'uint3', 'uint4', 'half1', 'half2', 'half3', 'half4', 'bool1', 'bool2', 'bool3', 'bool4', 'Texture1D', 'Texture2D', 'Texture3D', 'TextureCube', 'Texture2DArray', 'TextureCubeArray', 'RWTexture1D', 'RWTexture2D', 'RWTexture3D', 'StructuredBuffer', 'RWStructuredBuffer', 'AppendStructuredBuffer', 'ConsumeStructuredBuffer', 'ByteAddressBuffer', 'RWByteAddressBuffer', 'SamplerState', 'SamplerComparisonState', 'PointStream', 'LineStream', 'TriangleStream', 'InputPatch', 'OutputPatch', 'PatchConstant', 'SV_Position', 'SV_Target', 'SV_Depth', 'SV_VertexID', 'SV_InstanceID', 'SV_PrimitiveID', 'SV_IsFrontFace', 'SV_ViewportArrayIndex', 'SV_RenderTargetArrayIndex', 'SV_DispatchThreadID', 'SV_GroupThreadID', 'SV_GroupID', 'SV_GroupIndex', 'SV_Coverage', 'SV_StencilRef', 'SV_OutputControlPointID', 'SV_TessFactor', 'SV_InsideTessFactor', 'SV_DomainLocation', 'SV_SampleIndex', 'SV_GSInstanceID'],
    builtins: ['tex2D', 'tex2Dlod', 'tex2Dbias', 'tex2Dproj', 'tex2Dgrad', 'tex3D', 'texCUBE', 'Sample', 'SampleLevel', 'SampleBias', 'SampleGrad', 'SampleCmp', 'SampleCmpLevelZero', 'Load', 'Gather', 'GatherRed', 'GatherGreen', 'GatherBlue', 'GatherAlpha', 'CalculateLevelOfDetail', 'GetDimensions', 'GetSamplePosition', 'GetSampleCount', 'InterlockedAdd', 'InterlockedMin', 'InterlockedMax', 'InterlockedAnd', 'InterlockedOr', 'InterlockedXor', 'InterlockedCompareExchange', 'InterlockedCompareStore', 'InterlockedExchange', 'Append', 'Consume', 'RestartStrip', 'saturate', 'lerp', 'clamp', 'smoothstep', 'step', 'normalize', 'dot', 'cross', 'length', 'distance', 'reflect', 'refract', 'pow', 'exp', 'log', 'exp2', 'log2', 'sqrt', 'rsqrt', 'abs', 'sign', 'floor', 'ceil', 'frac', 'mod', 'trunc', 'round', 'sin', 'cos', 'tan', 'asin', 'acos', 'atan', 'sinh', 'cosh', 'tanh', 'radians', 'degrees', 'mul', 'transpose', 'determinant', 'min', 'max', 'asfloat', 'asint', 'asuint', 'fmod', 'mad', 'rcp', 'ddx', 'ddy', 'fwidth', 'clip', 'd3dcolortoubyte4', 'any', 'all', 'isnan', 'isinf', 'isfinite', 'noise', 'lit'],
    operators: '$@',
  });

  defineWordlistLanguage({
    id: 'actionscript',
    extensions: ['.as'],
    commentLine: '//',
    commentBlock: { start: '/*', end: '*/' },
    strings: ['double', 'single'],
    keywords: ['package', 'import', 'class', 'interface', 'extends', 'implements', 'function', 'var', 'const', 'new', 'return', 'if', 'else', 'for', 'each', 'while', 'do', 'switch', 'case', 'default', 'break', 'continue', 'this', 'super', 'public', 'private', 'protected', 'internal', 'static', 'dynamic', 'final', 'override', 'get', 'set', 'namespace', 'use', 'include', 'void', 'delete', 'typeof', 'instanceof', 'in', 'with', 'try', 'catch', 'finally', 'throw', 'null', 'true', 'false', 'as', 'is', 'arguments', 'anonymous', 'prototype', 'constructor', 'destructor', 'sealed'],
    types: ['int', 'uint', 'Number', 'String', 'Boolean', 'Array', 'Object', 'Date', 'RegExp', 'Function', 'XML', 'XMLList', 'Vector', 'void', 'Class', 'Error', 'Event', 'EventDispatcher', 'Sprite', 'MovieClip', 'Shape', 'DisplayObject', 'Point', 'Rectangle', 'Timer', 'ByteArray', 'Dictionary', 'Math', 'Namespace', 'QName'],
    builtins: ['trace', 'parseInt', 'parseFloat', 'isNaN', 'isFinite', 'escape', 'unescape', 'encodeURI', 'decodeURI', 'encodeURIComponent', 'decodeURIComponent', 'getTimer', 'setInterval', 'setTimeout', 'clearInterval', 'clearTimeout', 'addEventListener', 'removeEventListener', 'dispatchEvent', 'navigateToURL', 'sendToURL', 'ExternalInterface'],
  });

  defineWordlistLanguage({
    id: 'awk',
    extensions: ['.awk'],
    commentLine: '#',
    strings: ['double', 'single'],
    keywords: ['begin', 'end', 'function', 'func', 'if', 'else', 'while', 'for', 'do', 'break', 'continue', 'next', 'nextfile', 'exit', 'return', 'print', 'printf', 'delete', 'in', 'getline', 'and', 'or', 'not', 'xor', 'in', 'asort', 'asorti', 'gensub', 'match', 'split', 'sub', 'gsub', 'sprintf', 'substr', 'length', 'index', 'tolower', 'toupper', 'system', 'close', 'fflush', 'srand', 'rand', 'int', 'sqrt', 'exp', 'log', 'sin', 'cos', 'atan2', 'sinh', 'cosh', 'tanh', 'exp', 'log'],
    types: ['number', 'string', 'array', 'function'],
    constants: ['nr', 'nf', 'fs', 'ofs', 'ors', 'rs', 'fnr', 'filename', 'argv', 'argc', 'environ', 'rstart', 'rlength', 'subsep', 'ofmt', 'convfmt', 'true', 'false'],
    operators: '$',
  });

  defineWordlistLanguage({
    id: 'commonlisp',
    extensions: ['.lisp', '.cl', '.lsp'],
    caseInsensitive: true,
    commentLine: ';',
    strings: ['double'],
    keywords: ['defun', 'defmacro', 'defvar', 'defparameter', 'defconstant', 'defstruct', 'defclass', 'defmethod', 'defgeneric', 'defpackage', 'defsystem', 'defsetf', 'define-modify-macro', 'defmethod', 'in-package', 'require', 'provide', 'let', 'let*', 'letrec', 'lambda', 'if', 'when', 'unless', 'cond', 'case', 'ecase', 'typecase', 'etypecase', 'loop', 'do', 'do*', 'dolist', 'dotimes', 'while', 'progn', 'prog1', 'prog2', 'block', 'return', 'return-from', 'catch', 'throw', 'unwind-protect', 'handler-case', 'handler-bind', 'ignore-errors', 'restart-case', 'restart-bind', 'setq', 'setf', 'psetq', 'psetf', 'quote', 'function', 'eval-when', 'load', 'compile', 'compile-file', 'format', 'print', 'princ', 'prin1', 'terpri', 'read', 'read-line', 'read-from-string', 'write', 'write-line', 'write-string', 'write-to-string', 'with-open-file', 'with-open-stream', 'with-output-to-string', 'with-input-from-string', 'open', 'close', 'assert', 'check-type', 'declare', 'the', 'special', 'dynamic-extent', 'inline', 'notinline', 'ignorable', 'ignore', 'type', 'values', 'multiple-value-bind', 'multiple-value-call', 'multiple-value-prog1', 'destructuring-bind', 'tagbody', 'go', 'labels', 'flet', 'macrolet', 'symbol-macrolet', 'handler-bind', 'lambda', 'parse-error', 'error', 'warn', 'cerror', 'signal', 'break', 'floor', 'ceiling', 'truncate', 'round', 'mod', 'rem', 'abs', 'sqrt', 'expt', 'log', 'sin', 'cos', 'tan', 'asin', 'acos', 'atan', 'exp', 'expt', 'min', 'max', 'signum', 'zerop', 'plusp', 'minusp', 'evenp', 'oddp', 'integerp', 'floatp', 'numberp', 'stringp', 'characterp', 'listp', 'consp', 'atom', 'null', 'not', 'eq', 'eql', 'equal', 'equalp', 'car', 'cdr', 'cons', 'list', 'append', 'reverse', 'nreverse', 'mapcar', 'maplist', 'mapc', 'mapl', 'apply', 'funcall', 'nconc', 'assoc', 'assq', 'member', 'memq', 'remove', 'remq', 'remove-if', 'remove-if-not', 'delete', 'delete-if', 'find', 'find-if', 'position', 'count', 'substitute', 'sort', 'stable-sort', 'merge', 'reduce', 'every', 'some', 'notevery', 'notany', 'search', 'subseq', 'length', 'elt', 'nth', 'first', 'second', 'third', 'rest', 'last', 'butlast', 'nbutlast', 'push', 'pop', 'pushnew', 'set-difference', 'intersection', 'union', 'set-exclusive-or', 'subsetp', 'pairlis', 'acons', 'rplaca', 'rplacd', 'string-downcase', 'string-upcase', 'string-capitalize', 'string-trim', 'string-left-trim', 'string-right-trim', 'intern', 'gensym', 'symbol-name', 'symbol-value', 'symbol-plist', 'type-of', 'class-of', 'make-instance', 'make-array', 'aref', 'svref', 'vector', 'vector-push', 'vector-pop', 'fill-pointer', 'adjustable', 'hash-table', 'make-hash-table', 'gethash', 'remhash', 'clrhash', 'hash-table-count', 'maphash', 'maphash-keys', 'loop', 'macrolet', 'labels', 'flet'],
    types: ['integer', 'float', 'rational', 'complex', 'number', 'string', 'character', 'symbol', 'list', 'cons', 'vector', 'array', 'hash-table', 'function', 'stream', 'package', 'pathname', 'boolean', 'fixnum', 'bignum', 'short-float', 'single-float', 'double-float', 'long-float', 'simple-string', 'simple-vector', 'simple-array', 'sequence', 'condition', 'restart'],
    constants: ['t', 'nil', 'pi', 'most-positive-fixnum', 'most-negative-fixnum', 'most-positive-single-float', 'most-negative-single-float', 'most-positive-double-float', 'most-negative-double-float', 'least-positive-single-float', 'least-negative-single-float', 'least-positive-double-float', 'least-negative-double-float'],
    operators: "'()*",
  });
}
