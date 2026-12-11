import { describe, expect, it, vi } from 'vitest';
import { overUploadCap, splitByUploadCap, stageFile, stagePictureFromPath, stagedKind } from './stageHelper';

vi.mock('$lib/platform/files', () => ({
  importPastedImagePath: vi.fn(async (path: string) => {
    if (path.startsWith('/tmp/good-')) {
      return '/app/cache/picks/uuid/valid-image.png';
    }
    return null;
  }),
  localFileUrl: vi.fn(async (path: string) => `asset://localhost${path}`),
  attachmentSize: vi.fn(async (path: string) => (path.endsWith('.pdf') ? 100654 : 4096)),
}));

describe('stagePictureFromPath', () => {
  it('stages an imported picture with a renderable preview', async () => {
    const result = await stagePictureFromPath('/tmp/good-image.png');
    expect(result).toEqual({
      path: '/app/cache/picks/uuid/valid-image.png',
      name: 'valid-image.png',
      kind: 'image',
      preview: 'asset://localhost/app/cache/picks/uuid/valid-image.png',
      size: 4096,
    });
  });

  it('returns null when the path cannot be imported', async () => {
    const result = await stagePictureFromPath('/tmp/invalid-file.txt');
    expect(result).toBeNull();
  });
});

describe('stagedKind', () => {
  it('recognises pictures by extension, case-insensitively', () => {
    for (const path of ['/tmp/a.png', '/tmp/a.JPG', '/tmp/a.jpeg', '/tmp/a.gif', '/tmp/a.webp', '/tmp/a.avif', '/tmp/a.heic']) {
      expect(stagedKind(path)).toBe('image');
    }
  });

  it('recognises videos by extension', () => {
    for (const path of ['/tmp/a.mp4', '/tmp/a.m4v', '/tmp/a.MOV', '/tmp/a.webm', '/tmp/a.mkv', '/tmp/a.ogv']) {
      expect(stagedKind(path)).toBe('video');
    }
  });

  it('leaves anything else a plain file', () => {
    for (const path of ['/tmp/a.pdf', '/tmp/a.txt', '/tmp/a.zip']) {
      expect(stagedKind(path)).toBe('file');
    }
  });
});

describe('stageFile', () => {
  it('gives a video a preview URL the webview can draw', async () => {
    const result = await stageFile('/tmp/clip.mp4');
    expect(result).toEqual({
      path: '/tmp/clip.mp4',
      name: 'clip.mp4',
      kind: 'video',
      preview: 'asset://localhost/tmp/clip.mp4',
      size: 4096,
    });
  });

  it('leaves a plain file without a preview', async () => {
    const result = await stageFile('/tmp/report.pdf');
    expect(result.kind).toBe('file');
    expect(result.preview).toBeNull();
  });

  it('carries the byte size the preview card shows', async () => {
    const result = await stageFile('/tmp/report.pdf');
    expect(result.size).toBe(100654);
  });
});

describe('splitByUploadCap', () => {
  const item = (path: string, size: number | null) => ({ path, size });

  it('refuses a file larger than the chat cap and keeps the rest', () => {
    const { accepted, refused } = splitByUploadCap(
      [item('/cache/big.mov', 30_000_000), item('/cache/small.png', 1_024)],
      26_214_400
    );
    expect(refused.map((i) => i.path)).toEqual(['/cache/big.mov']);
    expect(accepted.map((i) => i.path)).toEqual(['/cache/small.png']);
  });

  it('accepts a file exactly at the cap', () => {
    expect(splitByUploadCap([item('/cache/fit.png', 26_214_400)], 26_214_400).refused).toEqual([]);
  });

  it('never refuses a file whose size or chat cap is unknown', () => {
    expect(splitByUploadCap([item('/cache/a.png', null)], 1).refused).toEqual([]);
    expect(splitByUploadCap([item('/cache/a.png', 5_000)], null).refused).toEqual([]);
    expect(splitByUploadCap([item('/cache/a.png', 5_000)], undefined).refused).toEqual([]);
  });

  it('overUploadCap is the single comparison splitByUploadCap uses', () => {
    expect(overUploadCap(11, 10)).toBe(true);
    expect(overUploadCap(10, 10)).toBe(false);
    expect(overUploadCap(9, 10)).toBe(false);
    expect(overUploadCap(null, 10)).toBe(false);
  });
});
