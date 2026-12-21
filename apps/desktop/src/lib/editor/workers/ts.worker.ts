// Worker shim. monaco 0.56 changed its exports map: `./*` now maps to
// `./esm/vs/*.js`, so the old `monaco-editor/esm/vs/...` deep path resolves to
// a doubled esm/vs/esm/vs/... that does not exist. The package subpath below
// is the supported specifier.
import 'monaco-editor/language/typescript/ts.worker';
