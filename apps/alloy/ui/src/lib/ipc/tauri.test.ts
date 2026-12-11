import { beforeEach, describe, expect, it, vi } from 'vitest';

const core = vi.hoisted(() => ({
  invoke: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: core.invoke,
  Channel: class Channel {
    onmessage: ((event: unknown) => void) | null = null;
  },
}));

import { TauriTransport } from './tauri.js';
import type { EngineCommand, EngineResponse } from '../generated/index.js';

const command = {
  action: 'SubscribeRoomList',
  params: { filter: null },
} as EngineCommand;

const response = {
  type: 'RoomListSubscribed',
  payload: { subscription_id: 's1' },
} as unknown as EngineResponse;

const commandsSent = () => core.invoke.mock.calls.map(([name]) => name);

describe('TauriTransport', () => {
  beforeEach(() => {
    core.invoke.mockReset();
  });

  it('registers the event channel before the first command reaches the engine', async () => {
    const registration = Promise.withResolvers<void>();
    core.invoke.mockImplementation((name: string) =>
      name === 'alloy_subscribe' ? registration.promise : Promise.resolve(response)
    );

    const transport = new TauriTransport();
    transport.subscribe(() => {});

    const pending = transport.invoke(command);
    await Promise.resolve();
    // The command waits for the channel: the engine must know where its diffs go first.
    expect(commandsSent()).toEqual(['alloy_subscribe']);

    registration.resolve();
    await expect(pending).resolves.toBe(response);
    expect(commandsSent()).toEqual(['alloy_subscribe', 'alloy_invoke']);
    expect(core.invoke.mock.calls[1]?.[1]).toEqual({ command });
  });

  it('registers the channel once, not per command', async () => {
    core.invoke.mockResolvedValue(response);
    const transport = new TauriTransport();
    transport.subscribe(() => {});

    await transport.invoke(command);
    await transport.invoke(command);

    expect(commandsSent().filter((name) => name === 'alloy_subscribe')).toHaveLength(1);
  });

  it('still sends commands when the subscription failed', async () => {
    core.invoke.mockImplementation((name: string) =>
      name === 'alloy_subscribe' ? Promise.reject(new Error('no backend')) : Promise.resolve(response)
    );
    const transport = new TauriTransport();
    transport.subscribe(() => {});

    await expect(transport.invoke(command)).resolves.toBe(response);
    expect(commandsSent()).toEqual(['alloy_subscribe', 'alloy_invoke']);
  });

  it('retries a failed subscription on the next command', async () => {
    core.invoke
      .mockRejectedValueOnce(new Error('no backend'))
      .mockResolvedValueOnce(response)
      .mockResolvedValueOnce(response);

    const transport = new TauriTransport();
    await transport.invoke(command);
    await transport.invoke(command);

    expect(commandsSent()).toEqual([
      'alloy_subscribe',
      'alloy_invoke',
      'alloy_subscribe',
      'alloy_invoke',
    ]);
  });
});