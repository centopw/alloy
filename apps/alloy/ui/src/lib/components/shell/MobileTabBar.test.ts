import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

/**
 * The phone tab bar carries the two destinations a phone has (Chats, Settings) plus the theme
 * switch the desktop rail also shows, spans the list card's width, and marks the active tab.
 */

const barSource = readFileSync(resolve(process.cwd(), 'src/lib/components/shell/MobileTabBar.svelte'), 'utf8');

import MobileTabBar from './MobileTabBar.svelte';

function render() {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const onchats = vi.fn();
  const onsettings = vi.fn();
  const component = mount(MobileTabBar, { target, props: { active: 'chats', onchats, onsettings, unread: 3 } });
  flushSync();
  return { target, component, onchats, onsettings };
}

describe('mobile tab bar', () => {
  it('carries both destinations and the theme switch, and announces the unread count', () => {
    const { target, component, onchats, onsettings } = render();
    const tabs = [...target.querySelectorAll('button')];
    expect(tabs).toHaveLength(3);
    expect(tabs.map((t) => t.querySelector('.label')?.textContent?.trim())).toEqual([
      'Chats',
      'Settings',
      'Theme',
    ]);
    // The visible label is the name; the count rides along as hidden context instead of an
    // aria-label that would override it (WCAG 2.5.3).
    expect(tabs[0].getAttribute('aria-label')).toBeNull();
    expect(tabs[0].querySelector('.sr-only')?.textContent?.trim()).toBe(', 3 unread');
    expect(tabs[0].getAttribute('aria-current')).toBe('page');
    expect(tabs[1].getAttribute('aria-current')).toBeNull();
    tabs[1].click();
    expect(onsettings).toHaveBeenCalled();
    tabs[0].click();
    expect(onchats).toHaveBeenCalled();
    unmount(component);
    target.remove();
  });

  it('names the Chats tab without a count when nothing is unread', () => {
    const target = document.createElement('div');
    document.body.appendChild(target);
    const component = mount(MobileTabBar, { target, props: { active: 'settings', onchats: vi.fn(), onsettings: vi.fn() } });
    flushSync();
    const tabs = [...target.querySelectorAll('button')];
    expect(tabs[0].getAttribute('aria-label')).toBeNull();
    expect(tabs[0].querySelector('.label')?.textContent?.trim()).toBe('Chats');
    expect(tabs[0].querySelector('.sr-only')).toBeNull();
    expect(tabs[1].getAttribute('aria-current')).toBe('page');
    unmount(component);
    target.remove();
  });

  it('caps the announced count at 99+', () => {
    const target = document.createElement('div');
    document.body.appendChild(target);
    const component = mount(MobileTabBar, { target, props: { active: 'chats', onchats: vi.fn(), onsettings: vi.fn(), unread: 250 } });
    flushSync();
    expect(target.querySelector('button .sr-only')?.textContent?.trim()).toBe(', 99+ unread');
    unmount(component);
    target.remove();
  });

  it('spans the list card and stretches its tabs evenly', () => {
    expect(barSource).toContain('width: 100%;');
    expect(barSource).toContain('flex: 1 1 0;');
    expect(barSource).not.toContain('width: fit-content;');
  });

  it('acknowledges a press without turning it into the selected state', () => {
    expect(barSource).toContain('.tab:active .glyph {');
    expect(barSource).toContain('.tab:active .label {');
  });
});
