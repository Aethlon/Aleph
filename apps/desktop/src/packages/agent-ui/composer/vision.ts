/**
 * Local vision capability catalogue for the composer preflight.
 *
 * The provider list does not report image input yet, so this is deliberately
 * conservative: only models we can name are classified, everything else is
 * `unknown` and produces no warning. A warning that is wrong is worse than no
 * warning - the run itself still reports the provider's rejection.
 */
export type VisionSupport = 'vision' | 'text-only' | 'unknown';

const VISION_MODEL =
  /(gpt-4o|gpt-4\.1|gpt-4-turbo|gpt-4-vision|gpt-5|o3|o4|claude|gemini|grok|llava|pixtral|qwen.*(?:vl|vision)|internvl|minicpm-v)/i;

const TEXT_ONLY_MODEL =
  /(deepseek-(?:chat|reasoner|coder|r1|v3|v4)|glm-|kimi|qwen3-coder|minimax|codex-mini|text-embedding|davinci)/i;

export function modelVisionSupport(modelId: string | null | undefined): VisionSupport {
  const id = (modelId ?? '').trim();
  if (!id) return 'unknown';
  if (VISION_MODEL.test(id)) return 'vision';
  if (TEXT_ONLY_MODEL.test(id)) return 'text-only';
  return 'unknown';
}

/** Whether an attachment is an image the provider must accept as vision input. */
export function isImageAttachment(mediaType: string | undefined): boolean {
  return Boolean(mediaType && mediaType.trim().toLowerCase().startsWith('image/'));
}

/** The preflight condition: an image attached to a catalogued text-only model. */
export function shouldWarnVision(
  modelId: string | null | undefined,
  mediaTypes: readonly (string | undefined)[],
): boolean {
  return mediaTypes.some(isImageAttachment) && modelVisionSupport(modelId) === 'text-only';
}
