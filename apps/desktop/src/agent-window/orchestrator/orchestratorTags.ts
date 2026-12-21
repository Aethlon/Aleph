export interface TagProject {
  id?: string;
  name: string;
  path: string;
  trusted?: boolean;
}

export interface TagToken {
  /** Index of the `#` character. */
  start: number;
  /** Text typed after `#` up to the caret. */
  query: string;
}

/** A stable tag for a project name: `Latic Studio` -> `Latic-Studio`. */
export function projectSlug(name: string): string {
  return name
    .trim()
    .replace(/\s+/g, '-')
    .replace(/[^\p{L}\p{N}_.-]/gu, '');
}

export function projectTag(name: string): string {
  return `#${projectSlug(name)}`;
}

function baseName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

/** The `#` token immediately before the caret, if any. */
export function findTagToken(text: string, caret: number): TagToken | null {
  const before = text.slice(0, caret);
  const match = /(?:^|\s)#([^\s#]*)$/u.exec(before);
  if (!match) return null;
  return { start: caret - match[1].length - 1, query: match[1] };
}

/** Replace the active `#` token (or insert at the caret) with a project tag. */
export function insertProjectTag(
  text: string,
  caret: number,
  name: string,
): { text: string; caret: number } {
  const tag = `${projectTag(name)} `;
  const token = findTagToken(text, caret);
  if (!token) {
    return {
      text: `${text.slice(0, caret)}${tag}${text.slice(caret)}`,
      caret: caret + tag.length,
    };
  }
  return {
    text: `${text.slice(0, token.start)}${tag}${text.slice(caret)}`,
    caret: token.start + tag.length,
  };
}

/** Projects referenced by `#tags` in the text, in first-seen order. */
export function taggedProjects(text: string, projects: TagProject[]): TagProject[] {
  const seen = new Set<string>();
  const found: TagProject[] = [];
  for (const match of text.matchAll(/(?:^|\s)#([^\s#]+)/gu)) {
    const needle = match[1].toLowerCase().replace(/[.,;:!?]+$/, '');
    const project = projects.find((candidate) => {
      const slugs = [projectSlug(candidate.name), projectSlug(baseName(candidate.path))];
      return slugs.some((slug) => slug.toLowerCase() === needle);
    });
    if (project && !seen.has(project.path)) {
      seen.add(project.path);
      found.push(project);
    }
  }
  return found;
}

/** Remove one project tag from the text, leaving the rest intact. */
export function removeProjectTag(text: string, name: string): string {
  const slug = projectSlug(name);
  const pattern = new RegExp(`(?:^|\\s)#${escapeRegExp(slug)}(?=\\s|$)`, 'gu');
  return text.replace(pattern, ' ').replace(/[ \t]{2,}/g, ' ').trimStart();
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}
