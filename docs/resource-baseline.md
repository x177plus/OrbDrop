# 常驻资源基线与场景测量（N-04）

> 空闲基线测量日期：2026-12-22
> 脚本场景扩展日期：2026-12-23（新增自动场景；完整规模结果栏为待补测）
> 环境：Windows x64，release 单文件 `src-tauri/target/release/orbdrop.exe`
> 方法：`scripts/measure-resource.ps1`（`npm run measure:resource` 仍是原默认 `idle` 用法）；全部自动场景使用临时数据目录、`ORBDROP_ALLOW_MULTI=1` 与 `ORBDROP_MEASURE_MODE=1`，不读写真实 OrbDrop 数据、不触碰真实 Beyond Compare 配置、系统自启动项、CFAPI 同步根与全局快捷键。

## 1. 空闲基线（2026-12-22，`idle`）

启动后预热 5 秒，随后连续采样 12 秒（每秒 1 个样本）。

| 指标 | 平均 | 最大 |
|---|---:|---:|
| 工作集（Working Set） | 56.5 MB | 57.6 MB |
| 私有内存（Private Memory） | 22.0 MB | 22.4 MB |
| 句柄数 | 612.7 | 629 |
| 线程数 | 80.7 | — |
| 进程累计 CPU 时间（最后样本，含启动/预热/采样全程） | 0.42 s | — |

说明：
- 这是**空白数据目录、单实例、无活跃传输/共享项/长连接**的空闲基线，不代表大目录传输或大量会话时的峰值。
- 表中 CPU 是进程累计 CPU 时间（最后样本；不是稳态 12 秒窗口的增量）。当前脚本保留 `cpuSecondsTotal` / 各阶段 `cpuSecondsLast` 累计值兼容字段，并新增各阶段 `cpuSecondsStart`、`cpuSecondsDelta` 与按阶段实际时长计算的 `avgCpuPercent`；稳态窗口消耗直接看 `details.phases.steady.cpuSecondsDelta` / `avgCpuPercent`。`avgCpuPercent` 以单核为 100%（多核可超过 100%），由阶段首尾样本 CPU 累计值差值计算（样本精度 0.01 s，样本数 ≥ 2 且阶段时长 > 0 时有值）。
- 2026-12-22 的基线由旧版脚本采集（未采样启动/预热期）；当前脚本会把启动/预热期也纳入采样并计入全程 `peak*`，复跑对比请使用相同脚本参数，并参考 `details.phases` 中的 `startup`/`warmup`/`steady` 分阶段结果。
- 本机只有一个悬浮球常驻与后台服务器/mDNS/UDP 发现任务；无轮询动画（符合 N-04 的设计目标）。
- 本轮同时落地的热点优化：
  - 目录树普通层首批只渲染 200 项，滚动到按钮附近自动追加（桌面/移动）。
  - 会话消息窗口最多挂 240 条，切换窗口时按可见锚点补偿滚动位置；引用跳转直接切到目标附近窗口。
  - 聊天库的本地发送/已读/文件记录/群发名单与入站消息统一走追加 journal（1 MiB 合并快照），不再每次本地操作重写整份 `chat.dat`。
  - 接收传输增加全进程并发上限（2 个接收会话、同对端 1 个），避免多设备同时推送时连接数与句柄无序膨胀。

## 2. 场景与自动化方式

`scripts/measure-resource.ps1` 保持原参数 `-Exe` / `-Seconds` / `-WarmupSeconds` 兼容，新增 `-Scenario`、场景规模参数、`-OutputFormat`（`Json` 默认 / `Table`）与 `-OutputPath`。查看完整参数：`powershell -NoProfile -ExecutionPolicy Bypass -File scripts/measure-resource.ps1 -Help`。

| 场景（`-Scenario`） | 自动化 | 脚本如何构造 / 驱动 | 默认负载规模 | 建议记录栏 |
|---|---|---|---|---|
| `idle`（默认） | 自动 | 临时空数据目录，写入隔离 `config.toml`（`autoStart=false`、临时假 BC 路径），按启动期→预热期→稳态期采样 | 1 进程、无共享项/会话/连接；预热 5s、稳态按 `-Seconds` 12s | 见 §1 与 §4；`details.phases` |
| `tree` | 自动 | 在临时目录生成目录树；写入隔离 `config.toml` 登记共享项并开播；启动后经本机 `/tree` 逐目录扫描并校验返回条目数 | 100 目录 × 100 文件（10,000 文件），扫描根+子目录 3 轮，并发 4；负载后稳态采样 `-Seconds` 秒 | 峰值内存/线程/句柄、`details.scanMs`、`details.requests`、`details.responseBytes`、`details.phases` |
| `chat` | 自动 | 在临时数据目录的 `chat-vault/chat.dat` 生成会话与消息（使用 `readAt`/`localsendMessages`/`localsendReadAt` 字段；旧明文 JSON 可由应用读取）；启动后由测量模式摘要校验加载后的消息数/未读数 | 120 对一会话 × 每会话 500 条（60,000 条）；稳态采样 `-Seconds` 秒 | 峰值内存/线程/句柄、启动期峰值、`details.chatDatBytes`、`details.verifiedMessages`、`details.verifiedUnread` |
| `transfer` | 自动（服务端数据面） | 在临时共享目录生成文件；启动后经 `/s/<shareId>/...?...` 免配对链接并发流式下载，读完后校验总字节；吞吐耗时由负载任务自身计时 | 8 文件 × 16 MiB × 2 轮（单轮 8 并发，共读 256 MiB）；负载后稳态采样 `-Seconds` 秒 | 峰值内存/线程/句柄、`details.transferMs`、`details.throughputMiBps`、`details.phases` |
| `connections` | 自动 | 隔离配置/凭据中写入随机生成的本机 deviceId、模拟对端 id 与 token；服务端测量模式仅绑定 127.0.0.1；用回环 WebSocket 连接 `/events?token=...` 并保持；稳态期间持续核验存活连接数，掉线即失败 | 32 条回环 WS 长连接（上限 48；回环连接名额 64，留余量给 HTTP）；保持期稳态采样 `-Seconds` 秒 | 建链与保持期峰值、`details.openedConnections`、`details.steadyMinLiveConnections`、`details.closedConnections`、`details.normalClosedConnections`、`details.forcedAbortedConnections`、`details.abnormalClosedConnections`、`details.phases` |
| `attach` | 手动采样 | 不启动/不终止任何进程，跳过 `-Exe` 解析与网络辅助初始化，只采集指定 PID（预热期+稳态期） | 由用户在其他场景（如完整双端文件消息推送）执行时指定 | `details.pid`、峰值/均值、`details.phases`；见 §5 |
| `all` | 自动 | 依次执行 `idle`、`tree`、`chat`、`transfer`、`connections` | 各场景默认规模（耗时较长，不建议在 CI 频繁跑） | JSON 数组 |

隔离与清理约定：
- 每个自动场景都在 `%TEMP%\orbdrop-measure-<guid>` 下创建独立数据目录、临时共享/下载目录与临时“便携版”假 BC（`fake-bc\BCompare.exe` + `BCState.xml`）；设置 `ORBDROP_DATA_DIR` 指向该临时数据目录、`ORBDROP_ALLOW_MULTI=1`、`ORBDROP_MEASURE_MODE=1`，不接触真实 `%LOCALAPPDATA%\OrbDrop` 数据。
- 所有自动场景的临时 `config.toml` 都显式写 `autoStart = false`（与 `Config` 的 camelCase 字段一致）并写 `bcExePath` 指向临时假 BC，避免触发真实系统自启动写入或真实 BC 配置清理。
- 测量模式（`ORBDROP_MEASURE_MODE=1`，默认不开启且不影响正常启动）下：
  - 服务端强制只绑定 `127.0.0.1`（复用回环启动路径，不监听 `0.0.0.0`）；`bc::provision_profiles` 跳过真实 BC 预写/prune（`locate_exe` 也不再探测真实安装）；`autostart` 跳过 Windows `HKCU\...\Run\OrbDrop` 写入；跳过自动更新、mDNS/UDP 局域网发现、LocalSend、对端探活/长连接恢复与群同步等后台网络任务。
  - **粘贴暂存隔离**：启动时跳过 `paste::sweep()`，且 `paste_dir()` 改用隔离实例自己的 `<temp-root>\orbdrop-paste-measure`（不再触碰普通 `%TEMP%\orbdrop-paste`）；普通实例默认行为不变，仍按 7 天龄期清理。
  - **镜像与 CFAPI 隔离**：跳过 `mirror::ensure_ready`（不注册/连接 CFAPI 同步根）、`mirror::sweep`、`mirror::writeback::prune_missing`、`mirror::start_sweeper`、`mirror::auto::start` 与退出时的 `mirror::shutdown`；`mirror::win` 的 `ensure_ready`/`shutdown`/`disconnect` 在测量模式下也直接拒绝/返回。不会注册持久同步根，即使采样进程被强制结束也无 CFAPI 残留。
  - **全局快捷键隔离**：跳过 `shortcut::setup`，不注册系统全局热键，不占用真实用户热键。
  - **能力与实例校验**：测量构建在二进制内嵌能力标记 `orbdrop-measure-capability-v2`；脚本启动前在目标 exe 字节中查找该标记，旧构建/不兼容构建尽早失败（非零退出）。启动后在临时数据目录写 `measure-state.json`：启动时包含 `measureMode`、`capability`、`instanceId`、`pid`、`version` 与加载后的会话摘要（`conversations`/`messages`/`unread`），服务监听成功后补写 `listenAddress = "127.0.0.1"` 与实际 `port`。所有自动场景（`idle`/`tree`/`chat`/`transfer`/`connections`）启动后都统一等待并核对以上字段，同时通过系统 TCP 监听表确认该端口只绑定回环地址。
- `connections` 每次运行随机生成本机 deviceId、模拟对端 id 与凭据 token（随机 hex），只连接 `ws://127.0.0.1:<port>`；测量模式下服务端同样只绑定回环，不会向局域网暴露模拟实例。保持期持续记录实时存活数、异常关闭数与最低存活数；稳态采样期间逐样本核验且读取持续统计的 `minLive`，任何连接掉线（`live < requested` 或 `abnormal > 0`）都会判场景失败并以非零退出。收尾时区分正常关闭（成功发送 close 帧且连接在等待窗口内关闭，`normalClosedConnections`）与强制中止（等待超时后 `Abort`，`forcedAbortedConnections`），并报告总关闭数 `closedConnections` 与异常关闭数 `abnormalClosedConnections`。
- 场景结束（含异常 `finally`）先尝试温和关闭脚本启动的进程（`CloseMainWindow`，有限等待后仍存活再 `Stop-Process -Force`），并删除本次临时根目录（含假 BC 目录与隔离粘贴目录）；若进程被强杀导致脚本未走完 `finally`，残留的 `orbdrop-measure-*` 也是可安全删除的临时目录；测量模式本身不落地持久注册。
- 脚本不删除任何用户文件，不修改真实共享/配置/日志/BC 配置/注册表。

## 3. 指标口径与输出字段

- **采样阶段**：自动场景明确划分 `startup`（进程启动到 `/pair/info` 就绪，约 150 ms 采样）、`warmup`（预热期也采样，250 ms 间隔）、`load`（`tree`/`transfer` 扫描或下载负载、`connections` 建链，任务进行中按 50–100 ms 采样）与 `steady`（负载后的稳态窗口，自动场景 250 ms 间隔；`idle`/`attach` 稳态每秒 1 个样本）。每个阶段都在 `details.phases.<phase>` 记录真实 `startMs`/`endMs`/`durationMs`（相对进程启动的毫秒）、`samples` 与阶段峰值；无样本阶段（如 `WarmupSeconds=0`）峰值为 `null`。
- **峰值**：`peakWorkingSetMb`、`peakPrivateMb`、`peakThreads`、`peakHandles`（以及兼容字段 `workingSetMaxMb`、`privateMaxMb`、`threadsMax`、`handlesMax`）取**全程所有样本**（含启动/预热/负载/稳态）的最大值；阶段峰值单列在 `details.phases`。
- **平均值**：`workingSetAvgMb`、`privateAvgMb`、`threadsAvg`、`handlesAvg` 只取**稳态窗口**（`MeasureStartIndex` 之后的 `steady` 样本）平均。
- **CPU**：`cpuSecondsTotal` 是最后一个样本时的进程累计 CPU 秒数（含启动/预热/负载/稳态，与旧版字段兼容；**不是**稳态窗口差值）。每个阶段（`details.phases.<phase>`）同时给出 `cpuSecondsStart`（该阶段首个样本累计值）、`cpuSecondsLast`（末个样本累计值）、`cpuSecondsDelta`（末值减首值，最小为 0）与 `avgCpuPercent`（`cpuSecondsDelta / durationMs * 1000 * 100`，仅当阶段样本数 ≥ 2 且实际时长 > 0 时计算，否则为 `null`）。`avgCpuPercent` 的单核百分比口径为 **100% = 一个 CPU 核心满载**，多核并行时可超过 100%；顶层 `cpuPercentBasis` 字段重复说明该口径。CPU 采样值精度为 0.01 s，短窗口的差值有约 0.01 s 量化误差。
- **样本/时长**：`samples` 为稳态窗口样本数，`samplesTotal` 为全程样本数，`warmupSeconds`/`measureSeconds` 分别为预热阶段/稳态阶段的**实际**经过秒数（来自阶段起止时间，不是命令行请求值），`durationMs` 为从启动到收尾的毫秒数。
- **负载耗时/吞吐**：`tree` 的 `details.scanMs` 与 `transfer` 的 `details.transferMs` 由 C# 负载任务内部 `Stopwatch` 在真实请求/下载前后计时，不含 PowerShell 轮询等待；`throughputMiBps` 按该耗时计算。`-Seconds` 对 `tree`/`transfer` 是负载后再持续采样的稳态秒数。
- **隔离校验字段**：自动场景 `details.listenAddress` 为 `127.0.0.1`（来自启动后统一核验的 `measure-state.json`）；`connections` 额外提供 `steadyMinLiveConnections`、`normalClosedConnections`、`forcedAbortedConnections`、`abnormalClosedConnections`、`closedConnections`。
- **输出**：默认 JSON（兼容旧字段）；`-OutputFormat Table` 输出汇总表（不含长 `details`）；`-OutputPath <file>` 额外把同一份 JSON 写入文件，便于归档比较。JSON 里每个对象都含 `scenario`、`exe`、`warmupSeconds`、`measureSeconds` 与完整 `details`。

## 4. 结果栏与记录方式

### 4.1 汇总结果栏

> 新场景的完整规模结果**本轮未执行**（2026-12-23 只做了小规模机制冒烟，见 §6），因此下表新增行为 `待补测`；请在同机同 exe 条件下运行完整参数后填写。`idle` 行保留 2026-12-22 基线。

| 场景 | 参数 / 规模 | 日期 / 环境 | 工作集 平均 / 峰值 | 私有内存 平均 / 峰值 | 线程 平均 / 峰值 | 句柄 平均 / 峰值 | CPU 累计 / 备注 |
|---|---|---|---:|---:|---:|---:|---|
| idle | 预热 5s，采样 12s | 2026-12-22 / Win x64 release | 56.5 / 57.6 MB | 22.0 / 22.4 MB | 80.7 / — | 612.7 / 629 | 0.42 s |
| tree | 100×100 文件，3 轮 `/tree` | 待补测 | 待补测 | 待补测 | 待补测 | 待补测 | 待补测 |
| chat | 120 会话 × 500 条（60,000 条） | 待补测 | 待补测 | 待补测 | 待补测 | 待补测 | 待补测 |
| transfer（自动服务端流式） | 8 × 16 MiB × 2 轮 | 待补测 | 待补测 | 待补测 | 待补测 | 待补测 | 待补测 |
| connections | 32 条回环 WS 长连接 | 待补测 | 待补测 | 待补测 | 待补测 | 待补测 | 待补测 |
| 完整双端会话文件推送（手工 + `attach`） | 见 §5 | 待补测 | 待补测 | 待补测 | 待补测 | 待补测 | 待补测 |

### 4.2 记录方法（可重复）

1. 在同一台机器、同一构建的 `orbdrop.exe`、同一 `WarmupSeconds`/`Seconds` 下执行，例如：
   ```powershell
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/measure-resource.ps1 -Scenario tree -OutputPath .\measure-tree-2026-12-23.json
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/measure-resource.ps1 -Scenario chat -OutputFormat Table
   ```
   （不要把这行示例里的 JSON 写进源码仓库；归档到对应验收记录/附件目录。）
2. 把 JSON 中 `scenario`、`details`、`exe` 与运行环境（OS 版本、CPU/磁盘、是否接电源、电源模式、PowerShell 版本、是否有其他重负载程序）一起记入记录文件。
3. 在 §4.1 表格追加/更新该行；若结果回退，保留旧行并注明构建日期/提交或版本号，避免覆盖历史。
4. 小参数冒烟（如 `-TreeDirs 2 -TreeFilesPerDir 5`）只用于确认脚本机制，不作为性能数字填入结果栏。

## 5. 无法自动驱动的场景（脚本化手工步骤）

### 5.1 完整双端会话文件消息推送（含真实网络带宽）

`transfer` 自动场景走的是本机共享项的 `/s/` 并发流式下载（服务端 HTTP 数据面），**不等同于**两台 OrbDrop 之间通过会话「＋」完成的端到端文件消息推送内核（分块并行、SHA-256 校验、断点续传、进度卡）。完整双端推送按以下步骤采样：

1. 准备两台真实设备（如 Windows + Android，见 [acceptance-matrix.md](acceptance-matrix.md) A-01/A-04）或同机两份隔离实例（各自设置不同的 `ORBDROP_DATA_DIR`、`config.toml` 端口与 `ORBDROP_ALLOW_MULTI=1`；不要指向真实数据目录），确认已配对且长连接在线。
2. 准备测试文件（例如 8 个文件，每个 16–64 MiB，或 1 个 1 GiB 文件），记录发送端与接收端的进程 PID。
3. 在接收端（以及必要时发送端）另开终端运行采样：
   ```powershell
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/measure-resource.ps1 -Scenario attach -AttachPid <PID> -Seconds 60 -OutputPath .\measure-push-receiver.json
   ```
4. 采样开始后，在发送端会话里点「＋」选择测试文件/目录并发送到接收端；等待两端均显示完成。
5. 记录 `details.pid`、峰值工作集/私有内存/线程/句柄，以及实际传输耗时、总字节、平均吞吐；核对两端文件 SHA-256 一致。若要比较不同并发/块大小，修改设置后重复步骤 1–4，并保留相同参数与文件大小。

### 5.2 大量会话/长列表的前端交互

`chat` 自动场景构造 60,000 条消息并启动应用，覆盖启动加载与会话快照内存；**不驱动**会话列表滚动/打开长会话/搜索分页等界面操作。需要验证前端渲染时：

1. 使用隔离数据目录准备大量会话（可复制自动场景生成的临时 `chat-vault/chat.dat`，或在隔离实例上造数；不要动真实数据目录）。
2. 启动应用，分别执行：打开会话列表到底部并点「显示更多」、打开一个 500 条消息的会话上下滚到边缘换窗、打开跨会话全局搜索并输入关键字翻页。
3. 关键操作前后各运行一次 `-Scenario attach -AttachPid <PID> -Seconds 15`，对比工作集/私有内存/句柄/线程峰值；记录是否出现卡顿、滚动锚点丢失或白屏。

### 5.3 多长连接的真实对端行为

`connections` 自动场景用本机回环 WebSocket 模拟 32 个已配对对端的已连接状态（不启动额外应用窗口、不发真实网络流量）：每次运行随机生成本机 deviceId、模拟对端 id 与 token，且 `ORBDROP_MEASURE_MODE=1` 下服务端强制只监听 `127.0.0.1`，不会向局域网暴露测试实例。稳态采样期间逐样本核验存活连接数，并通过 `steadyMinLiveConnections` / `abnormalClosedConnections` 判定保持期是否掉线；掉线即非零退出，不产出成功结果。收尾报告区分正常关闭与强制中止（`normalClosedConnections` / `forcedAbortedConnections`）。真实设备/多实例并发时的 TLS 握手、重连退避与网络流量按 A-01/A-02/A-06 真机矩阵记录，并可在期间用 `attach` 采样。

## 6. 复跑与验证记录

```bash
npm run measure:resource
```
等价于 `-Scenario idle`（原有基线的复跑方式，输出字段保持兼容）。

新增场景示例：
```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/measure-resource.ps1 -Scenario tree -OutputFormat Table
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/measure-resource.ps1 -Scenario chat -OutputPath .\measure-chat.json
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/measure-resource.ps1 -Scenario transfer
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/measure-resource.ps1 -Scenario connections -Connections 32
```

本轮（2026-12-23，测量隔离与连接校验修复后）仍不产出完整规模结论，验证记录如下：
- 语法与参数：PowerShell 5.1 / PowerShell 7 的 AST 解析均通过；`-Help` 退出码 0 且包含测量模式/隔离说明；非法参数（`-Seconds 0`、`-WarmupSeconds -1`、`-Scenario tree -TreeRounds 0`、`-Scenario transfer -TransferFileMb -1`、`-Scenario chat -ConvoCount 0`、`-Scenario connections -Connections 49`）在启动前被拒绝（非零退出，PowerShell 5.1/7 均验证）。
- 能力校验：用无能力标记的旧 release 构建（重建前）运行脚本在启动前失败（exit 1，提示未找到 `orbdrop-measure-capability-v2`）；重建后的 `src-tauri/target/release/orbdrop.exe` 确认含该标记，所有自动场景启动后均通过 `measure-state.json` 的 `measureMode`/`capability`/`instanceId`/`pid`/`port`/`listenAddress=127.0.0.1` 统一核验，且系统 TCP 监听表确认仅回环地址。
- 小规模 `all` 冒烟通过（重建后的 release 构建、默认 `-Exe` 路径、独立 TEMP 父目录 + 临时数据目录，exit 0）：`idle`、`tree`（2 目录 × 3 文件 × 1 轮）、`chat`（3 会话 × 5 条，`verifiedMessages=15`、未读 0）、`transfer`（2 文件 × 1 MiB × 1 轮，读取 2,097,152 字节）、`connections`（2 条随机凭据回环 WS，`steadyMinLiveConnections=2`、`closedConnections=2`、`normalClosedConnections=2`、`forcedAbortedConnections=0`、`abnormalClosedConnections=0`）；各场景 `details.listenAddress` 均为 `127.0.0.1`，`details.phases.steady` 含 `cpuSecondsStart`/`cpuSecondsDelta`/`avgCpuPercent`。debug 构建亦通过同样小规模 `all` 冒烟；PowerShell 7 单独跑 `idle` 冒烟通过（C# helper 编译与执行正常）。冒烟后无新增 `orbdrop` 进程，临时根目录清理干净。
- `connections` 掉线注入：设置内部回归变量 `ORBDROP_MEASURE_TEST_DROP_CONNECTION_MS=300` 运行 2 条连接、2 秒稳态，脚本以 exit 1 失败（`connection dropped during steady state: live=1/2 minLive=1 abnormalClosed=1`），未产出成功 JSON，临时目录与进程已清理。
- 测量隔离实测：
  - 在真实 `%TEMP%\orbdrop-paste` 放入 8 天前 mtime 的探针文件后运行测量 `idle`（使用默认 TEMP），探针文件仍存在且 mtime/大小/SHA-256 均不变；`%TEMP%\orbdrop-measure-*` 无残留。Rust 单测 `paste::tests::measure_mode_never_sweeps_or_reuses_the_ordinary_paste_dir` 覆盖测量模式不清扫普通目录、默认模式仍按龄清理。
  - 以独立临时数据目录启动测量实例（预建 `mirror` 目录）并用 `CfGetSyncRootInfoByPath` 检查：启动前/运行中均为未注册（`0x80070186`）；同时用 `RegisterHotKey(Alt+Backquote)` 探针确认启动前与运行中均可用（测量实例未占用全局快捷键）；实例日志含“隔离后台任务（自动更新/发现/镜像/快捷键/粘贴清理均跳过）”与“测量模式：跳过全局快捷键注册”，且无“同步根已注册/已连接/已就绪”；`/pair/info` 仅经 `127.0.0.1` 可访问。
  - 冒烟前后快照核对 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\OrbDrop` 值一致；本机未发现真实 `BCProfiles.xml`（无真实 BC 配置可触碰），测量模式代码路径亦跳过 BC 预写/prune。
- Rust：`cargo check` 通过；`cargo build --release` 通过；受影响单测 `cargo test --lib paste::tests -- --test-threads=1`（9 passed）与 `cargo test --lib measure_state_reports_capability -- --test-threads=1`（1 passed）通过。未启动重负载完整规模场景。

后续若出现常驻内存/CPU/句柄回退，以**同一脚本、同一参数、同一环境**对比 §4.1 的结果；空闲基线对比默认仍以 §1 的 `idle` 为准。
