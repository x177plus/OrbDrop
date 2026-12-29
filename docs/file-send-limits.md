# 文件发送大小上限与安全护栏

> 版本 / 状态：2026-12-29 / 现行。本文记录 OrbDrop 文件发送链路上**所有保留的上限**、
> 它们属于“业务大小限制”还是“防伪造清单 OOM/DoS 的安全护栏”，以及大文件路径已知的
> 性能/内存事实。代码位置：`src-tauri/src/transfer/push_job.rs`、`transfer/stream.rs`、
> `transfer/download.rs`、`transfer/resume.rs`、`server/mod.rs`、`server/routes_push.rs`、
> `localsend/server.rs`、`server/routes_dav.rs`、`live.rs`、`live_convert.rs`。

## 1. 结论（用户视角）

- 桌面端、Android、会话文件消息、Live 原文件（「发送实况照片」开启）与
  `upload_to_share` 共用同一条链路：
  `push_paths` → `manifest_for_paths` → `/push/invite`（或 WS `push_invite`）→
  `/push/stream` 分块拉取。
- **单文件大小、单批总字节数不再有 1 TiB / 10 TiB 这种业务上限。**
  唯一与文件大小相关的是接收端的**块数安全护栏** `MAX_INVITE_BLOCKS = 4,194,304`
  （见 §2.1）：它按接收端配置的 `transfer_block_mb` 折算，默认 4 MiB 块 = **16 TiB**，
  最小 1 MiB 块 = 4 TiB，最大 32 MiB 块 = **128 TiB**。超过时明确拒绝并提示增大分块大小
  或分批发送，不会回绕块号、不会静默截断。
- `/push/stream` 的并发控制已与邀请清单解析分开：正常接收端最多
  `MAX_RECEIVE_SESSIONS(2) × transfer_workers(≤8) = 16` 路在飞，流式数据面有独立的
  64 个许可，**满槽时排队等待而不是返回 429**；不再按 60 次/分钟对块请求限流
  （旧实现第 60 块约 240 MiB 后 429 卡死大文件）。邀请清单仍是 60 次/分钟 + 8 路并发
  （防 64 MiB JSON 解析占内存），与数据面互不挤占。

## 2. 保留的上限（准确数值与理由）

### 2.1 OrbDrop 推送 / 分块接收

| 常量 / 参数 | 数值 | 类别 | 理由 |
|---|---:|---|---|
| `MAX_INVITE_BLOCKS` | 4,194,304 块 | 安全护栏（内存） | 接收端会为每个块建 `Task::Block`（约 24–32 B/项）、位图（1 bit/块）和每块 64 B 哈希记录；不设限时伪造 `size = u64::MAX` 的清单会在真正传输前把内存打满。4,194,304 块最坏约 128 MiB 队列 + 1 MiB 位图/会话。旧 10 TiB 上限在 4 MiB 块下是 2,621,440 块，同一量级。 |
| `MAX_INVITE_BLOCKS × 32 MiB`（`MAX_INVITE_FILE_BYTES` / `MAX_INVITE_TOTAL_BYTES`） | 128 TiB（140,737,488,355,328 B） | 安全护栏（反序列化提前拒绝伪造清单） | 与最大可配置块大小 `MAX_TRANSFER_BLOCK_BYTES = 32 MiB` 折算的协议可表示上界；仅用于流式 JSON 反序列化阶段提前拒绝 `u64::MAX` 级清单，**不是业务大小限制**。实际按接收端 `block_size` 在 `validate_invite_for_block_size` 精确校验（默认 4 MiB → 16 TiB）。 |
| `MAX_INVITE_FILES` | 100,000 个文件 | 安全护栏（清单/队列内存） | 限制单条邀请的清单条数与接收端队列/内存；正常目录远低于此值（基准 3,000 个文件）。 |
| `MANIFEST_BODY_LIMIT` | 64 MiB | 安全护栏（请求体/解析内存） | `/push/invite`、`/push/upload/invite`、`/push/stream` 的 JSON 请求体上限；清单边解析边检查条数/路径长度/字节护栏，超限提前中止并回 413。 |
| `MAX_INVITE_PATH_BYTES` | 4096 字节 | 安全护栏（清单内存/路径） | 单条路径长度上限，超限在反序列化阶段拒绝。 |
| `MAX_STREAM_TASKS` | 1024 条/请求 | 安全护栏（单请求工作量） | 块任务条数由对端决定；接收端正常最多一批 256 小文件或 1 个大文件块。 |
| `MAX_STREAM_BLOCK` | 64 MiB | 安全护栏（单块工作量） | 发送端校验对端请求的 `blockSize`；接收端可配置块大小上限是 32 MiB（`clamp_transfer_block_mb`），留一档余量给旧/异常对端。 |
| `MAX_INBOUND_INVITES` / `MAX_INBOUND_BYTES` | 128 条 / 512 MiB | 安全护栏（公开邀请表内存） | `/push/invite` 是公开路由且 `await1` 邀请没有时钟；按最老淘汰，防止反复换 invite id 撑爆内存。 |
| `BUNDLE_MAX_TASKS` / `BUNDLE_MAX_BYTES` / `BUNDLE_FILE_MAX` | 256 条 / 8 MiB / 1 MiB | 内部批处理参数（非用户上限） | 小文件打包策略，只影响往返次数，不拒绝文件。 |
| `MAX_RECEIVE_SESSIONS` / `transfer_workers` / `transfer_block_mb` | 2 会话 / 1–8（默认 4）/ 1–32 MiB（默认 4） | 并发与块大小配置（非大小上限） | 限制同时接收会话数与每会话并发 worker；块大小越大，同一 `MAX_INVITE_BLOCKS` 能表示的文件越大。 |
| `MAX_PUBLIC_STREAM_INFLIGHT` | 64 路 | 安全护栏（并发流有界） | 独立于邀请的 8 个清单解析许可；满槽排队等待（不是 429），许可随响应体持有到写出结束，限制同时存在的流式响应数量。覆盖正常 2×8=16 路并发并留 4 倍余量。 |
| 邀请路由 `LARGE_BODY_RATE` / `MAX_LARGE_PUBLIC_BODIES` | 60 次/分钟 / 8 路 `try_acquire` | 安全护栏（公开面防刷） | 只作用于 `/push/invite`、`/push/upload/invite` 的 64 MiB 清单解析；**不作用于 `/push/stream`**，与数据面许可池分离。 |

`/push/stream` 请求体仍受 `DefaultBodyLimit::max(MANIFEST_BODY_LIMIT)`（64 MiB）、
30s 请求体空闲超时，以及 handler 内的邀请白名单/配对 token 认证约束。

### 2.2 LocalSend（接收侧）

| 常量 | 数值 | 类别 | 理由 |
|---|---:|---|---|
| `MAX_FILES` | 10,000 个文件 | 安全护栏（清单内存） | `prepare-upload` 清单整份反序列化后存进会话表；与请求体 64 MiB 上限一起限制内存。 |
| `MANIFEST_BODY_LIMIT`（路由挂载） | 64 MiB | 安全护栏（请求体） | `prepare-upload` 的 `DefaultBodyLimit`。 |
| `MAX_PREVIEW_BYTES` | 256 KiB | 安全护栏（文本正文/事件载荷） | 只对 LocalSend 文本消息的 `preview` 生效，超过按普通文件处理。 |
| `MAX_AUTO_IMAGE_BYTES` / `MAX_AUTO_IMAGES` / `MAX_AUTO_IMAGE_TOTAL` | 12 MiB/张 / 16 张 / 48 MiB | 安全护栏（自动接收图片的内存/磁盘） | 自动接收没有用户点击那一步，限制单批图片规模；超限降级为普通文件确认。 |
| `PREPARE_BODY_MAX`（客户端读回包） | 8 MiB | 安全护栏（响应 JSON 内存） | 读取对端 `prepare-upload` 回包的整包上限；10,000 个文件的 token 表通常远小于此值。若第三方接受超过约数万文件，回包可能超过该上限。 |
| 单文件 / 总字节 | **无业务上限** | — | 接收端按声明 `size` 流式写到 `.part`，不按 size 预分配内存；只拒绝多个 `size` 累加溢出 `u64` 的伪造清单（`validate_files`）。 |

### 2.3 WebDAV `PUT`

| 常量 | 数值 | 类别 | 理由 |
|---|---:|---|---|
| `PUT_BODY_LIMIT` | 64 MiB | 保留的**服务端单请求上限**（非 OrbDrop 应用内发送路径） | WebDAV `PUT` 直接吃 body 流写共享方磁盘（无分块、无续传），单次请求必须有界以防对端写满共享磁盘；`Content-Length` 预检 + 流上 `take(limit+1)` 双保险，超限 413 且不留临时文件。OrbDrop 自己的文件发送/上传到共享项走分块 `/push/stream`，不受此限；需要把大文件写进共享项时用应用内上传或分块推送。 |

### 2.4 Live 照片（内存/预览护栏，非原文件发送上限）

| 常量 | 数值 | 类别 | 理由 |
|---|---:|---|---|
| `MAX_PREPARE_STATIC_BYTES` | 64 MiB | 安全护栏（整份读入内存） | 「发送实况照片」开关**关闭**时，Live/图片候选经 `live_prepare_static` 整份读取后做静态提取/原样拷贝；超过 64 MiB 明确报错并拦截（不把超大文件读进内存）。开关**开启**时 Live 原文件走 `push_paths`，不受此限（只受 §2.1 块数护栏）。 |
| `MAX_PROBE_BYTES` | 256 MiB | 安全护栏（探测整份读取） | `live_probe` 对图片魔数候选/封装按上限读完整并解析；明确非图片只读 16 KiB 文件头判 `not_image`，不受此限。图片候选 >256 MiB 返回 `unknown("too_large")`：开关开启时仍按原文件发送；关闭时按未知内容拦截。 |
| `MAX_CONVERT_BYTES` | 64 MiB | 安全护栏（接收端保存转换内存） | Android 接收端「保存到相册」自动转 Motion Photo 时源/输出上限；转换峰值约 3× 源大小。超限/失败回退保存原文件，保存流程不会失败。 |
| `MAX_THUMB_SOURCE_BYTES` | 64 MiB | 安全护栏（缩略图读取） | 缩略图源文件读取上限。 |
| `MAX_VIDEO_BYTES` / `MAX_STILL_BYTES` | 64 MiB / 32 MiB | 安全护栏（IPC base64 内存） | 应用内播放追加视频 / 静态主图转 data URL 的大小上限。 |
| `MAX_CHAT_IMAGE_BYTES`（`blobs::MAX_IMAGE_BYTES`） | 8 MiB | 图片消息内联上限（非文件发送） | 会话内联图片消息（base64 进消息体）上限；更大的图片按普通文件走 `push_paths` 分块发送，不受此限。 |

## 3. `stream::block_count` 的 `u32` 截断修复

- 旧实现 `size.div_ceil(block_size) as u32` 在块数超过 `u32::MAX` 时静默回绕；`FILE`
  记录的 `block_count` 字段是 u32，后续 `block_range`/队列会按错误布局算区间。
- 现在返回 `Result<u32, BlockCountError>`：
  - 空文件 → `Ok(0)`；
  - 非空且 `block_size == 0` → `Err(ZeroBlockSize)`；
  - `ceil(size / block_size) > u32::MAX` → `Err(TooManyBlocks { size, block_size, blocks })`。
- 所有调用方显式处理：
  - `validate_invite_for_block_size` 在建目录/组队列前返回明确错误（HTTP 413，或接收前报错）；
  - `stream_send::serve` 对异常 `block_size`/size 发 `ERR` 记录而不是回绕；
  - `FileResume::done_bytes/is_complete` 对损坏/旧续传记录按"未完成"处理，不 panic；
  - `block_range`/`missing_blocks` 对溢出返回 `None`/`Err`。
- 回归测试：`stream::tests::block_count_rejects_u32_overflow_instead_of_wrapping`、
  `push_job::tests::invite_limits_reject_forged_oversized_and_overlong_manifests`。

## 4. 大文件路径已知的性能/内存事实（未做重构）

- **超长文件续传记录成本（O(n²)）**：`FileResume` 的 `blocks` 是十六进制位图（约
  0.25 B/块），`hashes` 是 `Vec<String>`（每块 24 B `String` + 64 B hex ≈ 88 B/块）。
  一个 1 TiB / 4 MiB 块文件 = 262,144 块，记录在内存约 23 MB；`complete_block` 每块
  都 `rec.clone()`（包含整份 hashes/位图），`ResumeStore::save_file` 每 250 ms 把整个
  `resume.json` 序列化并原子重写。超长文件（特别是数 TiB、接近块数护栏上限时记录可达
  数百 MB）会出现明显的 CPU/磁盘写放大，传输会变慢但不是卡死/失败。将来若要把数 TiB
  级传输做到线性成本，需要把块哈希/位图改为增量落盘或二进制/紧凑编码。
- **接收队列按块展开**：`download::run` 启动时把每个缺失块都放进内存队列
  （`Task::Block`），并生成 `missing_blocks` 的 `Vec<u32>`；这正是 `MAX_INVITE_BLOCKS`
  必须存在的原因，也是极大文件启动阶段内存峰值的来源。超过护栏会明确拒绝。
- **小文件清单**：`MAX_INVITE_FILES = 100,000` 与 `MANIFEST_BODY_LIMIT = 64 MiB`
  共同限制清单/队列内存；正常基准（3,000 文件）远低于两者。
- **请求体/块流内存**：`/push/stream` 发送端按 256 KiB chunk 边读边发，接收端按
  256 KiB 缓冲边写边算哈希；内存只与并发连接/chunk 有关，不随文件大小增长（块队列与
  续传记录除外，见上两条）。

## 5. 验证记录（本次改动）

- `cargo check --tests`（`src-tauri`）。
- 定向测试：`orbdrop_lib::server::tests::push_stream_*`（含 16 路并发无 429）、
  `orbdrop_lib::transfer::stream::tests::*`、`orbdrop_lib::transfer::push_job::tests::*`、
  `orbdrop_lib::localsend::server::tests::*`、`orbdrop_lib::transfer::download::tests::*`、
  `orbdrop_lib::transfer::resume::tests::*`。
- 未跑全量测试套件；未在真机做多 TiB 级实际传输（受测试环境磁盘/时间限制）。
