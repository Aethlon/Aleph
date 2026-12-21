import { useEffect, useState, useCallback } from 'react';
import { useStore } from '../../store';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  MagnifyingGlassIcon as Search01Icon,
  PlusIcon as PlusSignIcon,
  TrashIcon as Delete01Icon,
  PencilSimpleIcon as PencilEdit01Icon,
  CheckIcon as Tick01Icon,
  XIcon as Cancel01Icon,
  LightbulbIcon as Idea01Icon,
} from '@phosphor-icons/react';
import { motion, AnimatePresence } from 'framer-motion';
import { memoryApi } from '../../lib/api/memory';
import type { KnowledgeFact } from '../../lib/api/memory';
import { Loader } from '../../packages/motion';
import { ListOverflow, useBoundedList } from './boundedList';
import './memory.css';

export default function KnowledgeView() {
  const cdir = useStore((s) => s.currentDir);
  const [knowledgeFacts, setKnowledgeFacts] = useState<KnowledgeFact[]>([]);
  const [knowledgeLoading, setKnowledgeLoading] = useState(false);
  const fetchKnowledge = useCallback(async (dir: string) => {
    if (!dir) return;
    setKnowledgeLoading(true);
    try {
      const res = await memoryApi.getKnowledgeFacts(dir);
      setKnowledgeFacts(res || []);
    } catch (e) {
      console.error('Failed to fetch knowledge facts:', e);
    } finally {
      setKnowledgeLoading(false);
    }
  }, []);
  const deleteFact = useCallback(
    async (dir: string, key: string) => {
      try {
        await memoryApi.deleteFact(dir, key);
        await fetchKnowledge(dir);
      } catch (e) {
        console.error('Failed to delete fact:', e);
      }
    },
    [fetchKnowledge]
  );
  const [search, setSearch] = useState('');
  const [showAdd, setShowAdd] = useState(false);
  const [newKey, setNewKey] = useState('');
  const [newValue, setNewValue] = useState('');
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editKey, setEditKey] = useState('');
  const [editValue, setEditValue] = useState('');

  useEffect(() => {
    if (cdir) fetchKnowledge(cdir);
  }, [cdir, fetchKnowledge]);

  const handleAdd = async () => {
    if (!cdir || !newKey.trim() || !newValue.trim()) return;
    try {
      await memoryApi.storeFact(cdir, newKey.trim(), newValue.trim());
      setNewKey('');
      setNewValue('');
      setShowAdd(false);
      await fetchKnowledge(cdir);
    } catch (e) {
      console.error('Failed to store fact:', e);
    }
  };

  const handleUpdate = async (fact: (typeof knowledgeFacts)[0]) => {
    if (!cdir) return;
    try {
      await memoryApi.deleteFact(cdir, fact.key);
      await memoryApi.storeFact(cdir, editKey.trim() || fact.key, editValue.trim() || fact.value, fact.confidence, fact.source || undefined);
      setEditingId(null);
      await fetchKnowledge(cdir);
    } catch (e) {
      console.error('Failed to update fact:', e);
    }
  };

  const filtered = search.trim()
    ? knowledgeFacts.filter((f) => f.key.toLowerCase().includes(search.toLowerCase()) || f.value.toLowerCase().includes(search.toLowerCase()))
    : knowledgeFacts;
  const list = useBoundedList(filtered);

  return (
    /* The gutter and block gap come from `.haru-memory-body`; the search field is
       one `--row-h` tall, the fact cards are `--memory-card-gap` apart, and the
       confidence chip is the shell's `--badge-h`. */
    <div style={{ display: 'flex', flexDirection: 'column', gap: 'var(--memory-card-gap)', flex: 1, minHeight: 0 }}>
      {/* Search + Add Bar */}
      <div className="haru-memory-chips" style={{ flexWrap: 'nowrap' }}>
        <div className="haru-memory-search" style={{ flex: 1, minWidth: 0 }}>
          <span className="haru-memory-search-icon">
            <PhosphorIcon icon={Search01Icon} size={13} strokeWidth={1.8} />
          </span>
          <input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Search facts..."
            aria-label="Search stored facts"
            className="haru-memory-search-input"
          />
        </div>
        <button
          onClick={() => setShowAdd((v) => !v)}
          title="Add new fact"
          aria-expanded={showAdd}
          className="haru-memory-tool-btn"
          data-active={showAdd}
          style={{
            background: showAdd ? 'color-mix(in srgb, var(--warning) 15%, transparent)' : 'var(--overlay-hover)',
            color: showAdd ? 'var(--warning)' : 'var(--text-dim)',
            fontFamily: 'var(--font-sans)',
            fontSize: 'var(--font-2xs)',
            height: 'var(--row-h)',
            padding: '0 var(--row-pad-x)',
          }}
        >
          <PhosphorIcon icon={PlusSignIcon} size={13} strokeWidth={2} />
          <span>Add</span>
        </button>
      </div>

      {/* Add Form */}
      <AnimatePresence>
        {showAdd && (
          /* §5: the expand is a height transition at 0.18s, the same budget as
             the rest of the shell's content transitions. */
          <motion.div
            initial={{ opacity: 0, height: 0 }}
            animate={{ opacity: 1, height: 'auto' }}
            exit={{ opacity: 0, height: 0 }}
            transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
            style={{ overflow: 'hidden', flexShrink: 0 }}
          >
            <div
              className="haru-memory-card"
              style={{
                background: 'color-mix(in srgb, var(--warning) 6%, var(--bg-card))',
                gap: 'var(--row-gap)',
              }}
            >
              <input
                value={newKey}
                onChange={(e) => setNewKey(e.target.value)}
                placeholder="Key (e.g. jwt_expiry)"
                aria-label="Fact key"
                className="haru-memory-search-input"
                style={{ background: 'var(--bg-deep)', boxShadow: 'var(--dock-ring)', borderRadius: 'var(--row-radius)', padding: '0 var(--row-pad-x)', minHeight: 'var(--row-h)', fontFamily: 'var(--font-mono)', fontSize: 'var(--font-2xs)' }}
              />
              <input
                value={newValue}
                onChange={(e) => setNewValue(e.target.value)}
                placeholder="Value (e.g. JWT expires in 15 minutes)"
                aria-label="Fact value"
                className="haru-memory-search-input"
                style={{ background: 'var(--bg-deep)', boxShadow: 'var(--dock-ring)', borderRadius: 'var(--row-radius)', padding: '0 var(--row-pad-x)', minHeight: 'var(--row-h)', fontFamily: 'var(--font-mono)', fontSize: 'var(--font-2xs)' }}
              />
              <div className="haru-memory-chips" style={{ justifyContent: 'flex-end' }}>
                <button onClick={() => setShowAdd(false)} className="haru-memory-tool-btn" style={{ fontFamily: 'var(--font-sans)', fontSize: 'var(--font-2xs)', height: 'var(--row-h)', padding: '0 var(--row-pad-x)' }}>
                  Cancel
                </button>
                <button
                  onClick={handleAdd}
                  className="haru-memory-tool-btn"
                  style={{ background: 'color-mix(in srgb, var(--warning) 20%, transparent)', color: 'var(--warning)', fontFamily: 'var(--font-sans)', fontSize: 'var(--font-2xs)', height: 'var(--row-h)', padding: '0 var(--row-pad-x)' }}
                >
                  Save Fact
                </button>
              </div>
            </div>
          </motion.div>
        )}
      </AnimatePresence>

      {/* Loading state */}
      {knowledgeLoading && (
        <div className="haru-memory-loading">
          <Loader variant="dots" />
        </div>
      )}

      {/* Empty state: icon + one sentence (§5) */}
      {!knowledgeLoading && filtered.length === 0 && (
        <div className="haru-empty">
          <span className="haru-empty-icon">
            <PhosphorIcon icon={Idea01Icon} size={24} strokeWidth={1.5} />
          </span>
          <span className="haru-empty-sentence">
            {search ? 'No matching facts' : 'No memory yet'}
          </span>
          {!search && (
            <span className="haru-empty-hint">
              Run an agent to populate project memory.
            </span>
          )}
        </div>
      )}

      {/* Fact cards list */}
      <AnimatePresence>
        {list.visible.map((fact: KnowledgeFact) => (
          <motion.div
            key={fact.id}
            initial={{ opacity: 0, y: 4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, x: -10 }}
            transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
            className="haru-memory-card"
            data-selected={editingId === fact.id}
            style={editingId === fact.id ? { background: 'color-mix(in srgb, var(--warning) 6%, var(--bg-card))' } : undefined}
          >
            {editingId === fact.id ? (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 'var(--row-gap)' }}>
                <input
                  value={editKey}
                  onChange={(e) => setEditKey(e.target.value)}
                  placeholder="Key"
                  aria-label="Fact key"
                  className="haru-memory-search-input"
                  style={{ background: 'var(--bg-deep)', boxShadow: 'var(--dock-ring)', borderRadius: 'var(--row-radius)', padding: '0 var(--row-pad-x)', minHeight: 'var(--row-h)', fontFamily: 'var(--font-mono)', fontSize: 'var(--font-2xs)' }}
                />
                <input
                  value={editValue}
                  onChange={(e) => setEditValue(e.target.value)}
                  placeholder="Value"
                  aria-label="Fact value"
                  className="haru-memory-search-input"
                  style={{ background: 'var(--bg-deep)', boxShadow: 'var(--dock-ring)', borderRadius: 'var(--row-radius)', padding: '0 var(--row-pad-x)', minHeight: 'var(--row-h)', fontFamily: 'var(--font-mono)', fontSize: 'var(--font-2xs)' }}
                />
                <div className="haru-memory-chips" style={{ justifyContent: 'flex-end' }}>
                  <button
                    onClick={() => setEditingId(null)}
                    aria-label="Cancel editing this fact"
                    className="haru-memory-icon-btn"
                  >
                    <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={1.8} />
                  </button>
                  <button
                    onClick={() => handleUpdate(fact)}
                    aria-label="Save this fact"
                    className="haru-memory-icon-btn"
                    data-tone="warning"
                  >
                    <PhosphorIcon icon={Tick01Icon} size={12} strokeWidth={2} />
                  </button>
                </div>
              </div>
            ) : (
              <>
                {/* One row: key, confidence chip, actions — `.haru-memory-card-head`
                    is `--row-gap` on `--row-h`, so the key and its chip are on the
                    same baseline as the toolbar buttons above. */}
                <div className="haru-memory-card-head" style={{ alignItems: 'flex-start' }}>
                  <div className="haru-memory-chips" style={{ flexWrap: 'nowrap', minWidth: 0 }}>
                    <span className="haru-memory-card-title" style={{ fontFamily: 'var(--font-mono)', color: 'var(--accent-2, var(--info))' }}>
                      {fact.key}
                    </span>
                    <span
                      className="haru-memory-fact"
                      style={{
                        background: fact.confidence > 0.8 ? 'color-mix(in srgb, var(--success) 14%, transparent)' : fact.confidence > 0.5 ? 'color-mix(in srgb, var(--warning) 14%, transparent)' : 'color-mix(in srgb, var(--error) 14%, transparent)',
                        color: fact.confidence > 0.8 ? 'var(--success)' : fact.confidence > 0.5 ? 'var(--warning)' : 'var(--error)',
                      }}
                    >
                      {Math.round(fact.confidence * 100)}%
                    </span>
                  </div>

                  <div className="haru-memory-chips" style={{ flexWrap: 'nowrap' }}>
                    <button
                      onClick={() => {
                        setEditingId(fact.id);
                        setEditKey(fact.key);
                        setEditValue(fact.value);
                      }}
                      aria-label={`Edit ${fact.key}`}
                      title={`Edit ${fact.key}`}
                      className="haru-memory-icon-btn"
                    >
                      <PhosphorIcon icon={PencilEdit01Icon} size={12} strokeWidth={1.8} />
                    </button>
                    <button
                      onClick={() => cdir && deleteFact(cdir, fact.key)}
                      aria-label={`Delete ${fact.key}`}
                      title={`Delete ${fact.key}`}
                      className="haru-memory-icon-btn"
                      data-tone="error"
                    >
                      <PhosphorIcon icon={Delete01Icon} size={12} strokeWidth={1.8} />
                    </button>
                  </div>
                </div>

                <div className="haru-memory-card-body">
                  {fact.value}
                </div>

                {fact.source && (
                  <div className="haru-memory-card-meta">
                    Source: {fact.source}
                  </div>
                )}
              </>
            )}
          </motion.div>
        ))}
      </AnimatePresence>
      <ListOverflow hidden={list.hidden} onShowAll={list.showAll} />
    </div>
  );
}
