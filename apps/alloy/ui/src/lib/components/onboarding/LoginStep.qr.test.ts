import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount } from 'svelte';
import type { LoginStepDto } from '$lib/generated/index.js';

/**
 * The QR encoder must be fetched on demand, not with the page: the module factory counts its own
 * evaluations, so a step that shows no QR proves nothing loaded it.
 */
const qr = vi.hoisted(() => ({
  loads: 0,
  toDataURL: vi.fn(),
}));

vi.mock('qrcode', () => {
  qr.loads += 1;
  return { toDataURL: qr.toDataURL };
});

import LoginStep from './LoginStep.svelte';

function render(step: LoginStepDto) {
  return mount(LoginStep, {
    target: document.body,
    props: {
      step,
      networkName: 'Telegram',
      busy: false,
      error: null,
      onsubmit: () => {},
      onswitch: () => {},
      oncancel: () => {},
      onretry: () => {},
      onback: () => {},
    },
  });
}

const qrStep = (): LoginStepDto => ({
  type: 'qr',
  payload: 'tg://login?token=abc',
  expires_at: Date.now() + 120_000,
});

afterEach(() => {
  document.body.replaceChildren();
  qr.toDataURL.mockReset();
});

describe('LoginStep QR flow', () => {
  it('does not load the encoder for a step that shows no QR', () => {
    render({ type: 'phone_number' });
    flushSync();
    expect(qr.loads).toBe(0);
  });

  it('loads the encoder on demand and renders the QR it returns', async () => {
    qr.toDataURL.mockResolvedValue('data:image/png;base64,QR');
    render(qrStep());

    await vi.waitFor(() => expect(document.querySelector('img')).not.toBeNull());
    const img = document.querySelector<HTMLImageElement>('img')!;
    expect(img.getAttribute('src')).toBe('data:image/png;base64,QR');
    expect(qr.loads).toBe(1);
    expect(qr.toDataURL).toHaveBeenCalledWith('tg://login?token=abc', {
      margin: 1,
      width: 216,
      errorCorrectionLevel: 'M',
    });
  });

  it('shows the failure in place of the picture when the encoder rejects', async () => {
    qr.toDataURL.mockRejectedValue(new Error('no canvas'));
    render(qrStep());

    await vi.waitFor(() => expect(document.querySelector('[role="alert"]')).not.toBeNull());
    expect(document.querySelector('img')).toBeNull();
  });
});
