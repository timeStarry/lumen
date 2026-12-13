import { batch, createEffect, createMemo, createSignal } from 'solid-js';
import type { Library, Volume } from '../model';
import { destinationKey } from './review-state';
import { needsNetworkApproval, networkPath } from './scan-session';

interface TargetOptions {
  initialId: string;
  targets: () => readonly Library[];
  source: () => string;
  volumes: () => readonly Volume[];
  ready: () => boolean;
  volumeError: () => string;
  backup: () => string | undefined;
}

/** A restored ID is a requested binding. It must never become another library
 * just because the requested one is missing or hasn't finished loading. */
export function createImportAccess(options: TargetOptions) {
  const [targetId, setId] = createSignal(options.initialId);
  const [hold, setHold] = createSignal('');
  const [approvedTarget, setApprovedTarget] = createSignal('');
  const [approvedBackup, setApprovedBackup] = createSignal('');
  const selectedTarget = createMemo(() =>
    options.targets().find((library) => library.id === targetId()),
  );
  const unknownVolume = () => !options.ready() || !!options.volumeError();
  const mapped = (path?: string) => networkPath(path, options.volumes());
  const targetIsRemote = () => needsNetworkApproval(selectedTarget(), options.volumes());
  // A drive reassigned to a network mount must not inherit local approval.
  const targetKey = () => JSON.stringify([destinationKey(selectedTarget()), targetIsRemote()]);
  const backupKey = () => JSON.stringify([options.backup()?.trim(), mapped(options.backup())]);
  const needsBackupApproval = () =>
    !!options.backup() &&
    (unknownVolume() || mapped(options.backup())) &&
    approvedBackup() !== backupKey();
  const permitted = () =>
    !!selectedTarget() &&
    !needsBackupApproval() &&
    ((!unknownVolume() && !targetIsRemote()) || approvedTarget() === targetKey());
  const networkVolume = () =>
    unknownVolume() ||
    mapped(options.source()) ||
    mapped(selectedTarget()?.root) ||
    mapped(options.backup());
  const targetNotice = () =>
    hold() ||
    (targetId() && !selectedTarget() && options.targets().length
      ? '原定图片库不可用，请重新选择目标。'
      : '');

  createEffect(() => {
    if (targetId() || hold() || !options.ready()) return;
    const fallback = options
      .targets()
      .find((library) => !needsNetworkApproval(library, options.volumes()));
    if (fallback) setId(fallback.id);
  });

  function holdDestination(message: string) {
    batch(() => {
      setHold(message);
      setApprovedTarget('');
      setId('');
    });
  }
  function restore(id: string) {
    if (!id) {
      holdDestination('这个方案没有可用的目标，请选择图片库。');
      return;
    }
    batch(() => {
      setId(id);
      setHold('');
    });
  }
  function choose(id: string) {
    batch(() => {
      restore(id);
      setApprovedTarget(targetKey());
    });
  }
  function approveScan() {
    batch(() => {
      setApprovedBackup(backupKey());
      setApprovedTarget(targetKey());
    });
  }

  return {
    targetId,
    selectedTarget,
    targetIsRemote,
    targetNotice,
    holdDestination,
    restore,
    choose,
    approveScan,
    permitted,
    needsBackupApproval,
    unknownVolume,
    networkVolume,
  };
}
