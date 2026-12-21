import { PhosphorIcon } from '../PhosphorIcon';
import {
  FolderIcon as Folder01Icon,
  FolderOpenIcon,
  FolderIcon as FolderCodeIcon,
  FolderIcon as FolderGitIcon,
  FolderIcon as FolderCogIcon,
  FileCodeIcon,
  FileCodeIcon as FileBracesIcon,
  FileCodeIcon as FileTerminalIcon,
  FileIcon as FileDatabaseIcon,
  FileImageIcon,
  FileVideoIcon,
  FileAudioIcon,
  FileZipIcon,
  FileLockIcon as FileLockedIcon,
  FileIcon as File01Icon,
  FileIcon as FileCogIcon,
  FileHtmlIcon as HtmlFile01Icon,
  FileCssIcon as CssFile01Icon,
  FolderIcon as FolderArchiveIcon,
} from '@phosphor-icons/react';

/**
 * The hexes below are a theme-independent data palette: the hue encodes which
 * language/role a row is, so it must stay put across all 16 themes. They are
 * never painted raw, though - every hue is handed through `glyph()`, which
 * mixes it toward the theme's far pole (white on dark, black on light) so the
 * glyph clears 3:1 against --bg-surface everywhere. See --glyph-keep /
 * --glyph-shift-to in tokens.css for the two values.
 */
function glyph(hue: string): string {
  return `color-mix(in oklch, ${hue} var(--glyph-keep), var(--glyph-shift-to))`;
}

/* ─── Folder Color Logic ─── */
function getFolderColor(name: string): string {
  const lower = name.toLowerCase();
  if (['src', 'source', 'lib', 'libraries'].includes(lower)) return '#a855f7';
  if (['components', 'views', 'layouts', 'pages', 'screens'].includes(lower)) return '#ec4899';
  if (['build', 'dist', 'target', 'out', 'release', 'debug', 'output'].includes(lower)) return '#f59e0b';
  if (['gradle', 'config', 'configs', 'settings', 'conf'].includes(lower)) return '#0284c7';
  if (['node_modules', 'packages', 'vendor', 'deps', 'dependencies'].includes(lower)) return '#22c55e';
  if (['.git', 'git', '.github'].includes(lower)) return '#f97316';
  if (['test', 'tests', '__tests__', 'spec', 'specs'].includes(lower)) return '#facc15';
  if (['assets', 'static', 'public', 'resources', 'res'].includes(lower)) return '#06b6d4';
  if (['docs', 'documentation', 'doc'].includes(lower)) return '#60a5fa';
  return '#818cf8';
}

function getFolderIcon(name: string): typeof Folder01Icon {
  const lower = name.toLowerCase();
  if (['src', 'source', 'lib', 'components', 'views', 'layouts', 'pages'].includes(lower)) return FolderCodeIcon;
  if (['.git', 'git', '.github'].includes(lower)) return FolderGitIcon;
  if (['build', 'dist', 'target', 'out', 'release', 'debug'].includes(lower)) return FolderArchiveIcon;
  if (['config', 'configs', 'settings', 'gradle', 'conf'].includes(lower)) return FolderCogIcon;
  return Folder01Icon;
}

export function MaterialFolderIcon({ name, expanded }: { name: string; expanded: boolean }) {
  const color = getFolderColor(name);
  const ClosedIcon = getFolderIcon(name);
  const OpenIcon = expanded && ClosedIcon === Folder01Icon ? FolderOpenIcon : ClosedIcon;

  return (
    <PhosphorIcon
      icon={expanded ? OpenIcon : ClosedIcon}
      size={18}
      color={glyph(color)}
      strokeWidth={1.5}
      style={{ flexShrink: 0 }}
    />
  );
}

/* ─── File Icon + Color Logic ─── */
type FileIconDef = { icon: typeof File01Icon; color: string };

function getFileIconDef(name: string): FileIconDef {
  const lower = name.toLowerCase();
  const ext = lower.split('.').pop() ?? '';

  // Exact filename overrides
  if (lower === 'package.json' || lower === 'package-lock.json') return { icon: FileBracesIcon, color: '#22c55e' };
  if (lower === 'cargo.toml' || lower === 'cargo.lock') return { icon: FileCodeIcon, color: '#f97316' };
  if (lower === 'build.gradle' || lower === 'settings.gradle') return { icon: FileCogIcon, color: '#0284c7' };
  if (lower === 'dockerfile' || lower === '.dockerignore') return { icon: FileTerminalIcon, color: '#0284c7' };
  if (lower === '.gitignore' || lower === '.gitmodules') return { icon: File01Icon, color: '#f97316' };
  if (lower === '.env' || lower.startsWith('.env.')) return { icon: FileLockedIcon, color: '#facc15' };
  if (lower === 'readme.md' || lower === 'readme.txt') return { icon: File01Icon, color: '#60a5fa' };

  // Extension map
  switch (ext) {
    // Systems
    case 'rs':       return { icon: FileCodeIcon, color: '#f97316' };
    case 'c':
    case 'h':        return { icon: FileCodeIcon, color: '#3b82f6' };
    case 'cpp':
    case 'hpp':
    case 'cc':       return { icon: FileCodeIcon, color: '#60a5fa' };
    case 'cs':       return { icon: FileCodeIcon, color: '#a855f7' };
    case 'go':       return { icon: FileCodeIcon, color: '#06b6d4' };
    // JVM
    case 'java':
    case 'jar':
    case 'class':    return { icon: FileCodeIcon, color: '#f59e0b' };
    case 'kt':
    case 'kts':      return { icon: FileCodeIcon, color: '#c084fc' };
    case 'scala':    return { icon: FileCodeIcon, color: '#ef4444' };
    case 'gradle':   return { icon: FileCogIcon, color: '#0284c7' };
    // Web
    case 'ts':       return { icon: FileCodeIcon, color: '#38bdf8' };
    case 'tsx':      return { icon: FileCodeIcon, color: '#38bdf8' };
    case 'js':
    case 'mjs':
    case 'cjs':      return { icon: FileCodeIcon, color: '#facc15' };
    case 'jsx':      return { icon: FileCodeIcon, color: '#facc15' };
    case 'html':
    case 'htm':      return { icon: HtmlFile01Icon, color: '#ef4444' };
    case 'css':      return { icon: CssFile01Icon, color: '#c084fc' };
    case 'scss':
    case 'sass':     return { icon: CssFile01Icon, color: '#ec4899' };
    // Scripting
    case 'py':       return { icon: FileCodeIcon, color: '#38bdf8' };
    case 'rb':       return { icon: FileCodeIcon, color: '#ef4444' };
    case 'php':      return { icon: FileCodeIcon, color: '#818cf8' };
    case 'lua':      return { icon: FileCodeIcon, color: '#818cf8' };
    case 'swift':    return { icon: FileCodeIcon, color: '#f97316' };
    case 'sh':
    case 'bash':
    case 'zsh':
    case 'ps1':      return { icon: FileTerminalIcon, color: '#4ade80' };
    // Data & Config
    case 'json':     return { icon: FileBracesIcon, color: '#22c55e' };
    case 'yaml':
    case 'yml':      return { icon: FileBracesIcon, color: '#22c55e' };
    case 'toml':     return { icon: FileBracesIcon, color: '#22c55e' };
    case 'xml':      return { icon: FileBracesIcon, color: '#f59e0b' };
    case 'properties': return { icon: FileCogIcon, color: '#94a3b8' };
    case 'sql':      return { icon: FileDatabaseIcon, color: '#a855f7' };
    // Docs
    case 'md':
    case 'markdown': return { icon: File01Icon, color: '#60a5fa' };
    case 'txt':
    case 'log':      return { icon: File01Icon, color: '#94a3b8' };
    // Assets
    case 'png':
    case 'jpg':
    case 'jpeg':
    case 'gif':
    case 'webp':
    case 'svg':
    case 'ico':      return { icon: FileImageIcon, color: '#ec4899' };
    case 'mp4':
    case 'mov':
    case 'avi':
    case 'webm':     return { icon: FileVideoIcon, color: '#c084fc' };
    case 'mp3':
    case 'wav':
    case 'ogg':      return { icon: FileAudioIcon, color: '#c084fc' };
    // Archives
    case 'zip':
    case 'tar':
    case 'gz':
    case 'rar':
    case '7z':       return { icon: FileZipIcon, color: '#f59e0b' };
    case 'lock':     return { icon: FileLockedIcon, color: '#64748b' };
    default:         return { icon: File01Icon, color: '#94a3b8' };
  }
}

export function MaterialFileIcon({ name }: { name: string }) {
  const { icon, color } = getFileIconDef(name);
  return (
    <PhosphorIcon
      icon={icon}
      size={18}
      color={glyph(color)}
      strokeWidth={1.5}
      style={{ flexShrink: 0 }}
    />
  );
}
