import { For, Show, createMemo, createSignal, onMount } from 'solid-js';
import {
  broadcastAiPacksChanged,
  chooseModelFile,
  chooseRuntimeFile,
  chooseSkillExportPath,
  desktop,
  execute,
  exportCliSkill,
  getCliStatus,
  installCliToPath,
  probeCli,
  uninstallCliFromPath,
  type AiPackCategory,
  type AiPacksSnapshot,
  type AiPackView,
  type CliProbeResult,
  type CliStatus,
} from '../api';
import { bytes, errorMessage } from '../model';
import { Badge, Banner, Button, Group, IconButton, ListRow } from '../ui';
import './AiWorkspaceSection.css';

export default function AiWorkspaceSection() {
  const [cli, setCli] = createSignal<CliStatus | null>(null);
  const [packs, setPacks] = createSignal<AiPacksSnapshot | null>(null);
  const [probe, setProbe] = createSignal<CliProbeResult | null>(null);
  const [busyKey, setBusyKey] = createSignal<string>('');
  const [notice, setNotice] = createSignal<{ tone: 'info' | 'ok' | 'err'; text: string } | null>(
    null,
  );

  const cmdName = () => cli()?.command_prefix || cli()?.command_name || 'lumen-cli';
  const registered = () => cli()?.path_registered ?? cli()?.on_path ?? false;
  const reviewBuild = () => Boolean(cli()?.review_identifier);
  const windows = () => cli()?.binary_path?.includes('\\') ?? false;
  const cliAvailable = () => !!cli()?.bundled;
  const pathHint = () => {
    if (!desktop) return '桌面版可在本机运行命令行工具。浏览器中的模型操作仅供演示。';
    if (!cli()) return '正在读取本机工具状态…';
    if (!cliAvailable()) return '缺少随附的 lumen-cli，请检查应用安装目录。';
    if (reviewBuild()) return '独立预览版不修改用户 PATH。请复制下方完整命令，使用预览图库。';
    if (registered() && !cli()?.on_path)
      return windows() ? '已写入用户 PATH。请在新开的终端验证 lumen-cli --version。'
        : '已创建用户链接。请在终端确认 ~/.local/bin 已加入 PATH。';
    if (!registered() && cli()?.on_path) return '当前进程的 PATH 包含此目录。尚未由 Lumen 注册到用户环境。';
    return windows() ? '注册只修改当前账户的 PATH。' : '注册会在 ~/.local/bin 中创建指向随附工具的链接。';
  };

  const quickCommands = () => [
    {
      cmd: `${cmdName()} skill`,
      desc: '查看命令与操作指南',
    },
    {
      cmd: `${cmdName()} ai-context --id ASSET_ID --profile ai-edit --out-dir ./tmp-ai`,
      desc: '生成元数据和预览图',
    },
    {
      cmd: `${cmdName()} auto --id ASSET_ID --style natural --strength 80 --dry-run`,
      desc: '预览调整，不保存配方',
    },
  ];

  async function refreshAll() {
    try {
      const [cliRes, packsRes] = await Promise.all([
        desktop ? getCliStatus() : Promise.resolve(null),
        execute<AiPacksSnapshot>('ai.packs.list', { verify: false, implemented_only: true }).catch(
          () => null,
        ),
      ]);
      setCli(cliRes);
      if (packsRes) setPacks(packsRes);
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || '无法读取 CLI 状态' });
    }
  }

  function commitPacksSnapshot(snap: AiPacksSnapshot) {
    setPacks(snap);
    broadcastAiPacksChanged(snap);
  }

  const CATEGORY_ORDER: AiPackCategory[] = ['super_res', 'denoise', 'segmentation', 'level', 'tone'];
  const CATEGORY_LABELS: Record<AiPackCategory, string> = {
    super_res: '超分辨率放大',
    denoise: '深度高感降噪',
    segmentation: '语义分割蒙版',
    level: '自动调平',
    tone: '白盒色调',
  };

  const groupedPacks = createMemo(() => {
    const list = packs()?.packs ?? [];
    const groups: { category: AiPackCategory; label: string; items: AiPackView[] }[] = [];
    for (const cat of CATEGORY_ORDER) {
      const items = list.filter((p) => p.category === cat);
      if (items.length) {
        groups.push({ category: cat, label: CATEGORY_LABELS[cat], items });
      }
    }
    return groups;
  });

  const runtimeBadgeText = createMemo(() => {
    const rt = packs()?.runtime;
    if (!rt || !rt.runtime_available) return '未检测到';
    const ep = rt.provider || 'CPU';
    if (rt.runtime_source === 'system') return `系统内置 · ${ep}`;
    if (rt.runtime_managed) {
      return rt.has_system_runtime ? `已覆盖 · ${ep}` : `已导入 · ${ep}`;
    }
    if (rt.runtime_source === 'env') return `环境变量 · ${ep}`;
    return `运行时就绪 · ${ep}`;
  });

  const runtimeImportLabel = createMemo(() => {
    const rt = packs()?.runtime;
    if (!rt || !rt.runtime_available) return '导入运行库…';
    if (rt.runtime_managed) return '替换…';
    return '导入覆盖…';
  });

  async function handleImportRuntime() {
    if (busyKey()) return;
    setBusyKey('rt-install');
    setNotice(null);
    try {
      const chosen = await chooseRuntimeFile();
      if (!chosen) return;
      const res = await execute<{ snapshot: AiPacksSnapshot }>('ai.runtime.install', {
        path: chosen,
      });
      commitPacksSnapshot(res.snapshot);
      setNotice({
        tone: 'ok',
        text: `ONNX Runtime 已就绪（加速后端：${res.snapshot.runtime.provider || 'CPU'}）`,
      });
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || '导入 ONNX Runtime 失败' });
    } finally {
      setBusyKey('');
    }
  }

  async function handleRemoveRuntime() {
    if (busyKey()) return;
    setBusyKey('rt-remove');
    setNotice(null);
    try {
      const res = await execute<{ snapshot: AiPacksSnapshot }>('ai.runtime.remove', {});
      commitPacksSnapshot(res.snapshot);
      const nextRt = res.snapshot.runtime;
      const fallbackLabel =
        nextRt.runtime_source === 'system'
          ? `自动恢复为系统内置运行库（${nextRt.provider || 'CPU'}）`
          : nextRt.runtime_source === 'env'
            ? `当前由环境变量指定的运行库接管（${nextRt.provider || 'CPU'}）`
            : nextRt.runtime_source === 'bundled'
              ? `自动恢复为随附运行库（${nextRt.provider || 'CPU'}）`
              : '相关能力将自动回退内置纯 Rust 引擎';
      setNotice({
        tone: 'info',
        text: `已移除托管的 ONNX Runtime 运行库，${fallbackLabel}`,
      });
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || '移除运行库失败' });
    } finally {
      setBusyKey('');
    }
  }

  async function handleImportPack(pack: AiPackView) {
    if (busyKey()) return;
    setBusyKey(`install:${pack.id}`);
    setNotice(null);
    try {
      const chosen = await chooseModelFile(pack.display_name);
      if (!chosen) return;
      const res = await execute<{ pack: AiPackView; snapshot: AiPacksSnapshot }>('ai.packs.install', {
        id: pack.id,
        path: chosen,
        implemented_only: true,
      });
      commitPacksSnapshot(res.snapshot);
      setNotice({
        tone: res.snapshot.runtime.runtime_available ? 'ok' : 'info',
        text: res.snapshot.runtime.runtime_available
          ? `已导入「${pack.display_name}」（模型签名验证通过并记录 SHA-256，无需重启立即生效）`
          : `已导入「${pack.display_name}」（已记录 SHA-256；配置 ONNX 运行库后即可启用）`,
      });
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || '导入模型失败' });
    } finally {
      setBusyKey('');
    }
  }

  async function handleVerifyPacks() {
    if (busyKey()) return;
    setBusyKey('packs-verify');
    setNotice(null);
    try {
      const snap = await execute<AiPacksSnapshot>('ai.packs.verify', { implemented_only: true });
      commitPacksSnapshot(snap);
      const corrupted = snap.packs.filter((p) => p.status === 'corrupted');
      setNotice(
        corrupted.length
          ? { tone: 'err', text: `${corrupted.length} 个模型校验异常，请重新导入` }
          : { tone: 'ok', text: '全部已安装模型 SHA-256 完整性校验通过' },
      );
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || '校验失败' });
    } finally {
      setBusyKey('');
    }
  }

  async function handleRemovePack(pack: AiPackView) {
    if (busyKey()) return;
    setBusyKey(`remove:${pack.id}`);
    setNotice(null);
    try {
      const res = await execute<{ snapshot: AiPacksSnapshot }>('ai.packs.remove', {
        id: pack.id,
        implemented_only: true,
      });
      commitPacksSnapshot(res.snapshot);
      setNotice({ tone: 'info', text: `已移除「${pack.display_name}」` });
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || '移除模型失败' });
    } finally {
      setBusyKey('');
    }
  }

  onMount(() => {
    void refreshAll();
  });

  async function togglePathInstall() {
    const status = cli();
    if (!status || reviewBuild() || busyKey()) return;
    setBusyKey('cli-path');
    setNotice(null);
    try {
      const removing = registered();
      const updated = removing ? await uninstallCliFromPath() : await installCliToPath();
      setCli(updated);
      setNotice({
        tone: 'ok',
        text: removing
          ? '已移除用户注册。已打开的终端可能仍保留原来的 PATH。'
          : '已完成用户注册。请新开终端运行 lumen-cli --version，确认调用的版本。',
      });
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || '更新 PATH 失败' });
    } finally {
      setBusyKey('');
    }
  }

  async function runProbe() {
    if (busyKey()) return;
    setBusyKey('cli-probe');
    setNotice(null);
    try {
      const res = await probeCli();
      setProbe(res);
      setNotice({ tone: res.ok ? 'ok' : 'err', text: res.summary });
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || 'CLI 自检失败' });
    } finally {
      setBusyKey('');
    }
  }

  async function copyText(text: string, okText: string) {
    try {
      await navigator.clipboard.writeText(text);
      setNotice({ tone: 'ok', text: okText });
    } catch {
      setNotice({ tone: 'info', text: '当前环境禁止写入剪贴板，请手动复制或导出 SKILL.md' });
    }
  }

  async function copyAgentPrompt() {
    const status = cli();
    if (!status) return;
    await copyText(
      status.agent_prompt,
      '已复制 AI Agent 引导指令（可直接粘贴至 Antigravity / Claude Code / Codex）',
    );
  }

  async function handleExportSkill() {
    if (busyKey()) return;
    setBusyKey('cli-export');
    setNotice(null);
    try {
      const target = await chooseSkillExportPath();
      if (!target) return;
      const saved = await exportCliSkill(target);
      setNotice({ tone: 'ok', text: `已导出 Agent 技能指南至 ${saved}` });
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || '导出 SKILL.md 失败' });
    } finally {
      setBusyKey('');
    }
  }

  return (
    <div id="settings-ai" class="settings-group ai-settings-stack" data-testid="settings-ai-section">
      <Show when={notice()}>
        {(msg) => (
          <Banner
            tone={msg().tone === 'ok' ? 'pick' : msg().tone === 'err' ? 'error' : 'info'}
            message={msg().text}
            onClose={() => setNotice(null)}
          />
        )}
      </Show>

      <Group title="命令行工具与 AI 助手">
        <Show when={!desktop}>
          <Banner tone="info" message={pathHint()} />
        </Show>
        <ListRow
          data-setting-id="ai-cli"
          title="随附命令行工具"
          description={
            <>
              <Show when={cli()?.binary_path}>
                <span class="ai-pack-path">{cli()!.binary_path}</span>
              </Show>
              <Show when={desktop}><span class="cli-hint">{pathHint()}</span></Show>
            </>
          }
          control={
            <div class="ai-status-cluster">
              <Badge tone={cli()?.bundled ? 'pick' : 'neutral'}>
                {desktop ? cli()?.bundled ? cli()?.version || '已随附' : '未检测到' : '仅桌面版'}
              </Badge>
              <Show when={!reviewBuild()} fallback={<Badge tone="neutral">独立预览</Badge>}>
                <Show when={cliAvailable()}>
                  <Badge tone={registered() ? 'pick' : 'neutral'}>
                    {registered() ? '已注册' : '未注册'}
                  </Badge>
                </Show>
                <Button
                  size="sm"
                  variant={registered() ? 'secondary' : 'primary'}
                  disabled={!cli()?.bundled || Boolean(busyKey())}
                  busy={busyKey() === 'cli-path'}
                  onClick={() => void togglePathInstall()}
                >
                  {registered() ? '移除用户注册' : windows() ? '加入用户 PATH' : '创建用户链接'}
                </Button>
              </Show>
              <Button
                size="sm"
                variant="secondary"
                disabled={!cli()?.bundled || Boolean(busyKey())}
                busy={busyKey() === 'cli-probe'}
                onClick={() => void runProbe()}
              >
                通道自检
              </Button>
            </div>
          }
        />

        <ListRow
          data-setting-id="ai-agent"
          title="AI Agent 快速接入"
          description={reviewBuild()
            ? '请保留复制命令中的程序路径和数据目录，避免调用正式版。请将 ASSET_ID 替换为照片 ID。'
            : '用 lumen-cli skill 查看指南。复制的指令会指定当前数据目录。请将示例中的 ASSET_ID 替换为照片 ID。'}
          control={
            <div class="ai-status-cluster">
              <Button
                size="sm"
                variant="secondary"
                disabled={!cliAvailable()}
                onClick={() => void copyAgentPrompt()}
              >
                复制 Agent 引导指令
              </Button>
              <Button
                size="sm"
                variant="secondary"
                disabled={!cliAvailable() || !!busyKey()}
                busy={busyKey() === 'cli-export'}
                onClick={() => void handleExportSkill()}
              >
                导出 SKILL.md…
              </Button>
            </div>
          }
        />

        <Show when={cliAvailable() && cli()?.command_prefix}>
        <div class="ai-code-card" aria-label="命令示例">
          <For each={quickCommands()}>
            {(item) => (
              <div class="ai-code-line">
                <code title={item.cmd}>{item.cmd}</code>
                <span class="ai-code-desc">{item.desc}</span>
                <IconButton
                  size="sm"
                  icon="copy"
                  label={`复制命令 · ${item.desc}`}
                  onClick={() => void copyText(item.cmd, `已复制：${item.cmd}`)}
                />
              </div>
            )}
          </For>
          <Show when={probe()}>
            {(p) => (
              <div class="ai-code-line">
                <code>{p().summary}</code>
                <span>{p().ok ? '通道就绪' : '需要排查'}</span>
              </div>
            )}
          </Show>
        </div>
        </Show>
      </Group>

      <Group title="内置光学与智能引擎">
        <ListRow
          data-setting-id="ai-builtin-engine"
          title="本地调整"
          description="自动调平、白平衡、色彩调整、降噪和镜头校正在本机处理。使用下方的可选模型时，还需要安装推理运行时。"
          control={
            <div class="ai-status-cluster">
              <Badge tone="pick">内置纯 Rust 引擎</Badge>
              <Badge tone="neutral">完全离线</Badge>
            </div>
          }
        />
      </Group>

      <Group
        title="ONNX 推理运行时"
        meta="自动探测系统库 · 支持手动覆盖"
        class="ai-packs-group"
      >
        <ListRow
          data-setting-id="ai-onnx-runtime"
          title="ONNX Runtime 共享运行库"
          description={
            packs()?.runtime.runtime_available ? (
              <>
                <span class="ai-pack-path">
                  {packs()!.runtime.runtime_path}
                  {packs()!.runtime.runtime_version ? ` · v${packs()!.runtime.runtime_version}` : ''}
                </span>
                <Show when={packs()?.runtime.runtime_source === 'env'}>
                  <div class="ai-pack-meta">
                    <span>当前由环境变量 LUMEN_ORT_LIB / ORT_DYLIB_PATH 优先接管，移除环境变量后方可启用手动覆盖</span>
                  </div>
                </Show>
                <Show when={packs()?.runtime.runtime_managed && packs()?.runtime.has_system_runtime}>
                  <div class="ai-pack-meta">
                    <span>恢复默认后将自动使用系统内置运行库</span>
                  </div>
                </Show>
              </>
            ) : (
              '为本地超分辨率与深度降噪提供硬件加速（onnxruntime.dll / .dylib / .so）。未检测到时各功能自动回退内置纯 Rust 引擎。'
            )
          }
          control={
            <div class="ai-status-cluster">
              <Badge tone={packs()?.runtime.runtime_available ? 'pick' : 'neutral'}>
                {runtimeBadgeText()}
              </Badge>
              <Button
                size="sm"
                variant="secondary"
                icon="upload"
                disabled={Boolean(busyKey()) || packs()?.runtime.runtime_source === 'env'}
                busy={busyKey() === 'rt-install'}
                onClick={() => void handleImportRuntime()}
              >
                {runtimeImportLabel()}
              </Button>
              <Show when={packs()?.runtime.runtime_managed}>
                <Button
                  size="sm"
                  variant="ghost"
                  class="ai-pack-remove-btn"
                  disabled={Boolean(busyKey())}
                  busy={busyKey() === 'rt-remove'}
                  onClick={() => void handleRemoveRuntime()}
                >
                  {packs()?.runtime.has_system_runtime ? '恢复默认' : '移除'}
                </Button>
              </Show>
            </div>
          }
        />
      </Group>

      <Group
        title="本地 AI 增强模型（可选）"
        meta="按需导入 · 主程序零膨胀"
        class="ai-packs-group"
        data-setting-id="ai-models"
        action={
          <Show when={(packs()?.packs ?? []).some((p) => p.status !== 'not_installed')}>
            <Button
              size="sm"
              variant="secondary"
              disabled={Boolean(busyKey())}
              busy={busyKey() === 'packs-verify'}
              onClick={() => void handleVerifyPacks()}
            >
              校验全部
            </Button>
          </Show>
        }
      >
        <For each={groupedPacks()}>
          {(catGroup) => (
            <>
              <div class="ai-pack-category-head">{catGroup.label}</div>
              <For each={catGroup.items}>
                {(pack) => {
                  const aiActive = () =>
                    pack.status === 'installed' && Boolean(packs()?.runtime.runtime_available);
                  const badgeTone = () =>
                    pack.status === 'corrupted'
                      ? 'reject'
                      : aiActive()
                        ? 'pick'
                        : pack.status === 'installed'
                          ? 'warn'
                          : 'neutral';
                  const badgeText = () =>
                    pack.status === 'corrupted'
                      ? '校验异常'
                      : aiActive()
                        ? 'AI 已就绪'
                        : pack.status === 'installed'
                          ? '缺运行时'
                          : '未安装';
                  return (
                    <ListRow
                      title={pack.display_name}
                      description={
                        <>
                          <span>{pack.description}</span>
                          <Show
                            when={pack.status === 'corrupted' && pack.issue}
                            fallback={
                              <Show
                                when={pack.status === 'installed'}
                                fallback={
                                  <div class="ai-pack-meta">
                                    <span>预计体积 ~{bytes(pack.estimated_bytes)}</span>
                                    <span>·</span>
                                    <span>目标文件名 {pack.filename}</span>
                                  </div>
                                }
                              >
                                <div class="ai-pack-meta">
                                  <span>{bytes(pack.installed_bytes || pack.estimated_bytes)}</span>
                                  <Show when={pack.sha256}>
                                    <span>·</span>
                                    <span class="ai-pack-path">
                                      SHA-256 {pack.sha256!.slice(0, 10)}…
                                    </span>
                                  </Show>
                                </div>
                              </Show>
                            }
                          >
                            <div class="ai-pack-issue">{pack.issue}</div>
                          </Show>
                        </>
                      }
                      control={
                        <div class="ai-status-cluster">
                          <Badge tone={badgeTone()}>{badgeText()}</Badge>
                          <Show
                            when={pack.status === 'installed'}
                            fallback={
                              <>
                                <Button
                                  size="sm"
                                  variant="secondary"
                                  icon="upload"
                                  disabled={Boolean(busyKey())}
                                  busy={busyKey() === `install:${pack.id}`}
                                  onClick={() => void handleImportPack(pack)}
                                >
                                  {pack.status === 'corrupted' ? '重导…' : '导入 .onnx…'}
                                </Button>
                                <Show when={pack.status === 'corrupted'}>
                                  <Button
                                    size="sm"
                                    variant="ghost"
                                    class="ai-pack-remove-btn"
                                    disabled={Boolean(busyKey())}
                                    busy={busyKey() === `remove:${pack.id}`}
                                    onClick={() => void handleRemovePack(pack)}
                                  >
                                    移除
                                  </Button>
                                </Show>
                              </>
                            }
                          >
                            <Button
                              size="sm"
                              variant="ghost"
                              class="ai-pack-remove-btn"
                              disabled={Boolean(busyKey())}
                              busy={busyKey() === `remove:${pack.id}`}
                              onClick={() => void handleRemovePack(pack)}
                            >
                              移除
                            </Button>
                          </Show>
                        </div>
                      }
                    />
                  );
                }}
              </For>
            </>
          )}
        </For>

        <div class="ai-pack-footnote">
          所有导入的模型与运行库仅保存在 Lumen 受管数据目录，完全离线运行，绝不修改或污染用户照片目录。
        </div>
      </Group>
    </div>
  );
}
