import { ImageIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';

/**
 * One compact preflight line when an image is attached to a model catalogued
 * as text-only. It never blocks sending: it only offers the model picker.
 */
export default function ImageModelWarning({
  modelId,
  onChooseModel,
}: {
  modelId?: string | null;
  onChooseModel: () => void;
}) {
  return (
    <div className="haw-composer-vision-warning" role="status">
      <PhosphorIcon icon={ImageIcon} size={12} strokeWidth={1.7} color="currentColor" />
      <span>{modelId || 'This model'} cannot read images.</span>
      <button type="button" onClick={onChooseModel}>
        Choose a vision model
      </button>
    </div>
  );
}
