import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import {
  Attachment,
  AttachmentInfo,
  AttachmentPreview,
  AttachmentRemove,
  Attachments,
  attachmentsFromParts,
  formatAttachmentPrompt,
  isVisionMediaType,
  mediaTypeForFile,
  projectRelativePath,
  type AttachmentData,
} from '../attachments';

const file: AttachmentData = {
  id: 'C:/project/src/App.tsx',
  path: 'C:/project/src/App.tsx',
  filename: 'App.tsx',
  mediaType: 'text/plain',
  state: 'done',
};

describe('Attachments', () => {
  it('renders the file name and calls onRemove from the remove control', () => {
    const onRemove = vi.fn();
    render(
      <Attachments variant="inline">
        <Attachment data={file} onRemove={onRemove}>
          <AttachmentPreview />
          <AttachmentInfo />
          <AttachmentRemove />
        </Attachment>
      </Attachments>,
    );
    expect(screen.getByText('App.tsx')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /Remove attachment: App\.tsx/ }));
    expect(onRemove).toHaveBeenCalledTimes(1);
  });

  it('builds a prompt block the agent can act on', () => {
    expect(formatAttachmentPrompt([file], 'fix the header')).toBe(
      'Attached files (read these before you start):\n- C:/project/src/App.tsx\n\nfix the header',
    );
    expect(formatAttachmentPrompt([], 'plain')).toBe('plain');
  });

  it('separates vision images from files the agent must read', () => {
    const shot: AttachmentData = {
      id: 'assets/shot.png',
      path: 'assets/shot.png',
      filename: 'shot.png',
      mediaType: 'image/png',
      state: 'done',
    };
    expect(formatAttachmentPrompt([shot, file], 'match this')).toBe(
      [
        'Attached images (use vision, not text reads):',
        '- assets/shot.png',
        '',
        'Attached files (read these before you start):',
        '- C:/project/src/App.tsx',
        '',
        'match this',
      ].join('\n'),
    );
  });

  it('maps extensions to media types', () => {
    expect(mediaTypeForFile('shot.png')).toBe('image/png');
    expect(mediaTypeForFile('clip.mp4')).toBe('video/mp4');
    expect(mediaTypeForFile('lib.rs')).toBe('text/plain');
    expect(mediaTypeForFile('icon.svg')).toBe('image/svg+xml');
    expect(mediaTypeForFile('archive.bin')).toBe('application/octet-stream');
  });

  it('does not direct the agent to open unsupported images as text', () => {
    const bmp: AttachmentData = {
      id: 'assets/old.bmp',
      path: 'assets/old.bmp',
      filename: 'old.bmp',
      mediaType: 'image/bmp',
      state: 'done',
    };
    expect(formatAttachmentPrompt([bmp], 'look')).toBe(
      'Attached images (use vision, not text reads):\n- assets/old.bmp\n\nlook',
    );
    expect(isVisionMediaType('image/png')).toBe(true);
    expect(isVisionMediaType('image/bmp')).toBe(false);
  });

  it('stores project files relative to the root so worktrees resolve them', () => {
    expect(projectRelativePath('C:/project', 'C:\\project\\src\\App.tsx')).toBe('src/App.tsx');
    expect(projectRelativePath('C:/project/', 'C:/project/src/App.tsx')).toBe('src/App.tsx');
    expect(projectRelativePath('C:/project', 'C:/elsewhere/App.tsx')).toBeNull();
    expect(projectRelativePath(null, 'C:/elsewhere/App.tsx')).toBe('C:/elsewhere/App.tsx');
  });

  it('renders a thumbnail when a preview is available', () => {
    const shot: AttachmentData = {
      id: 'assets/shot.png',
      path: 'assets/shot.png',
      filename: 'shot.png',
      mediaType: 'image/png',
      state: 'done',
    };
    const { container } = render(
      <Attachments>
        <Attachment data={shot}>
          <AttachmentPreview src="data:image/png;base64,AAAA" />
          <AttachmentInfo showMediaType />
        </Attachment>
      </Attachments>,
    );
    expect(container.querySelector('img')).toHaveAttribute(
      'src',
      'data:image/png;base64,AAAA',
    );
  });

  it('reads attachment metadata projected into a chat turn', () => {
    expect(
      attachmentsFromParts({
        attachments: [
          { path: 'assets/shot.png', media_type: 'image/png' },
          { path: 'src\\App.tsx' },
          { path: '' },
          'nope',
        ],
      }),
    ).toEqual([
      {
        id: 'assets/shot.png',
        path: 'assets/shot.png',
        filename: 'shot.png',
        mediaType: 'image/png',
        state: 'done',
      },
      {
        id: 'src\\App.tsx',
        path: 'src\\App.tsx',
        filename: 'App.tsx',
        mediaType: 'text/plain',
        state: 'done',
      },
    ]);
    expect(attachmentsFromParts({})).toBeUndefined();
    expect(attachmentsFromParts(null)).toBeUndefined();
  });
});
