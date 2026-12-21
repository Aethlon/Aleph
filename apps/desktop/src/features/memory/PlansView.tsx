import { useEffect, useState, useCallback, useMemo, useRef } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { useStore } from '../../store';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  CheckSquareIcon as Task01Icon,
  CaretDownIcon as ArrowDown01Icon,
  CaretUpIcon as ArrowUp01Icon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import { memoryApi, Plan } from '../../lib/api/memory';
import { Loader } from '../../packages/motion';
import { ListOverflow, useBoundedList } from './boundedList';
import './memory.css';

/** One entry of a plan's JSON-encoded `steps` array; the step may carry any
 *  subset of these, hence every field optional. */
interface PlanStep {
  label?: string;
  kind?: string;
  description?: string;
}

export default function PlansView() {
  const cdir = useStore((s) => s.currentDir);
  const [plans, setPlans] = useState<Plan[]>([]);
  const [plansLoading, setPlansLoading] = useState(false);
  const [plansError, setPlansError] = useState<string | null>(null);
  const notifiedError = useRef<string | null>(null);
  const fetchPlans = useCallback(async (dir: string) => {
    if (!dir) return;
    setPlansLoading(true);
    try {
      const res = await memoryApi.getPlans(dir);
      setPlans(res || []);
      setPlansError(null);
      notifiedError.current = null;
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      setPlansError(`Could not load plans — ${detail}`);
      if (notifiedError.current !== detail) {
        notifiedError.current = detail;
        useStore.getState().addNotification(`Memory plans failed to load — ${detail}`, 'error');
      }
    } finally {
      setPlansLoading(false);
    }
  }, []);
  const [expanded, setExpanded] = useState<Set<string>>(new Set());

  useEffect(() => {
    if (cdir) fetchPlans(cdir);
  }, [cdir, fetchPlans]);

  // `plan.steps` is a JSON string - parse once per data change, not once per
  // render (the list re-renders on every expand toggle).
  const rows = useMemo(
    () => plans.map((plan) => {
      let steps: PlanStep[] = [];
      try {
        const parsed = JSON.parse(plan.steps);
        if (Array.isArray(parsed)) steps = parsed;
      } catch {
        // malformed steps payload - ignore
      }
      return { plan, steps };
    }),
    [plans],
  );
  const list = useBoundedList(rows);

  const toggleExpand = (id: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  if (plansLoading) {
    return (
      <div className="haru-memory-loading" style={{ flex: 1 }}>
        <Loader variant="dots" />
      </div>
    );
  }

  if (plansError) {
    return (
      /* `.haru-empty`: the sentence plus the one action that fixes it (§5). */
      <div className="haru-empty" style={{ flex: 1 }}>
        <span className="haru-empty-sentence" style={{ color: 'var(--error)' }}>{plansError}</span>
        <button onClick={() => cdir && fetchPlans(cdir)} className="haru-memory-tool-btn">
          <PhosphorIcon icon={RefreshIcon} size={11} strokeWidth={1.8} />
          Retry
        </button>
      </div>
    );
  }

  if (!plans.length) {
    return (
      <div className="haru-empty" style={{ flex: 1 }}>
        <span className="haru-empty-icon">
          <PhosphorIcon icon={Task01Icon} size={24} strokeWidth={1.5} />
        </span>
        <span className="haru-empty-sentence">No memory yet</span>
        <span className="haru-empty-hint">
          Run an agent to populate project memory.
        </span>
      </div>
    );
  }

  return (
    <div className="haru-memory-scroll-list">
      {list.visible.map(({ plan, steps }) => {
        const total = plan.success_count + plan.failure_count;
        const rate = total > 0 ? Math.round((plan.success_count / total) * 100) : 0;
        const isExpanded = expanded.has(plan.id);

        return (
          <motion.div
            key={plan.id}
            initial={{ opacity: 0, y: 4 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
            className="haru-memory-card"
            data-interactive={steps.length > 0}
            onClick={() => steps.length > 0 && toggleExpand(plan.id)}
          >
            {/* One row: the goal, the type chip, the risk chip, the chevron.
                `.haru-memory-card-head` is `--row-gap` on the card's own
                baseline, so the chips no longer sit on a line of their own below
                the goal. */}
            <div className="haru-memory-card-head">
              <span className="haru-memory-card-title">{plan.goal}</span>
              {steps.length > 0 && (
                <span
                  className="haru-row-icon"
                  style={{ transform: isExpanded ? 'rotate(180deg)' : undefined, transition: 'transform 0.14s var(--ease-out)' }}
                  aria-hidden="true"
                >
                  <PhosphorIcon icon={isExpanded ? ArrowUp01Icon : ArrowDown01Icon} size={12} strokeWidth={2} />
                </span>
              )}
            </div>

            <div className="haru-memory-chips">
              <span
                className="haru-memory-fact"
                style={{ background: 'color-mix(in srgb, var(--accent) 14%, transparent)', color: 'var(--accent)' }}
              >
                <PhosphorIcon icon={Task01Icon} size={10} strokeWidth={1.8} />
                {plan.task_type}
              </span>
              {plan.risk && (
                <span
                  className="haru-memory-fact"
                  style={{
                    background: plan.risk === 'high' ? 'color-mix(in srgb, var(--error) 14%, transparent)' : plan.risk === 'medium' ? 'color-mix(in srgb, var(--warning) 14%, transparent)' : 'color-mix(in srgb, var(--success) 14%, transparent)',
                    color: plan.risk === 'high' ? 'var(--error)' : plan.risk === 'medium' ? 'var(--warning)' : 'var(--success)',
                  }}
                >
                  {plan.risk} risk
                </span>
              )}
            </div>

            {/* Success/failure bar */}
            {total > 0 && (
              <div className="haru-memory-chips">
                <div style={{ flex: 1, height: 4, borderRadius: 2, background: 'var(--overlay-active)', overflow: 'hidden', display: 'flex' }}>
                  {plan.success_count > 0 && <motion.div initial={{ width: 0 }} animate={{ width: `${rate}%` }} transition={{ duration: 0.4 }} style={{ height: '100%', background: 'var(--success)', borderRadius: 2 }} />}
                  {plan.failure_count > 0 && <div style={{ flex: `${100 - rate}%`, height: '100%', background: 'color-mix(in srgb, var(--error) 40%, transparent)' }} />}
                </div>
                <span className="haru-memory-card-meta">{rate}% success</span>
                <span className="haru-memory-card-meta">({plan.success_count}/{total})</span>
              </div>
            )}

            {/* Steps (expandable) */}
            <AnimatePresence>
              {isExpanded && steps.length > 0 && (
                <motion.div
                  initial={{ opacity: 0, height: 0 }}
                  animate={{ opacity: 1, height: 'auto' }}
                  exit={{ opacity: 0, height: 0 }}
                  transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
                  style={{ overflow: 'hidden' }}
                >
                  {/* A top highlight, not a border: §1 keeps the shell
                      borderless, and this is the card's only divider. */}
                  <div
                    className="haru-memory-list"
                    style={{
                      marginTop: 'var(--row-gap)', paddingTop: 'var(--row-gap)',
                      boxShadow: '0 -0.5px 0 color-mix(in srgb, var(--text-main) 7%, transparent)',
                    }}
                  >
                    {steps.map((s, i) => (
                      <div
                        key={i}
                        className="haru-memory-conn"
                        data-clickable="false"
                        style={{ fontFamily: 'var(--font-sans)', fontSize: 'var(--font-2xs)' }}
                      >
                        <span className="haru-badge">{i + 1}</span>
                        <span>{s.label || s.kind || s.description || JSON.stringify(s).slice(0, 50)}</span>
                      </div>
                    ))}
                  </div>
                </motion.div>
              )}
            </AnimatePresence>
          </motion.div>
        );
      })}
      <ListOverflow hidden={list.hidden} onShowAll={list.showAll} />
    </div>
  );
}
