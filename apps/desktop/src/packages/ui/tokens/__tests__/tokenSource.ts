/**
 * The full token source, concatenated in the same order `index.css` imports it.
 *
 * Stylesheet tests read tokens with `?raw`, but `index.css` now only contains
 * `@import` lines, so a single raw import would be empty. Reading every token
 * file and joining them in import order keeps those tests pointed at the real
 * declarations instead of a stale copy.
 */
const modules = import.meta.glob('../*.css', {
  query: '?raw',
  import: 'default',
  eager: true,
}) as Record<string, string>;

const indexCss = modules['../index.css'] ?? '';
const order = [...indexCss.matchAll(/@import\s+['"]\.\/([^'"]+)['"]/g)].map((m) => m[1]);

export const tokensCss = order.map((name) => modules[`../${name}`] ?? '').join('\n');
