# 命令契约 v1

桌面前端调用 `invoke('execute', { command, params })`。[命令行](CLI.md) 使用 `lumen-cli run <command> --json '<params>'`，由同一服务分派。成功返回业务 JSON，命令错误为 `{code,message}`。字段统一 snake_case。可选请求字段可省略，响应中的 Rust Option 字段使用 JSON null。

## 图库 / 影像（core）

启动时在 SQLite 事务内将已识别的目录结构迁移到 schema15。schema14 提供色标、精选集和层级关键词，schema15 在此基础上新增 `assets.edit_json`、`edit_snapshots`、`edit_presets` 和 `edit_batches`，并回填旧裁剪配方。预览版 schema9/10 及曾被 0.2.0 标成 schema11 的同源目录会依次补齐指纹、列表修订、EXIF 索引、虚拟组织层和编辑记录，保留用户数据和预览版扩展表。无法识别的结构或更新版本返回 `E_SCHEMA`。回退到不支持 schema15 的旧程序时须同时恢复升级前备份。

- `location.list {}` → `Location[]`：`{id,kind:'local'|'removable'|'webdav'|'s3',name,endpoint,root,bucket?,region?,tls_certificate_sha256?,implicit,created_at,availability,network_path?,library_ids}`；含选目录建库产生的隐式本地位置，不含凭据。存储源的增删同步到位置表；被库使用的位置不可删除（`E_IN_USE`），隐式位置随其库移除。`Library.location_id`、`Asset.key`（位置根下含库前缀的 `/` 分隔键）为 v7 新增字段。
- `library.list {}` → `Library[]`；每项附运行时 `availability`：`unchecked`（本进程尚未访问远端，启动不联网）/ `online` / `offline`（卷未挂载、目录不存在、主机不可达或超时）/ `auth_required`（凭据缺失、401/403、安全存储不可用）/ `trust_required`（证书变化、过期或未信任）/ `error`（其他失败，不猜测为离线）。WebDAV 和 S3 根据实际列举、读取或检查结果更新，普通本机目录直接检查。经文件系统访问的 UNC 或 Windows 网络映射盘仍属于文件夹来源，`library.list` 和 `location.list` 会附 `network_path:true` 并报告 `unchecked`。列举不测试网络目录是否存在，也不把可浏览索引计作在线。`connected` 保留为 `availability=='online'`。`storage.list`、`storage.check` 同样返回 `availability`。本地建库 `library.add {name,root,pair_raw_jpeg?}` 直接登记目录，不创建存储源；远端建库 `library.add {name,storage_id,prefix?,pair_raw_jpeg?}` 绑定已保存连接。两者返回 `Library`，配对默认关闭。显式引用旧本地storage_id的调用继续兼容。
- `library.update {id,name?,pair_raw_jpeg?,root?,storage_id?,source_prefix?}` → `Library`。省略字段保留原值，空前缀须显式传 `""`。`root` 与 `storage_id` 互斥，指定 `root` 改为直接使用本地目录。实际更换来源或目录时清除该库旧索引及配方，随后需要重新扫描，原文件保持不变。
- 同一物理目录的直连图库与本地存储源可以双向转换。用 `library.add` 指定本地存储源，若存储位置、存储根目录及 `prefix` 合成的目录与原直连库一致，复用原图库。`library.update` 在两种引用方式间切换时也会核对目录。转换在同一事务内更新位置、文件键及工作绑定，保留资产 ID、标记、编辑和任务进度。若已有扫描等操作占用该库，`library.add` 返回 `E_IN_USE`，可在操作结束后重试。
- `library.relocate {id,root}` → `Library`；外接移动硬盘挂载路径变化后无损重新定位本地图片库根目录，保留全部资产 ID、星级、旗标、色标、裁剪配方、精选集成员与层级关键词，重写库内资产绝对路径而无需清空重建索引，不修改原文件。
- `library.remove {id}` → `{id,removed_assets}`；移除库登记和索引/配方，不删除原文件、来源目录或存储源。
- `library.scan {library_id}` → `{indexed,skipped,moved?,missing?,errors:[{path,message}],partial?,cancelled?}`。本地扫描跳过 `.photoslibrary`、`.aplibrary`、`.lrdata`、`.lrcat-data`、`.app`、`.bundle`、`.framework` 等子包目录。远端递归索引目录属性，不下载原图。
- 本地完整扫描与快速扫描的 `missing` 表示本次新标记为缺失的文件数。只在目录枚举完整、根目录仍可访问时核对缺失。已识别的移动、已进废纸篓和此前已标缺失的文件不重复计数。即使 `indexed` 和 `moved` 均为零，`missing > 0` 也需要刷新图库。
- `moved` 仅在本地扫描中返回。只有一份缺失记录与一份新增文件的大小和快速指纹匹配时，扫描才认定为移动或改名。新路径和原资产 ID 在同一事务中更新，保留标记、配方和精选集。候选有歧义时保留原记录，不推断归属。快速指纹不是完整文件的内容校验，详见 `library.fingerprint.start`。
- `library.scan_quick {library_id}` 对本地库比较目录修改时间。目录未变时跳过索引，检查原地改写的内容请使用 `library.scan`。取消后保留已提交的批次，未完成扫描不发布新的目录时间记录，下次快速扫描会重新检查。扫描中断开根目录返回 `E_OFFLINE`，不会把整库误判为已删除。
- `asset.list {library_id?,collection_id?,folder?,query?,rating?,rating_max?,focal_min?,focal_max?,iso_min?,iso_max?,flag?:'any'|'pick'|'none'|'reject'|'not_reject',review_state?:'pick'|'reject'|'rated'|'unmarked',color_label?:'any'|'none'|'red'|'yellow'|'green'|'blue',keyword?,format?:'all'|'photo'|'raw'|'jpeg'|'video',sort_by?:'captured_at'|'created_at'|'modified_at'|'filename'|'rating',sort_direction?:'asc'|'desc',import_batch_id?,camera?,lens?,captured_from?,captured_to?,limit?,offset?}` → `{items:Asset[],total,file_total}`；`format='photo'` 限定静态图像（排除 `kind='video'`），`format='video'` 限定常见视频格式（`mp4`/`mov`/`m4v`/`webm`/`avi`/`mkv`/`mts`/`m2ts`/`3gp`）；`collection_id` 限定手动精选集成员或动态套用智能精选集规则；`keyword` 按层级关键词前缀匹配（筛选父词如 `人像` 自动包含 `人像 > 客片`）；`camera` / `lens` 精确匹配 EXIF 或 QuickTime 元数据的 `Camera` / `Lens`，`captured_from` / `captured_to` 为含端点的 `YYYY-MM-DD`，按相机当地日期比较，没有拍摄时间的影像不落入任何日期范围，格式不对返回 `E_INVALID`；格式/评级/旗标/色标/关键词/搜索与排序字段/方向可任意组合，后端缺省为 all / any / captured_at / desc（桌面与前端可在“设置 → 外观与浏览 → 图片库默认排序”配置进入图库与重置视图时默认应用的排序字段与方向，初始默认为 `captured_at` / `desc`）；`not_reject` 隐藏淘汰。筛选、配对、排序均先于分页，`total` 为显示项数，`file_total` 为筛选命中的实体文件数。captured_at与created_at升降序的未知值均置后，再以path/id升序稳定排序。选择拍摄时间只查索引，不隐式读取整库原件或连接远端。
  - 已确认缺失的本地原片（`source_key IS NULL` 且 `availability='missing'`）从列表、全选 ID、概览、文件夹和精选集计数中排除。仍可按 ID 读取索引记录。文件放回原路径并重新扫描后，原 ID、标记、编辑配方和精选集归属重新可见。外接卷离线不会自动隐藏照片，远端条目的离线浏览规则不变。
  - `query` 最多 256 个字符。含字母或数字时按全文词前缀检索，并检索关键词路径。纯符号查询在文件名和关键词路径中按原文查找，`%`、`_` 与表情不会变成通配符。`keyword` 匹配完整路径或以该路径为父项的子级，区分大小写。`folder` 按库内相对目录分段精确匹配并含子目录。
  - `rating` 为最低星级，`rating_max` 为最高星级，均为 0 至 5。焦段（毫米）和 ISO 上下限也包含端点。概览图表的分组区间已与现有筛选求交。
- `asset.cull_marks {ids:string[],include_items?:boolean}` → `{checked:number,marks:{id,flag:'pick'|'reject'}[],missing:string[],items?:Asset[]}`。桌面与 CLI 共用只读查询。每次 1 至 1,000 个互不重复的 ID，每个为 1 至 64 个 ASCII 字母、数字或连字符。非法输入返回 `E_INVALID`。按传入顺序核对，既不重新匹配筛选，也不折叠显式指定的 ID。`checked` 包括未打旗及缺失项，`marks` 仅返回留用和淘汰，`missing` 列出已删除、已进入废纸篓或不存在的 ID。原片离线但记录仍在的照片可以核对。
  - 默认只读取旗标，不加载原片、配方或 EXIF。`include_items:true` 时只为有旗标的照片返回 `items`，关键词和配对关系与 `asset.list` 相同，与本次旗标处于同一 SQLite 快照。多次请求不共享快照。复核时须处理期间的标记变化，缺失、重复或不完整的清单不能用于操作。移动时仍须校验 `expected_flag` 和 `expected_members`。
- `asset.ids` 与 `asset.list` 共用筛选、配对和排序规则，忽略 `limit` / `offset`，返回 `{ids:string[],total,file_total}`。其中 `ids` 是全部显示项的有序 ID，供整库全选和批量导出使用，`file_total` 为命中的实体文件数。传入 `include_companions:true` 时另返回 `companions:Record<string,string>`。键是显示项 ID，值是同一快照中可一并移动的另一份文件 ID。无配对、配对有歧义或另一份文件已缺失时不写入该键。指定格式筛选时，另一份文件可能在筛选范围外。
- `library.fingerprint.status {library_id}` → `{library_id,total,known,pending,pending_bytes,remote,job}`；`library.fingerprint.start {library_id}` / `library.fingerprint.cancel {library_id,job_id}`：显式后台计算未知 SHA-256 写入 `assets.sha256`，语义同拍摄时间索引（协作式停止、同一时间仅一个库、`E_IN_USE`/`E_CONFLICT`）。本地读取原片；远端优先使用当前有效的缓存原图，否则流式完整读取直接计算哈希，不写缓存、不进预览队列。读取期间文件被替换则不记录。扫描发现文件大小或修改标记变化、远端版本变化时清除旧哈希。离线、登录或证书问题会提前停止。
- `library.capture_index.status {library_id}` → `CaptureIndexStatus`；只读本库的持久计数及当前 Service 实例的最新作业，不启动读取。拍摄时间与指纹两类作业先取进度，再读数据库。作业在查询期间结束时，当前响应仍可能为运行中，下次轮询可得到已提交的终态和计数。
- `library.capture_index.start {library_id}` → `CaptureIndexStatus`；显式后台处理启动时仍为pending的实体文件。同库已有running/stopping作业时返回该作业；同一Service实例内另一库正在运行时返回`E_IN_USE`。
- `library.capture_index.cancel {library_id,job_id}` → `CaptureIndexStatus`；校验最新job_id，活动作业转stopping，终态作业保持原状态。无作业返回`E_NOT_FOUND`，job_id已变返回`E_CONFLICT`。
- `asset.facets {library_id}` → `{cameras:[{value,count}],lenses:[{value,count}],captured:{first,last}}`：库内未丢失照片的机身与镜头（按数量降序，各最多 200 项）及拍摄日期范围，供筛选菜单使用，只读索引。
- `asset.list`、`asset.ids` 和 `asset.stats` 可选 `review_state`。普通筛选先限定文件，配对后再按代表照片区分留用（`pick`）、淘汰（`reject`）、有星无旗（`rated`）和无星无旗（`unmarked`）。该条件对应概览四项，文件数与容量仍包括这些照片在原筛选范围内的两份文件。历史标记不一致时同一照片不会同时计入两项。此条件不写入智能精选集规则。
- `asset.get {id}` → `Asset`，附 `color_label` 与 `keywords?:string[]`。`asset.get`、`asset.list` 和选片复核详情会为 UNC 路径和已识别的网络映射盘附加 `network_path:true`，供界面安排预览和隐藏本地废纸篓操作。此值不表示在线，也不授权文件访问。远端只读索引与离线快照，不发起图像正文请求。普通本机文件按需检查变更。对网络文件夹，`asset.get` 仅读取目录索引，显式刷新或渲染时才检查原文件。已移到废纸篓的 ID 返回 `E_NOT_FOUND`。
- `asset.rate {id,rating}`、`asset.flag {id,flag:'none'|'pick'|'reject'}`、`asset.label {id,color_label:'none'|'red'|'yellow'|'green'|'blue'}` 返回更新后的 `Asset`。评级为 0–5 的整数，旗标与色标默认为 `none`。
- `asset.mark_batch {ids,rating?,rating_delta?,flag?,color_label?,return_changes?}` → `{updated,changes?}`。每次接受 1–1000 个同库资产，至少设置一项。可用 `rating_delta:1` 或 `-1` 代替 `rating`，按每个实体文件自己的星级增减并限制在 0–5 星。单张与批量打标都会在一个 SQLite 事务内更新整组配对文件。重复 ID 只处理一次。默认只返回 `updated`，表示匹配的实体文件数，含原值未变的文件。
  - 显式传入 `return_changes:true` 时，还返回 `changes:[{id,before,after}]`，包含实际变化的每个实体文件，包括被折叠的配对成员。`before` 和 `after` 的字段相同，只含本次值有变化的 `rating`、`flag` 或 `color_label`。全部未变化时返回空数组，不需撤销。
  - `asset.mark_batch {ids,restore:changes}` → `{updated}`。撤销时提交这一批原始的 `ids` 和非空回执，不要同时提交新标记。服务在同一写事务中核对每个成员仍在选择范围或当前配对内，且相关字段仍等于 `after`，再按成员分别还原为 `before`。其他字段保留，包括后续新增的标记。`updated` 是还原的实体文件数。也可传 `return_changes:true` 获取反向回执。
  - 记录已移除或在废纸篓中返回 `E_NOT_FOUND`。跨库、越界、重复回执、字段不匹配或成员超出范围返回 `E_INVALID`。相关值已改变或重复撤销返回 `E_CONFLICT`。任一校验或写入失败整批回滚。大选择应先固定 `asset.ids` 的结果，分批保存原始 ID 和回执，再逆序逐批撤销。多个请求不共享事务。
  - 打标不改变原片或使图像预览失效。开启自动同步时，提交后再尝试为改动成员写入本地或远端 `.xmp`。伴随文件不参与 SQLite 事务。
  - 桌面图库和查看器通过 `BroadcastChannel('lumen.catalog.flags')` 向其他查看窗口同步已提交的标记。消息为 `[{id,rating?,flag?,color_label?}]`，每个发生变化的配对成员单独列出。写入成功后取回执的 `after`，撤销成功后取 `before`。省略字段保留原值，`0` 星和 `none` 表示清除。可见窗口即时更新，隐藏窗口按文件和字段合并，重新显示时应用。该通道不传路径、原图或其他元数据，不生成新写入和撤销记录。独立查看器向图库发送的 `asset-updated` 事件继续负责刷新列表和统计。
- `edit.set {id,recipe?,patch?}` 写入完整配方或修改已有配方。使用 `recipe:null` 重置。配方省略 `version` 时按 v1 处理。显式指定不支持的版本、未知顶层字段或把整个命令响应当作配方传入时，返回 `E_INVALID`，保留原配方。支持的顶层字段为 `version`、`geometry`、`optics`、`wb`、`tone`、`curve`、`color`、`hsl`、`masks`、`detail` 和 `super_res`。
- `edit.batch_apply` 接受 `{ids,recipe?,patch?,sections?,label?,source?}` 或 `{items:[{id,recipe?,patch?,sections?}],label?,source?}`，每次最多 1000 项，共享同一批次 ID。返回 `{batch_id,updated,updated_ids,skipped}`，跳过视频，没有可编辑照片时 `batch_id` 为 `null`。`edit.batch_auto` 的批量自动优化也可按批次撤销。
- `edit.batch_list {limit?}` 返回最近的批次及其 `undone` 状态，默认 20 项。`edit.batch_undo {batch_id}` → `{batch_id,restored}`。撤销前在写事务内核对整批照片当前的编辑和裁剪配方。批次或照片已移除时返回 `E_NOT_FOUND`。批次已撤销或有照片在此后又被编辑时返回 `E_CONFLICT`，请先撤销后续编辑。后续打星或改旗标不会阻止撤销，也不会被撤回。任一核对或写入失败均不改变照片及批次状态，可在解决问题后重试。
- `collection.list {library_id}` → `Collection[]`。`collection.get {id}`、`collection.create {library_id,name,kind?,rules?,asset_ids?}`、`collection.update {id,name?,rules?}` → `Collection`。返回字段为 `{id,library_id,name,kind:'manual'|'smart',rules?,rule_error?,item_count,created_at}`。`collection.delete {id}` → `{id}`，只移除虚拟精选集。
  - 默认为手动精选集。创建和可选的初始 `asset_ids` 同事务提交，最多 100,000 个输入 ID。安装版 0.3.1 曾忽略初始列表，混用旧服务时须复核 `item_count`。`collection.add_assets {id,asset_ids}` → `{added,collection}`，`collection.remove_assets {id,asset_ids}` → `{removed,collection}`。每次 1 至 100,000 个 ID，按当前配对规则展开并去重。找不到、已回收、跨库或写入失败会回滚整批。`added` 和 `removed` 计实际变化的文件数，`item_count` 计当前可见照片数。
  - 智能精选集用 `rules` 保存列表筛选条件，拒绝手动成员、未知字段、跨库、引用其他精选集及分页条件。旧规则损坏时返回 `rule_error`，不影响其他精选集。查询该集会返回 `E_INVALID`，须先重新编辑规则。
- `library.keywords {library_id}` → `[{path,count}]`。每条路径包含所有子级命中，配对后每张只计一次。与图库列表一致，排除废纸篓和已确认缺失的本地原片。先按命中数降序，再按路径升序，最多 500 项。
- `asset.keywords.set {ids,replace?:string[],add?:string[],remove?:string[]}` → `{updated,keywords:string[]}`。同库每次 1 至 1,000 个 ID，扩展配对。先以 `replace` 替换，再移除、添加。`replace:[]` 表示清空。支持 `>` 或 `|` 分隔，最多 8 层、160 字符。无有效操作、同时添加和移除同一路径、非法路径或失效 ID 会拒绝整批。`keywords` 是首个 ID 最终的路径列表。`updated` 统计改变的实体文件，仅对这些文件按策略同步 XMP。重复提交相同内容返回 0，不触发写入。
- `asset.refresh {id}` → `Asset`；显式更新原图，包含固定离线版本。远端新文件完整接收、核对长度、计算 SHA-256 并校验发布后才切换引用。即使旧版本没有指纹，刷新也会记录新摘要；网络、预约或发布失败保留旧缓存。评级与裁剪保留。
- `asset.fetch_original {id}` → `Asset`；显式获取缺失原图，已有当前缓存时复用；允许手动预览策略下下载。
- `asset.offline.set {id,pinned:boolean}` → `{asset_id,pinned,stats}`；固定前先取得完整原图，固定当前快照并计入总限额。远端重扫发现更新后不自动替换该快照；`asset.get` 附 `cache_update_available=true`，由用户执行 refresh 更新。解除固定允许作用于已移除库留下的孤立固定项。
- `file.open {path}` → `Asset`；只索引指定文件，独立查看不隐式扫描同目录或新增可见图片库。
- `asset.preview {id,tier?:'t256'|'t512'|'t1024'|'p2560'|'full',uncropped?,prefer_raw?,max_size?}` → `{width,height,source,tier,coordinate_mapping?,asset?}`，只返回元数据，不含像素（旧 `data_url` 已移除）；像素经下文 `neb` 协议获取。默认 `p2560`，应用配方；查焦放大超过 `p2560` 时按需请求 `full`（最长边 9600px）；编辑裁剪时以 `uncropped=true` 请求方向校正后的全图。RAW 在各档位默认优先使用相机内嵌全尺寸 JPEG（`prefer_raw` 缺省或 `false`），传 `prefer_raw=true` 时强制使用 RAW 传感器显影（若该 RAW 仅含远小于传感器分辨率的缩略图，`p2560`/`full` 也会自动回退传感器显影）。未知 tier 返回 `E_INVALID`。`max_size`（32–4096）已弃用，保留一个版本：未给 tier 时映射为最长边不小于它的最小档，大于 1024 映射为 `p2560`；同时给出时以 tier 为准。桌面响应的 `coordinate_mapping={orientation,full_width,full_height,crop,preview_width,preview_height}` 记录实际渲染采用的 EXIF 方向、裁剪前方向校正后的帧尺寸及实际像素取整后的归一化裁剪；用于可靠的画面叠加与 1:1 比例换算，不修改图像。
- 远端预览因获取策略需要手动下载，或内嵌预览实际超出分段读取预算时，返回 `E_DOWNLOAD_REQUIRED`；前端可调用 `asset.fetch_original` 后重新预览。预算耗尽不自动升级为完整下载，即使当前为自动获取策略。
- `asset.focus {id}` → `FocusInfo`；独立读取相机对焦元数据；远端优先有界分段读取，缺少可靠Range能力时返回不可用，不为自动能力检测下载整份原图。与RAW传感器解码是否成功无关。查看器在当前 `asset.get` 成功后自动检测可用性，不预取其他照片；显示开关只控制覆盖层。
- `asset.histogram {id,prefer_raw?:boolean,uncropped?:boolean}` → `{red:number[],green:number[],blue:number[],luminance:number[],pixels:number,source:string,asset?}`。按同模式 `p2560` 显示预览取样，每通道 256 个箱。缺省使用自动模式和保存的配方。显式请求传感器解码失败时返回错误。
- `asset.crop {id,x,y,width,height}` → `Asset` (normalized 0..1, oriented coordinates)
- `asset.reset_crop {id}` → `Asset`
- `asset.export {id,destination,max_edge?,quality?,create_parent_dir?,color_space?:'preserve'|'srgb'|'display_p3'|'adobe_rgb'}` → `{path}`（新建 JPEG，绝不覆盖。`create_parent_dir=true` 允许新建最后一级自动子目录。该子目录若是符号链接、目录联接或其他重解析点，返回 `E_PATH`。渲染结束及最终发布前再次检查。`max_edge` 范围 `256..=16384`，仅缩小不放大；`quality` 范围 `30..=100`，默认 `95`；`color_space` 默认 `'preserve'`，显式指定目标色域时在线性光空间执行 3×3 矩阵色域变换并嵌入标准 ICC v2.1 配置）
- `asset.export_original {id,destination}` → `{path,bytes}`。按原字节导出照片或视频。可用的远端原片缓存优先复用，离线固定版本按自身快照校验。未缓存时直接流式写到同目录临时文件，完整读取请求只接受 HTTP 200 且无 `Content-Range` 的响应。空文件、已知大小不符或本地读取期间大小、修改时间发生变化时拒绝交付。所选版本有 SHA-256 指纹时边复制边核验，摘要不符返回 `E_CHECKSUM`。如已确认远端原片被更新为同样大小的新版本，显式 `asset.refresh` 可更新缓存并计算新指纹。
- 原片与调色导出都在写入完成后以不覆盖方式发布。目标名称被占用时返回 `E_EXISTS`，可尝试新名称。写入、同步与提交等其他 I/O 失败返回 `E_IO`，不要按重名反复重试。
- `xmp.policy.get {}` 和 `xmp.policy.set {auto_write:boolean,remote_auto_write?:boolean}` 均返回 `{auto_write,remote_auto_write}`。`auto_write` 是自动写入 `.xmp` 的总开关，默认开。WebDAV / S3 还需 `remote_auto_write` 同时开启，默认关。旧版显式保存过总开关为开启的用户沿用原选择，未保存过设置的新旧图库都默认关闭网络自动写入。省略 `remote_auto_write` 保留该偏好。两个值在同一事务中存入 `app_settings`。手动调用 `asset.xmp.write` 独立生效，读取和入库不依赖自动写入开关。
- `asset.xmp.write {ids?:string[],library_id?:string}` → `{written,skipped,errors:[{id,path,message}]}`；`asset.xmp.read {ids?:string[],library_id?:string}` → `{updated,skipped,errors:[{id,path,message}]}`：非破坏性双向同步 Adobe/Lightroom/Capture One 兼容 `.xmp` 伴随文件（`xmp:Rating`、拒片 `Rating="-1"` / `xmpDM:pick` / `neb:Flag`、`xmp:Label` 红/黄/绿/蓝色标、`dc:subject` 扁平词 + `lr:hierarchicalSubject` `|` 分隔层级关键词、轴对齐 `crs:HasCrop` + `CropLeft/Top/Right/Bottom`），保留第三方已有 `crs:*` 冲印参数与非托管标签，原图文件严格只读；支持本地目录及远端存储（WebDAV / S3，不改动原片且原子/条件更新同名 `.xmp`）；初始扫描本地或远端目录时若发现同名 `.xmp` 自动导入星级、旗标、色标、层级关键词与轴对齐裁剪。
  - 本地先查找同主名的 `照片.xmp`，不存在时才尝试 `照片.JPG.xmp`。每组只检查扩展名的 8 种大小写组合，不枚举整个照片目录。存在不同身份的候选、链接重定向、内容损坏或文件版本冲突时保留原文件并报告原因。
  - 远端读写按图库、连接版本、目录前缀和对象键绑定。连接更改后，排队的自动写入失效，本地标记保留。手动同步会报告受影响照片的错误，可检查位置后重新同步。已发出的网络请求可能完成，读取返回后会在应用到图库前再次校验。仅在当前父目录中匹配主名完全相同、扩展名大小写不限的 XMP。目录无法列举或有多个候选时停止该项操作，不猜测路径。
- `asset.list` 另接受 `folder`（库内相对路径，已剥离图片库本级 `source_prefix`，如 `01 岚山`，含子文件夹；只匹配完整的路径段）、`rating_max`、`focal_min`/`focal_max`（EXIF Focal Length，mm）、`iso_min`/`iso_max`，均为闭区间。“未处理”即 `{flag:'none',rating_max:0}`。
- `asset.stats`（与 `asset.list` 相同的筛选参数）→ `{photos,files,bytes,picks,rejects,rated,unprocessed,undated,days:[{day,count}],cameras:[{name,count}],lenses:[{name,count}],focal:[{label,min,max,count}],iso:[{label,min,max,count}]}`。照片数按网格的配对折叠计算，`files`/`bytes` 计所有文件。每个 `focal`/`iso` 分组的 `min`/`max` 可直接作为筛选参数。选片漏斗按显示代表项分类。日期、机身、镜头、焦段和 ISO 各分组分别去重。同一对文件的参数不同时，可落入多个分组。任一命中成员有日期即视为已有日期。
  - 如同一组照片有两个不同日期，按周或月聚合时可能出现重复。需要时另返回 `timeline_overlaps?:{week:Record<string,number>,month:Record<string,number>}`。周键为 ISO 周一日期 `YYYY-MM-DD`，月键为 `YYYY-MM`。各期的每日计数之和减去对应值即为照片数。缺省值为 0。
- `library.folders {library_id}` → `{library_id,total,folders:[{path,name,count,children}]}`：库内直接子文件夹树（不包含图片库本级根目录节点），计数与网格一致（配对算一张）；`path` 即 `asset.list` 的库内相对 `folder`。
- `asset.trash {ids,expected_flag?:'reject',expected_members?:Record<string,string[]>}` → `{trashed:[id],tokens:{[id]:操作标识},failed:[{id,message}]}`。默认只移动明确选中的本地原片。启用配对后，按筛选前的配对关系一并移动未标记为丢失的同组 RAW 或 JPEG。存在歧义时不扩展。网络存储照片返回 `E_REMOTE`。移动和恢复均根据实际路径重新核对网络位置，覆盖 UNC、Windows 网络映射盘与远端来源。原路径或父目录被链接、Windows 重解析点重定向，或文件大小、修改版本、已有指纹与索引不一致时，整组预检失败。系统移动逐文件执行，可能部分成功，撤销应使用实际返回的 `trashed`。移入后记录 `trashed_at` 和回收项标识，在列表、计数与移动识别中隐藏，评级、旗标与裁剪保留 30 天。
  - `expected_members` 是每个请求 ID 对应的文件清单。网格、查看器的常规移动和选片清理都会携带。整库全选时，已显示的成员按全选前的网格记录，未加载部分取自 `asset.ids` 的 `companions`。清单必须包含该 ID，可另含一个不同的配对 ID。每批只包含当前 `ids` 对应的键，缺项、重复成员、空值或在还原时传入该字段返回 `E_INVALID`。执行时若某一组的实际文件清单发生变化，该组返回 `E_CONFLICT` 并保留原片。其他组仍可处理。省略时按当前图片库的配对规则展开。
  - 批量清理淘汰照片时传 `expected_flag:'reject'`。每移动一份文件前，在同一个 SQLite 写事务内核对实际配对组全部成员的旗标。若任何成员已被留用或取消淘汰，未移动的文件保留在原处，`failed[].message` 以 `E_CONFLICT` 开头。已完成的移动仍提供回执。直接选择照片移入废纸篓时可省略此条件。传 `null`、其他值或在 `asset.restore` 中传入 `expected_flag` 会返回 `E_INVALID`。
- `asset.restore {ids,expected?}` → `{restored,failed}`。界面撤销时按本批 `ids` 从移除结果的 `tokens` 取出对应子集传给 `expected`，不传系统回收站路径。缺项或标识格式错误会在操作前返回 `E_INVALID`。若另一窗口已还原再移除，原操作的标识在事务内失配，该文件返回 `E_CONFLICT`，不会还原另一次移除。省略 `expected` 的显式还原仍针对当前回收项。按回收项标识将照片放回原处。原处已被占用、上级目录被重定向或无法核实旧回收项身份时拒绝恢复。在系统废纸篓中手动放回后，扫描和单文件打开需核对登记的卷、文件标识、长度与修改时间。无可用回执或身份不符时报告 `E_CONFLICT`，保留旧记录。新照片应先改名，再核对原片和重扫。数据库写入失败时，会尝试将刚移入废纸篓的文件放回原处。若无法补偿，或文件已恢复但目录提交失败，`failed[].message` 中的 `E_RECOVERY` 会给出核对及重扫提示。
- `file.siblings {path}` → `{folder,index,files:[{name,path,size}]}`：所给文件所在目录中的影像文件，按名称排序，只读目录项，不读图像内容、不建立索引。独立查看器据此在同一文件夹内前后浏览，切换到某张时再 `file.open`。
- 本地和远端的直方图使用预览键区分图像版本、配方、原始底图和传感器模式。缓存命中时复用结果。编辑器未保存的调色由本地画布实时取样，独立于命令行返回的直方图。

`Library={id,name,root,created_at,storage_id,source_prefix,hidden,pair_raw_jpeg,source_kind,source_name,source_endpoint,source_revision?,connected,network_path?,asset_count,latest_capture,cover_asset_ids}`。`library.list` 的汇总取自同一个索引快照，`asset_count` 统计未移入废纸篓、未标记丢失的文件数（RAW 与 JPEG 各计一份），`latest_capture` 为其中最新的拍摄日或 `null`，`cover_asset_ids` 最多 4 个可用或远端文件。`source_prefix` 相对于存储源的 root；远端库的 `root` / `Asset.path` 是历史稳定逻辑路径，不保证指向现用物理缓存。实际I/O按缓存对象的root/relative_path解析，迁移不改库绑定或资产身份；原始位置用来源字段表示。独立打开文件的隐藏库不出现在 `library.list` 和默认 `asset.list` 中。

`pair_raw_jpeg=true` 时，同库、同目录、同文件名主体且恰好一份 RAW 和一份 JPG/JPEG，二者的导入批次相同（或都未登记批次）才配对，文件名主体区分大小写，扩展名忽略大小写。配对在筛选前确定。按批次登记变化会使旧的配对和分页缓存失效，避免自动切换编辑源、同步标记或回收时涉及其他导入。只有一份命中时显示命中的文件。两份都命中时优先显示未丢失的文件，再优先显示有编辑的 RAW，其他情况显示 JPEG。按代表文件的字段排序。配对项附 `variants:[{id,filename,extension,kind,has_edits,size,missing}]`，按 RAW、JPEG 顺序排列。两份文件可以分别打开、编辑和导出，打标与关键词操作作用于整组。读取 XMP 后，如果 RAW 的编辑状态发生变化，下次列表查询会重新选择代表文件。

本地配对中有一份已标记缺失时，剩余文件单独显示，缺失项不能作为编辑源或跟随批量操作。同名文件的歧义检查仍包含缺失记录，以免误配。

`Asset={id,library_id,path,filename,extension,kind:'raster'|'raw'|'video',size,modified_at,created_at,captured_at,capture_status:'available'|'missing'|'pending',width?:number,height?:number,rating:number,metadata:Record<string,string>,crop?:{x,y,width,height},availability:string,source_key:string|null}`。视频资产（`kind='video'`）索引容器宽高、旋转方向、`Duration`、`Duration Seconds`、`Video Codec`、`Frame Rate` 及 QuickTime `Camera`/`Lens`/拍摄时间；macOS 通过硬件加速 `AVAssetImageGenerator` 提取关键帧海报缩略图，无关键帧解码器或不支持 Range 的远端存储自动回退至等比视频暗色封面卡，绝不为生成缩略图下载整部远端大视频。视频完整支持星级、旗标、色标、关键词、精选集、`.xmp` 伴随文件与 `asset.export_original` 原片导出；静态图像专属能力（`asset.crop`、`asset.histogram`、`asset.export` JPEG 重编码）对视频明确返回 `E_UNSUPPORTED`。远端 `path` 为缓存位置，`source_key` 为存储源内原始键；`asset.get`不下载正文，preview/histogram/export可按需获取并解析，文件名始终保留原名。未获得远端修改时间时 `modified_at` 为空，不把缓存写入时间伪装成拍摄或原始修改时间。

`captured_at`只来自相机EXIF DateTimeOriginal及可用的SubSecTimeOriginal，规范为`YYYY-MM-DDTHH:mm:ss.nnnnnnnnn`；按相机墙上时间排序，不转UTC，不从文件创建/修改时间、EXIF DateTime或入库时间回退。有效OffsetTimeOriginal保留在metadata的`Capture Time Zone`，缺失时不猜测；排序也不按该offset跨时区换算。未知`captured_at`为空。`capture_status=available`表示已有有效值；missing表示已检查但未获得有效值，包括未记录、记录无效或格式暂不支持，不能一概解释为相机未记录；pending表示尚未完成检查或读取失败后仍待重试。v4→v5仅从SQLite已有metadata建立拍摄索引，保留id/评级/裁剪，不读原件、不解码像素、不访问网络；已有有效或无效DateTimeOriginal记为已检查，没有该记录的旧资产仍为pending。

`created_at`是源文件系统的创建/birth时间或WebDAV成功属性中的DAV:creationdate，统一UTC RFC3339纳秒精度；未知为空，不回退到EXIF拍摄时间、入库时间、缓存文件或S3 LastModified。v3→v4迁移保留原索引/评级/配方，旧本地库首次选择创建排序时补齐真实元信息，文件IO不持Core数据库锁，未知结果也记录已检查，后续scan/refresh重试。旧远端库须扫描更新才能补充服务端创建属性；浏览器File无创建信息时保持未知。文件详情仅在已知时显示创建时间。

界面将captured_at命名为“拍摄时间”（默认），created_at/modified_at保留并命名为“文件创建时间”/“文件修改时间”。浏览器File只提供修改时间，不能据此伪造创建或拍摄时间。

### 拍摄时间后台索引

远端拍摄时间和指纹任务绑定启动时的存储位置版本。发起读取和退回顺序读取前会核对版本，响应结束后在记录结果前再次核对。连接在此期间发生变更时停止该任务，不把旧结果写入新连接的索引。已完成的项保留。

三个`library.capture_index.*`命令均返回：

```ts
type CaptureIndexStatus = {
  library_id: string;
  total: number;
  known: number;
  missing: number;
  pending: number;
  job: null | {
    id: string;
    library_id: string;
    status: 'running' | 'stopping' | 'completed' | 'cancelled' | 'failed';
    total: number;
    processed: number;
    found: number;
    missing: number;
    failed: number;
    error: string | null;
  };
};
```

拍摄时间和内容指纹统计均排除已移到废纸篓的文件，按实体文件计数，不受网格筛选、分页或 RAW/JPEG 合并影响。拍摄时间统计满足 `total = known + missing + pending`。已标记文件缺失的待查项保留在 `pending`，重扫找回后可再启动。`job.total` 是启动时未标记文件缺失的候选数。processed为已处理候选数（包括错误及因已被其他操作更新而跳过的项），found/missing只计本次成功写入的有效/无有效时间结果，failed为读取失败数，因此processed不保证等于found+missing+failed。error为首个单项错误或使任务提前停止的作业错误，正常无错时为null。无候选时立即返回completed且job.total=0；候选处理结束但有失败项时为failed，网络/认证失败可提前停止。错误项不标为missing，仍保留pending供再次start重试。

静态图像读取 JPEG APP1 EXIF、经典 TIFF 主 IFD0→ExifIFD、Canon CR3 ISO-BMFF `moov/uuid(CMT1/CMT2)` 或 HEIC/HEIF/AVIF ISO-BMFF `meta/iinf(Exif)` 中的 DateTimeOriginal/SubSecTimeOriginal/OffsetTimeOriginal。这适用于采用上述结构的图像与 RAW，不解析 MakerNote、BigTIFF 或缩略图/子图的拍摄时间。单项解析累计读取上限128KiB，单目录512/总计1024条目、单字段256字节、JPEG最多256段。越界、结构损坏、传输或预算耗尽返回错误并保留pending；已确认不支持的容器或无效日期记为missing。已存在当前版本原图缓存时可复用租约读取；否则远端优先使用版本锁定Range。Range不可用且允许安全回退时，仅从单个GET响应逐64KiB读取最多1MiB前缀并重试解析，不拼接不同响应，不发布或增加原图缓存。图像 EXIF 的解析预算为 128 KiB，底层 Range 传输另受 256 KiB 块、16 MiB 和 128 请求等边界约束。ISO-BMFF / QuickTime 视频使用独立容器解析器，顺序回退最多读取 256 KiB 的前缀。视频 `moov` 或 HEIF 的 EXIF 偏移超出可读范围时保留为待查，允许缓存原片后重试。

后台不持全局catalog锁、不进入预览/下载队列，不解码图片像素；当前项使用库与资产租约，核对库绑定及登记版本后仅写入拍摄字段，不改评级、裁剪、尺寸和其他元数据。cancel是协作式停止：当前读取可完成并保留结果，发起下一项前停止，随后转cancelled；切换页面不取消。已完成索引持久化，但job仅保存在当前Service实例内存，重启不续跑；重启后status的job为null，再次显式start处理剩余pending。单次CLI进程不提供跨调用持久后台作业，持续任务应由常驻Service承载。

界面仅在running/stopping时每秒读状态，终态后统一重新查询已加载窗口；拍摄元数据变化不递增preview_revision或重新解码已加载缩略图/直方图，不逐项发起全库查询。

Metadata uses human-readable keys (Camera, Lens, ISO etc); absent data remains absent. Re-scan preserves rating and crop.

远端扫描上限为50k条目、2048目录、4096页；未完整完成时保留已有索引，不将未枚举项目标记为丢失。普通缓存按版本复用，离线固定保留用户选中的快照。重扫能发现大小变化，外部写入导致的同尺寸变化需要显式 `asset.refresh`。Lumen 自身导入时按本次发布的 SHA-256 登记版本，同路径同大小的新内容也不会沿用旧预览或旧指纹。已固定的快照仍需用户明确更新。导入关联 XMP 时只接受与本次复制回执长度及摘要均一致的字节，源卡不可用或文件已变化时尝试读取已发布的文件。缓存清理与磁盘策略见下节。

远端 `asset.get` 的额外字段为 `cache_pinned?:boolean` 与 `cache_update_available?:boolean`；固定快照的只读尺寸/EXIF/大小及拍摄时间字段来自快照，评级与裁剪始终使用当前记录。旧快照缺少拍摄索引字段时，仅从该快照的有效EXIF Original推导available；无有效值保持pending，不冒充已检查。预览/直方图可附带 `asset` 补齐冷图元数据，前端应核对id后接收。

`asset.list.rating` 表示最低星级，`asset.rate.rating` 为 0–5 整数。预览档位为五档：`t256`/`t512`/`t1024`/`p2560`/`full`（最长边 256/512/1024/2560/9600px）；网格按滑块尺寸与 devicePixelRatio 选档，最高 `t1024`；查看器默认请求 `p2560`，放大超过 `p2560` 分辨率时后台无缝升级到 `full`。直方图基于已应用裁剪的渲染图，不能作为传感器 RAW 直方图。预览与 JPEG 导出保留源文件内嵌 ICC 配置（如 Display P3 / Adobe RGB），若相机内嵌 JPEG 或源文件未附 ICC 但 EXIF 标注 `ColorSpace=2` / `InteropIndex=R03` 则自动合成标准 `Adobe RGB (1998)` ICC v2.1 配置；导出剥离源 EXIF，永不修改原文件。

`FocusInfo={status:'available'|'missing'|'unsupported',reason?:string,source:'nikon_afinfo2'|null,coordinate_space:'oriented_full_image',orientation:number,image_width?:number,image_height?:number,regions:[{x,y,width,height,kind:'selected'|'active'}]}`。区域为按主EXIF方向校正后的完整图像归一化矩形，未应用用户裁剪；宽高是对应方向下AF坐标帧尺寸。当前只解析标准JPEG EXIF/TIFF（含NEF）中的Nikon Type3 MakerNote（2.10/2.11）AFInfo2 0300/0301、0400/0401/0402显式坐标；040x使用独立的Expeed 7布局（Z5 II实片为0402），不推断纯点位bitmask、不读取其他私有字段、不返回MakerNote原文。记录缺失与格式/版本不支持明确区分，损坏或越界数据不猜测为中心点。

查看器核对实际预览的方向及帧比例后，按实际crop映射并裁边区域，跟随缩放/平移；无法可靠显示时将对焦按钮置灰，原因放在悬停提示与可访问描述中，不占用画布。裁剪编辑期间暂隐藏对焦框。选定区域不代表合焦成功或最终最清晰区域，锁焦后重新构图、主体移动或后期编辑可使其不再对应当前主体。

RAW 传感器解码失败时，查看与直方图可回退到标准 TIFF IFD / IFD1 / SubIFD 中最大的可解码内嵌 JPEG，`source=embedded_jpeg`。默认选择内嵌图并不表示传感器解码失败。仅当 `Decode Status` 或请求错误明确给出解码限制时，界面才显示“RAW 原始解码不可用”。若 RAW 元数据头也无法解析，Asset 宽高使用方向校正后的预览尺寸，并附 `Preview Source/Preview Dimensions/Decode Status`，不能视为传感器分辨率；元数据头可读时仍保留原始尺寸，实际渲染来源以预览/直方图响应为准。JPEG 自身有效 EXIF 方向优先，再采用所在 IFD 和主/父 IFD 方向。`asset.export` 始终要求 RAW 传感器解码成功，绝不悄悄导出内嵌预览。

该回退只读取经典 TIFF 明确标注的 JPEGInterchangeFormat/Length，或 Compression 6/7 的完整单条 JPEG strip；不扫描 JPEG 签名、不解析 MakerNote/BigTIFF、不拼接多 strip。上限：32 个 IFD、深度 8、每目录 1024/总计 4096 条目、16 个候选、单 JPEG 32 MiB、累计读取 96 MiB、目录元数据 1 MiB、单图 120 MP、候选累计解码 240 MP；原文件仍限制 512 MiB。EXIF ASCII 字段去除空白/NUL 填充，空字段省略，原始有效字段保留在 EXIF 展开区。

Nikon Z 5 II（`NIKON Z5_2`）和 Z 30（`NIKON Z 30`）使用 rawler 0.8.0 的机型资料与传感器解码，适用于本地预览、内存预览及 JPEG 导出。其余相机继续使用 rawloader 0.37.2。两条路径在转换到 D65 的 sRGB 空间后归一化白点。上述两种 NEF 还可利用同一文件 IFD0 内可信的低分辨率 RGB 参考估计全局亮度曲线。参考缺失、错位或不可靠时跳过曲线估计。不读取同名 JPG，显影像素来自传感器，返回 `source=raw_demosaic`。`Decoder` 标注后端，内嵌图仍返回 `embedded_jpeg`。HE / HE*（TicoRAW）在头探测阶段即拒绝，检查结果写入 `Decode Status` 并回退内嵌 JPEG；强制传感器预览及 JPEG 导出明确报不支持。不因此宣称支持其他 rawler 机型或 CR3 传感器显影。

## 工作流（core / service）

每项工作独立保存阶段进度。同一批照片可以供多项工作使用。留用、淘汰、星级与编辑仍随照片共享，修改这些标记不会自动完成阶段。

- `workflow.list {}` → `{items: Workflow[]}`。列出全部图片库的工作，包含已完成、已归档和来源失效的工作。按 `updated_at` 降序排列，时间相同时按 `id` 升序排列。
- `workflow.get {id}` → `Workflow`。按 ID 读取单项工作的当前来源及进度。来源失效时仍可查看工作。
- `workflow.create {name, library_id, folder?, import_batch_id?, stages: string[], expected_binding?}` → `Workflow`。工作名为 1–100 个 Unicode 码点，阶段为 1–12 项，每项 1–32 个码点。名称去除首尾空白后须为非空单行文本。新工作的 `completed=0`、`archived=false`、`revision=1`。
- `workflow.update {id, expected_revision, name?, stages?, completed?, archived?}` → `Workflow`。每次请求执行一种操作，可同时修改名称和阶段，或单独设置已完成阶段数，或单独切换归档状态。来源不可改。有效变更使版本加一，相同值保留原版本和时间。撤销时也要使用最近一次响应中的版本。

`Workflow` 包含 `{id, name, library_id, library_name, source_unavailable, folder?, import_batch_id?, batch?: ImportBatch, stages: string[], completed, archived, revision, created_at, updated_at}`。时间为 UTC RFC 3339 字符串。无值的 `folder`、`import_batch_id`、`batch` 省略。批次通过实际 ID 关联，与 `import.history` 使用同一份目录记录，超过 `import.batches` 最近 200 条的范围仍可用。

创建时仅检查本机索引中的可见图库和可浏览文件。所选范围只有已确认缺失的本地原片或废纸篓记录时，返回 `E_NOT_FOUND`。传 `folder` 使用 `library.folders` 的相对路径，区分大小写，含子目录。省略或传空字符串代表整库。传 `import_batch_id` 限定到本库对应批次，不能同时指定非空目录。客户端可将选择来源时 `library.list` 返回的原始字段作为 `expected_binding: {root: string, storage_id?: string | null, source_prefix?: string}` 传入。创建事务内按原值比对，省略的存储 ID 和前缀分别视为 `null` 和空串。绑定已变更时返回 `E_CONFLICT`。传入的路径只用于比对，不会打开或写入该路径。

工作范围随索引变化。列表不读取原图，也不逐项请求照片统计。查看工作时向 `asset.stats`、`asset.list`、`asset.ids` 传入可选的 `workflow_id` 和工作对应的 `library_id`、`folder`、`import_batch_id`。查询会在读取照片的同一事务内校验来源，包括缓存命中时。工作不存在、来源失效或范围不一致时返回 `E_CONFLICT`。可叠加星级、旗标等普通筛选。`workflow_id` 只随当前查询传递，不能写入智能精选集规则。`asset.cull_marks` 仍按冻结的文件 ID 读取。

从工作进入查看器时，`asset.ids` 先在同一个查询中校验来源并返回成员 ID。显式切换到配对文件时可传 `include_companions: true` 核对配对关系。打开前若来源变更、请求的照片已移出或清单不完整，查看器不使用临时封面或部分列表代替校验结果。

`completed` 是连续确认的阶段数，取值为 0 至阶段总数，每次可前进或回退一步。等于总数即已完成，归档另行控制。编辑须保留已确认阶段的名称和顺序，不能通过增删阶段完成或重开工作。归档后须先恢复才能编辑。

工作以附加表保存在 schema 15 中。移除图片库、更换绑定或删除对应批次会使来源永久失效、保留原库名并递增版本。失效工作仅支持归档和恢复，`source_unavailable=true` 时客户端不应继续使用原库 ID 查询照片。保留照片身份的 `library.relocate` 迁移、同一目录的直连与本地存储源双向转换都会同步更新绑定。存储暂时离线或范围内暂时没有照片不会使来源失效。

参数非法、跳步、修改已确认阶段或同时提交不同操作返回 `E_INVALID`。工作、图库、批次不存在或创建范围内没有可用索引记录返回 `E_NOT_FOUND`。版本不符或工作当前状态不允许修改返回 `E_CONFLICT`，客户端应重新读取后让用户决定下一步。

## 本机缓存（service + core/cache）

- `cache.stats {}` → `{policy,location,usage,objects_count,pinned,migration}`。
- `cache.policy.set {budget_bytes?,max_unused_days?,preview_policy?}` → 完整stats；总上限1–1024GiB，默认10GiB；普通原图默认30天未使用回收，0表示仅按容量。`preview_policy='automatic'|'manual'` 决定不能分段预览时是否自动完整获取。降低容量不能突破固定、在用、预约及不可托管内容的保护边界。
- `cache.prune {originals:boolean,previews:boolean,temporary:boolean,dry_run?:boolean}` → `{reclaimable_bytes,freed_bytes,skipped_bytes}`；预检不删除文件，实际清理跳过固定、租约中和迁移中的对象。不删除远端/本地用户原件、评级、裁剪或凭据。
- `cache.location.check {path}` → `{path,valid,can_use,hard_links,available_bytes,reason}`；检查专用目录归属、库/应用数据冲突、链接/卷根、可写与无覆盖发布能力。当前FAT/exFAT不支持安全硬链接发布，明确拒绝。非法目录也可返回命令错误。
- `cache.migration.plan {path,mode:'all'|'pinned',allow_overage?:boolean}` → `{plan_id,from_path,to_path,bytes,extra_bytes,budget_overage_bytes,available_bytes,can_start,reason}`；extra为临时复制副本占用，budget_overage为临时超过预算的部分。计划失效必须重审。
- `cache.migration.start {plan_id,allow_overage:boolean}` → `Migration`；只有临时超额才必须授权；后台逐文件复制/哈希校验，SQLite事务切换对象引用。模式pinned只迁移固定内容，其余普通内容在安全边界回收。
- `cache.migration.get {id}` / `cache.migration.cancel {id}` → `Migration={id,status,from_path,to_path,total_bytes,copied_bytes,error}`；status为running/completed/cancelled/failed/cleanup_pending。提交前可取消，提交后只剩旧根清理；在用文件延迟清理，崩溃日志重开恢复。

`policy={budget_bytes,max_unused_days,preview_policy}`；`location={path,state:'online'|'offline',available_bytes}`；`usage={total_bytes,originals_bytes,previews_bytes,temporary_bytes,pinned_bytes,reserved_bytes,unmanaged_bytes,in_use_bytes}`。total含物理对象、临时副本和未消费预约；pin/in_use是可重叠的保护子集，不再相加。pinned列表项为 `{asset_id,name,size,last_used}`。磁盘断开不自动回退C盘，元数据与设置仍可打开。

启动恢复/兼容登记后及新写入预约时执行维护；普通原图按过期与LRU回收，预览优先保留。持久预览与缩略图共用预算；同资产跨线程/CLI合并访问，Service每实例最多4个远程下载/预览操作，本地预览不占远程名额。本地预览遇到缓存锁忙时直接解码，最多2个后台持久写入，不等待缓存维护。缓存容量被保护内容占满时停止新增磁盘文件；已成功生成的预览仍可仅在内存显示。

预览热路径使用SQLite容量账和按id查找，不遍历整个缓存目录；新写入仍检查预约与磁盘可用空间。启动、stats、显式维护、改容量和清理会对账磁盘的外部增删/未知内容。旧缓存全库接管只执行一次；之后可对当前访问的单资产恢复旧进程留下且数据库可证明归属的文件。

远端经典TIFF/RAW的内嵌JPEG读取采用强ETag或S3 versionId锁定；不以弱ETag、mtime、大小代替可靠版本。严格校验206、Content-Range、正文长度与版本，每次reader最多16MiB/128请求，单块256KiB、8块内存LRU。无Content-Length的响应在有效正文结束后最多额外读取1字节以确认EOF；超长正文返回协议错误，不进入缓存。服务器忽略Range、无版本或无标准内嵌图时按策略回退完整GET；版本改变、协议错误及传输失败直接报错，不拼接混用。预览预算耗尽返回 `E_DOWNLOAD_REQUIRED`，由用户明确下载原图后重试；对焦检测和拍摄索引不会因此下载原图。`source=remote_embedded_jpeg` 表示主动使用相机预览，未断言RAW传感器解码失败；导出仍须完整原始解码。

远端预览的EXIF不使用会顺序读取整份TIFF的容器解析器，而是只定点读取经典TIFF的IFD0及ExifIFD常用公开字段。最多2个目录、每目录512条、256个保留字段、单字段4KiB、累计128KiB逻辑元数据读取；底层网络仍按上述Range分块计费。MakerNote、UserComment、GPS、缩略图及像素数据指针不在此路径中展开；不支持、越界或超限的可选字段保持缺失，真实I/O与版本错误仍使本次预览失败。本地原图的EXIF读取不受此选择性路径影响。

旧remote-cache仅登记SQLite明确引用的文件；无法确认归属的文件计入unmanaged，不自动删除。数据库、凭据目录不迁移。跨进程按库共享/独占租约保护完整资产操作与重绑；远端扫描在网络期间释放库/目录锁，发布每页前重新核对绑定，同库扫描另行串行，避免交错标记缺失。存储check/browse/fetch捕获连接快照后在注册表锁外执行网络。短时目录结构锁与缓存事务预约、租约共同保护扫描、导出、清理及迁移。

## 存储 / 导入（service + storage/ingest）

- `storage.list {}` → `StorageConfig[]`
- `storage.remove {id,expected_revision?}` → `StorageConfig`；移除配置、会话连接和该源系统凭据，不删除本地/远端文件。有关联图片库时返回 `E_IN_USE` 并列明库名，先编辑关联或移除库。凭据删除/验证或配置发布失败时保留源并恢复原凭据；不把部分失败当作删除成功。
- `storage.add {name,kind:'local'|'webdav'|'s3',endpoint,root?,bucket?,region?,username?,password?,access_key?,secret_key?,session_token?,tls_certificate_sha256?,remember_credentials?,create_only?,expected_id?,expected_revision?,confirm_same_account?}` → `StorageConfig`。返回值不含秘密。保存配置不自动测试连接，也不验证写入。关闭 `remember_credentials` 后仅在本次会话中使用凭据，更新原连接时会移除该位置已有的系统凭据。
- `storage.probe` 使用与 `storage.add` 相同的请求结构和身份条件。它在隔离的候选配置上列举目录，不保存配置或凭据，不改变原连接状态，不发送写入测试。建议传入临时名称和 `remember_credentials: false`。返回结构与 `storage.check` 相同。
- 新建或另存为新连接时，`storage.add` 与 `storage.probe` 使用 `create_only: true`。编辑已有连接时使用 `expected_id: "<已有连接 id>"`。前者拒绝已有位置，后者要求同一位置仍属于指定连接。服务按协议、规范化地址、根目录及 S3 存储桶匹配，在读取原凭据前拒绝冲突并返回 `E_CONFLICT`。两者同时指定为创建和编辑，或传入空白 id，均返回 `E_INVALID`。省略这两个条件保留原有 CLI 幂等行为，相同位置可沿用 id 与已有凭据。无论刚才是否测试成功，保存时都会重新检查条件。
- `StorageConfig.revision` 是不透明字符串，旧配置显示为空串。每次保存都会更换，包括单独修改密码。编辑和测试已有连接时请原样回传 `expected_id` 与 `expected_revision`（只给版本而没有 id 会返回 `E_INVALID`）。移除时传 `id` 和 `expected_revision`。版本不符时返回 `E_CONFLICT`，请重新读取列表、核对变更后再试。省略版本仍兼容旧调用。进程间使用同一数据目录内的 `storage.lock` 保护设置重读、凭据变更和配置发布。发出网络请求前释放该锁，已开始的传输继续使用各自的连接快照。
- `storage.check`、`storage.browse`、`storage.fetch` 和 `storage.write_check` 都可传 `expected_revision`。有值时在读取凭据、联网或创建输出前核对连接版本。远端图片库的 `Library.source_revision` 对应所在连接的版本。针对该库调用 `storage.write_check` 或 `import.plan` 时还可传 `expected_prefix`，与 `Library.source_prefix`（忽略两端的斜线）核对。任一不匹配返回 `E_CONFLICT`。远端导入计划在服务进程内绑定库 id、存储 id、前缀和连接版本，即使客户端省略这两个条件，执行时也会在写入探测前重新检查。遇到冲突应刷新列表并重新审核。
- 远端导入还应传 `expected_storage_id: Library.storage_id`，避免两个旧连接的版本同为空串时误用另一台设备。连接已关联图片库时，`storage.add` 只允许同一 WebDAV 用户名或 S3 访问密钥标识，密码或密钥内容可以轮换。已知账号不符返回 `E_CONFLICT`。仅在旧版连接无法核实原账号时返回 `E_CONFIRM_ACCOUNT`，核实后可带原 `expected_id`、`expected_revision` 和 `confirm_same_account: true` 重试，不能跳过已知的不匹配。
- 连接配置中的 `account_binding` 仅供本机核对账号是否变化。它是以位置 id 区分的账号标识摘要，不包含口令、密钥内容或令牌，不出现在 API 响应和 SQLite 中。环境凭据只用于运行时认证，修改配置时空白字段不会从环境变量补入。域名只在实际发起读取、写入或连接测试时解析。静态 IP 和证书指纹格式在保存前校验。
- `storage.check {id,expected_revision?}` → `{id,connected,availability,credential_status,checked_at,error:string|null}`。仅列举已保存位置的目录。认证或网络失败返回 `connected=false` 与 `error`，调用成功返回不代表已连接。进入“位置”与刷新配置列表都不会自动发起连接或写入测试。
- `storage.inspect_tls {endpoint}` → `{endpoint,sha256,subject,issuer,not_before,not_after,subject_alt_names:string[]}`；无凭据检查局域网 HTTPS 服务器证书，不保存或自动信任证书。日期使用 RFC3339。
- `storage.browse {id,prefix?,limit?,cursor?,expected_revision?}` → `{entries:[{key,size,is_dir,created_at?:string}],next_cursor:string|null}`；limit 默认 200，范围 1–1000。created_at可选，来自源的真实创建属性；缺失/无效省略，S3不把LastModified视为创建时间。
- `storage.fetch {id,key,destination,expected_revision?}` → `{path,size,sha256}`（新文件，无覆盖发布）
- `import.plan {source,scan_id?:string,destination?,library_id?,expected_storage_id?,expected_revision?,expected_prefix?,backup_destination?,rules?:OrganizeRules,layout?:'preserve'|'date',deduplicate?:boolean}` → `ImportPlan`；`rules` 优先，`layout` 为兼容别名（preserve = 保留卡内目录，date = 拍摄日 `Y-M-D`），默认 preserve / true，创建计划不复制文件。`OrganizeRules={date_basis:'capture'|'import'|'none'|'preserve',date_layout?:'Y-M-D'|'Y/Y-M-D'|'Y/M/Y-M-D'|'Y/M/D',type_split?:'none'|'by_kind',unknown_date?:'folder'|'modified_time',subfolder?,rename_mode?:'keep'|'date_prefix_seq'|'prefix_original',rename_prefix?,include_videos?:boolean}`：固定选项而非自由模板；`include_videos` 默认 `true`（设为 `false` 时扫描跳过视频及其专属伴随 `.xmp`）；`by_kind` 在日期目录内分 RAW/JPG/TIFF/VIDEO/OTHER，伴随 XMP 跟随其主文件（RAW 优先，其次图像或视频）；拍摄日缺失默认进入 `unknown-date/`，仅显式选择 `modified_time` 时按源文件修改日并逐项标注 `date_source`；导入日在规划时冻结为 `ImportPlan.import_day`；`subfolder` 与 `rename_prefix`（最长 40 字节）拒绝越级、分隔符与系统保留名；启用 `date_prefix_seq` 或 `prefix_original` 时同目录同主名的 RAW + JPEG + XMP 伴随组共享同一重命名主名与四位序号。可选 `backup_destination` 指定与来源、主目标互不重叠的本地副盘目录。`ImportPlan.rules` 记录冻结的规则。
- 可选的 `scan_id` 由调用方逐次生成，限 1–128 个 ASCII 字母、数字、下划线或短横线。省略时仍只返回完整计划。并发请求由同一 `Service` 内的 `import.plan.status {scan_id}` 查询，`import.plan.cancel {scan_id}` 只停止规划。两者返回 `{scan_id,status,progress}`，状态为 `idle/queued/running/stopping/cancelled/completed/failed`。未见过的 ID 查询返回 `idle`。先到的取消可阻止后到的同 ID 规划，成功完成后的取消不会撤销已交付计划。取消生效的规划返回 `E_CANCELLED`，不会得到可执行计划。
- `progress` 可为 `null`，有值时为 `{stage,source_files,source_bytes,formats,done,total,targets_done?,targets_total?,current_file,sample_files}`。阶段依次可能为 `source/dates/destination/compare/verify/confirm`，只执行需要的阶段。来源计数表示扫描中看到的文件，核对后可能减少。`formats` 按小写扩展名给出 `{count,bytes}`，JPG 合入 JPEG，TIF 合入 TIFF。每阶段重新计数，`total=null` 表示尚不确定。内容核对阶段的 `done/total` 只表示待核对的来源文件，匹配的图库候选另报 `targets_done/targets_total`。两侧文件数可能不同。`confirm` 只对内容匹配的来源复核文件身份与路径，不重复读取正文。客户端应允许候选计数缺失，并只显示有明确分母的比例。文件字段只含文件名，样例最多 6 个，终态移除名称。第一项与阶段切换立即上报，持续扫描约每 100 毫秒更新一次。
- 同 ID 仍在扫描时返回 `E_IN_USE`，近期已用的 ID 返回 `E_CONFLICT`。并发待处理上限 16。状态和提前取消记录保留至多 120 秒，分别按 128 条限额回收。计划仅在当前服务进程有效，缓存最多 32 份，并按累计 20 万条或约 128 MiB 清退旧计划，始终保留刚交付的最新计划。失效后重新规划。
- `import.status {}` → `{active,plan_id,cancelling,progress,indexing}`。查询独立于复制和网络请求。`plan_id` 在准备阶段即可用，空闲时为 `null`。`progress` 可为 `null` 或保留上一作业终态，调用方应同时核对 `active` 和 `plan_id`。
- `progress={plan_id,status,total_items,done_items,total_bytes,processed_bytes,copied_bytes,current_file?,backup_copied,cancelling,staged?}`。`processed_bytes` 汇总已处理项的计划大小，含重复与失败。`copied_bytes` 只计主目标成功发布的字节。副盘另计 `backup_copied` 文件数。本地主目标的 `staged={written_bytes,total_bytes}` 表示当前临时文件写入进度，即使达到总长度也仍需同步、校验并无覆盖发布。入库阶段的 `indexing={done,total}` 按唯一媒体路径计数，其余时间为 `null`，入库期间不能取消已经结束的复制。
- `import.cancel {plan_id?:string}` → `{active:boolean,cancelling:boolean}`。建议传入当前计划 ID。`active` 表示存在导入作业，`cancelling` 表示本次取消获接受。计划不匹配、空闲或复制已结束时不接受。省略 ID 兼容取消当前导入。已启动的伴随组会在安全边界停止，已完成文件保留。
- `storage.write_check {id,library_id? | prefix?,expected_revision?,expected_prefix?}` → `{id,write_capability:'verified'|'unsupported'|'unverified',error?,leftover?,checked_at}`：显式写入测试，仅限 WebDAV/S3。写入一个随机小对象，再证明对同一键的第二次写入被拒绝，然后删除；无法删除的测试对象如实返回 `leftover`。服务器替换了已有对象判为 `unsupported`。结果只在本进程内对所测前缀有效。`storage.list` 只报告配置根目录的能力，`library.list` 报告各自前缀的能力。不传可选参数或显式传 `prefix: ""` 只测试配置根目录，失败不会改写其他共享目录。`library_id` 与 `prefix` 互斥，传入的图片库必须属于该位置。
- 规划按需探测 EXIF 或 QuickTime `moov`，单文件读取元数据的上限为 256 KiB。读取拍摄日期时可复用首个 4 KiB 窗口排除等长异内容候选。缺少窗口、头部相同或有歧义时继续抽样首尾各 64 KiB 与长度。启用普通照片跨目录查重仍需枚举目标目录。本地目标和同批次候选只有在抽样匹配并验证全文件 SHA-256 后才标记 `duplicate`。无尺寸碰撞的新文件无需预先计算全量指纹。执行时重新校验本地目标，单凭计划里的路径或抽样值不会跳过文件。
- 远端计划返回 `library_id`、`write_capability`、`destination_location` 和 `destination_prefix`。WebDAV/S3 将来源与图库已登记的大小、格式和 SHA-256 比对，执行时重新读取来源校验，不为判重下载 NAS 原片。复用图库里的已知原片前还会以 HEAD 确认文件仍存在且长度一致。如已丢失、长度变化或服务端无法确认长度，按失败记录并阻止同组 XMP 发布。`duplicate` 表示来源符合索引指纹且通过本次检查。HEAD 无法发现来自外部的同尺寸内容改写。副盘补齐从保留的来源读取。需要核对当前远端内容时，应先重新扫描并按需刷新原片。无哈希但文件名（忽略大小写）、大小和拍摄日均相同的候选记为 `likely_duplicate`，默认跳过。`include_likely_duplicates:true` 可纳入复制。批内重复项只有在此前的同内容项确实写入后才跳过，首项未选或失败时会尝试写入当前项。
- 远端执行先核对计划、目标存储及前缀、选择范围和副盘路径。未验证的前缀会先自动进行无覆盖探测，失败时不会上传照片。WebDAV 最多 4 路并发，缓存父目录 `MKCOL`，流式 `PUT` 到随机临时文件（`If-None-Match: *`），核对源大小、修改时间和 SHA-256 后以 `MOVE` 和 `Overwrite: F` 发布。失败时尽力清理本次临时文件，不下载整份文件读回。S3 使用带 `If-None-Match: *` 的 `PUT`，由 SigV4 签名覆盖 SHA-256。校验不符返回 `E_VERIFY`，不支持条件写返回 `E_UNSUPPORTED`。单文件上限 5 GiB，超限返回 `E_LIMIT`，暂不分片。
- 本地写入临时文件并同步到磁盘，再以无覆盖硬链接发布，硬链接不可用时，仅在系统支持无覆盖原子改名时使用该方式。两种方式均不可用时拒绝发布。独立文件遇到同名不同内容时采用哈希后缀。对于含 XMP 的伴随组，主目标与副盘分别在组内第一项写入前检查所有已选目标，远端对待写入项使用 `HEAD`。已开启去重且远端同名 XMP 已存在时，执行阶段可读取最多 2 MiB 的伴随文件，完整校验一致才复用。冲突会阻止该目标整组写入，组内成员失败后停止写入后续成员。其他进程可在预检后改动文件，因此已完成成员保留，不提供整组回滚。
- `card.identify {mount_path,volume_label?,volume_serial?,capacity_bytes?}` → `{status:'known',card}` | `{status:'unknown'|'foreign',candidates:Card[],identity_id?}`；只读。按卷根 `/.nebulume/volume.json` 识别；卷标/序列号/容量只作“可能是这张卡”的提示，从不自动绑定。未挂载返回 `E_OFFLINE`。
- `card.register {mount_path,name,...}` → `Card`：写入身份文件并读回校验（写保护卡返回 `E_IO`），同时建立 `removable` 位置。已登记返回 `E_CONFLICT`。`card.bind {mount_path,card_id,...}` → `Card`：把当前卷（如格式化后的卡）绑定到用户选择的已有记录，重写身份文件，继承名称、默认方案与历史。`card.list {}`、`card.update {id,name?,default_preset_id?:string|null}`、`card.remove {id}`（只删记录，不触碰卡与已导入文件）。身份文件是唯一写入卡的内容。
- `preset.list {}`、`preset.save {id?,name,library_id,rules:OrganizeRules,deduplicate?}`（规则经 neb-ingest 校验）、`preset.remove {id}`（引用它的卡改为无默认方案）。
- `import.batches {library_id}` → `ImportBatch[]`：`{id,library_id,card_id?,source,rules,started_at,finished_at?,status,copied,duplicates,failed,asset_count}`。`asset.list`、`asset.ids`、`asset.stats` 和智能精选集规则都接受 `import_batch_id` 筛选。`asset_count` 是登记的文件行数，含后来不可用或移入废纸篓的记录。当前可见的配对照片数取自筛选后的列表或统计。
- `import.execute {plan_id,library_id?,card_id?,include_likely_duplicates?,selected_sources?:string[],backup_destination?}` → `ImportResult`。仅当前进程审核过的计划可用。省略 `selected_sources` 处理整份计划，也会核对可复用的已有文件及其副盘状态。手动缩小范围后，桌面端在同一来源的改规则、重扫与副盘重试中继续显式提供子集。显式选择可用每项的 `source` 或 `source_relative_path`，上限 100,000 项，空数组或含未知路径返回 `E_INVALID`。同目录、同主名的 `.xmp` 随选中的媒体自动加入，选择 JPEG 不会顺带选中未勾选的 RAW。单独勾选 XMP 不会反向选中媒体。其余项计入 `skipped_unselected`。
- 远端执行在打开写入连接前，会在同一份目录快照中核对所选的既有重复项。若键、长度、SHA-256、存在状态或回收状态不符则返回 `E_CONFLICT`，不消费计划。执行时还会向远端复核目标长度。操作未逐一下载既有远端文件，外部程序等长覆盖且目录摘要未更新时仍可能复用旧结果。
- `backup_destination` 在规划时冻结。执行时可省略或重复同一路径，新增或替换路径需重新规划。副盘会无覆盖地写入并校验本次复制或已验证重复的源文件，已存在的相同内容不会重复写入。跳过的疑似重复项不写副盘。`backup_copied` 只统计新写入数，失败另记 `backup_failed` 与 `backup_errors`。副盘故障后保留原卡并重新规划即可补齐缺失内容。参数验证失败不会消费计划，进入执行后无论是否只选子集、部分完成或取消，重试都需新计划。
- `import.history {summary?:boolean}` → `ImportResult[]`。读取本机日志快照，不等待扫描或复制的互斥锁。默认返回完整收据。活动写入标记仍被持有的任务不在历史中显示，进度另查 `import.status`。遗留 `running` 日志按 `interrupted` 返回。旧版进程不会创建活动标记，跨版本读取时同样按遗留记录处理。创建初始日志失败时返回 `E_IO` 并停止复制。复制中日志写入失败会在已启动的组结束后停止，完成时日志落盘失败也会保留真实的逐项回执，并通过 `journal_error` 和 `partial` 或 `failed` 报告。此时历史可能只保留较早的检查点，恢复后请重新规划核验。
- `summary:true` 时只在 `items` 中保留失败明细，并另附 `receipt_counts:{total,copied,duplicate,likely_duplicate,failed}`。总数包括未识别状态，重复与疑似重复分开统计。只有作业 ID、启动时间和来源均与本地批次匹配时才补充 `library_id` 和 `batch`。索引忙、已移除或未登记时可缺失，客户端不应从路径猜测对应批次。
- 大批次中途检查点将新增回执追加到同目录的私有 `.partial` 文件，原子更新的 JSON 记录已同步的边界和摘要。历史读取忽略未提交尾部，损坏时回退到可核验的检查点并给出提示。初始、首项和最终回执保持完整 JSON，完成后无需辅助文件。
- `system.info {}` → runtime version, capability status and explicit limits.

WebDAV 列表按各 `propstat` 的成功状态合并属性，忽略失败属性块。空、空白或缺失的 `getcontentlength` 按未知大小处理；当前 `size` 字段沿用 0 占位，不能仅凭它判断文件为空。成功属性中的非空非法长度、负数、溢出或相互冲突的长度仍报错。

`StorageConfig={id,revision,name,kind,endpoint,root,bucket,region,connected,tls_certificate_sha256,remember_credentials,credential_status}`。本地 endpoint 为目录；远端 endpoint 为 HTTPS URL，或指向局域网的 HTTP URL；root 为 source 内相对前缀。`credential_status` 为 system/session/missing/unavailable/not_required。connected 表示当前进程最近实际连接结果，启动/保存后须测试或浏览才得到验证。

远端 `remember_credentials` 默认true，凭据安全存入Windows Credential Manager/macOS Keychain/Linux Secret Service，按用户数据目录、源id与具体位置绑定；启动不访问钥匙库或网络，首次操作按需恢复。设false为仅会话，系统库不可用时明确报错；配置/SQLite/日志/返回JSON不保存秘密。旧版会话凭据无法追溯，升级需首次重连。同位置编辑时省略/空秘密保留已有值；改身份须提供匹配秘密。按source id作用域的环境变量仍可用。

HTTP 允许私有 IPv4、回环、链路本地、RFC 6598 组网内网（`100.64.0.0/10`，如 Tailscale / ZeroTier / 飞牛异地组网）及 IPv6 ULA。主机名须全部解析为允许的地址，连接固定这些解析结果并禁用代理/重定向；公网 HTTP 拒绝。标准 HTTPS 继续使用公共 CA 和主机名校验。

`tls_certificate_sha256` 为用户明确确认的服务器叶证书 SHA-256，适用于局域网或组网内网 HTTPS 自签证书或私有 CA。仅对应存储源生效，允许证书名称与访问地址不同及长期未续签的自签证书，但仍严格比对叶证书 SHA-256 指纹与 TLS 握手签名。证书指纹变化会拒绝连接，须重新检查确认；缺省或 null 恢复标准校验。指纹作为非秘密连接配置持久化，原有配置缺少该字段时保持原行为。UI 将确认绑定本次 endpoint 与证书，地址变化或重新检查会清空确认。

`ImportPlan={id,source,destination,layout,rules,import_day,deduplicate,items,total_bytes,duplicate_count,likely_duplicate_count,warnings,created_at,backup_destination?}`。`items` 每项包含 `source,source_relative_path,relative_path,size,status,sha256,quick_fingerprint?,date_source,duplicate_path,modified_nanos`。`status` 为 `pending`、`duplicate` 或 `likely_duplicate`。`date_source` 可为 `preserved`、`exif`、`paired_exif`、`unknown`、`modified_time` 或 `import_date`。`modified_nanos` 是 Rust 内部快照，前端不得以 JavaScript Number 重建其精确值。执行时不接受客户端回传的计划内容。

`ImportResult={id,plan_id,source,destination,status,started_at,finished_at,total,copied,duplicates,failed,items,originals_retained,rules,skipped_unselected,backup_destination?,backup_copied,backup_failed,backup_errors?,journal_error?}`。结果项为 `{source,destination,status,size,sha256,error}`，状态为 `copied`、`duplicate`、`likely_duplicate` 或 `failed`。汇总 `duplicates` 含跳过的疑似重复项，可通过逐项状态区分。`total` 为所选范围内应处理的数量，取消或日志故障时可能大于已有回执数。原片始终保留。

目标目录属于已登记的本地图片库时，只按已发布和已核实的重复项回执更新相应媒体，附加 `library_id` 与 `indexing` 或 `indexing_error`。复制后至入库及批次登记之间，以打开文件的身份、大小和高精度修改时间复核版本，缺少可靠凭据时重新核实摘要。版本冲突会报告错误，不用旧摘要登记新文件。其他照片的状态与标记不因局部入库而更新。需要核对整个目录时可调用 `library.scan`。远端直接按已发布文件的键与大小登记。索引后记录 `batch`，批次记录失败返回 `batch_error`。仅实际写入的文件关联新批次并记录 SHA-256，跳过的重复项保留原归属。索引或批次失败不改变已成功复制的文件状态。

## 预览协议（app）

桌面 webview 通过自定义协议读取预览 JPEG，不经 IPC 传 base64：`neb://localhost/<id>/<tier>/<crop>/<rev>[/raw]`（Windows 为 `http://neb.localhost/...`）。前端用 `convertFileSrc(path,'neb')` 构造，整段可被百分号编码为单段，服务端先解码再解析。`id` 为 1–64 个 ASCII 字母数字或 `-`；`tier` 为上述五档之一（`t256`/`t512`/`t1024`/`p2560`/`full`）；`crop` 为 `0`（应用裁剪）或 `1`（uncropped）；`rev` 为数字，仅用于前端区分版本，不参与服务端缓存键；可选第 5 段 `raw` 表示 `prefer_raw=true`（强制 RAW 传感器显影，参与服务端缓存键区分）。路径不合法时在任何文件查找前返回 400。

- 恢复远端图库时使用 `neb://localhost/<id>/<tier>/0/<rev>/cached`。仅接收 `t256`、`t512`、`t1024`，不允许未裁剪标志、`raw`、超分辨率或其他修饰段。此路径查找远端资产的内存预览及可核实的默认磁盘预览，允许从已缓存的更高标准档（最高 `p2560`）缩小返回。仅内存策略不读取磁盘预览，恢复路径也不跟随迁移后的自定义缓存目录。对 UNC 文件夹，图库根、索引路径和相对键必须一致，缓存键使用索引指纹。普通本机文件、无法核实绑定的映射盘、未命中均返回 409 `E_CACHE_MISS`。即使携带 `If-None-Match: *` 也不会回退到常规渲染。此请求不探测原目录、不读取原片或固定副本、不生成磁盘缓存。
- 200：`Content-Type: image/jpeg`，`Cache-Control: no-cache`，`ETag`，以及 `X-Neb-Width`/`X-Neb-Height`/`X-Neb-Source`。
- 304：`If-None-Match` 与当前 ETag 相同（或为 `*`）时返回，不解码像素、不访问远端。`cached` 路径会先确认存在可用缓存。ETag 为所请求档位的完整 `preview-v3:` 缓存键的小写十六进制 SHA-256（带引号）。本地键取自实时文件状态，远端键取自最近的目录索引或已固定的离线快照。
- 路径或档位不合法返回 400 `E_INVALID`。资产不存在返回 404 `E_NOT_FOUND`。需要显式下载或预览缓存未命中返回 409 `E_DOWNLOAD_REQUIRED` 或 `E_CACHE_MISS`。不支持的编码返回 415 `E_UNSUPPORTED_CODEC`。缓存忙、工作线程停止、服务正在启动或源离线返回 503 `E_CACHE_BUSY`、`E_WORKER` 或 `E_OFFLINE`，其他错误返回 500。错误正文为 `{code,message}`，响应头包含 `Content-Type: application/json` 和 `Cache-Control: no-store`。
- 响应均带 `Vary: Origin`。仅为 `tauri://localhost`、`http://tauri.localhost`、`https://tauri.localhost` 回写 `Access-Control-Allow-Origin`，调试构建还允许 `http://localhost:5173`。
- CSP `img-src 'self' blob: neb: http://neb.localhost; media-src 'self' blob: neb: http://neb.localhost http://127.0.0.1:*`，`img-src` 不再允许 `data:`（`font-src` 保留）。协议无需新增窗口权限。
- 视频分段流式协议：桌面进程启动绑定仅本机回环的 `127.0.0.1:0` 流式媒体端点（由 `media_stream_base {}` 返回带单次随机 256-bit 能力令牌的 `http://127.0.0.1:<port>/media/<token>` 前缀，另保留 `neb://localhost/media/<id>/<rev>` 兜底），支持 `GET`、`HEAD` 与 `OPTIONS`，完整响应 `Accept-Ranges: bytes` 及不截断的 `Range: bytes=N-M` / `bytes=N-` / `bytes=-N`（206 Partial Content，按 64 KiB 缓冲块直接流式写回套接字，越界返回 416 Range Not Satisfiable），使 macOS `AVPlayer` / Windows `WebView2` 可秒级跳过大体积 `mdat` 读取尾部 `moov` 原子并边播边拉取本地原片或 WebDAV/S3 远端分段流。WebView 原生不支持的编码容器（如 `.avi`/`.mkv`/`.mts`）在播放端优雅降级并提供一键调用外部播放器。

`lumen-cli preview --id ID --tier TIER [--uncropped] [--prefer-raw] --out FILE` 调用同一 `Service::preview_image_with_mode`，把与协议相同的 JPEG 字节写入新文件，成功时 stdout 为空。显式 `--tier` 配合 `--base64` 返回含 `tier`、`width`、`height`、`source_kind` 和 `base64` 的 JSON。单独指定 `--base64` 仍默认使用 `ai-edit` 代理图。`--tier`、`--uncropped`、`--prefer-raw` 与代理图的 `--profile`、`--recipe` 互斥。`--compare-before` 需要提供候选配方。`--detail-out` 仅适用于 `ai-detail`。

预览、拼图和代理图逐文件暂存后无覆盖发布。目标已存在时返回 `E_EXISTS`。双文件会预检全部目的地，若发布第二个文件时发生并发冲突，错误中会标明已保留的第一个文件。`scripts/bench-preview.mjs` 默认测量单张启动、渲染与写文件的端到端耗时，`--session` 则在单一 `stdio` 会话中测量 `asset.preview` 的请求往返耗时。

## 原生窗口接口

这些Tauri调用由app适配层处理：`open_viewer {assetId,assetIds,mode?:'view'|'cull',queue?:{library_id,options,replace_representative_id?},fromFile?}` → 新窗口label；`fromFile` 表示从文件打开（访达、文件关联、拖入与“打开文件…”同样如此），单张时窗口浏览其所在文件夹；`queue.options` 为 `asset.list` 筛选/排序参数，序列化后不超过 8 KiB。`viewer_context {}` → 当前查看窗口专属 `{asset_id,asset_ids,mode,queue,from_file}`；`assetIds` 仅用于独立窗口初始传参。输入最多 10,000 项，去重后补入 `assetId` 也不能超过 10,000 项。`queue.replace_representative_id` 指向被所选 RAW / JPEG 替换的配对代表 ID，不能为空或含控制字符，限 128 字节。提供 `queue` 时，查看器优先用 `asset.ids` 读取符合条件的全部显示项，再按需读取周边详情。普通查看保留起始照片。直接进入选片时，以返回的范围为准，起始照片已不符合条件则从第一张开始，空范围不能操作。取不到 ID 列表时，前端回退到 `asset.list`，每页 1,000 项，最多 100,000 项。队列建好后，当前会话的打标不会移除成员。`show_manager {}` 打开管理页；`list_volumes {}` → `[{id,name,path,kind,removable,available_bytes?}]`。卷类型由OS报告，不把所有可移动卷推断为SD卡；可以手选挂载目录。`watch_libraries {enabled}` 替换当前监视并返回被监视的库 id：递归监视在线本机库，跳过 UNC 路径和 Windows 网络映射盘，影像文件或目录变化静默 3 秒后执行 `library.scan`，成功后发出事件 `library-changed {library_id,indexed,moved}`；`enabled:false` 停止监视。

**缩略图预生成**

`pregenerate_previews {libraryId,tier,jobId?}` 在后台渲染本地网格预览（`t256` / `t512` / `t1024`，应用裁剪）。`jobId` 为调用方提供的 UUID，省略时由原生端生成。非法参数或重复的当前任务 ID 会拒绝调用。命令在任务结束后返回最终报告，调用方无需轮询。关闭“自动预生成”只影响扫描后的触发，仍可从图片库菜单手动执行。

- 同一时刻只有一个解码任务。新请求和 `prepare_for_update` 会要求上一任务在两张照片之间退出。`cancel_pregeneration {jobId}` 仅取消当前匹配的任务，返回布尔值表示是否匹配。取消请求获接收后仍需等待终态。
- `pregenerate-progress` 事件和命令终态均为 `{job_id,library_id,status,processed,total,rendered,cached,failed,skipped,cancelled,skip_reason,error}`。运行事件 `running` 的最小间隔为 200 毫秒，结束时另发一条终态。界面按任务和图片库 ID 过滤进度，以命令返回值收尾。事件丢失不会导致提前完成。
- `total` 只统计任务开始时未移入废纸篓、未标记丢失的本地候选影像，不下载远端原件。`processed = rendered + cached + failed + skipped`。已取消的任务保留实际处理数，未开始的影像不计入 `skipped`。任务中失去资格的影像计入 `skipped`。`Service::pregenerate_previews_with_report` 在每张处理结束后更新分类计数。
- 终态为 `completed`、`cancelled`、`skipped` 或 `failed`。无本地候选影像或仅内存缓存时返回 `skipped`，`skip_reason` 分别为 `no_local_assets`、`memory_only`。单张失败会继续处理其他影像，未取消且存在失败时终态为 `failed`。任务级错误由 `error` 返回，不会虚增单张失败数。

命令行图片路径或安装包文件关联打开独立查看器；已有进程接收后续文件打开请求，不重复启动管理实例。不会改动用户系统默认应用设置。

`classify_dropped {paths}` → `{folders,images,ignored}`：只读文件元数据，把拖入主窗口的路径分为文件夹与受支持影像，其余计入 `ignored`；不读取内容、不建库、不打开文件。

- `reveal_in_folder {path}` 在系统文件管理器中定位本地文件。`open_data_dir {}` 打开应用本机数据目录。
- `open_external {id?,path,appPath?}` 在本机打开文件。带 `id` 时先核对本地照片与请求的规范路径，路径不符返回 `E_CONFLICT`。省略 `appPath` 时用系统默认应用查看，Lumen 不写伴随文件。只有传入有效的外部编辑器路径、本地资产 ID 且开启自动同步时，才在启动前刷新同名 `.xmp`。同步失败会返回原因并停止交接，可以关闭自动同步后重试。应用实际启动失败时，已经完成的伴随文件写入不会撤销。显式 `asset.xmp.write` 不受自动同步开关限制。
- `eject_volume {path}` 校验路径属于 `volumes::enumerate()` 已枚举的可移动卷且非系统根后安全推出存储卡（macOS `diskutil eject` / Linux `gio mount -e`）。

仅安装版主窗口可请求应用内更新。`update_support {}` → `{supported,kind}`，`kind` 为 `installer`、`portable`、`development` 或 `unsupported_platform`。独立预览不启用更新。

下载结束后再次检查查看器和批量任务。`prepare_for_update {}` → `{cancelled_jobs,pending_writes,timed_out,ticket:string|null}`。独立查看器未关闭、服务正在执行命令或正在迁移缓存时推迟安装。请求停止预生成、拍摄时间和指纹任务，等待索引、预览和远端 XMP 写入，轮询限时 5 秒。只有 `timed_out=false`、`pending_writes=0` 且有票据时才调用安装器。准备失败或超时保留本次下载，允许重试。服务在交接期间拒绝新的工作请求。若安装器返回，调用 `resume_after_update {ticket}` → `boolean`，仅匹配的票据有效。进程内预约在 120 秒后失效，防止 WebView 重载后持续锁住。独立 CLI 有自己的进程生命周期。Windows 安装器启动时应用会直接退出。

## 命令行与桌面端集成

- `lumen-cli info` 返回 `system.info` 的字段和当前绝对路径 `data_dir`。数据目录依次取 `--data-dir`、`NEBULUME_DATA_DIR`、桌面默认值。`lumen-cli run system.info` 保留服务原始响应。
- 仅独立预览构建会在 `lumen-cli info` 与 Tauri `cli_status` 额外返回 `review_identifier`。预览版默认使用该应用标识的本地数据目录，忽略继承的 `NEBULUME_DATA_DIR`，CLI 仍允许显式 `--data-dir`。`cli_probe` 要求两端来自同一通道并使用相同的绝对数据目录。独立预览不注册正式版更新插件，`update_support` 报告为不可自动更新的便携版。此构建的 `cli_install_path` 和 `cli_uninstall_path` 均返回 `E_UNSUPPORTED`。
- `run --json` 与代理图的 `--recipe` 接受内联 JSON、`@文件路径` 或 `-`（从 stdin 读取到 EOF），文件和管道支持 UTF-8 BOM。可用 `--compact` 输出单行 JSON。单次命令失败向 stderr 写入 `{code,message}` 并退出 1，命令行语法错误输出用法并退出 2。
- `lumen-cli stdio` 在同一服务实例保留会话凭据和导入计划，逐行输入 `{id,command,params}`，输出 `{id,result}` 或 `{id,error}`，不监听网络端口。省略 `params` 等同于 `{}`。空白行忽略，坏行返回 `E_INVALID_JSON` 后继续。单条 JSON 文件、管道输入或会话记录上限为 32 MiB，超限返回 `E_LIMIT`。
- `lumen-cli stdio --live-import` 允许在一个 `import.plan` 或 `import.execute` 等待期间启动一次独立的 `import.history`，以及处理 `import.plan.status`、`import.plan.cancel`、`import.status` 和 `import.cancel`。查询状态和取消操作可以在历史读取期间继续。另一条不同 ID 的并发历史请求返回带该 ID 的 `E_IN_USE`。逐行读回即时刷新的回复，按 `id` 配对。其他命令包括第二个长任务会等待先前的任务和历史读取结束，排在它们后面的控制请求也随之等待。关闭 stdin 会等待任务终止。普通 `stdio` 仍按输入顺序应答。
- `--live-import` 要求每条请求带有 `id`，接受 i64 或 u64 范围内的整数，或不全为空白且最多 128 字节的 UTF-8 字符串。无效或缺失的 `id` 返回 `E_INVALID_PARAMS`，此时回复的 `id` 为 `null`。重复使用尚在处理的 `id` 返回 `E_IN_USE`，该错误帧的 `id` 为 `null`，原请求保留其 ID。请求完成后允许复用。`id` 用来匹配回复，`scan_id` 和 `plan_id` 分别指向扫描和复制任务。
- 单次 `run library.capture_index.start`、`run library.fingerprint.start` 和 `run cache.migration.start` 会等待任务完成，失败或取消以非零退出。缓存迁移若已提交且旧目录仍在使用，返回 `cleanup_pending`，由缓存管理器稍后清理。`stdio` 保留异步服务语义，在原会话中用对应的 `.status` 或 `cache.migration.get` 轮询，收到终态后再关闭 stdin。
- Tauri `cli_status`、`cli_install_path` 与 `cli_uninstall_path` 返回 `{bundled,binary_path,bin_dir,path_registered,on_path,version,command_name,command_prefix,data_dir,skill_markdown,agent_prompt}`。`path_registered` 表示 Windows 用户级 PATH 条目或 Unix 下指向随附程序的 `~/.local/bin/lumen-cli` 链接存在。`on_path` 表示桌面进程当前继承的 PATH 含对应目录，注册后新终端的环境可能不同。Unix 不替换或删除其他文件和无关链接。
- `command_prefix` 为已进行 PowerShell（Windows）或 POSIX shell（Unix）转义的可执行文件绝对路径及 `--data-dir` 参数。快捷命令与 `agent_prompt` 复用同一前缀，追加一个空格和子命令即可。找不到随附程序时为 `null`，此时不应退回裸命令自动执行。`command_name` 是展示用名称。
- Tauri `cli_probe` 核对程序标识、接口版本、桌面版本、构建通道和数据目录。缺少目录或返回相对路径时自检失败。返回 `{ok,binary_path,latency_ms,version,summary}`。`cli_export_skill {path}` 只接受无上级目录分量的绝对路径，创建指南后返回其完整路径。相同内容的普通文件可重复导出，其他已存在目标返回 `E_EXISTS`。

契约变更需同步 Rust、前端类型、本文件及相应集成验证。此文档记录当前发布实现，未来版本的功能以产品设计和里程碑管理。
