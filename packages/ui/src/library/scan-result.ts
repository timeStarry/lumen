import type { Library, ScanResult } from '../model';

function missingDetail(result: ScanResult) {
  return result.missing ? `${result.missing} 个原文件缺失，已从列表隐藏` : '';
}

export function scanDetail(result: ScanResult) {
  if (result.cancelled) return `已取消，保留已索引 ${result.indexed} 项`;
  return [`索引 ${result.indexed} 项，跳过 ${result.skipped} 项`, missingDetail(result)]
    .filter(Boolean)
    .join('，');
}

function scanNotice(result: ScanResult, automatic?: Library) {
  if (automatic) {
    const changes = [
      result.indexed && `发现 ${result.indexed} 项更新`,
      result.moved && `${result.moved} 项移动`,
      missingDetail(result),
    ];
    return `自动同步：${automatic.name} ${changes.filter(Boolean).join('，')}。`;
  }
  if (result.cancelled)
    return `扫描已停止：已保留本次索引的 ${result.indexed} 项，可随时重新扫描继续。`;
  const details = [
    scanDetail(result),
    result.moved && `识别 ${result.moved} 张移动或改名的照片并保留标记`,
    result.errors.length && `${result.errors.length} 项异常`,
  ];
  return `扫描完成：${details.filter(Boolean).join('，')}。`;
}

export function createScanCompletion(port: {
  current: () => string | undefined;
  invalidate: () => void;
  refreshLibraries: () => Promise<void>;
  membershipChanged: () => void;
  loadFacets: (id: string) => Promise<void>;
  reload: (preserve: boolean) => Promise<void>;
  pregenerate: (library: Library) => void;
  notice: (message: string) => void;
}) {
  return async (library: Library, result: ScanResult, mode: 'manual' | 'auto') => {
    const automatic = mode === 'auto';
    const updated = result.indexed || result.moved;
    if (automatic && !updated && !result.missing) return;
    port.invalidate();
    await port.refreshLibraries();
    if (port.current() === library.id) {
      port.membershipChanged();
      void port.loadFacets(library.id);
      await port.reload(automatic);
    }
    // A deletion-only sync changes the grid without adding any preview work.
    if (!result.cancelled && (updated || !result.missing)) port.pregenerate(library);
    port.notice(scanNotice(result, automatic ? library : undefined));
  };
}
