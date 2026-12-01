import { For, Show, createSignal, onMount } from 'solid-js';
import {
  chooseModelFile,
  chooseSkillExportPath,
  execute,
  exportCliSkill,
  getCliStatus,
  installCliToPath,
  probeCli,
  uninstallCliFromPath,
  type AiPackView,
  type AiPacksSnapshot,
  type CliProbeResult,
  type CliStatus,
} from '../api';
import { errorMessage } from '../model';
import { Badge, Banner, Button, Group, ListRow } from '../ui';
import './AiWorkspaceSection.css';

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes >= 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${bytes} B`;
}

function engineLabel(engine: string): string {
  if (engine.startsWith('onnx:')) return `ONNX 加速（${engine.slice(5)}）`;
  switch (engine) {
    case 'builtin:lsd':
      return '内置纯 Rust LSD 调平';
    case 'builtin:oklab':
      return '内置 OKLab 感知调色';
    case 'builtin:haar_mad':
      return '内置 Haar 小波降噪';
    default:
      return engine;
  }
}

function packStatusBadge(pack: AiPackView): { tone: 'neutral' | 'pick' | 'reject'; text: string } {
  if (pack.status === 'installed') return { tone: 'pick', text: '已安装' };
  if (pack.status === 'corrupted') return { tone: 'reject', text: '校验异常' };
  return { tone: 'neutral', text: '未安装' };
}

export default function AiWorkspaceSection() {
  const [cli, setCli] = createSignal<CliStatus | null>(null);
  const [probe, setProbe] = createSignal<CliProbeResult | null>(null);
  const [packsSnap, setPacksSnap] = createSignal<AiPacksSnapshot | null>(null);
  const [busyKey, setBusyKey] = createSignal<string>('');
  const [notice, setNotice] = createSignal<{ tone: 'info' | 'ok' | 'err'; text: string } | null>(
    null,
  );

  async function refreshAll(verify = false) {
    try {
      const [cliRes, packsRes] = await Promise.all([
        getCliStatus(),
        execute<AiPacksSnapshot>(verify ? 'ai.packs.verify' : 'ai.packs.list', {}),
      ]);
      setCli(cliRes);
      setPacksSnap(packsRes);
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || '无法读取智能引擎状态' });
    }
  }

  onMount(() => {
    void refreshAll(false);
  });

  async function togglePathInstall() {
    const status = cli();
    if (!status || busyKey()) return;
    setBusyKey('cli-path');
    setNotice(null);
    try {
      const updated = status.on_path ? await uninstallCliFromPath() : await installCliToPath();
      setCli(updated);
      setNotice({
        tone: 'ok',
        text: updated.on_path
          ? '已将随附的 lumen-cli 命令行工具注册到用户 PATH（新开终端或 Agent 立即生效）'
          : '已从用户 PATH 中移出 lumen-cli 命令行工具',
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

  async function copyAgentPrompt() {
    const status = cli();
    if (!status) return;
    try {
      await navigator.clipboard.writeText(status.agent_prompt);
      setNotice({
        tone: 'ok',
        text: '已复制 AI Agent 引导指令（可直接粘贴至 Antigravity / Claude Code / Codex）',
      });
    } catch {
      setNotice({ tone: 'info', text: '当前环境禁止写入剪贴板，请使用「导出 SKILL.md」' });
    }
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

  async function handleInstallPack(pack: AiPackView) {
    if (busyKey()) return;
    setBusyKey(`install:${pack.id}`);
    setNotice(null);
    try {
      const filePath = await chooseModelFile(pack.display_name);
      if (!filePath) return;
      const res = await execute<{ pack: AiPackView; snapshot: AiPacksSnapshot }>(
        'ai.packs.install',
        { id: pack.id, path: filePath },
      );
      setPacksSnap(res.snapshot);
      setNotice({
        tone: 'ok',
        text: `已导入并校验「${pack.display_name}」（SHA-256 已记录，仅存受管目录）`,
      });
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || `导入「${pack.display_name}」失败` });
    } finally {
      setBusyKey('');
    }
  }

  async function handleRemovePack(pack: AiPackView) {
    if (busyKey()) return;
    setBusyKey(`remove:${pack.id}`);
    setNotice(null);
    try {
      const res = await execute<{ pack: AiPackView; snapshot: AiPacksSnapshot }>(
        'ai.packs.remove',
        { id: pack.id },
      );
      setPacksSnap(res.snapshot);
      setNotice({ tone: 'ok', text: `已移除「${pack.display_name}」并清理关联受管缓存` });
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || `移除「${pack.display_name}」失败` });
    } finally {
      setBusyKey('');
    }
  }

  async function handleVerifyAll() {
    if (busyKey()) return;
    setBusyKey('verify-all');
    setNotice(null);
    try {
      const snap = await execute<AiPacksSnapshot>('ai.packs.verify', {});
      setPacksSnap(snap);
      const broken = snap.packs.filter((p) => p.status === 'corrupted');
      setNotice({
        tone: broken.length ? 'err' : 'ok',
        text: broken.length
          ? `检测到 ${broken.length} 个扩展包校验异常，请重新导入或移除`
          : `全部已安装扩展包校验通过（共 ${snap.runtime.installed_count} 个）`,
      });
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || '校验失败' });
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

      <Group title="端内附带 CLI（lumen-cli）与 AI Agent 集成">
        <ListRow
          title="随附命令行工具"
          description={
            cli()?.binary_path ? (
              <span class="ai-pack-path">{cli()!.binary_path}</span>
            ) : (
              '随 Lumen 桌面版同目录分发，为多模态 AI Agent 提供低体积 sRGB 视觉代理（~80 KB）、联系表与可回滚批修能力。'
            )
          }
          control={
            <div class="ai-status-cluster">
              <Badge tone={cli()?.bundled ? 'pick' : 'neutral'}>
                {cli()?.bundled ? cli()?.version || '已随附' : '未检测到'}
              </Badge>
              <Badge tone={cli()?.on_path ? 'pick' : 'neutral'}>
                {cli()?.on_path ? '已加入 PATH' : '未加入 PATH'}
              </Badge>
              <Button
                size="sm"
                variant={cli()?.on_path ? 'secondary' : 'primary'}
                disabled={!cli()?.bundled || Boolean(busyKey())}
                busy={busyKey() === 'cli-path'}
                onClick={() => void togglePathInstall()}
              >
                {cli()?.on_path ? '移出 PATH' : '加入系统 PATH'}
              </Button>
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
          title="AI Agent 快速接入"
          description="零配置接入 Antigravity、Claude Code、Codex 等支持终端的 Agent：无需常驻 MCP 上下文开销，运行 lumen-cli skill 即可自动掌握全部命令与安全边界。"
          control={
            <div class="ai-status-cluster">
              <Button
                size="sm"
                variant="secondary"
                disabled={!cli()}
                onClick={() => void copyAgentPrompt()}
              >
                复制 Agent 引导指令
              </Button>
              <Button
                size="sm"
                variant="secondary"
                disabled={Boolean(busyKey())}
                busy={busyKey() === 'cli-export'}
                onClick={() => void handleExportSkill()}
              >
                导出 SKILL.md…
              </Button>
            </div>
          }
        />

        <div class="ai-code-card" aria-label="Agent 自举命令速览">
          <div class="ai-code-line">
            <code>neb skill</code>
            <span>输出完整 Agent 工作流与安全护栏</span>
          </div>
          <div class="ai-code-line">
            <code>neb ai-context --id &lt;id&gt; --profile ai-edit --out-dir ./tmp-ai</code>
            <span>一次获取元数据、光学诊断与 ~80 KB sRGB 代理图</span>
          </div>
          <div class="ai-code-line">
            <code>neb auto --id &lt;id&gt; --style natural --strength 80 --dry-run</code>
            <span>零落盘试算内置一键智能优化</span>
          </div>
          <Show when={probe()}>
            {(p) => (
              <div class="ai-code-line">
                <code>{p().summary}</code>
                <span>{p().ok ? '通道就绪' : '需要排查'}</span>
              </div>
            )}
          </Show>
        </div>
      </Group>

      <Group title="可选本地 AI 增强扩展包（零膨胀按需安装）">
        <ListRow
          title="引擎与受管目录"
          description={
            packsSnap() ? (
              <>
                <span>
                  主程序始终保持零膨胀轻量体积；未安装可选 ONNX 模型时自动使用内置纯 Rust
                  光学引擎（LSD / FFCC / OKLab / 小波降噪）。模型与降噪缓存仅存于受管目录，绝不污染照片目录。
                </span>
                <div class="ai-pack-meta">
                  <span class="ai-pack-path">{packsSnap()!.runtime.packs_dir}</span>
                </div>
              </>
            ) : (
              '正在读取本地扩展包状态…'
            )
          }
          control={
            <div class="ai-status-cluster">
              <Badge tone={packsSnap()?.runtime.runtime_available ? 'pick' : 'neutral'}>
                {packsSnap()?.runtime.runtime_available ? 'ONNX Runtime 就绪' : '内置纯 Rust 引擎'}
              </Badge>
              <Show when={(packsSnap()?.runtime.installed_count ?? 0) > 0}>
                <Badge tone="neutral">
                  已用 {formatBytes(packsSnap()!.runtime.total_installed_bytes)}
                </Badge>
              </Show>
              <Button
                size="sm"
                variant="secondary"
                disabled={Boolean(busyKey())}
                busy={busyKey() === 'verify-all'}
                onClick={() => void handleVerifyAll()}
              >
                SHA-256 校验
              </Button>
            </div>
          }
        />

        <For each={packsSnap()?.packs ?? []}>
          {(pack) => {
            const badge = () => packStatusBadge(pack);
            return (
              <ListRow
                title={pack.display_name}
                description={
                  <>
                    <span>{pack.description}</span>
                    <div class="ai-pack-meta">
                      <span>当前生效：{engineLabel(pack.active_engine)}</span>
                      <span>·</span>
                      <span>
                        {pack.installed_bytes
                          ? `已安装 ${formatBytes(pack.installed_bytes)}`
                          : `约 ${formatBytes(pack.estimated_bytes)}`}
                      </span>
                      <Show when={pack.issue}>
                        {(issue) => <span>· {issue()}</span>}
                      </Show>
                    </div>
                  </>
                }
                control={
                  <div class="ai-status-cluster">
                    <Badge tone={badge().tone}>{badge().text}</Badge>
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={Boolean(busyKey())}
                      busy={busyKey() === `install:${pack.id}`}
                      onClick={() => void handleInstallPack(pack)}
                    >
                      {pack.status === 'installed' ? '替换模型…' : '导入本地 .onnx…'}
                    </Button>
                    <Show when={pack.status !== 'not_installed'}>
                      <Button
                        size="sm"
                        variant="ghost"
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
      </Group>
    </div>
  );
}
