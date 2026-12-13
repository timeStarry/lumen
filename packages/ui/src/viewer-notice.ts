import { createSignal, onCleanup, untrack } from 'solid-js';

interface NoticeAction {
  label: string;
  onClick: () => void;
}

export function createViewerNotice() {
  const [current, setCurrent] = createSignal<{ message: string; action?: NoticeAction }>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  function clear() {
    clearTimeout(timer);
    setCurrent(undefined);
  }
  function pause() {
    clearTimeout(timer);
  }
  function resume() {
    pause();
    if (!disposed && untrack(current)) timer = setTimeout(clear, 3600);
  }
  function show(message: string, action?: NoticeAction) {
    if (disposed) return;
    if (!message) return clear();
    setCurrent({ message, action });
    resume();
  }
  onCleanup(() => {
    disposed = true;
    pause();
  });
  return { current, clear, show, pause, resume };
}
