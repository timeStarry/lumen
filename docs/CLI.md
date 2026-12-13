# Lumen 命令行使用指南

`lumen-cli` 与桌面端共用图库和命令服务。第一次使用时，先看 `info` 返回的 `data_dir`，确认脚本操作的是预期图库。开发时可以用 `cargo run -p neb-cli --` 代替下列命令中的 `lumen-cli`。

```sh
lumen-cli --help
lumen-cli info
lumen-cli run library.list
lumen-cli preview --help
lumen-cli skill
```

常规构建优先使用 `--data-dir`，其次使用 `NEBULUME_DATA_DIR`，两者都未设置时使用桌面端默认数据目录。`info` 会打开或初始化该目录。`--help`、`--version` 和 `skill` 无需打开图库。

独立预览版的 `info` 会列出 `review_identifier`。它默认打开独立的预览图库，忽略从系统继承的 `NEBULUME_DATA_DIR`。预览版不能更改用户 PATH。请从预览窗口复制完整命令，保留其中的程序路径和数据目录。显式指定 `--data-dir` 仍然会打开你指定的图库。

从桌面端复制快捷命令或 Agent 指令时，两者共用 `cli_status.command_prefix`。它包含随附程序的完整路径和 `--data-dir`，已经按 Windows PowerShell 或 Unix shell 的规则处理空格与单引号。不要把这段前缀替换成 PATH 中的同名程序。未检测到随附程序时该字段为 `null`，请先检查安装目录。`path_registered` 显示用户级注册状态，`on_path` 显示桌面进程继承的 PATH 是否含相应目录。更改注册后可新开终端运行 `lumen-cli --version` 验证。

## 首次查找照片

以下示例使用 PowerShell 7，在已登记的第一个图库中查询最多 12 张评为四星及以上的照片。先核对名称，再读取预览。远端图库生成预览时可能需要下载内容。

```powershell
$catalog = 'D:\Lumen-review\data'
$libs = lumen-cli --data-dir $catalog run library.list | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or !$libs) { throw '请检查数据目录和图库登记' }
$library = @($libs)[0]
$library.name
$query = @{ library_id = $library.id; rating = 4; limit = 12 } | ConvertTo-Json -Compress
$photos = $query | lumen-cli --data-dir $catalog run asset.list --json - | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or !$photos.items) { throw '没有可用的查询结果' }
$photos.items | Select-Object id, filename, rating
$id = $photos.items[0].id
lumen-cli --data-dir $catalog preview --id $id --tier t512 --out "$id.jpg"
```

`rating` 表示最低星级，`rating_max` 表示最高星级。`asset.list` 每页最多 1,000 项，`total` 是配对折叠后的显示项数，`file_total` 是文件数。只需要全部匹配 ID 时使用 `asset.ids`，无需遍历每页的元数据。

## 查看待办工作和照片标记

沿用已经核对的 `$catalog`。以下示例只查本机索引。它读取最近更新的可用待办，列出当前阶段，再逐字沿用该工作的来源范围查询照片标记。

```powershell
$jobs = lumen-cli --data-dir $catalog run workflow.list | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw '无法读取工作列表' }
$job = $jobs.items | Where-Object {
    !$_.archived -and !$_.source_unavailable -and $_.completed -lt $_.stages.Count
} | Select-Object -First 1
if (!$job) { throw '没有可用的待办工作' }
$job.name
$job.stages[$job.completed]
$scope = @{
    workflow_id = $job.id
    library_id = $job.library_id
}
if ($job.folder) { $scope.folder = $job.folder }
if ($job.import_batch_id) { $scope.import_batch_id = $job.import_batch_id }
$stats = $scope | ConvertTo-Json -Compress |
    lumen-cli --data-dir $catalog run asset.stats --json - | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw '请重新核对工作来源' }
$stats | Select-Object photos, unprocessed, picks, rated, rejects
```

`unprocessed` 是零星且未打旗的照片数。`rated` 只计有星级且未打旗的照片。照片标记在多项工作间共享，阶段进度按工作分别保存。只有使用者确认完成后，才向 `workflow.update` 传入 `id`、`expected_revision` 和加一后的 `completed`。遇到 `E_CONFLICT` 时用 `workflow.get` 重读，核对阶段和来源，避免自动重试越过别人的修改。详见[工作流接口](API.md#工作流core--service)。

## 传递命令参数

`run` 接收 [API v1](API.md) 中的命令和一个参数对象，省略 `--json` 等同于 `{}`。`--json` 和预览的 `--recipe` 都支持以下写法。

| 写法 | 适合的操作 |
| --- | --- |
| `--json '{"rating":4,"limit":12}'` | 支持单引号的 shell 中的简短查询 |
| `--json '@queries/picks.json'` | 读取一个 UTF-8 JSON 文件，可带 BOM 和换行 |
| `--json -` | 从标准输入读取一个 UTF-8 JSON 对象，直到 EOF。适合管道、长参数和需要避免命令历史的敏感输入 |

不要把凭据放在命令参数、脚本、日志或提交到仓库的文件中。连接持久化交给系统凭据库。需要仅在一次会话中保存凭据时使用 `stdio`。脚本需要单行结果时添加 `--compact`。

## 查看、试算与编辑

| 操作 | 命令 |
| --- | --- |
| 生成与桌面同档的 JPEG | `lumen-cli preview --id ID --tier t512 --out thumb.jpg` |
| 取生成的 JPEG 字节及尺寸 | `lumen-cli preview --id ID --tier t512 --base64` |
| 检查查焦区域 | `lumen-cli preview --id ID --profile ai-detail --out view.jpg --detail-out crop.jpg` |
| 获取照片信息、分析和代理图 | `lumen-cli ai-context --id ID --out-dir ./inspection` |
| 将 1 至 16 张照片排成编号拼图 | `lumen-cli contact-sheet --ids ID1,ID2 --tile 384 --out sheet.jpg` |
| 试算自动调色 | `lumen-cli auto --id ID --actions tone,color --dry-run` |
| 对比当前配方和完整候选配方 | `lumen-cli preview --id ID --recipe '@candidate.json' --compare-before --out check.jpg` |

`--tier` 的可选值为 `t256`、`t512`、`t1024`、`p2560`（默认）和 `full`。可加 `--uncropped` 查看未裁剪帧，或加 `--prefer-raw` 优先使用传感器显影。普通预览写文件成功时 stdout 为空。

`--profile` 生成 sRGB 代理图。`ai-triage` 适合快速筛选，`ai-edit` 适合查看明暗和色彩，`ai-detail` 额外提供最多 512×512 的细节。实际解码来源见 `source_kind` 或 `ai-context` 返回的 `proxy.source_kind`。无法显影的 RAW 可能回退到相机内嵌 JPEG。`--base64` 单独使用时沿用 `ai-edit`，指定 `--tier` 后按该档输出。`--detail-out` 仅适用于 `ai-detail`。

预览、拼图和代理图只创建新文件。`--out` 和 `--detail-out` 的父目录需要存在，`ai-context --out-dir` 会创建目录。每个文件在目标目录暂存完毕后再以不覆盖方式发布。两个文件的目标都会先检查，若发布第二个文件时发生并发冲突，首个完整文件将保留，错误中会给出其路径。

`--recipe` 接收完整的候选配方，省略的部分使用默认值。`--compare-before` 需要配合 `--recipe`。`auto` 不加 `--dry-run` 会更新配方，按图库偏好也可能同步 XMP。批量编辑前先检查样图，编辑后保留返回的 `batch_id`。若照片在批次之后还有新编辑，整批撤销会返回 `E_CONFLICT`，避免覆盖新修改。详见[随附编辑指南](AI-EDITING-SKILL.md)。

## 持续会话与长任务

`lumen-cli stdio` 在本机保持一个服务实例，每行读入一条请求并立即写回一个结果。输入行可省略 `params`。请求按顺序执行，空白行忽略，EOF 结束会话。以下两行可以连续输入。

```jsonl
{"id":1,"command":"library.list"}
{"id":2,"command":"asset.list","params":{"rating":4,"limit":10}}
```

每个响应包含相同的 `id`，以及 `result` 或 `error`。错误行不会中止下一条请求。无法解析请求时 `id` 为 `null`。单条输入限 32 MiB，超限时丢弃该行并返回 `E_LIMIT`。导入计划和仅本次连接的凭据应在同一个会话中使用。

单次调用 `run library.capture_index.start` 和 `run library.fingerprint.start` 会等到任务完成才退出。后者会读取尚无指纹的原片，远端图库可能完整下载这些文件。需要中途检查进度或取消时，通过 `stdio` 调用相应的 `.start`、`.status` 和 `.cancel`，取消时带上 `library_id` 和 `job_id`。在收到终态前保持会话打开。另起进程无法接管已有任务。

单次调用 `run cache.migration.start` 也会等待迁移完成。若返回 `cleanup_pending`，新缓存位置已经启用，旧目录仍有待清理的文件。不要手动删除旧目录，稍后通过 `cache.migration.get` 和返回的 `id` 查看状态。使用 `stdio` 时，在迁移状态离开 `running` 前保持会话打开。

### 导入时查看进度和停止

同一会话需要边扫描边查询时，用 `lumen-cli stdio --live-import`。把下面的路径换成已获准读取的本地来源和目标目录。第一条只生成计划，不复制照片。

```jsonl
{"id":1,"command":"import.plan","params":{"source":"E:/DCIM","destination":"D:/Photos","scan_id":"card-1","rules":{"date_basis":"capture"}}}
{"id":2,"command":"import.plan.status","params":{"scan_id":"card-1"}}
{"id":"receipts","command":"import.history","params":{"summary":true}}
```

状态回复可能先到。程序应持续读 stdout，按请求 `id` 配对。首次查询若为 `idle`，长任务可能还没登记，可稍后重查。每次规划用新的 `scan_id`。检查 `progress.stage`、`source_files` 和 `source_bytes`，只有本阶段 `total` 已知时才可显示完成比例。内容核对的 `done/total` 只统计来源文件，图库端候选的 `targets_done/targets_total` 单独展示。要停止扫描，发送 `import.plan.cancel` 并带上同一个 `scan_id`，等待规划请求的最终回复。

核对清单、目标和备份位置后，再在原会话中调用 `import.execute`，传入规划结果的 `id` 作为 `plan_id`。写到已登记的图片库时同时带上 `library_id`。用 `import.status` 核对当前 `plan_id`、复制和入库进度。如需停止，向 `import.cancel` 传入本次 `plan_id`。已发布的照片保留，按最终回执决定是否需要重新规划。

每个在途请求用不同的整数或最多 128 字节的非空白字符串作 `id`。等待规划或复制时可查状态、取消或读一次历史。`summary:true` 返回收据计数及失败明细，适合边扫描边查看历史。旧批次若有 `library_id` 和 `batch.id`，可在扫描结束后用 `asset.list` 按 `import_batch_id` 查看。历史读取期间仍可查进度或取消。请等上次历史请求回复后再请求下一次，否则返回 `E_IN_USE`。普通命令和第二个导入任务会等待前者完成，排在其后的查询和取消也会等待。关闭 stdin 会等待任务结束。完整限制见[命令契约](API.md#命令行与桌面端集成)。

## 退出码和恢复

| 退出码 | 处理方式 |
| --- | --- |
| 0 | 命令正常完成。`stdio` 仍需逐行检查 `error`，批处理需检查 `updated`、`skipped` 或逐项结果 |
| 1 | 单次调用或会话本身失败。读取 stderr 的 `{code,message}` JSON |
| 2 | 命令行选项错误。读取 stderr 的用法提示，或运行对应命令的 `--help` |

遇到 `E_EXISTS` 请更换输出名。`E_INVALID_JSON` 表示 JSON 语法或编码错误，`E_INVALID_PARAMS` 表示参数不是所需对象。`E_DOWNLOAD_REQUIRED` 表示原片需显式获取，请确认网络访问和下载范围后再操作。`E_SCHEMA` 表示图库结构无法识别或由更高版本创建，请检查程序与数据目录是否匹配，保留原库及备份。

## 预览基准

```sh
node scripts/bench-preview.mjs --data-dir DIR --library ID --tier t512 --count 200
node scripts/bench-preview.mjs --data-dir DIR --library ID --tier t512 --count 200 --session
```

两种模式都顺序执行两轮相同 ID，默认使用 release 版 CLI，也可用 `--bin` 指定程序。`process` 记录每次启动、打开目录、预览和写入新 JPEG 的总时间。`stdio` 复用单个会话，记录 `asset.preview` 请求和元数据响应的往返时间，不传输 JPEG，`bytes` 为 `null`。两者都不清空用户缓存。只有在本来没有匹配缓存时，首轮 `cold_*` 才代表冷缓存。比较前后版本时保持相同硬件、相同模式、样本顺序、缓存条件和构建配置。
