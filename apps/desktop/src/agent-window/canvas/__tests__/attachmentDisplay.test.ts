import { describe, expect, it } from 'vitest';
import { extractAttachmentDisplay } from '../attachmentDisplay';

describe('extractAttachmentDisplay', () => {
  it('strips attached images preamble and yields renderable AttachmentData entries', () => {
    const raw = [
      'Attached images (included with this message as vision inputs):',
      '- .haru/attachments/abc-pasted-img.png',
      '',
      'i would like it to be something like the attached image',
    ].join('\n');

    const parsed = extractAttachmentDisplay(raw);
    expect(parsed.text).toBe('i would like it to be something like the attached image');
    expect(parsed.attachments).toHaveLength(1);
    expect(parsed.attachments[0]).toMatchObject({
      filename: 'abc-pasted-img.png',
      path: '.haru/attachments/abc-pasted-img.png',
      mediaType: 'image/png',
    });
  });

  it('deduplicates against explicit attachments already attached on optimistic echoes', () => {
    const raw = 'Attached images (included with this message as vision inputs):\n- .haru/attachments/shot.jpg\n\nCheck this layout';
    const parsed = extractAttachmentDisplay(raw, [
      {
        id: 'att-1',
        path: '.haru/attachments/shot.jpg',
        filename: 'shot.jpg',
        mediaType: 'image/jpeg',
        state: 'done',
        previewUrl: 'data:image/jpeg;base64,AAA',
      },
    ]);

    expect(parsed.text).toBe('Check this layout');
    expect(parsed.attachments).toHaveLength(1);
    expect(parsed.attachments[0]?.previewUrl).toBe('data:image/jpeg;base64,AAA');
  });
});
