import { describe, expect, it } from 'vitest';
import { isImageAttachment, modelVisionSupport, shouldWarnVision } from '../vision';

describe('composer vision preflight', () => {
  it('classifies catalogued vision models', () => {
    expect(modelVisionSupport('gpt-4o')).toBe('vision');
    expect(modelVisionSupport('gpt-4.1-mini')).toBe('vision');
    expect(modelVisionSupport('claude-sonnet-4-20250514')).toBe('vision');
    expect(modelVisionSupport('gemini-2.5-pro')).toBe('vision');
  });

  it('classifies catalogued text-only models', () => {
    expect(modelVisionSupport('deepseek-chat')).toBe('text-only');
    expect(modelVisionSupport('deepseek-reasoner')).toBe('text-only');
    expect(modelVisionSupport('glm-5.3')).toBe('text-only');
    expect(modelVisionSupport('kimi-k3')).toBe('text-only');
    expect(modelVisionSupport('qwen3-coder:480b')).toBe('text-only');
  });

  it('stays silent for models it cannot name', () => {
    expect(modelVisionSupport('some-new-model')).toBe('unknown');
    expect(modelVisionSupport('')).toBe('unknown');
    expect(modelVisionSupport(undefined)).toBe('unknown');
  });

  it('recognises image attachments only', () => {
    expect(isImageAttachment('image/png')).toBe(true);
    expect(isImageAttachment('IMAGE/JPEG')).toBe(true);
    expect(isImageAttachment('text/plain')).toBe(false);
    expect(isImageAttachment(undefined)).toBe(false);
  });

  it('warns only for an image with a catalogued text-only model', () => {
    expect(shouldWarnVision('deepseek-chat', ['image/png'])).toBe(true);
    expect(shouldWarnVision('glm-5.3', ['image/png', 'text/plain'])).toBe(true);
    expect(shouldWarnVision('gpt-4o', ['image/png'])).toBe(false);
    expect(shouldWarnVision('some-new-model', ['image/png'])).toBe(false);
    expect(shouldWarnVision('deepseek-chat', ['text/plain'])).toBe(false);
    expect(shouldWarnVision('deepseek-chat', [])).toBe(false);
  });
});
