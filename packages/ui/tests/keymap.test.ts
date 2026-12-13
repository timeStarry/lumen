import { describe, expect, it } from 'vitest';
import {
  ariaShortcut,
  displayShortcut,
  isOpenShortcut,
  KEYS,
  SHORTCUT_GROUPS,
} from '../src/keymap';

describe('platform-specific keyboard hints', () => {
  it('renders native chords in the settings table and in tooltips', () => {
    expect(displayShortcut('⌘ ⇧ C / ⌘ ⇧ V', false)).toBe('Ctrl+Shift+C / Ctrl+Shift+V');
    expect(displayShortcut(KEYS.trash, false)).toBe('Ctrl+Backspace');
    expect(displayShortcut('Meta+B Control+B', false)).toBe('Ctrl+B');
    expect(displayShortcut('收起图片库侧栏（⌘B）', false)).toBe('收起图片库侧栏（Ctrl+B）');
    expect(displayShortcut('⌘ ⇧ C / ⌘ ⇧ V', true)).toBe('⌘⇧C / ⌘⇧V');
    expect(displayShortcut('Ctrl+Shift+Z', true)).toBe('⌘⇧Z');
    expect(SHORTCUT_GROUPS.flatMap(({ rows }) => rows).some(([, keys]) => keys === KEYS.open)).toBe(
      true,
    );
  });
  it('gives assistive technology named modifiers and keys', () => {
    expect(ariaShortcut('⌘⇧E', false)).toBe('Control+Shift+E');
    expect(ariaShortcut('⌘⇧E', true)).toBe('Meta+Shift+E');
    expect(ariaShortcut('Meta+B Control+B', true)).toBe('Meta+B');
    expect(ariaShortcut('Esc', true)).toBe('Escape');
    expect(ariaShortcut(undefined)).toBeUndefined();
  });
  it('accepts the open key only with the system modifier', () => {
    const key = (ctrlKey: boolean, metaKey = false, altKey = false, shiftKey = false) =>
      isOpenShortcut({ key: 'O', ctrlKey, metaKey, altKey, shiftKey } as KeyboardEvent);
    expect(key(true)).toBe(true);
    expect(key(false, true)).toBe(true);
    expect(key(false)).toBe(false);
    expect(key(true, false, true)).toBe(false);
    expect(key(true, false, false, true)).toBe(false);
  });
});
