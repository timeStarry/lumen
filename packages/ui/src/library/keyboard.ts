import { ratingStepDelta } from '../culling';
import { keyToColorLabel } from '../undo';
import type { createMarkActions } from './mark-actions';

type MarkActions = ReturnType<typeof createMarkActions>;

function markIntent(event: KeyboardEvent): ((actions: MarkActions) => void) | undefined {
  if (event.repeat || event.ctrlKey || event.metaKey || event.altKey) return;
  const key = event.key.toLowerCase();
  const step = ratingStepDelta(event);
  const color = keyToColorLabel(event.key);
  if (/^[0-5]$/.test(key)) return (a) => void a.markSelection({ rating: Number(key) }, true);
  if (step !== null) return (a) => void a.stepSelectionRating(step, true);
  if (color) return (a) => void a.toggleColor(color);
  if (!event.shiftKey && ['p', 'x', 'u'].includes(key)) {
    const flag = key === 'p' ? 'pick' : key === 'x' ? 'reject' : 'none';
    return (a) => void a.markSelection({ flag }, true);
  }
}

/** Keep an existing selection while scrolling, without silently modifying a photo
 * that neither the grid nor the inspector is showing. Batch actions have their own dock. */
export function guardOffscreenAction(
  event: KeyboardEvent,
  offscreen: () => boolean,
  notify: () => void,
) {
  const key = event.key.toLowerCase();
  const command =
    (event.ctrlKey || event.metaKey) &&
    (key === 'delete' || key === 'backspace' || (event.shiftKey && key === 'e'));
  if ((!command && !markIntent(event)) || !offscreen()) return false;
  event.preventDefault();
  if (!event.repeat) notify();
  return true;
}

/** Only reversible marks can wait for a pending full-filter selection. */
export function gridMarkShortcut(
  event: KeyboardEvent,
  actions: MarkActions,
  run: (action: () => void) => void,
): boolean {
  const intent = markIntent(event);
  if (!intent) return false;
  run(() => intent(actions));
  event.preventDefault();
  return true;
}

export function guardPendingSelection(
  event: KeyboardEvent,
  cancel: () => void,
  notify: () => void,
) {
  const modifier = event.ctrlKey || event.metaKey;
  if (event.key === 'Escape' || (modifier && event.key.toLowerCase() === 'z')) cancel();
  else if (modifier && ['delete', 'backspace', 'e'].includes(event.key.toLowerCase())) notify();
  else return false;
  event.preventDefault();
  return true;
}

/** The manager stays mounted below the overview, drawers and modal views.
 * A hidden selection must not receive a rating, export, or Trash command. */
export function allowsPhotoShortcuts(
  event: KeyboardEvent,
  state: {
    allLibraries: boolean;
    view: 'photos' | 'overview';
    drawer: boolean;
    contextMenu: boolean;
    changing?: boolean;
  },
): boolean {
  if (event.isComposing || state.drawer || state.contextMenu) return false;
  if (event.defaultPrevented || event.key === 'Process') return false;
  if (
    event.key === '?' ||
    ((event.ctrlKey || event.metaKey) && [',', 'b'].includes(event.key.toLowerCase()))
  )
    return true;
  if (state.allLibraries) return false;
  if (state.changing || state.view === 'overview')
    return (
      (event.ctrlKey || event.metaKey) && ['1', '2', '3', 'f'].includes(event.key.toLowerCase())
    );
  return true;
}

/** Cycle through the visible rail and folder tree together in the narrow drawer. */
export function focusDrawer(event: KeyboardEvent, rail?: HTMLElement) {
  const buttons = Array.from(
    rail?.parentElement?.querySelectorAll<HTMLElement>(
      '.manager-navigation button:enabled, .library-sidebar button:enabled, .library-sidebar input:enabled',
    ) ?? [],
  ).filter((el) => el.tabIndex >= 0 && el.offsetParent !== null);
  const first = buttons[0];
  const last = buttons[buttons.length - 1];
  const active = document.activeElement as HTMLElement;
  if (!buttons.includes(active) || active === (event.shiftKey ? first : last)) {
    event.preventDefault();
    (event.shiftKey ? last : first)?.focus();
  }
}

/** The first Escape clears an active search, the second returns to the grid. */
export function onSearchKey(
  event: KeyboardEvent & { currentTarget: HTMLInputElement },
  clear: () => void,
  focusResult: () => void,
) {
  if (event.isComposing || (event.key !== 'Escape' && event.key !== 'Enter')) return;
  event.preventDefault();
  event.stopPropagation();
  if (event.key === 'Escape' && event.currentTarget.value) clear();
  else focusResult();
}
