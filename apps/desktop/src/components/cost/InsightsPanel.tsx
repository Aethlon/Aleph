// Insights - the one activity-rail surface that hosts the four "read the
// machine" panels.
//
// Each of these existed as an unreachable component before this host: the cost
// panel, the blast-radius panel, the branch switcher and the session rewind.
// They all answer a question about the CURRENT project, they all read the same
// directory, and they all want the full height of the sidebar. Giving each one
// its own rail icon would add four entries to a five-item rail, so they share
// one and switch with a segmented control - the same shape the memory panel
// already uses for its own sections (`features/memory/MemoryPanel.tsx`).
//
// Placement note: this lives beside `PanelChrome.tsx` because that file already
// established `components/cost/` as the home for chrome shared across the new
// surfaces. Nothing here is cost-specific.
//
// The segments are lazy-free on purpose: the sidebar panel is cheap, and
// keeping every panel mounted means switching back does not re-run four command
// batches. Each panel owns its own loading and error state.
import { useEffect, useMemo, useState } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import type { Icon as IconComponent } from '@phosphor-icons/react';
import {
  ArrowBendUpLeftIcon as ArrowTurnBackwardIcon,
  GitBranchIcon,
  GitForkIcon,
  MoneyIcon as Money01Icon,
  ArrowClockwiseIcon as Refresh01Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { harnessProjectThread, type HarnessTaskSection } from '../../lib/api/harness';
import { FONTS } from '../agentic/constants';
import ImpactPanel from '../impact/ImpactPanel';
import CostPanel from '../cost/CostPanel';
import BranchSwitcher from '../git/BranchSwitcher';
import SessionRewind from '../git/SessionRewind';
import { ErrorBlock, GhostButton, StateBlock } from './PanelChrome';
export type InsightTab = 'impact' | 'cost' | 'branches' | 'rewind';

interface Segment {
  id: InsightTab;
  label: string;
  icon: IconComponent;
  /** The rail's tooltip, and the sentence the empty state shows. */
  blurb: string;
}

const SEGMENTS: Segment[] = [
  {
    id: 'impact',
    label: 'Blast',
    icon: GitForkIcon,
    blurb: 'Name a symbol to see everything that has to be rechecked when it changes.',
  },
  {
    id: 'cost',
    label: 'Cost',
    icon: Money01Icon,
    blurb: 'Token and dollar spend for this project, with a ceiling you set.',
  },
  {
    id: 'branches',
    label: 'Branches',
    icon: GitBranchIcon,
    blurb: 'Switch or create a branch without typing git into a terminal.',
  },
  {
    id: 'rewind',
    label: 'Rewind',
    icon: ArrowTurnBackwardIcon,
    blurb: 'Put a file back the way it was before Haru changed it.',
  },
];

export interface InsightsPanelProps {
  /** Force a segment (used by the `haru:open-insights` event with a detail). */
  initialTab?: InsightTab;
  onClose?: () => void;
}

export default function InsightsPanel({ initialTab = 'impact', onClose }: InsightsPanelProps) {
  const projectPath = useHaruStore((s) => s.currentProject?.path);
  const openFile = useStore((s) => s.openFile);
  const [tab, setTab] = useState<InsightTab>(initialTab);
  const [epoch, setEpoch] = useState(0);

  useEffect(() => {
    setTab(initialTab);
  }, [initialTab]);

  const dir = projectPath ?? '';
  const active = SEGMENTS.find((s) => s.id === tab) ?? SEGMENTS[0];

  return (
    <div className="insights">
      <div className="insights-tabs" role="tablist" aria-label="Project insights">
        {SEGMENTS.map((segment) => (
          <button
            key={segment.id}
            type="button"
            role="tab"
            aria-selected={segment.id === tab}
            title={segment.label}
            className={`insights-tab${segment.id === tab ? ' active' : ''}`}
            onClick={() => setTab(segment.id)}
          >
            <PhosphorIcon icon={segment.icon} size={13} strokeWidth={1.6} color="currentColor" />
            <span>{segment.label}</span>
          </button>
        ))}
        <span style={{ flex: 1 }} />
        <button
          type="button"
          className="insights-tab"
          title="Reload this panel"
          onClick={() => setEpoch((n) => n + 1)}
        >
          <PhosphorIcon icon={Refresh01Icon} size={12} strokeWidth={1.6} color="currentColor" />
        </button>
        {onClose ? (
          <button type="button" className="insights-tab" title="Close this panel" onClick={onClose}>
            Close
          </button>
        ) : null}
      </div>

      <div className="insights-body" data-insight-tab={tab}>
        {!dir ? (
          <StateBlock
            icon={<PhosphorIcon icon={active.icon} size={22} strokeWidth={1.4} color="currentColor" />}
            sentence="Open a project first - these panels read that project's own data."
          />
        ) : tab === 'impact' ? (
          <ImpactPanel key={`impact-${epoch}`} dir={dir} onOpenFile={(path) => void openFile(path)} />
        ) : tab === 'cost' ? (
          <CostPanel key={`cost-${epoch}`} dir={dir} />
        ) : tab === 'branches' ? (
          <BranchSwitcher key={`branches-${epoch}`} dir={dir} />
        ) : (
          <RewindHost key={`rewind-${epoch}`} dir={dir} />
        )}
      </div>
    </div>
  );
}

/**
 * `SessionRewind` needs a session, and a session id is not something the rail
 * can know. So the host picks: the newest task section in this project, with the
 * rest one click away. A failed thread read is a real error state - silently
 * showing nothing would look like "this session has nothing to restore".
 */
function RewindHost({ dir }: { dir: string }) {
  const [sections, setSections] = useState<HarnessTaskSection[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [epoch, setEpoch] = useState(0);

  useEffect(() => {
    let live = true;
    void (async () => {
      try {
        const thread = await harnessProjectThread(dir);
        if (!live) return;
        setSections(thread);
        setError(null);
        setSelected((prev) =>
          prev && thread.some((t) => t.session_id === prev)
            ? prev
            : thread.length
              ? thread[thread.length - 1].session_id
              : null,
        );
      } catch (e) {
        if (!live) return;
        setSections([]);
        setError(e instanceof Error ? e.message : String(e));
      }
    })();
    return () => {
      live = false;
    };
  }, [dir, epoch]);

  const chosen = useMemo(
    () => sections?.find((s) => s.session_id === selected) ?? null,
    [sections, selected],
  );

  if (error) {
    return (
      <div style={{ padding: 12 }}>
        <ErrorBlock
          sentence="Could not read this project's sessions, so there is nothing to rewind."
          detail={error}
          onRetry={() => setEpoch((n) => n + 1)}
        />
      </div>
    );
  }

  if (!sections) {
    return (
      <div style={{ padding: 12, display: 'flex', gap: 6, alignItems: 'center' }}>
        <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-xs)', color: 'var(--text-dim)' }}>
          Reading sessions…
        </span>
      </div>
    );
  }

  if (sections.length === 0) {
    return (
      <StateBlock
        icon={<PhosphorIcon icon={ArrowTurnBackwardIcon} size={22} strokeWidth={1.4} color="currentColor" />}
        sentence="This project has no agent sessions yet, so there is nothing to rewind."
      />
    );
  }

  return (
    <div style={{ display: 'flex', flexDirection: 'column', minHeight: 0, flex: 1 }}>
      <div className="insights-session-list">
        {sections
          .slice()
          .reverse()
          .map((section) => (
            <button
              key={section.session_id}
              type="button"
              title={section.goal || section.session_id}
              aria-current={section.session_id === selected || undefined}
              className={`insights-session${section.session_id === selected ? ' active' : ''}`}
              onClick={() => setSelected(section.session_id)}
            >
              <span className="insights-session-goal">{section.goal || section.session_id}</span>
              <span className="insights-session-meta">
                {section.status} · {section.files_changed.length}{' '}
                {section.files_changed.length === 1 ? 'file' : 'files'}
              </span>
            </button>
          ))}
      </div>
      {chosen ? (
        <SessionRewind
          dir={dir}
          sessionId={chosen.session_id}
          sessionTitle={chosen.goal}
        />
      ) : (
        <div style={{ padding: 12 }}>
          <GhostButton title="Reload the session list" onClick={() => setEpoch((n) => n + 1)}>
            Reload sessions
          </GhostButton>
        </div>
      )}
    </div>
  );
}
