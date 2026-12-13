import { createEffect, createSignal, onCleanup } from 'solid-js';

import { describeScan } from './scan-presentation';
import type { PlanProgress } from './scan-session';

type Activity =
  | { phase: 'working'; message: string; fraction?: number }
  | { phase: 'review' | 'finished' | 'attention'; message: string; fraction?: never };

interface Indicators {
  visible: () => boolean;
  scanning: () => boolean;
  found: () => number;
  scanProgress?: () => PlanProgress | null | undefined;
  copying: () => boolean;
  progress: () => number | undefined;
  result: () => string | undefined;
  review: () => number | undefined;
  attention: () => boolean;
}

// One persistent Import workspace per management webview. No filesystem paths,
// credentials, or receipts leave its window. A finished job never forces navigation.
const [importActivity, setImportActivity] = createSignal<Activity>();
const [importNotice, setImportNotice] = createSignal<Activity>();
export { importActivity, importNotice };
export const dismissImportNotice = () => setImportNotice(undefined);

export function trackBackgroundImport(indicators: Indicators) {
  let pending = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  function report(value?: Activity) {
    setImportActivity(value);
    clearTimeout(timer);
    setImportNotice(value);
    if (value) timer = setTimeout(dismissImportNotice, 8000);
  }
  createEffect(() => {
    if (indicators.visible()) {
      pending = false;
      report();
      return;
    }
    if (indicators.copying() || indicators.scanning()) {
      pending = true;
      dismissImportNotice();
      if (indicators.copying()) {
        const fraction = indicators.progress();
        setImportActivity({
          phase: 'working',
          fraction,
          message:
            fraction === undefined ? '正在导入' : `正在导入 · ${Math.round(fraction * 100)}%`,
        });
      } else {
        const n = indicators.found();
        const scan = describeScan(indicators.scanProgress?.());
        const detail = scan.label || scan.catalog;
        const count = n ? `已发现 ${n} 项` : '';
        setImportActivity({
          phase: 'working',
          fraction: scan.fraction,
          message: [scan.title, detail, count].filter(Boolean).join(' · '),
        });
      }
      return;
    }
    if (!pending) return;
    const result = indicators.result();
    const count = indicators.review();
    const attention = indicators.attention();
    if (result || count != null || attention) {
      pending = false;
      report(
        attention
          ? { phase: 'attention', message: '导入有异常，请核对详情' }
          : result
            ? { phase: 'finished', message: result }
            : {
                phase: 'review',
                message: count ? `扫描完成 · ${count} 项待导入` : '扫描完成 · 请核对文件',
              },
      );
    } else {
      // A target can disappear while the user is in the library. An invalidated
      // plan has no result or review to display and must not leave a busy badge.
      pending = false;
      report();
    }
  });
  onCleanup(() => report());
}
