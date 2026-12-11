import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount } from 'svelte';

/** Counts its own evaluations: the encoder must be fetched when a ticket appears, not with the page. */
const qr = vi.hoisted(() => ({
  loads: 0,
  toString: vi.fn(),
}));

vi.mock('qrcode', () => {
  qr.loads += 1;
  return { toString: qr.toString };
});

import PairingOffer from './PairingOffer.svelte';

const SVG = '<svg xmlns="http://www.w3.org/2000/svg"><rect width="208" height="208"/></svg>';

function render(ticket: string | null) {
  return mount(PairingOffer, {
    target: document.body,
    props: { ticket, code: '4821', expiresAtMs: null },
  });
}

afterEach(() => {
  document.body.replaceChildren();
  qr.toString.mockReset();
});

describe('PairingOffer QR flow', () => {
  it('waits for a ticket before loading the encoder', () => {
    render(null);
    flushSync();
    expect(qr.loads).toBe(0);
    expect(document.querySelector('svg')).toBeNull();
  });

  it('loads the encoder on demand and renders the SVG it returns', async () => {
    qr.toString.mockResolvedValue(SVG);
    render('alloy-pair:ticket');

    await vi.waitFor(() => expect(document.querySelector('.qr svg')).not.toBeNull());
    expect(qr.loads).toBe(1);
    expect(qr.toString).toHaveBeenCalledWith('alloy-pair:ticket', {
      type: 'svg',
      margin: 2,
      width: 208,
      errorCorrectionLevel: 'M',
    });
  });

  it('reports a failed encode instead of an empty panel', async () => {
    qr.toString.mockRejectedValue(new Error('bad payload'));
    render('alloy-pair:ticket');

    await vi.waitFor(() => expect(document.querySelector('.qr-failure')).not.toBeNull());
    expect(document.querySelector('.qr svg')).toBeNull();
  });
});
