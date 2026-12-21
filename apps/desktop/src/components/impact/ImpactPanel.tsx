// Blast radius — "who uses this?" — the read side of
// `backend/src/indexer/impact_analyzer.rs`, which is 341 lines of analyzer with
// no caller a human could ever see.
//
// The question this answers is the one that makes an agentic editor safe: if
// Haru (or you) is about to change this symbol, what else has to be checked?
// The backend already computes the whole answer - direct dependents, the
// reverse-BFS closure, a risk score, strongly-connected-component membership —
// and threw it away. `lib/api/impact.ts` binds to it; `projectBlastRadius`
// folds it into the depth-ordered tree rendered here.
//
// The panel is deliberately explicit about the limits of that answer, because a
// blast radius that overstates its own completeness is worse than none:
//
//   - The closure is capped at `deps_traversal::MAX_IMPACT_DEPTH` hops, so a
//     deeper dependency is invisible. The footer says the depth it reached.
//   - It is only as fresh as the index. The header carries the indexer's own
//     state so a stale index cannot be mistaken for "nothing uses this".
//   - A symbol with no dependents is reported as "nothing in the index
//     references this", never as "safe to change".
//   - `risk_score` is unnormalised on the Rust side; the band it lands in is
//     this file's `riskLevel`, and the raw number is shown next to it so the
//     banding is falsifiable rather than magic.
import { useCallback, useEffect, useMemo, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningCircleIcon as Alert02Icon,
  CaretDownIcon as ArrowDown01Icon,
  ArrowUpRightIcon as ArrowUpRight01Icon,
  CopyIcon as Copy01Icon,
  FileSearchIcon,
  GitForkIcon,
  LinkIcon as Link02Icon,
  ArrowClockwiseIcon as Refresh01Icon,
  MagnifyingGlassIcon as Search01Icon,
  LinkBreakIcon as Unlink01Icon,
} from '@phosphor-icons/react';
import {
  classifyImpactError,
  describeBlastRadius,
  getImpactAnalysis,
  projectBlastRadius,
  riskLevel,
  type BlastRadius,
  type ImpactFailure,
  type ImpactResult,
} from '../../lib/api/impact';
import { FONTS } from '../agentic/constants';
import {
  Divider,
  EASE,
  ErrorBlock,
  GhostButton,
  PanelBody,
  PanelHeader,
  SectionLabel,
  StateBlock,
  type Tone,
} from '../cost/PanelChrome';

const RISK_TONE: Record<ReturnType<typeof riskLevel>, Tone> = {
  low: 'success',
  moderate: 'default',
  high: 'warning',
  severe: 'error',
};

const RISK_SENTENCE: Record<ReturnType<typeof riskLevel>, string> = {
  low: 'Low risk',
  moderate: 'Moderate risk',
  high: 'High risk',
  severe: 'Severe risk',
};

const NOT_INDEXED_SENTENCE =
  'The indexer has never seen this symbol. Run a workspace index, or check the spelling - an unindexed name is not a name nothing uses.';

interface ImpactState {
  symbol: string;
  filePath: string | null;
  result: ImpactResult | null;
  loading: boolean;
  error: string | null;
  failure: ImpactFailure | null;
}

const EMPTY: ImpactState = {
  symbol: '',
  filePath: null,
  result: null,
  loading: false,
  error: null,
  failure: null,
};

export interface ImpactPanelProps {
  dir: string;
  /** Symbol to analyse on mount. Also the default value of the query field. */
  symbol?: string;
  /**
   * File the symbol was resolved in. Always pass it when the caller knows it:
   * without it the backend resolves the name with `LIMIT 1`
   * (impact_analyzer.rs:239) and can pick the wrong file.
   */
  filePath?: string | null;
  onClose?: () => void;
  /** Jump to a file (1-based line) from a dependent row. */
  onOpenFile?: (path: string, line?: number) => void;
  /** Run the query as soon as the panel mounts. */
  autoRun?: boolean;
  /** How fresh the index is, when the host already knows. */
  indexedNote?: string | null;
}

export default function ImpactPanel({
  dir,
  symbol,
  filePath,
  onClose,
  onOpenFile,
  autoRun = true,
  indexedNote,
}: ImpactPanelProps) {
  const [draft, setDraft] = useState(symbol ?? '');
  const [state, setState] = useState<ImpactState>({
    ...EMPTY,
    symbol: symbol ?? '',
    filePath: filePath ?? null,
  });
  const [showDeps, setShowDeps] = useState(false);
  const [epoch, setEpoch] = useState(0);

  const run = useCallback(
    async (name: string, path: string | null) => {
      const trimmed = name.trim();
      if (!dir || !trimmed) {
        setState(EMPTY);
        return;
      }
      setState({ symbol: trimmed, filePath: path, result: null, loading: true, error: null, failure: null });
      try {
        const result = await getImpactAnalysis(dir, trimmed, path);
        setState({ symbol: trimmed, filePath: path, result, loading: false, error: null, failure: null });
      } catch (error) {
        const { failure, message } = classifyImpactError(error);
        setState({
          symbol: trimmed,
          filePath: path,
          result: null,
          loading: false,
          error: message,
          failure,
        });
      }
    },
    [dir],
  );

  useEffect(() => {
    if (!autoRun) return;
    void run(symbol ?? '', filePath ?? null);
    // Re-runs only when the host changes the target or asks for a refresh.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dir, symbol, filePath, autoRun, epoch]);

  const blast: BlastRadius = useMemo(
    () => projectBlastRadius(state.symbol, state.result, state.filePath),
    [state.symbol, state.result, state.filePath],
  );

  const submit = () => {
    setEpoch((n) => n + 1);
    void run(draft, state.filePath);
  };

  return (
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        minHeight: 0,
        height: '100%',
        background: 'var(--bg-surface)',
        color: 'var(--text-main)',
        fontFamily: FONTS.sans,
      }}
    >
      <PanelHeader
        title="Blast radius"
        subtitle="Who depends on this symbol, and how far the change travels."
        icon={GitForkIcon}
        actions={
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
            {state.symbol ? (
              <GhostButton title="Run the analysis again" onClick={submit} busy={state.loading}>
                <PhosphorIcon icon={Refresh01Icon} size={12} strokeWidth={1.7} color="currentColor" />
                Re-run
              </GhostButton>
            ) : null}
            {onClose ? (
              <GhostButton title="Close blast radius" onClick={onClose} tone="accent">
                Close
              </GhostButton>
            ) : null}
          </span>
        }
      />
      <Divider />

      <PanelBody>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            submit();
          }}
          style={{ display: 'flex', alignItems: 'center', gap: 6 }}
        >
          <span style={{ display: 'flex', color: 'var(--text-dim)', flex: '0 0 auto' }}>
            <PhosphorIcon icon={Search01Icon} size={13} strokeWidth={1.7} color="currentColor" />
          </span>
          <input
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            placeholder="Symbol name"
            aria-label="Symbol to analyse"
            spellCheck={false}
            style={{
              flex: 1,
              minWidth: 0,
              padding: '5px 8px',
              borderRadius: 7,
              border: 'none',
              boxShadow: 'inset 0 0 0 1px var(--border-subtle)',
              background: 'var(--bg-base)',
              color: 'var(--text-main)',
              fontFamily: FONTS.mono,
              fontSize: 'var(--font-xs)',
            }}
          />
          <GhostButton title="Analyse this symbol" tone="accent" onClick={submit} busy={state.loading}>
            Analyse
          </GhostButton>
        </form>

        {state.filePath ? (
          <span
            style={{
              fontFamily: FONTS.mono,
              fontSize: 'var(--font-3xs)',
              color: 'var(--text-dim)',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
            }}
            title={state.filePath}
          >
            resolved in {state.filePath}
          </span>
        ) : null}

        {indexedNote ? (
          <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>{indexedNote}</span>
        ) : null}

        {!state.symbol && !state.loading ? (
          <StateBlock
            icon={<PhosphorIcon icon={FileSearchIcon} size={22} strokeWidth={1.4} color="currentColor" />}
            sentence="Name a symbol to see everything that has to be rechecked when it changes."
          />
        ) : null}

        {state.error ? (
          <ErrorBlock
            sentence={state.failure === 'not-indexed' ? NOT_INDEXED_SENTENCE : 'Impact analysis failed.'}
            detail={state.error}
            tone={state.failure === 'not-indexed' ? 'warning' : 'error'}
            onRetry={submit}
          />
        ) : null}

        {state.loading ? (
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '6px 2px' }}>
            <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-xs)', color: 'var(--text-dim)' }}>
              Walking the dependency graph…
            </span>
          </div>
        ) : null}

        {state.result && !state.loading ? (
          <>
            <RiskHeader blast={blast} />

            {blast.inCycle ? (
              <div
                style={{
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 5,
                  padding: '9px 10px',
                  borderRadius: 8,
                  background: 'var(--overlay-hover)',
                  boxShadow: 'inset 0 0 0 1px color-mix(in oklch, var(--warning) 34%, transparent)',
                }}
              >
                <span
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    gap: 6,
                    fontFamily: FONTS.sans,
                    fontSize: 'var(--font-xs)',
                    color: 'var(--text-main)',
                    fontWeight: 600,
                  }}
                >
                  <span style={{ color: 'var(--warning)', display: 'flex' }}>
                    <PhosphorIcon icon={Alert02Icon} size={13} strokeWidth={1.7} color="currentColor" />
                  </span>
                  In a dependency cycle
                </span>
                <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', lineHeight: 1.45 }}>
                  It cannot be changed in isolation. These members form the same strongly-connected group, so a
                  change here ripples through all of them.
                </span>
                <span style={{ display: 'flex', flexWrap: 'wrap', gap: 4 }}>
                  {blast.cycleMembers.map((member) => (
                    <span
                      key={member}
                      style={{
                        fontFamily: FONTS.mono,
                        fontSize: 'var(--font-2xs)',
                        color: 'var(--text-main)',
                        padding: '1px 6px',
                        borderRadius: 5,
                        background: 'var(--overlay-active)',
                      }}
                    >
                      {member}
                    </span>
                  ))}
                </span>
              </div>
            ) : null}

            <Divider />
            <SectionLabel tone={RISK_TONE[blast.riskLevel]}>Blast radius</SectionLabel>
            <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-xs)', color: 'var(--text-main)', lineHeight: 1.5 }}>
              {describeBlastRadius(blast)}
            </span>

            {blast.isLeaf ? (
              <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-faint)', lineHeight: 1.45 }}>
                That is what the index knows, not a guarantee. Dynamic dispatch, reflection, and cross-repo calls
                are invisible to a static graph.
              </span>
            ) : null}

            {blast.groups.map((group) => (
              <DepthGroup key={group.depth} group={group} onOpenFile={onOpenFile} />
            ))}

            <Divider />
            <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <SectionLabel>What it depends on ({blast.directDeps.length})</SectionLabel>
              <GhostButton
                title={showDeps ? 'Hide the dependencies' : 'Show the dependencies'}
                onClick={() => setShowDeps((v) => !v)}
              >
                {showDeps ? 'Hide' : 'Show'}
              </GhostButton>
            </div>
            <AnimatePresence initial={false}>
              {showDeps ? (
                <motion.div
                  key="deps"
                  initial={{ opacity: 0, height: 0 }}
                  animate={{ opacity: 1, height: 'auto' }}
                  exit={{ opacity: 0, height: 0 }}
                  transition={{ duration: 0.2, ease: EASE }}
                  style={{ overflow: 'hidden' }}
                >
                  <DepList deps={blast.directDeps} onOpenFile={onOpenFile} />
                </motion.div>
              ) : null}
            </AnimatePresence>

            <Divider />
            <Limitations blast={blast} />
          </>
        ) : null}
      </PanelBody>
    </div>
  );
}

function RiskHeader({ blast }: { blast: BlastRadius }) {
  const tone = RISK_TONE[blast.riskLevel];
  const color =
    tone === 'error'
      ? 'var(--error)'
      : tone === 'warning'
        ? 'var(--warning)'
        : tone === 'success'
          ? 'var(--success)'
          : 'var(--text-dim)';
  return (
    <div
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 10,
        padding: '9px 10px',
        borderRadius: 8,
        background: 'var(--bg-base)',
      }}
    >
      <span style={{ display: 'flex', flexDirection: 'column', gap: 1, flex: 1, minWidth: 0 }}>
        <span
          style={{
            fontFamily: FONTS.mono,
            fontSize: 'var(--font-sm)',
            color: 'var(--text-main)',
            overflow: 'hidden',
            textOverflow: 'ellipsis',
            whiteSpace: 'nowrap',
          }}
          title={blast.symbol}
        >
          {blast.symbol}
        </span>
        <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)' }}>
          {blast.affectedFileCount} {blast.affectedFileCount === 1 ? 'file' : 'files'} affected
          {blast.maxDepth > 0 ? ` · ${blast.maxDepth} ${blast.maxDepth === 1 ? 'hop' : 'hops'}` : ''}
        </span>
      </span>
      <span
        title={`risk_score ${blast.riskScore.toFixed(2)} from the backend; banded locally because the Rust formula is unbounded`}
        style={{
          display: 'inline-flex',
          alignItems: 'center',
          gap: 5,
          fontFamily: FONTS.mono,
          fontSize: 'var(--font-2xs)',
          color,
          flex: '0 0 auto',
        }}
      >
        {RISK_SENTENCE[blast.riskLevel]}
        <span style={{ color: 'var(--text-faint)' }}>{blast.riskScore.toFixed(1)}</span>
      </span>
    </div>
  );
}

function DepthGroup({
  group,
  onOpenFile,
}: {
  group: BlastRadius['groups'][number];
  onOpenFile?: (path: string, line?: number) => void;
}) {
  return (
    <>
      <SectionLabel>
        {group.label} · {group.nodes.length}
      </SectionLabel>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
        {group.nodes.map((node) => (
          <div
            key={node.path}
            style={{
              display: 'flex',
              flexDirection: 'column',
              gap: 3,
              padding: '6px 8px',
              borderRadius: 7,
              background: 'var(--bg-base)',
            }}
          >
            <span style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <span style={{ color: 'var(--text-faint)', display: 'flex', flex: '0 0 auto' }}>
                <PhosphorIcon
                  icon={node.bucket === 'transitive' ? ArrowDown01Icon : Link02Icon}
                  size={12}
                  strokeWidth={1.7}
                  color="currentColor"
                />
              </span>
              <button
                type="button"
                onClick={() => onOpenFile?.(node.path)}
                disabled={!onOpenFile}
                title={node.path}
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  gap: 5,
                  flex: 1,
                  minWidth: 0,
                  background: 'transparent',
                  border: 'none',
                  padding: 0,
                  cursor: onOpenFile ? 'pointer' : 'default',
                  color: 'var(--text-main)',
                  fontFamily: FONTS.sans,
                  fontSize: 'var(--font-xs)',
                  textAlign: 'left',
                }}
              >
                <span
                  style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}
                >
                  {node.name}
                </span>
                <span
                  style={{
                    fontFamily: FONTS.mono,
                    fontSize: 'var(--font-3xs)',
                    color: 'var(--text-faint)',
                    overflow: 'hidden',
                    textOverflow: 'ellipsis',
                    whiteSpace: 'nowrap',
                    flex: 1,
                    minWidth: 0,
                  }}
                >
                  {node.path}
                </span>
              </button>
              {onOpenFile ? (
                <span style={{ color: 'var(--text-dim)', display: 'flex', flex: '0 0 auto' }}>
                  <PhosphorIcon icon={ArrowUpRight01Icon} size={12} strokeWidth={1.7} color="currentColor" />
                </span>
              ) : null}
            </span>

            {node.dependentSymbols.length ? (
              <span style={{ display: 'flex', flexWrap: 'wrap', gap: 4, paddingLeft: 18 }}>
                {node.dependentSymbols.slice(0, 8).map((name, i) => (
                  <span
                    key={`${name}-${i}`}
                    style={{
                      fontFamily: FONTS.mono,
                      fontSize: 'var(--font-3xs)',
                      color: 'var(--text-muted)',
                      padding: '0 5px',
                      borderRadius: 4,
                      background: 'var(--overlay-hover)',
                    }}
                  >
                    {name}
                  </span>
                ))}
                {node.dependentSymbols.length > 8 ? (
                  <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>
                    +{node.dependentSymbols.length - 8} more
                  </span>
                ) : null}
              </span>
            ) : node.affectedSymbols.length ? (
              <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', paddingLeft: 18 }}>
                reached through {node.affectedSymbols.slice(0, 4).join(', ')}
                {node.affectedSymbols.length > 4 ? `, +${node.affectedSymbols.length - 4} more` : ''}
              </span>
            ) : null}
          </div>
        ))}
      </div>
    </>
  );
}

function DepList({
  deps,
  onOpenFile,
}: {
  deps: BlastRadius['directDeps'];
  onOpenFile?: (path: string, line?: number) => void;
}) {
  if (deps.length === 0) {
    return (
      <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
        Nothing - this symbol calls no other indexed symbol.
      </span>
    );
  }
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
      {deps.map((dep, i) => (
        <button
          key={`${dep.file_path}:${dep.name}:${i}`}
          type="button"
          onClick={() => onOpenFile?.(dep.file_path, dep.line)}
          disabled={!onOpenFile}
          title={`${dep.file_path}:${dep.line} · ${dep.kind}`}
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: 6,
            padding: '4px 7px',
            borderRadius: 6,
            border: 'none',
            background: 'var(--bg-base)',
            color: 'var(--text-main)',
            cursor: onOpenFile ? 'pointer' : 'default',
            fontFamily: FONTS.mono,
            fontSize: 'var(--font-2xs)',
            textAlign: 'left',
          }}
        >
          <span style={{ color: 'var(--text-faint)', display: 'flex', flex: '0 0 auto' }}>
            <PhosphorIcon icon={ArrowDown01Icon} size={11} strokeWidth={1.7} color="currentColor" />
          </span>
          <span style={{ flex: '0 0 auto' }}>{dep.name}</span>
          <span
            style={{
              color: 'var(--text-faint)',
              flex: 1,
              minWidth: 0,
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
            }}
          >
            {dep.file_path}:{dep.line}
          </span>
        </button>
      ))}
    </div>
  );
}

function Limitations({ blast }: { blast: BlastRadius }) {
  return (
    <span style={{ display: 'flex', flexDirection: 'column', gap: 5 }}>
      <SectionLabel>What this does not know</SectionLabel>
      <span style={{ display: 'flex', alignItems: 'flex-start', gap: 6 }}>
        <span style={{ color: 'var(--text-faint)', display: 'flex', paddingTop: 1, flex: '0 0 auto' }}>
          <PhosphorIcon icon={Unlink01Icon} size={11} strokeWidth={1.7} color="currentColor" />
        </span>
        <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', lineHeight: 1.45 }}>
          The graph is capped at {blast.maxDepth} {blast.maxDepth === 1 ? 'hop' : 'hops'} and is only as fresh
          as the last index. Runtime lookups and cross-repo calls never appear here.
        </span>
      </span>
      <span style={{ display: 'flex', alignItems: 'flex-start', gap: 6 }}>
        <span style={{ color: 'var(--text-faint)', display: 'flex', paddingTop: 1, flex: '0 0 auto' }}>
          <PhosphorIcon icon={Copy01Icon} size={11} strokeWidth={1.7} color="currentColor" />
        </span>
        <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', lineHeight: 1.45 }}>
          Change it, then run the project&apos;s own check. This narrows what to read - it does not verify
          anything compiles.
        </span>
      </span>
    </span>
  );
}
