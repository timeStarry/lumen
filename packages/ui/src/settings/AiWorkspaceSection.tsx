import { For, Show, createSignal, onMount } from 'solid-js';
import {
  chooseSkillExportPath,
  exportCliSkill,
  getCliStatus,
  installCliToPath,
  probeCli,
  uninstallCliFromPath,
  type CliProbeResult,
  type CliStatus,
} from '../api';
import { errorMessage } from '../model';
import { Badge, Banner, Button, Group, IconButton, ListRow } from '../ui';
import './AiWorkspaceSection.css';

export default function AiWorkspaceSection() {
  const [cli, setCli] = createSignal<CliStatus | null>(null);
  const [probe, setProbe] = createSignal<CliProbeResult | null>(null);
  const [busyKey, setBusyKey] = createSignal<string>('');
  const [notice, setNotice] = createSignal<{ tone: 'info' | 'ok' | 'err'; text: string } | null>(
    null,
  );

  const cmdName = () => cli()?.command_name || 'lumen-cli';

  const quickCommands = () => [
    {
      cmd: `${cmdName()} skill`,
      desc: '输出完整 Agent 工作流与安全护栏',
    },
    {
      cmd: `${cmdName()} ai-context --id <id> --profile ai-edit --out-dir ./tmp-ai`,
      desc: '一次获取元数据、光学诊断与 ~80 KB sRGB 代理图',
    },
    {
      cmd: `${cmdName()} auto --id <id> --style natural --strength 80 --dry-run`,
      desc: '零落盘试算内置一键智能优化',
    },
  ];

  async function refreshAll() {
    try {
      const cliRes = await getCliStatus();
      setCli(cliRes);
    } catch (err) {
      setNotice({ tone: 'err', text: errorMessage(err) || '无法读取 CLI 状态' });
    }
  }

  onMount(() => {
    void refreshAll();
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

      <Group title="端内附带 CLI（lumen-cli）与 AI Agent 集成">
        <ListRow
          title="随附命令行工具"
          description={
            cli()?.binary_path ? (
              <span class="ai-pack-path">{cli()!.binary_path}</span>
            ) : (
              '随 Lumen 桌面版同目录分发，为多模态 AI Agent 提供低体积 sRGB 视觉代理（~80 KB）、联系表与可原子回滚的批量调色能力。'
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
          <For each={quickCommands()}>
            {(item) => (
              <div class="ai-code-line">
                <div class="ai-code-cmd-wrap">
                  <code>{item.cmd}</code>
                  <IconButton
                    size="sm"
                    icon="copy"
                    label={`复制命令 ${item.cmd}`}
                    onClick={() => void copyText(item.cmd, `已复制：${item.cmd}`)}
                  />
                </div>
                <span>{item.desc}</span>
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
      </Group>

      <Group title="内置光学与智能引擎">
        <ListRow
          title="纯本地白盒计算引擎"
          description="所有自动调平（LSD 直线检测）、白平衡（FFCC）、光影色彩（OKLab 感知均衡）、小波降噪与镜头库校正均由内置纯 Rust 引擎在本地离线完成，直接输出可微调的标准滑块参数，绝不上传原片或污染照片目录。"
          control={
            <div class="ai-status-cluster">
              <Badge tone="pick">内置纯 Rust 引擎</Badge>
              <Badge tone="neutral">完全离线</Badge>
            </div>
          }
        />
      </Group>
    </div>
  );
}
