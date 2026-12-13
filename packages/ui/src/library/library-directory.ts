import { batch, createSignal } from 'solid-js';
import { errorMessage, type Library } from '../model';

/** A missing catalog response is not an empty library list. A failed refresh
 * retains the last usable directory. Discard results from superseded reads. */
export function createLibraryDirectory(options: {
  read: () => Promise<Library[]>;
  current: () => Library[];
  accept: (entries: Library[]) => void;
  error: (message: string) => void;
}) {
  const [failure, setFailure] = createSignal('');
  const [reading, setReading] = createSignal(false);
  let sequence = 0;
  async function reload() {
    const active = ++sequence;
    setReading(true);
    try {
      const entries = await options.read();
      if (sequence !== active) return;
      if (!Array.isArray(entries)) throw new Error('图片库列表的响应无效。');
      batch(() => {
        options.accept(entries);
        setFailure('');
      });
    } catch (error) {
      if (sequence !== active) return;
      const message = errorMessage(error);
      if (options.current().some((library) => !library.hidden)) options.error(message);
      else setFailure(message);
    } finally {
      if (sequence === active) setReading(false);
    }
  }
  return { reload, failure, reading };
}
