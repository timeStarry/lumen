import { createSignal } from 'solid-js';
import type { WorkspaceSection } from './workspace';

/** A settings deep link only describes the active workspace. Keep the last settings
 * page in memory so reopening settings is convenient and reloading the grid is safe. */
export function createWorkspaceSection() {
  let lastSettings = location.hash.startsWith('#settings-') ? location.hash : '';
  const [section, setSection] = createSignal<WorkspaceSection>(
    lastSettings ? 'settings' : 'libraries',
  );
  function change(next: WorkspaceSection) {
    const url = new URL(location.href);
    const linked = url.hash.startsWith('#settings-');
    if (next !== 'settings' && linked) {
      lastSettings = url.hash;
      url.hash = '';
    } else if (next === 'settings' && !url.hash && lastSettings) {
      url.hash = lastSettings;
    }
    if (location.href !== url.href) history.replaceState(history.state, '', url.href);
    setSection(next);
  }
  return [section, change] as const;
}
