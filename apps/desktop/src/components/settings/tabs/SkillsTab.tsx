import { Fragment, useCallback, useEffect, useMemo, useState } from 'react';
import { useStore } from '../../../store';
import { listSkills, reloadSkills, type SkillInfo } from '../../../lib/api/skills';
import { invoke } from '@tauri-apps/api/core';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  CaretDownIcon as ArrowDown01Icon,
  ArrowClockwiseIcon as RefreshIcon,
  MagnifyingGlassIcon as Search01Icon,
} from '@phosphor-icons/react';
import { Section, F } from '../../../packages/settings/shared';
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '../../../components/ui/table';

/* -------------------------------------------------------------------------------
   Skills Tab - Skills registry + skill content viewer
   ------------------------------------------------------------------------------- */

interface SkillContent {
  content_block?: string;
  sibling_files?: string[];
}

function relativePath(filePath: string, dir: string): string {
  const normalized = filePath.replace(/\\/g, '/');
  const root = dir.replace(/\\/g, '/').replace(/\/$/, '');
  return root && normalized.startsWith(`${root}/`) ? normalized.slice(root.length + 1) : normalized;
}

export default function SkillsTab() {
  const currentDir = useStore((s) => s.currentDir);
  const [skills, setSkills] = useState<SkillInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState('');
  const [expanded, setExpanded] = useState<string | null>(null);
  const [skillContent, setSkillContent] = useState<SkillContent | null>(null);
  const [viewerLoading, setViewerLoading] = useState<string | null>(null);

  const dir = currentDir || '.';

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setSkills(await listSkills(dir));
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : 'Failed to load skills');
      setSkills([]);
    } finally {
      setLoading(false);
    }
  }, [dir]);

  useEffect(() => { load(); }, [load]);

  const handleReload = async () => {
    setLoading(true);
    setError(null);
    try {
      await reloadSkills(dir);
      setSkills(await listSkills(dir));
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : 'Failed to reload skills');
    } finally {
      setLoading(false);
    }
  };

  const handleViewSkill = async (name: string) => {
    setExpanded(expanded === name ? null : name);
    if (expanded === name) return;
    setViewerLoading(name);
    setSkillContent(null);
    try {
      const res = await invoke<SkillContent>('skill_load_cmd', { dir, name });
      setSkillContent(res);
    } catch (e: unknown) {
      setSkillContent({ content_block: `Failed to load skill: ${e instanceof Error ? e.message : String(e)}` });
    } finally {
      setViewerLoading(null);
    }
  };

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return skills;
    return skills.filter((s) => `${s.name} ${s.description}`.toLowerCase().includes(q));
  }, [skills, query]);

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 20, color: 'var(--text-main)', fontFamily: F.sans }}>
      <Section title="Skills">
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12, marginBottom: 10, flexWrap: 'wrap' }}>
          <label
            style={{
              display: 'inline-flex', alignItems: 'center', gap: 7, flex: '0 1 320px',
              height: 30, padding: '0 9px', borderRadius: 7,
              border: '1px solid var(--border-subtle)', background: 'transparent',
              color: 'var(--text-dim)',
            }}
          >
            <PhosphorIcon icon={Search01Icon} size={13} strokeWidth={1.7} color="currentColor" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Filter skills"
              aria-label="Filter skills"
              style={{
                flex: 1, minWidth: 0, border: 0, outline: 'none', background: 'transparent',
                color: 'var(--text-main)', fontFamily: F.sans, fontSize: 'var(--font-xs)',
              }}
            />
          </label>

          <div style={{ display: 'inline-flex', alignItems: 'center', gap: 10 }}>
            <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-faint)', fontFamily: F.mono }}>
              {loading
                ? 'loading...'
                : `${visible.length}/${skills.length} · ${skills.filter((s) => s.builtin).length} built-in`}
            </span>
            <button
              type="button"
              onClick={handleReload}
              disabled={loading}
              title="Reload skills"
              aria-label="Reload skills"
              style={{
                display: 'inline-flex', alignItems: 'center', gap: 6,
                height: 28, padding: '0 9px', border: 0, borderRadius: 7,
                background: 'transparent', color: 'var(--text-dim)',
                fontFamily: F.sans, fontSize: 'var(--font-xs)', cursor: loading ? 'default' : 'pointer',
                opacity: loading ? 0.55 : 1,
              }}
            >
              <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.7} color="currentColor" />
              Reload
            </button>
          </div>
        </div>

        {error && (
          <div style={{
            padding: '9px 12px', borderRadius: 6, fontSize: 'var(--font-xs)', marginBottom: 10,
            background: 'color-mix(in srgb, var(--error) 8%, transparent)',
            border: '1px solid color-mix(in srgb, var(--error) 25%, transparent)',
            color: 'var(--error)',
          }}>
            {error}
          </div>
        )}

        {!loading && skills.length === 0 && !error && (
          <div style={{ color: 'var(--text-muted)', fontSize: 'var(--font-sm)', fontFamily: F.sans }}>
            No skills found. Add a `SKILL.md` under `.haru/skills` or `.agents/skills`, then reload.
          </div>
        )}

        {visible.length > 0 && (
          <div className="haru-settings-table">
            <Table>
              <TableHeader>
                <TableRow className="haru-settings-head">
                  <TableHead>Skill</TableHead>
                  <TableHead className="haru-settings-source-col">Source</TableHead>
                  <TableHead aria-label="Expand" />
                </TableRow>
              </TableHeader>
              <TableBody>
                {visible.map((s) => {
                  const isOpen = expanded === s.name;
                  const source = s.source ?? (s.builtin ? 'builtin' : 'workspace');
                  return (
                    <Fragment key={s.name}>
                      <TableRow
                        key={s.name}
                        className="haru-settings-row"
                        onClick={() => void handleViewSkill(s.name)}
                        onKeyDown={(event) => {
                          if (event.key !== 'Enter' && event.key !== ' ') return;
                          event.preventDefault();
                          void handleViewSkill(s.name);
                        }}
                        tabIndex={0}
                        aria-expanded={isOpen}
                      >
                        <TableCell className="haru-settings-name-cell">
                          <span className="haru-settings-name">{s.name}</span>
                          <span className="haru-settings-desc">{s.description || 'No description'}</span>
                        </TableCell>
                        <TableCell>
                          <span className="haru-settings-tag" data-kind={source} title={s.trust}>
                            {source}
                          </span>
                          {s.shadows ? (
                            <span
                              className="haru-settings-tag"
                              data-kind="conflict"
                              title={`Does not replace higher-trust ${s.shadows}`}
                            >
                              shadows {s.shadows}
                            </span>
                          ) : null}
                          {s.user_invocable ? null : <span className="haru-settings-tag" data-kind="agent-only">agent only</span>}
                        </TableCell>
                        <TableCell className="haru-settings-chev">
                          <PhosphorIcon
                            icon={ArrowDown01Icon}
                            size={12}
                            strokeWidth={1.5}
                            color="var(--text-dim)"
                            style={isOpen ? { transform: 'rotate(180deg)', transition: 'transform 0.18s' } : { transition: 'transform 0.18s' }}
                          />
                        </TableCell>
                      </TableRow>
                      {isOpen && (
                        <TableRow key={`${s.name}-content`} className="haru-settings-detail-row">
                          <TableCell colSpan={3}>
                            <div style={{ padding: '4px 0 10px' }}>
                              <div className="haru-settings-detail-path">{relativePath(s.file_path, dir)}</div>
                              {viewerLoading === s.name ? (
                                <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.mono }}>
                                  Loading skill content...
                                </div>
                              ) : (
                                <pre className="haru-settings-pre">{skillContent?.content_block || 'No content.'}</pre>
                              )}
                              {!!skillContent?.sibling_files?.length && (
                                <div className="haru-settings-files">
                                  {skillContent.sibling_files.map((file) => (
                                    <span key={file}>{file}</span>
                                  ))}
                                </div>
                              )}
                            </div>
                          </TableCell>
                        </TableRow>
                      )}
                    </Fragment>
                  );
                })}
              </TableBody>
            </Table>
          </div>
        )}
      </Section>
    </div>
  );
}
