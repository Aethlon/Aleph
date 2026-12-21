import { PhosphorIcon } from '../../components/PhosphorIcon';
import { SparkleIcon } from '@phosphor-icons/react';
import { useFilteredSuggestions, useModelSuggestions } from './modelSuggestHook';

/** One-click model suggestions detected from the configured providers. */
export function ModelSuggestions({
  provider,
  model,
  onPick,
}: {
  provider: string;
  model: string;
  onPick: (provider: string, model: string) => void;
}) {
  const { suggestions, loading, error } = useModelSuggestions();
  const visible = useFilteredSuggestions(suggestions, provider, model);

  if (loading) {
    return <p className="haru-room-model-suggest-hint">Detecting available models…</p>;
  }
  if (visible.length === 0) {
    return error ? <p className="haru-room-model-suggest-hint">{error}</p> : null;
  }
  return (
    <div className="haru-room-model-suggest" aria-label="Suggested models">
      <span className="haru-room-model-suggest-title">
        <PhosphorIcon icon={SparkleIcon} size={12} strokeWidth={1.7} color="currentColor" />
        Suggested for you
      </span>
      <div className="haru-room-model-suggest-list">
        {visible.map((entry) => (
          <button
            key={`${entry.provider}:${entry.model}`}
            type="button"
            className="haru-room-model-suggest-chip"
            title={`Use ${entry.providerLabel} · ${entry.model}`}
            onClick={() => onPick(entry.provider, entry.model)}
          >
            <span className="haru-room-model-suggest-name">{entry.label}</span>
            <span className="haru-room-model-suggest-meta">
              {entry.providerLabel} · {entry.reason}
            </span>
          </button>
        ))}
      </div>
    </div>
  );
}
