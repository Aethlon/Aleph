/**
 * Built-in theme metadata shared by Aleph Desktop and the Aleph dashboard.
 *
 * Mirrors `apps/desktop/src/lib/theme/themes.ts` (ids, labels, order and
 * dark/light mode). Custom themes remain a desktop-local feature; their ids
 * are deliberately not part of this shared contract.
 */
export const themeOptions: readonly { id: string; label: string; dark: boolean }[] = [
  { id: "haru", label: "HARU", dark: true },
  { id: "linear", label: "Linear", dark: true },
  { id: "dark", label: "Ashen", dark: true },
  { id: "light", label: "Porcelain", dark: false },
  { id: "midnight", label: "Midnight Blue", dark: true },
  { id: "crew", label: "Crew", dark: true },
  { id: "sand", label: "Warm Sand", dark: false },
  { id: "opencode-dark", label: "Graphite", dark: true },
  { id: "dracula", label: "Dracula", dark: true },
  { id: "nord", label: "Nord", dark: true },
  { id: "tokyo-night", label: "Tokyo Night", dark: true },
  { id: "catppuccin", label: "Catppuccin", dark: true },
  { id: "obsidian", label: "Obsidian", dark: true },
  { id: "rose-pine", label: "Rose Pine", dark: true },
  { id: "github-dark", label: "GitHub Dark", dark: true },
  { id: "opencode-light", label: "Paper", dark: false },
  { id: "nord-light", label: "Nord Light", dark: false },
  { id: "solarized-light", label: "Solarized", dark: false },
  { id: "github-light", label: "GitHub Light", dark: false },
  { id: "catppuccin-latte", label: "Catppuccin Latte", dark: false },
  { id: "tokyo-day", label: "Tokyo Day", dark: false },
  { id: "rose-pine-dawn", label: "Rose Pine Dawn", dark: false },
  { id: "gruvbox-light", label: "Gruvbox", dark: false },
];

const THEME_IDS: ReadonlySet<string> = new Set(themeOptions.map((option) => option.id));

export function isThemeId(value: unknown): value is string {
  return typeof value === "string" && THEME_IDS.has(value);
}

export type ThemePreference = { theme: string; updatedAt: string };
