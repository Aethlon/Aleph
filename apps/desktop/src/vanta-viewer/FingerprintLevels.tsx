import type { FingerprintView as Levels } from '../lib/api/vantaViewer';

const LEVELS: { key: keyof Omit<Levels, 'has_behavior'>; label: string; meaning: string }[] = [
  { key: 'identity', label: 'identity', meaning: 'Name, kind, container, arity — a change makes it a different symbol' },
  { key: 'structure', label: 'structure', meaning: 'Declaration shape, body excluded' },
  { key: 'interface', label: 'interface', meaning: 'Params, return type, visibility, generics' },
  { key: 'dependency', label: 'dependency', meaning: 'Sorted set of names referenced or imported' },
  { key: 'behavior', label: 'behavior', meaning: 'Control flow and effect' },
];

/**
 * A symbol's five fingerprint levels, the inputs every propagation decision is
 * made from.
 *
 * Two things are stated rather than left implicit. A level at `0` means *not
 * computed*, not unchanged — and the classifier deliberately widens when it is
 * missing, because narrowing on absent data is the direction that loses
 * dependents. And `behavior` is the one that is often uncomputed: it is markedly
 * more expensive than the levels above it.
 */
export default function FingerprintLevels({ fingerprint }: { fingerprint: Levels }) {
  return (
    <dl className="mt-2.5 flex flex-col gap-1">
      {LEVELS.map((level) => {
        const value = fingerprint[level.key];
        const uncomputed = value === 0;
        return (
          <div key={level.key} className="flex items-baseline gap-2">
            <dt className="w-[62px] shrink-0 text-[10px] text-[var(--text-tertiary)]">{level.label}</dt>
            <dd className="font-mono text-[10px] text-[var(--text-main)]">
              {uncomputed ? '—' : value.toString(16).slice(0, 10)}
            </dd>
            <dd className="ml-auto text-right text-[9px] leading-[1.3] text-[var(--text-faint)]" title={level.meaning}>
              {uncomputed ? 'not computed' : 'recorded'}
            </dd>
          </div>
        );
      })}
      {!fingerprint.has_behavior && (
        <p className="mt-1 text-[9px] leading-[1.5] text-[var(--text-faint)]">
          Behavior is uncomputed, so a change to it is classified conservatively rather than assumed local.
        </p>
      )}
    </dl>
  );
}
