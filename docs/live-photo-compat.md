# 实况照片跨设备兼容与接收端保存转换

> 版本：2026-12-26（Live 第 3 步）：移动端「保存到相册」按设备 profile 把 Live 容器转换成
> 目标相册可播放的 Google Motion Photo 容器；**代码与单测已落地，真机验收待逐项填写（见 §5）**。
> 实现入口：`src-tauri/src/live.rs`（识别/提取/转换材料）、`src-tauri/src/live_convert.rs`
> （profile 判定 + 容器转换 + `_MP` 文件名）、`src-tauri/src/export.rs`（临时文件替换）、
> `src-tauri/src/mobile.rs`（`save_file_to_phone`）、
> `src-tauri/gen/android/.../ExportFilePlugin.kt`（`deviceProfile` + MediaStore 保存）。

## 1. 保存链路与行为

- 只在移动端**「保存到相册」**（`saveFileToPhone(path, name)` → `mobile::save_file_to_phone`）里转换；
  UI/API 签名不变，`prepare_open`（用系统程序打开）不转换。
- 输出容器 = 主图 JPEG + 原样追加的 MP4：不重编码、不改原图像素与 EXIF/ICC；保留
  `DateTimeOriginal` / `OffsetTimeOriginal` / GPS / Orientation 等原 EXIF 标签。
- 文件名规范化为 `<stem>_MP.jpg`（已有 `_MP` 不重复追加，扩展名统一 `.jpg`；满足 Google 的
  `...MP.jpg` 约定）。重名编号插在 `_MP` 前：`foo_MP.jpg` → `foo (1)_MP.jpg`；普通文件仍是
  `foo (1).jpg`。超长名字先为 `_MP.jpg`（7 字节）预留空间，再按 UTF-8 字符边界裁剪原词干，
  保留词干而不是退化成 `live_MP.jpg`。
- 目录沿用 `Pictures/OrbDrop/`（MediaStore `RELATIVE_PATH = "Pictures/OrbDrop/"`，`Pictures/`
  由媒体库自动索引）；**未**改成 `DCIM/Camera/OrbDrop/`，后续可据真机验收再评估。
- 走 MediaStore 保存时 `DATE_TAKEN` 继续从转换后 JPEG 的 EXIF 读取写入；API < 29 的 SAF 流程
  不转换、原样复制。
- **原始文件归属校验**：读取/解包/转换前，Rust 侧先按与 Kotlin `AppFiles.requireOwned` 相同口径
  做 canonical 归属校验（只允许应用数据根 `dataDir/OrbDrop` 与 cacheDir 之下），不通过直接拒绝；
  最终临时文件仍由 Kotlin 二次校验。
- **转换校验与失败回退**（原名、原路径、原字节，保存流程不失败）：
  - 自动转换只接受严格校验通过的源容器：完整 `moov`（`mvhd` + 视频轨 `trak/mdia/hdlr=vide`
    + `minf/stbl` 非空 `stsd` + `stsz`/`stz2` 至少一个样本；分片 MP4 同样必须有该视频轨与
    非空 `stsd`，并具备 `mvex`（含 `trex`）+ 至少一个合法 `moof/traf`（`tfhd` + `trun` 样本数 > 0））
    与非空 `mdat`；顶层盒子必须完整闭合、不得有截断盒头；仅 `ftyp+moov`、仅 `ftyp+mdat`、空
    `mdat`、音频分片/无轨分片、`size=0` 的任意顶层盒（尤其末尾 `mdat`，未知尾部会被吞入且无法
    独立确认边界）、显式长度 `mdat` 后的未知尾部等不完整或有歧义的输入一律不转换、回退原文件。
    播放/预览探测对旧式 `moov`、`size=0` 与未知尾部保持宽容，但自动转换与转换自检都走严格校验。
  - MPF 逐段校验：只有**唯一**一段 MPF、该段完整确认是「双项 JPEG + MP4」时才算确认；出现任一
    无法确认/非双项（多辅助项）MPF、或多段 MPF（即便都指向同一处）一律回退；严格模式下视频偏移
    必须精确等于确认的 MPF 指向（不做 ±64 容差，也不在 MPF 失败时改信 XMP 偏移）。
  - 已知厂商尾（华为/荣耀 60B `LIVE_` 尾、三星 SEF 尾）在解析 MP4 盒子前先限定候选边界；
    `Item:Length` / `MicroVideoOffset` 精确等于真实 MP4 字节数（不含厂商尾部）。
  - 设备 profile 先按明确品牌/ROM 属性判定；未知品牌不会因 `display` 含 `aosp_` 开启转换；
    厂商字段或 ROM 属性冲突/缺失保守回退。
  - **XMP 严格校验与幂等**：输出必须通过独立严格校验（只能有一个根元素且完整闭合、文本/属性实体
    全部可反转义（`&bogus;`/裸 `&` 失败）、所有使用到的命名空间前缀有显式声明、无 DOCTYPE、无
    非法注释/CDATA、嵌套深度 ≤ 64 层）；扫描阶段反转义错误不再忽略，过滤阶段文本先反转义再
    重新转义写出（不写回未验证的原始文本事件）；属性统一走单次转义字节写出（命名空间提升不会
    二次转义）；额外包内容先于动态 `rdf:Description` 固定插入到 `</rdf:RDF>` 前，多包输入连续转换
    两次输出字节一致。命名空间声明累计预算 256 条 / 64 KiB，超限报错回退。
  - **发布状态三态与失败回退**：Kotlin `ExportFilePlugin.saveToMediaStore` 用 `Invoke.reject(msg, code)`
    返回结构化错误码：准备/未插入/占位删除成功（`resolver.delete() > 0`）→ `NOT_PUBLISHED`；删除失败
    /返回 0 / insert 抛异常 / 发布后未分类异常 → `UNKNOWN_STATE`。Rust 解析 `[CODE] - message`，只对
    `NOT_PUBLISHED` 回退用原文件再保存一次；`UNKNOWN_STATE`（以及缺 code 的未知插件错误）直接如实
    报错、**不自动重试**，避免 MediaStore 已发布时重复相册项。两次都失败如实合并报错。
  - **内存与并发**：自动转换源/输出上限 **64 MiB**（转换同时持有源 + 去 XMP 主图 + 输出，峰值约
    3× 源 ≤ ~192 MiB，不再是 256 MiB 源时的 >500 MiB）；预览/探测仍按 256 MiB。保存转换与 Live
    解析/播放共用同一并发闸（移动 1 个、桌面 2 个），多张 Live 并发保存不会同时展开多份转换缓冲。
  - 其余回退条件：非 Live、非 JPEG、截断/损坏/不完整、超限（源或输出 > 64 MiB）、
    Ultra HDR / GainMap（命名空间或 `Item:Semantic = "GainMap"` 等语义，容忍合法空白）、
    扩展 XMP（含动态关键词的扩展 XMP 不会被部分删除，自动转换整体回退）、非实况或无法确认/多段
    MPF、未知私有动态段、设备 profile 读取失败、XMP 合并冲突/超出 APP1 容量/严格校验失败、
    转换/写临时文件失败。转换临时文件仍落在 `data_dir/export` 下，随 `PreparedExport` 析构清理。
- **关闭实况发送时的静态主图提取**：混合 XMP 做结构化过滤（保留其它字段）；COM/IPTC/已知普通
  APP 段不因 `live photo` / `microvideo` 等关键词被删；未知私有动态段不盲删但使自动转换回退。
  静态提取遇到扩展 XMP（不尝试部分重组/删块）或 XMP 扫描/过滤/严格校验失败时显式返回错误
  （**绝不产出缺块文件、绝不回传原 Live 文件路径**）；普通无扩展 XMP 图片照常。提取产物若进入离线
 文件队列，启动清理会跳过未完成队列仍引用的路径（队列完成/取消后按正常龄限回收）；启动清理先按
 词法前缀筛出可能位于暂存目录下的候选路径，再只对候选做规范化比较（§13）。

## 2. Google Motion Photo 容器字段

规范基线：Android 官方只有 Motion Photo 1.0；社区「v2」写法如下。输出主图只保留**一个** XMP
APP1 段（`http://ns.adobe.com/xap/1.0/\0`）：合并源 XMP 的其它元数据，剔除旧的动态条目
（`MicroVideo*` / `MotionPhoto*` / `Container:Directory` / live photo / video offset 等），不重复
APP1、不破坏 EXIF；XML 长度受 JPEG APP1 段上限约束（超限回退原文件）。

命名空间：

- `GCamera=http://ns.google.com/photos/1.0/camera/`
- `Container=http://ns.google.com/photos/1.0/container/`
- `Item=http://ns.google.com/photos/1.0/container/item/`

Google 目标（Google / Pixel / 明确 AOSP 或 Android 构建）写入：

| 字段 | 值 |
|---|---|
| `GCamera:MotionPhoto` | `1` |
| `GCamera:MotionPhotoVersion` | `1` |
| `GCamera:MotionPhotoPresentationTimestampUs` | 尽量沿用源 XMP 值（可负）；取不到写 `0` |
| `Container:Directory` → `rdf:Seq` 第 1 项 Primary | `Item:Mime="image/jpeg"`、`Item:Semantic="Primary"`、`Item:Length="0"`、`Item:Padding="0"` |
| `Container:Directory` → `rdf:Seq` 第 2 项 MotionPhoto | `Item:Mime="video/mp4"`、`Item:Semantic="MotionPhoto"`、`Item:Length="<MP4 字节数>"`、`Item:Padding="0"` |

小米目标（HyperOS + 相册版本满足门槛）在 Google V2 字段之外附加旧兼容字段：

| 字段 | 值 |
|---|---|
| `GCamera:MicroVideo` | `1` |
| `GCamera:MicroVideoVersion` | `1` |
| `GCamera:MicroVideoOffset` | `<MP4 字节数>` |
| `GCamera:MicroVideoPresentationTimestampUs` | 源 XMP 时间戳；取不到写 `0` |

- 视频段取真实 MP4 盒子（逐字节原样），**不含**华为/荣耀 60B `LIVE_` 尾、三星 SEF 尾等厂商尾部；
  视频结束即文件 EOF，后面不再有字节。
- 不输出 OPPO / 三星 / vivo 等未验证的厂商私有字段。
- XMP 合并按「命名空间 URI + 局部名」识别 rdf / GCamera / Container / Item / GainMap 相关元素与
  属性；属性值解码后按 XML 规则**单次**转义；额外 XMP 包缺失的祖先命名空间绑定提升到主包
  `rdf:RDF`；同前缀绑定不同 URI 或无法安全提升的输入回退原文件；输出经 quick-xml 独立严格校验
  （单根、实体合法、前缀已声明、无 DOCTYPE/非法注释、嵌套 ≤ 64 层），失败回退原文件。源 XMP 包数
  上限 16、合并前做容量预估、命名空间声明累计 256 条 / 64 KiB 预算、输出超过 APP1 段 65504 字节
  上限及时失败；JPEG 元数据段数量上限 256、累计上限 4 MB。
- 混合 XMP 结构化过滤保留无关字段（标题、CreatorTool 等）；COM/IPTC/普通 APP 段不因关键词删除。

## 3. 自动转换的设备 profile 范围

设备信息由 `ExportFilePlugin.deviceProfile`（只读命令）返回给 Rust：`manufacturer`、`brand`、
`model`、`sdkInt`、`release`、`display`；ROM 属性 best-effort 反射
`android.os.SystemProperties`（`ro.miui.ui.version.code`、`ro.build.version.oplusrom`、
`ro.build.version.emui`、`ro.build.version.magic`、`ro.vivo.os.version`，读不到给空串）；相册包
版本号（`com.miui.gallery` 等，查不到省略；`AndroidManifest.xml` 的 `<queries>` 已声明这些包名
的包可见性）。读不到 profile 或字段缺失 → 回退原文件。

仅启用两类目标（`live_convert::resolve_target`）：

| 设备 | 条件 | 输出 |
|---|---|---|
| Google / Pixel / AOSP | 明确品牌为 Google，或 `model` 以 Pixel 开头；无其它明确品牌时 `manufacturer` / `brand` 为 AOSP / Android（`display` 含 `aosp_` 不算） | Google V2 |
| 小米 / Redmi / POCO | `ro.miui.ui.version.code >= 816`（HyperOS）**且** `com.miui.gallery` versionCode **> 407621** | Google V2 + MicroVideo 兼容字段 |

其余品牌/情况一律**回退保存原文件**（保留原字节，代码里只保留厂商枚举与日志，不写私有格式）：

| 品牌 | 回退原因 |
|---|---|
| OPPO / 一加 / realme | ColorOS 14/15/16 对 MPF / GainMap / UserComment 要求冲突，未验证 |
| 三星 | 依赖 SEF / XMP 条件且机型差异大，未验证 |
| vivo / iQOO | ≤ X200 为双文件 `JPG+MP4` + 私有 JSON 配对；X300+ 单文件带 VCamera/C2PA，未验证 |
| 华为 / 荣耀 | 单文件 60B `LIVE_` 尾需专用 writer；鸿蒙 5+ 为多文件 + 数据库，未验证 |
| 小米 MIUI / 无法确认相册版本 | 门槛不满足或信息不足，回退 |
| 未知设备 / 字段缺失 / 厂商信息冲突 | 信息不足或明确品牌/ROM 属性冲突，回退 |
| iPhone | 不能作为目标：iOS Live Photo 是 HEIC/JPEG + MOV 双文件，由系统相册管理，不走 Android MediaStore 保存链路 |

## 4. 文件名、目录与 MediaStore XMP 注意点

- **文件名**：Rust 转换输出保证 `..._MP.jpg`；Kotlin `uniqueName(..., live = true)` 只在实况时把
  编号插在 `_MP` 前（`foo (1)_MP.jpg`），普通文件维持 `foo (1).jpg`。`live = false` 时行为与旧版一致。
- **目录**：`Pictures/OrbDrop/`（`place = "gallery"`）；真机验收时对比 `Pictures/OrbDrop` 与
  `DCIM/Camera/OrbDrop` 的相册索引/时间线表现，再决定是否调整。
- **MediaStore XMP 列**：小米相册依赖 `XMP` 索引列（只读，由 MediaProvider 解析文件得到）。
  Kotlin 在 `IS_PENDING=0` 后查询 `MediaStore.MediaColumns.XMP`（API 30+，`MediaStore.Images.Media`
  继承可用）并记日志（`orbdrop-export`）：已索引记 `Log.i`，为空/空游标/异常记 `Log.w`。**不伪造
  写入只读列**，也不改变保存返回值 `{saved, place}`。
- 评估过 `MediaScannerConnection.scanFile`：`saveToMediaStore` 只有 `content://` URI，没有可靠的
  公共文件路径；重复扫描在部分 ROM 可能产生重复条目，因此当前只记日志、不调用，留给真机验收确认
  （若小米相册在真机上未识别，再评估该路径）。**不把 XMP 列索引当作硬保证。**

## 5. 真机验收矩阵（待测）

已在代码/单测侧确认（**不等于真机通过**）：容器字段、MP4 逐字节保留、EXIF/主图数据保留、XMP
命名空间合并/转义/良构校验与幂等、严格容器校验与厂商尾边界、profile 门槛与冲突回退、原文件归属
校验、转换副本保存失败回退、`_MP` 文件名规范化（含超长名保留词干）、Kotlin 编译与 `DATE_TAKEN`
时间回退。
以下需真机逐项记录（结果：待测 / 通过 / 失败 + 日期、机型/ROM、日志/截图）：

| 目标设备 | 转换行为 | 动态标记 | 长按播放 / 声音 | 封面 / 编辑 | 重启后 / 再次分享 | 目录对比（`Pictures/OrbDrop` vs `DCIM/Camera/OrbDrop`） | `DATE_TAKEN` | MediaStore `XMP` 列 | 结果 |
|---|---|---|---|---|---|---|---|---|---|
| Pixel / Google（Google Photos / Files 相册） | 自动转换 Google V2 | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 |
| 小米 HyperOS（`com.miui.gallery` > 407621） | 自动转换 Google V2 + MicroVideo | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 | 待测（重点） | 待测 |
| 小米 MIUI / 低版本相册 | 回退原文件 | 待测（应保持原样） | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 |
| OPPO / 一加 / realme | 回退原文件 | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 | N/A | 待测 |
| 三星 | 回退原文件 | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 | N/A | 待测 |
| vivo / iQOO | 回退原文件 | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 | N/A | 待测 |
| 荣耀 | 回退原文件 | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 | N/A | 待测 |
| 华为 | 回退原文件 | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 | N/A | 待测 |
| iPhone | 不能作为目标（iOS 双文件 Live Photo） | N/A | N/A | N/A | N/A | N/A | N/A | N/A | 不适用 |

每行验收共同点：

1. 从 OrbDrop 会话/收件里保存一张源 Live 图（分别用 Google v1/v2、OPPO MPF、华为 `LIVE_` 尾等
   源形态各测一次），确认目标相册出现 `<名字>_MP.jpg`（重名时 `名字 (1)_MP.jpg`）。
2. 相册缩略图有动态/LIVE 标记，长按可播放视频且 **有声音**，封面为静态主图；查看图片的编辑/信息页
   正常（不因 XMP 合并损坏 EXIF）。
3. 重启设备后再看动态标记仍在；把保存后的文件再次分享/发回 OrbDrop，仍能被识别为实况照片。
4. 检查 `DATE_TAKEN` 是否为源拍摄时间（`adb shell content query --uri content://media/external/images/media
   --projection _display_name:date_taken:relative_path:xmp`），并记录 `relative_path` 是
   `Pictures/OrbDrop/` 还是 `DCIM/Camera/OrbDrop/`。
5. 小米 HyperOS 额外核对 `xmp` 列是否包含 `GCamera:MotionPhoto` / `Container:Directory` / `MicroVideo`
   字段；若为空，抓 `adb logcat` 里 `orbdrop-export` 日志并记录是否由 MediaProvider 异步索引/ROM
   未解析。

## 6. 会话端发送 / 预览 / 缓存（前端，2026-12-26 评审修复）

- **关闭「发送实况照片」不发原文件**（三次复核后改为四态内容探测 + `live_prepare_static`，
  见 §10）：桌面/移动输入区在整条消息发送前捕获一次开关状态。
  关闭时每个图片候选一律经 `live_prepare_static` 原子准备发送文件（草稿缓存的 `liveState`
  与扩展名均不作为信任依据）；reject、空路径或仍指向原文件一律视为失败：该分段不调用
  `chat_send_image` / `group_send_image` / `push_paths`，
  保留在草稿里并给出明确错误（中文界面带后端原因，非中文界面只显示翻译后的提示）。≤8MB 走
  图片消息、>8MB 走 `push_paths(live=false)` 并保留原显示名。Android 系统分享、桌面选文件/拖入
  会话、Android 文件选择的 Live 项同样遵循开关；关闭时逐张提取静态主图，提取失败计入失败且
  绝不回退发送原 Live 文件。
- **多选/混选拆分**：桌面选文件/拖入会话、Android 文件选择/系统分享、输入区多张图里的每张
  Live 各自成为独立的单文件批次（`push_paths([path], ..., live=true)`），普通非 Live 文件仍按
  原逻辑合并；接收端因此收到 `is_dir=false, count=1` 的文件消息，可逐张打开缩略图、大图并播放
  追加 MP4。Windows/Android 都覆盖。
- **群聊**：
  - 关闭实况且静态主图 ≤8MB 时走 `groupSendImage`，不依赖本机设备表；
  - 开启实况或静态主图 >8MB 需要文件推送时，若群名册成员不在本机设备表中，阻止发送并在错误里
    列出缺失成员（草稿保留），不再静默当作全部成功；
  - 推送邀请/离线排队/重启恢复/批次快照均携带 `groupId` 与 `quote`（`WsEvent::PushInvite` /
    `InviteBody` / `InboundInvite` / `PushJob` / `OutJob` / `OutBatch` / `BatchView`）；
    接收端 `noteInboundInvite` 写入 `ChatFileMsg.groupId`，Live 文件归入对应群聊天记录。老对端不带
    这两个字段时按空串/`None` 解析，行为与旧版相同（老对端仍不会把收到的群文件归群）；文件消息
    的 `quote` 写入 `chat.dat` 并在气泡上方显示，随推送邀请带给新对端。
- **预览通道**：输入区选图/粘贴/DOM 认领先 `live_probe` 四态探活（见 §10），Live 项预览直接走
  `live_still_data_url`（主图上限 32MB），不再用 12MB 整文件预览上限拒绝或读整份 Live 容器；静态
  图/未知图仍走 `read_image_data_url`。分段在内存与 DOM（`data-live-state`）都保留四态
  （`live`/`still`/`not_image`/`unknown`），输入文字/重建 DOM 不会把 unknown 洗成普通静态图。缩略图正常预览
  与加载占位叠加 LIVE 角标，失败回退文件行仍保留 LIVE 徽标。
- **缓存策略**：前端 `src/lib/images.ts` 不再按裸路径做长期缓存，只合并在途请求（完成后即丢弃
  结果）；长期缓存由 Rust `live.rs` 按 `path + mtime + size` 版本化负责（静态图每次现读）。
  `forgetImage(path)` 递增 generation 并摘掉在途表项：旧在途请求以可识别的
  `ImageRequestSupersededError`（`isImageRequestSuperseded`）收尾、不能回填；generation 只在有
  在途请求（含被作废尚未收尾的）时保留，最后一个在途请求结束时回收，表大小与并发在途数同阶，
  不随历史路径无限增长。只在文件真的被替换/清空会话记录时调用 `forgetImage`；关闭大图不再调用它
  （大图与缩略图共享同一趟在途请求），`ImagePreview` 遇到被作废的共享请求会重试一次，不进入永久
  失败态。
- **大图查看器**：播放层以 `<video>` 的 `play`/`pause` 事件与 `play()` Promise 驱动真实状态；无
  声音自动播放或自动播放被 WebView 拦截（`NotAllowedError`）时留在视频层提示用户点视频或底部
  「播放实况」，并保留「回到静态图」；视频解码/加载失败回退静态图并提示。操作栏允许换行并带
  ≤360px 紧凑边距以适配 320px 小窗/英文按钮；非中文界面不拼接 Rust 返回的中文详情。
- **重试**：批次快照与 `push_out.json` 保留与 `sourcePaths` 逐位对齐的 `sourceNames`，失败设备
  重试时原样复用（>8MB 静态提取临时图仍按原显示名送给对端）。
- **回归**：`scripts/test-live-send.mjs`（`npm test` 自动发现）覆盖 4MB/9MB 提取失败不发送原
  文件与草稿保留、成功分流、开关捕获、多张 Live 拆分、系统分享分流、群聊设备表检查与 groupId、
  纯 Live 回复引用、`forgetImage` 在途作废；Rust 单测覆盖推送邀请体新字段与 `push_out`/`chat.dat`
  落盘。

## 7. 2026-12-26 二次复核后端修复（P0-N01 / P1-01…）

> 本节只记录后端 Rust / Android Kotlin / 文档侧已落地项；前端对三态探测的消费、入口开关捕获、
> 草稿并发合并、单聊群文件过滤、重发策略等适配已在 §8 完成，契约如下。

- **P0-N01 `live_probe` 三态契约（Rust 已改，前端已在 §8 适配；三次复核扩展为四态，见 §9）**：命令名仍为 `live_probe`，入参
  `{ paths: string[] }`，返回与 `paths` 逐位对齐的数组；单项 JSON：
  - `{"state":"live","kind":"motionV1"|"motionV2"|"mpf"|"appendedMp4"}`
  - `{"state":"still"}`（完整 JPEG 到 EOI 且无追加字节；或结构完整的 PNG/GIF/WebP/静态 HEIC/AVIF）
  - `{"state":"unknown","reason":"not_found"|"not_file"|"too_large"|"read_failed"|"parse_failed"|"unsupported_format"|"invalid_jpeg"|"invalid_image"|"unconfirmed_trailer"}`
  命令整体 reject（IPC/任务启动失败）时前端同样按 `unknown` 处理；只有 `still` 可当普通静态图
  直接发送，只有 `live` 走 Live 分支。探测读取/解析失败不 panic，单文件失败收敛为 `unknown`。
- **P1-01 XMP 严格校验**：最终输出校验单根元素、实体合法（`&bogus;`/裸 `&` 失败）、所用命名空间
  前缀均有声明、无 DOCTYPE/非法注释/CDATA、嵌套深度受限；扫描阶段反转义错误不忽略，过滤阶段不
  写回未验证原始文本；验证失败转换回退原文件。测试覆盖双根、未声明前缀、非法/裸露实体。
- **P1-02 命名空间提升单次转义 + 多包幂等**：统一属性字节写出（单次转义）；额外包内容固定先于
  动态 Description 插入，多包输入连续转换两次整份输出字节一致；测试含特殊 URI 字符 `&` 与多包
  往返。
- **P1-03 严格 MP4**：常规 MP4 要求 `mvhd` + 视频轨（`hdlr=vide` + 非空 `stsd` + 样本表有样本）；
  分片 MP4 同样必须有视频轨与 `stsd`，且 `mvex`（`trex`）+ `moof/traf`（`tfhd` + 非空样本 `trun`）；
  音频分片/无轨分片/空样本表/缺 `stsd`/缺 `stbl` 严格拒绝，探测仍宽容。
- **P1-04 未知尾部与 `size=0`**：严格转换拒绝任何无显式长度的顶层盒（尤其末尾 `size=0 mdat`）与
  显式长度 `mdat` 后的未知尾部；探测模式保持宽容。
- **P1-05 MPF**：逐段记录校验结果，仅唯一且双项 JPEG+MP4 时确认；任一未确认 MPF、多段 MPF、多辅助
  项一律转换回退；严格视频偏移必须精确等于确认 MPF 指向；测试覆盖一合法一异常、多段、多辅助项、
  偏移不一致（Probe 可确认但 Strict 指向不同真视频）。
- **P1-06 扩展 XMP 静态提取**：不再把带关键词的扩展 XMP 块加入 `drop_ranges`；静态提取遇到扩展
  XMP 显式返回错误，不产出缺块文件；普通无扩展 XMP 图片照旧。
- **P1-13 发布状态**：见 §1「发布状态三态与失败回退」；Kotlin 错误码 `NOT_PUBLISHED` /
  `UNKNOWN_STATE`（`Invoke.reject(msg, code)` → Tauri `[CODE] - message`），Rust 只对
  `NOT_PUBLISHED` 重试原件一次；单测覆盖两种状态与错误解析。
- **P1-14 并发与内存**：转换与 Live 解析共用并发闸（移动 1 / 桌面 2）；自动转换源/输出上限
  64 MiB 并回退原文件；XMP 嵌套深度 ≤ 64、命名空间声明累计 256 条 / 64 KiB 预算（超限报错回退）；
  `NsScopes::resolve` 改为借用 URI 减少复制；单测覆盖超限回退与深度/命名空间预算超限。
- **P1-N01 文件邀请群归属校验**：接收端以本机群名册为可信来源校验「群存在、本机仍在群、发送方
  是当前成员」（`group::group_membership_ok` / `transfer::trusted_group_id`），不通过一律**降级为
  普通设备会话（清空 `groupId`）**；同步 WS 邀请、HTTP `/push/invite`、离线续传
  `resume_pending` 与发送端离线队列重投四处；单测覆盖非成员、已退群、群不存在、合法成员。
- **P1-N02 单聊清空隔离**：`chat::clear_peer` 只清 `group_id` 为空的一对一/群发文件记录，保留群
  文件记录；清群仍由 `clear_group_files` 按 `group_id` 精确摘除；反向测试补齐。前端单聊读取/摘要/
  搜索过滤与清空持久化已在 §8 适配。
- **P1-N04 引用预算**：文本/文件消息共用 `quote_bytes` 口径并计入文件消息预算；`clean_quote` 对
  引用 id 设 256 字节上限（超长坏引用整块丢弃）；测试覆盖文件引用参与 64 MiB 裁剪扣减与超长 id。
- **P2 已知残余**：`live.rs` data URL 缓存仍按 `path + mtime + size` 版本化，极端同路径/同大小/
  同 mtime 内容替换可能命中旧值（跨平台 `std` 无稳定 inode，暂不扩展，文档注明）。失败文件消息的
  历史 `sourcePaths` 若指向静态提取暂存图，未完成队列路径在启动清理时受保护；批次完成/失败/取消后
  引用移除，暂存目录按 7 天龄限回收，超过 7 天的历史失败批次「重试失败设备」可能找不到提取产物
  （按源缺失如实报错）。
- **验证记录**：`cargo check --tests`、相关单测（`live`、`live_convert`、`export`、`chat`、
  `transfer`、`group`、`server`，`--test-threads=1`）、Android `cargo check --target
  aarch64-linux-android --lib` 与 `gradlew.bat :app:compileUniversalDebugKotlin --offline`。

## 8. 2026-12-26 二次复核前端修复（P0-N01 / P1-N02 / P1-N03 / P2）

- **P0-N01 三态探测消费**（**历史记录，已被 §10/§11/§12 取代；现行契约以 §10 + §12 为准**）：
  二次复核时 `api.ts` 导出 `LiveSpanKind` / `LiveProbe`，`liveProbe(paths)` 返回与 paths 逐位
  对齐的三态数组；命令整体 reject、短数组、缺项或非法 `state`/`kind` 一律收敛为 `unknown`
  （不 reject）。**旧规则（已废弃）**：开关关闭时 `live` 先 `live_extract_static`、`unknown`
  直接禁止发送；`live_extract_static` 仅后端兼容保留、前端不再调用。**现行规则**（三次复核
  四态 + 原子准备 + 四次复核 `staticOnly`）：所有非目录文件都交给 `live_probe` 四态内容嗅探
  （不按扩展名筛"图片候选"；LocalSend 发送协议不探测/不带 live 标记，但输入区选图/粘贴/DOM
  认领为预览仍会做内容探测与静态主图预览，见 §10/§12）；开关关闭时 `live`/`still`/`unknown`
  一律经 `live_prepare_static` 原子锁定发送字节，`not_image` 走原路径普通文件且 `push_paths`
  必须带 `staticOnly=true`（仅整批都是该原路径且目标全为 OrbDrop；见 §12），`unknown` 拦截；
  输入区图片段/DOM 保留四态 `liveState`。文件选择、拖入会话、Android 系统分享/文件选择、
  手动重发与失败批次重试均走同一套规则。
- **P1-N02 单聊群文件隔离**：`directFiles` 统一排除 `groupId` 非空文件，单聊时间线、最近消息摘要、
  托盘摘要与全局/单会话搜索都不再出现群文件；清空单聊只移除 `groupId` 为空的单聊/群发文件记录，
  `groupId` 非空的群文件保留并回写 `chat_files_set`（与后端 `chat::clear_peer` 口径一致），清空群聊
  仍按 `groupId` 精确清理。
- **P1-N03 草稿并发合并与防重入**（三次复核改为提交分离模型，见 §10；四次复核补充活跃输入区按会话键版本消费外部恢复，见 §12）：`sendComposer` / `sendLocalSendComposer` 结束时不整份覆盖草稿，
  而是把失败的原分段合并回当前草稿、只移除已成功的原分段，发送期间新输入的文字/图片保留；引用
  只在整条发完且发送期间未被用户改过时清掉，期间更换/清空引用不被旧引用覆盖。store 以会话键持有
  发送锁，桌面与移动输入区均有发送中防重入（移动端补齐 `sending` 闸门）。
- **P2**：
  - 移动端手动重发把原 `item.quote` 带入 `push_paths` 与文件消息；桌面/移动重发统一按当前
    `liveSendOn` 策略（首次 await 前捕获）：开启保持 `live`，关闭时 Live 必须经
    `live_prepare_static` 准备静态图成功后发静态（失败拦截提示），`unknown` 与 `live`/`still`
    的准备失败均拦截（草稿/记录保留）；见 §10/§12。
  - `images.ts` generation 表随在途请求数回收；关闭大图不再 `forgetImage`，`ImagePreview` 对
    `ImageRequestSupersededError` 重试一次。
  - **已知限制**：跨设备文件/图片引用跳转仍按消息 id 定位，发送方文件气泡 id 为
    `file:<batchId>:<i>`、接收方为 `invite:<inviteId>`，两端 id 不同，引用某条文件/图片消息后
    点引用块在另一端无法跳到对应气泡（只显示引用快照）；本轮未改协议 id 约定，按限制记录。
- **回归**：`scripts/test-live-send.mjs` 新增探测 reject/短数组/缺项/非法 state、关闭实况且
  unknown 4MB/9MB 不发送且保草稿、混合选择、同批两张 Live 中途切换开关、Android 系统分享探测
  异常/短数组/开启实况 unknown、群文件隔离与清空单聊持久化、草稿并发合并/引用变更/快速双触发、
  移动端重发引用与 Live 策略等用例；`npm run check`、`node scripts/test-live-send.mjs`、
  `npm run check:i18n`、`npm run check:compat` 全部通过。

## 9. 2026-12-26 三次复核后端修复（P0-N01-A/B / P1-N01 / P1-03 / P1-N04 / P1-N05）

> 本节只记录后端 Rust / 文档侧已落地项；前端 TS/Svelte 侧已在 §10 按本节契约适配
> （本轮未改 `src/**` 与 `ExportFilePlugin.kt`）。

- **P0-N01-A `live_probe` 四态（内容嗅探，不依赖扩展名）**：命令名仍为 `live_probe`，入参
  `{ paths: string[] }`，返回与 `paths` 逐位对齐的数组；单项 JSON（camelCase）：
  - `{"state":"live","kind":"motionV1"|"motionV2"|"mpf"|"appendedMp4"}`
  - `{"state":"still"}`：完整解析的普通静态图片（JPEG 完整到 EOI 且无追加字节；或结构完整的
    PNG/GIF/WebP/静态 HEIC/AVIF/BMP/TIFF 容器）
  - `{"state":"not_image"}`：非空且内容没有图片魔数（PDF/ZIP/DOCX/文本/普通二进制等）；按普通
    文件直接发送，不阻断正常文档传输
  - `{"state":"unknown","reason":"<code>"}`：读取/解析失败或无法确认；`reason` ∈ `not_found` /
    `not_file` / `too_large` / `read_failed` / `parse_failed` / `empty`（0 字节文件）/
    `invalid_jpeg` / `invalid_image` / `unconfirmed_trailer`
  - 判定只看实际内容，不看文件名扩展名：`.jfif`/无扩展名真实 JPEG、JPEG MIME 但无扩展名的
    Live 都能识别；内容明显不是图片的文档即使叫 `.jpg` 也归 `not_image`。损坏/截断/超限/带
    无法识别尾部的图片候选仍为 `unknown`；读不到/非文件/目录仍为 `unknown`。
  - 前端（§10）：把所有非目录文件交给 `live_probe`；`not_image` 直接按普通文件发送，不再依赖
    图片扩展名筛选。
- **P0-N01-B 原子静态发送命令 `live_prepare_static`**：入参 `{ path: string }`；返回 JSON
  `{ "path": "<独立暂存文件绝对路径>", "size": <字节数>, "sourceLive": true|false }`。
  - 后端一次读取并解析源文件（独立于草稿缓存/扩展名），把将要发送的字节锁定到新暂存文件：
    - 判定 Live → 按与 `live_extract_static` 相同的严格静态提取规则生成静态主图（保留原
      EXIF/像素、去掉追加视频与动态数据；扩展 XMP 等无法安全处理 → Err），
      `sourceLive: true`；
    - 判定 still → 把本次读到的同一份字节原样写入独立暂存文件（不转码），`sourceLive: false`；
    - `unknown` / `not_image` / 读取失败 / 写盘失败 → Promise reject（中文可读错误）；**绝不返回
      原路径或未经确认的字节**。
  - 源文件大小上限 64 MiB（`live::MAX_PREPARE_STATIC_BYTES`）；读/解析/写盘在 `spawn_blocking`
    + 既有解析并发闸内执行。
  - 暂存目录与 `live_extract_static`/粘贴图共用 `paste::paste_dir()`（`%TEMP%\orbdrop-paste` 或
    测量模式隔离目录），文件名 `图片-<时间戳>.<ext>`；**无需**新增 `name` 入参：前端继续把原
    显示名交给 `push_paths(..., names)` / `chat_send_image(name)` / `group_send_image(name)`。
  - 生命周期：与既有暂存图同一套回收规则（启动时按 7 天龄限清理）；离线队列未完成时路径经
    `push_out.referenced_paths()` 引用保护不删，队列完成/取消后引用消失，下次启动按龄回收；
    不是发送后立即删除。
  - `live_extract_static` 保持原契约（严格提取，失败 Err，不含扩展 XMP 回退）。
  - 前端（§10）：关闭「发送实况照片」发送图片候选时改调 `live_prepare_static(path)`，用返回
    的 `path` 走后续图片/文件发送并保留原显示名；`unknown`/`not_image`/reject 按失败保留草稿。
- **P1-N01 未配对 HTTP 群归属降级与群引用清除**：
  - 只有身份已确认来源（WS 会话身份 / 已验证配对 token）且本机群名册校验通过（群存在、本机仍
    在群、对方是当前成员）才保留 `group_id` 与引用 `quote`。
  - 未配对 HTTP `/push/invite`：即使请求体 `sender.id` 在本机名册里，也清空 `group_id`（降级
    为普通设备会话）并清空群引用 `quote`，仍按普通文件邀请流程收下。
  - 已配对 + token 的成员保留 `group_id` 与 `quote`；已配对非成员 / 群不存在 / 本机已退群清空
    两者；未配对直连（`group_id` 为空）的合法 1:1 文件引用保留。
  - 发送端**每次**把邀请序列化/发送前（首次在线 WS/HTTP 投递、离线队列重投、重启恢复后重投）
    都按当前实际身份确认状态 `state.is_paired(peer)` 与群名册重新清洗群上下文
    （`spawn_invite_delivery` → `sanitize_outbound_invite`，WS 事件与 HTTP `/push/invite` 请求体
    共用同一份序列化结构，复用 `transfer::trusted_group_scope`）：未配对目标即使仍在群名册也
    清空 `group_id` 与群引用，已配对成员保留，成员失效/本机已退群/群不存在清空。接收端
    `resume_pending` 同样按 `state.is_paired(sender)` 清洗；发送端不再写死
    `identity_confirmed = true`。
- **P1-03 分片 MP4 样本与视频轨关联**：严格校验解析 `trak/tkhd.track_ID`（必须非零且唯一）、
  `mvex/trex.track_ID`、`moof/traf/tfhd.track_ID` 与 `trun` 样本数；每个 `traf` 的 `track_ID`
  必须能关联到 `moov` 轨与 `trex`，且至少一个 `sample_count > 0` 的 `traf` 属于
  `trak/mdia/hdlr=vide` 的视频轨。音频/视频混合容器但分片只有音频样本、视频 traf 样本数为 0、
  `track_ID` 为 0/未知、`trex` 缺失或不匹配、`moof` 无 `mvex`、缺 `tkhd` 等一律严格拒绝并回退
  原文件；探测模式保持宽容。
- **P1-N04 `chat_files_set` 落盘引用清洗**：`ChatStore::set_files` 在落盘前对每条
  `ChatFileMsg.quote` 执行与协议入口相同的 `clean_quote`（超长引用 id 整块丢弃、正文/名字按
  上限截断、字段去空白）；容量预算按清洗后的引用计算，重载后保持一致。
- **P1-N05 扩展 XMP Live 预览与原图发送**：
  - `live_still_data_url` 对扩展 XMP 的 Live 回退为**只读**的 SOI..EOI 主图 JPEG 字节
    （不改写/不拆分扩展 XMP，不产出缺块文件），可正常返回 `data:image/jpeg;base64,...` 用于
    本地预览；`live_video_data_url` 仍可取追加 MP4。
  - `live_extract_static` / `live_prepare_static` 对扩展 XMP Live 仍严格 reject。
  - 前端（§10）：输入区在开启实况时允许直接插入并发送 Live 原文件（预览走
    `live_still_data_url`）；查看器静态图失败时若已知 Live 仍保留播放按钮（播放走
    `live_video_data_url`）。
- **验证记录**：见交付报告（`cargo check --tests`、`--test-threads=1` 的 `live`/`live_convert`/
  `export`/`chat`/`transfer`/`group`/`server` 等单测、Android target check 若环境可用）。

## 10. 2026-12-26 三次复核前端适配（P0-N01-A/B / P1-N03-A/B / P1-N05）

- **四态探测（P0-N01-A）**：`api.ts` 导出四态 `LiveProbe` / `LiveProbeState`
  （`live` / `still` / `not_image` / `unknown`），`liveProbe` 对命令 reject、短数组、缺项、
  非法 `state` / `kind` 仍收敛为 `unknown`，`not_image` 原样保留。所有发送入口不再按扩展名
  筛探测候选：桌面/移动输入区、粘贴/选图/DOM 认领、桌面 `＋` 文件选择与拖入会话、Android
  文件选择/系统分享、手动重发、失败批次重试都把每个**非目录文件**交给 `live_probe`。
  **LocalSend 限定**：目标为 LocalSend 时发送协议不探测、不携带 live 标记（`push_paths`/
  图片分流保持原逻辑且不传 `staticOnly`）；但输入区选图/粘贴/DOM 认领为了生成预览仍会调用
  `live_probe` 并按内容走静态主图预览通道（探测只服务草稿展示，不改变 LocalSend 发送协议）。
  开关开启：`live` 原文件走 `push_paths(live=true)`；`still` / `unknown` 走普通图片或文件逻辑
  （`live=false`），`not_image` 即使名字像图片也按普通文件发送。各入口都在首次 `await` 前
  捕获开关状态。
- **原子静态准备（P0-N01-B）**：`api.ts` 新增 `livePrepareStatic(path)`（`{ path, size, sourceLive }`），
  `liveSend.ts` 提供统一 `probePaths` / `prepareLiveStaticOrThrow` / `planSendFile` /
  `resolveStaticForSend`。开关关闭时，文件入口中 `live` / `still` / `unknown` 全部调用
  `live_prepare_static`，`not_image` 走原路径普通文件（四次复核起原路径推送必须由调用方按 §12
  传 `push_paths(staticOnly=true)`）；输入区图片段不信任草稿缓存的 `liveState`
  （即使缓存为 `still` 也重新 prepare），`live` 原文件不再被直接发送。`prepare` reject、空路径、
  非正大小或回传原路径一律拦截：不调用 `chat_send_image` / `group_send_image` / `push_paths`，
  保留草稿/记录并提示（中文界面带后端原因，文案明确「无法安全转为静态图」；非中文只显示
  通用翻译）。成功后按返回的 `path` / `size` 与原始显示名发送：≤8MB 且显示名受后端图片消息
  名单支持时走图片消息，其余走文件推送并保留原名与引用；`sourceLive` 只用于批次拆分/提示，
  不绕过 prepare。前端已移除 `live_extract_static` 调用（后端命令保留兼容）。
- **草稿提交分离（P1-N03-A）**：`sendComposer` / `sendLocalSendComposer` 获取发送锁后、首次
  `await` 前就把本次提交的分段与引用从草稿移出（提交进入 pending）；发送期间用户输入的是
  全新草稿。完成时只把**失败项**以独立分段并回当前草稿（放在期间新输入之前），成功项不触碰
  新草稿/新输入，不按文本内容或图片路径去重（删除后重输同内容、重选同路径图片都不会被误删）；
  引用提交时移出，成功丢弃，失败时当前已有新引用则不覆盖、没有则恢复原引用。桌面
  `ConvoPanel` 与移动 `ChatScreen` 在提交后立即重画输入区清空已提交内容，发送期间输入照常
  写入新草稿。
- **会话切换防护（P1-N03-B）**：桌面与移动输入区维护输入区代际（`composerEpoch`），会话
  切换 / 浮层重开 / 输入框更换时递增；发送完成重画、失败恢复与异步 `syncDraft` 前都用
  `composerTargetAlive` 校验当前会话键、输入元素与代际一致。**四次复核发现的反例已在 §12
  修复**（异步准备与 DOM 写入分离、认领闸门按目标隔离、草稿外部版本通知与 IME 延迟合入）；
  现行保证范围与测试覆盖见 §12.2，不夸大为对所有异步路径的泛化隔离。
- **扩展 XMP Live（P1-N05）**：输入区对探测为 `live` 的扩展 XMP 文件直接走
  `live_still_data_url` 预览并保留原路径，开启实况时可直接插入草稿并发送原文件（不调用严格
  静态提取）；关闭实况时 `live_prepare_static` 对该类文件 reject（原因含扩展 XMP），前端拦截、
  保留草稿且不调用任何发送接口。大图查看器对 `live` 项不再因静态预览失败隐藏「播放实况」，
  仍可经 `live_video_data_url` 尝试播放；非 Live 项不显示播放入口。
- **回归覆盖**：`scripts/test-live-send.mjs` 更新既有 mock 为 `live_prepare_static` 并新增覆盖
  四态归一（含 `not_image`）、关闭实况下 `.jfif` / 无扩展名 / 仅 MIME image Live 经 prepare 且
  只发暂存路径、`.jfif` unknown 拦截、PDF/DOCX `not_image` 正常发送、开启实况 `not_image`
  按文件发送、草稿缓存 `still` 实际源变 Live 仍经 prepare、prepare reject 零发送与草稿保留、
  重试/重发同规则、草稿提交分离（文本/同路径图片/引用）、会话切换 A/B 草稿隔离与代际守卫、
  扩展 XMP Live 预览/插入/开启发送/关闭拦截与查看器播放入口；`npm run check`、
  `node scripts/test-live-send.mjs`、`npm run check:i18n`、`npm run check:compat` 全通过。
  （注：§8 中二次复核的旧探测口径与 `live_extract_static` 规则已被 §10/§12 取代；现行行为
  以 §10 + §12 为准。）

## 11. 2026-12-26 四次复核后端修复（P0-NEW-01 / P0-N01-B / P1-NEW-01/03/04/05 / P1-N01）

> 本节只记录后端 Rust / 文档侧已落地项（本轮未改 `src/**` 与 `ExportFilePlugin.kt`）。
> 前端对应适配（`staticOnly` 调用规则、跨会话异步 DOM 隔离、IME 草稿合入、Live 气泡/查看器
> 入口）已在 §12 完成。

### 11.1 契约变化（精确 JSON）

- `live_probe`：命令名、入参 `{ paths: string[] }`、四态返回 JSON 不变
  （`{"state":"live","kind":...}` / `{"state":"still"}` / `{"state":"not_image"}` /
  `{"state":"unknown","reason":"<code>"}`）。变化只在内部：先读有限文件头，明确非图片直接
  `not_image`（不读完整、不受 256 MiB 上限、不占解析并发闸）；图片候选/`ODB1` 封装才在解析
  闸内按上限读完整。
- `live_prepare_static`：入参 `{ path: string }`、返回
  `{ "path": string, "size": number, "sourceLive": boolean }` 不变；新增对源路径的发送源限制
  （链接/系统保留名/镜像目录/自家数据目录拒绝），动态 HEIC/AVIF（不可证明静态）按 `unknown`
  reject。
- `push_paths` 命令（Tauri invoke）：新增可选参数 **`staticOnly?: boolean`**（Rust 参数
  `static_only: Option<bool>`，缺省/`null` = false；Tauri 缺省键按 `None` 处理，旧前端不传仍
  兼容）。前端 JSON：
  ```json
  {
    "paths": ["..."], "peerIds": ["..."], "names": null, "at": null,
    "live": false, "staticOnly": true, "groupId": null, "quote": null
  }
  ```
  Rust 侧 `transfer::push_paths(state, paths, peer_ids, names, at, live, static_only)`、
  `push_paths_ext(..., live, static_only, group_id, quote)`；`chat`/`group`/`server`/测试调用
  点已同步。`upload_to_share` / `upload_to_share_from_mirror` 固定 `static_only=false`。

### 11.2 修复项

- **P0-NEW-01 HEIC/AVIF 动态容器误判静态**：`live.rs::complete_iso_still_image` 改为保守顶层
  白名单——只允许首位 `ftyp`（恰好一个，序列/多帧品牌 `avis`/`msf1`/`hevc`/`hevx`（major 或
  compatible）及非静态 major 品牌均拒绝）、恰好一个 `meta`、恰好一个非空 `mdat`、以及无媒体
  语义的 `free`/`skip`；出现 `mpvd`、`moov`、`moof`、`mfra`、`uuid`、多个 `meta`/`mdat`、任何
  未列入白名单的顶层盒或无法闭合的结构一律返回 `unknown`（`invalid_image`）。正常静态
  HEIC/AVIF（典型 `ftyp+meta+mdat`，可含 `free`/`skip`）仍判 `still`；动态容器在
  `live_prepare_static` 被拒绝，开启实况的原文件路径不受影响。五次复核补齐扩展长度 `ftyp`
  与序列品牌，见 §13 P0-NEW-01。
- **P0-N01-B `static_only` 静态独占发送**：
  - 构建清单后、建任务/发邀请前：`validate_static_only_sources` 对每个清单源文件只读文件头；
    必须明确 `not_image`（非空且无图片魔数、非 `ODB1` 图片封装），否则整批 `Err` 且不建批。
  - 标志持久化：`PushJob.static_only`、`OutJob.staticOnly`（`#[serde(default)]`，老文件按
    false 读），`out_job_of` / `restore_outbound` 原样带过；离线队列重投前
    `validate_queued_job` 重新按内容校验（替换成 JPEG 候选/空文件→取消批次、不发送）。
  - 实际打开读取前再次校验：分帧流 `stream_send::serve` 与老端点 `/push/download` 在已打开的
    同一个文件句柄上读有限文件头，`static_only` 且内容变成图片候选/无法确认时只回 `ERR` /
    `409 CONFLICT`，不输出任何字节块；`DownloadTarget::Found.static_only` 随任务传递。
  - 关闭实况且走原路径的普通文件（`not_image`）由前端传 `staticOnly=true`；经
    `live_prepare_static` 产出的暂存静态图 / 开启实况 / LocalSend / 普通图片消息不传或 false。
- **P1-NEW-01 有界文件头嗅探**：`live::PROBE_HEADER_BYTES = 16 KiB`；
  `sniff_header_path`/`classify_header` 先读前缀：明确非图片（ZIP/APK/PDF/MP4/文本/二进制等）
  直接 `not_image`（只 stat + 读前缀，不受 256 MiB 上限）；图片魔数候选（JPEG/PNG/GIF/WebP/
  HEIC/AVIF/BMP/TIFF）与 `ODB1` 封装沿用 `probe_candidate_path_with_limit` 按上限读完整并解析
  三态；超限仍 `unknown("too_large")`；空文件/读不到/目录/读失败保持 `unknown` 语义。
  `live_probe` 命令对非图片不再进入 `run_parse` 并发闸，仅候选走解析许可。
- **P1-N01 发送端群上下文清洗**：`transfer::spawn_invite_delivery` 在 WS/HTTP 分派前调用
  `sanitize_outbound_invite`，按当前 `state.is_paired(peer_id)` 复用
  `trusted_group_scope` 清洗 `PushInvite.group_id` 与 `quote`；首次投递、离线队列重投、
  重启恢复后重投与失败重试全部经过该出口。未配对但仍在群名册的目标清空两者（出站 JSON 省略
  `group_id`/`quote`）；已配对成员保留；成员失效/群不存在清空。`flush_peer_queued_once`
  不再写死 `true`。接收端 `routes_push`/`ws/session`/`resume_pending` 原有校验保持。
- **P1-NEW-03 静态暂存源路径限制**：抽取
  `transfer::check_send_source_meta_with`（manifest 与静态暂存共用）：
  `live_prepare_static`（`prepare_static_path`）与 `live_extract_static`（`extract_static_path`）
  在读取/生成副本前执行 `check_send_source_path`，拒绝符号链接/junction、系统保留名、镜像目录、
  OrbDrop 数据目录（含子树）与非普通文件；正常用户文件路径通过。五次复核改为解析实际规范路径
  并按该路径打开源文件（覆盖父目录链接/junction/路径别名），见 §13 P1-NEW-03。
- **P1-NEW-04 历史文件消息引用的暂存路径保护**：`ChatStore::referenced_paths` 收集所有已持久化
  `ChatFileMsg.path`；启动清理 `paste::sweep_protecting` 的保护集合 = 未完成队列
  `push_out.referenced_paths()` ∪ 聊天文件消息引用。仅回收无队列/无消息引用且超过 7 天的暂存
  文件；被历史气泡引用的暂存副本不再被 7 天清理删除（重发仍由前端按当前开关重新准备）。五次
  复核先按词法前缀筛选可能位于 `paste_dir()` 下的候选路径，再只对候选做规范化比较，避免为
  无关历史路径（离线网络盘/不可用磁盘等）阻塞启动，见 §13 P1-NEW-11。
- **P1-NEW-05 严格 MP4 预算与线性轨道关联**：`MoovCheck` 的 `track_ids`/`video_track_ids`/
  `trex_track_ids` 改为 `HashSet<u32>`（O(1) 关联）；严格模式预算：
  `trak ≤ 128`、`trex ≤ 128`（按整个 `moov` 累计，多个 `mvex` 不重置额度，超限提前终止）、每个
  `moof` 的 `traf ≤ 256`、全文件 `traf ≤ 65536`、每 `traf` `trun ≤ 64` 且样本总数
  `≤ 4,000,000`、单 `trun` 样本数 `≤ 1,000,000`；超限严格解析直接拒绝/回退原文件（探测保持
  宽容），避免占用解析并发闸过久；正常文件与既有严格校验用例不回归。五次复核补齐多 `mvex`
  累计预算，见 §13 P1-NEW-05。

### 11.3 验证记录（本轮实跑）

- `cargo check --tests`：通过。
- 相关单测（`--test-threads=1`）：`live`（32 通过）、`live_convert`（27 通过）、`export`
  （24 通过）、`chat`（48 通过，含匹配到的 `server::routes_chat`）、`transfer`（91 通过）、
  `group`（66 通过）、`server`（112 通过）、`paste`（12 通过），以及 `live_prepare_static` /
  `live_static_result` 用例（各 1 通过）全部通过。
- `cargo check --target aarch64-linux-android --lib`：通过（NDK 29 clang 工具链环境）。

## 12. 2026-12-26 四次复核前端适配（P0-N01-B / P1-N03-B / P1-NEW-02 / P1-N05）

> 对应 §11 的后端契约。改动范围：`src/lib/api.ts`、`src/lib/liveSend.ts`、`src/lib/composer.ts`、
> `src/lib/stores/chat.svelte.ts`、`src/App.svelte`、`src/lib/components/ConvoPanel.svelte`、
> `src/mobile/store.svelte.ts`、`src/mobile/ChatScreen.svelte`；未改 Rust 与
> `ExportFilePlugin.kt`。

### 12.1 `staticOnly` 调用规则（P0-N01-B）

- `api.ts::pushPaths(paths, peerIds, at?, names?, live?, groupId?, quote?, staticOnly?)` 支持可选
  第 8 参 `staticOnly`，invoke 固定发送 JSON 字段 `staticOnly: true|false`（缺省 false）。
- `liveSend.ts::LiveSendPlan` 的 `original` 分支新增 `staticOnly`：`planSendFile` / `resolveStaticForSend`
  在**关闭实况且探测为 `not_image` 的原路径**返回 `staticOnly: true`；开启实况、`prepared`
  （`live_prepare_static` 产出的暂存静态图）、`blocked` 与目录均为 false/不适用。
- 所有文件推送入口按同一规则传参：桌面 `sendPickedItems`（`＋` 文件选择 / 拖入会话）、
  `retryFailedBatch`（失败设备重试）、`ctxChatResend`（手动重发）、移动 `sendFilesToConvo`
  （文件选择/群文件/重发共用）与 `sendSharedToDevice`（Android 系统分享）；输入区图片段
  （`sendComposer`）关闭实况一律经 `live_prepare_static` 发暂存路径，不传 `staticOnly=true`。
- **批次聚合**：凡关闭实况的 `not_image` 原路径先单独收集成批并传 `staticOnly=true`；混有暂存
  静态图片、Live、目录或其它普通文件的批次分流到普通批（`staticOnly=false`）。
  `allowStaticOnlyBatch(allOrbTargets, entries)` 仍要求整批都是 `staticOnly` 原路径且目标全为
  OrbDrop；四次复核时混入 LocalSend 会因 `allOrbTargets=false` 保守降级，六次复核已改为在
  调用前**按目标协议拆批**（见 §14.1）：OrbDrop 批只含 OrbDrop 目标并保留保护，LocalSend
  独立走原路径推送、不探测/不静态化、不带 `staticOnly/live` 标记，不再让 LocalSend 影响
  OrbDrop 的 `staticOnly=true`。群聊文件推送沿用 `groupId`，同样适用该规则。
- **后端拒绝（源内容变化/不再 `not_image`）**：调用方只提示后端原话或记入失败计数，不回退普通
  发送；输入区发送失败由 `finishComposerDraft` 保留失败分段草稿，系统分享/重发不记成功消息，
  批次重试失败保留卡片。
- 回归：`scripts/test-live-send.mjs` 的 mock `push_paths` 记录并断言 `staticOnly`，覆盖
  `planSendFile` / `allowStaticOnlyBatch`、系统分享关闭/开启实况 PDF/DOCX、暂存静态图、
  `not_image` 与暂存图混批分流、LocalSend 不探测且 false、重发/文件选择/群文件同规则、
  `push_paths` reject 失败计数与草稿保留。

### 12.2 跨会话异步 DOM 隔离与草稿恢复（P1-N03-B①/②、P1-NEW-02）

- **异步准备与 DOM 写入分离（P1-N03-B①）**：`insertImages` / `insertImagePicks` 先在异步阶段
  完成落盘、探测、预览全部准备，再在最后一次 `ComposerInsertOptions.alive()` 校验通过后**同步**
  执行 `beforeInsert`（恢复光标）与 `insertChip`；期间会话键/输入元素/代际失效则丢弃准备结果、
  回收已创建的 `blob:` URL，返回 false 且不修改任何输入框。`adoptDomImages` 增加 `alive` 守卫，
  在每次 `replaceWith`/`remove` 前校验，失效时停止并回收未认领的 `blob:` 预览。桌面
  `ConvoPanel` 的选图/粘贴/DOM 认领与移动 `ChatScreen` 的 `pendingImages`/粘贴/认领均传入
  `composerTargetAlive` 守卫；选图的光标恢复移入 `beforeInsert`，不再在探测前提前写 DOM。
- **认领闸门按目标隔离（P1-NEW-02）**：`createAdoptionGate()` 按「会话键 + 输入元素 + 代际」
  记录认领状态，取代组件级共享布尔 `adopting`。A 会话认领中切到 B 后，B 的 `onInput` 不会被
  A 的状态吞掉，B 正常认领并同步 B 草稿；A 认领结束只清理自己的目标项，代际/目标失效时不碰
  B 的 DOM/草稿。同一输入区在认领期间到达的后续 `input` 用闸门 pending 标记并触发循环重扫
  未认领 DOM 图片（六次复核补齐，见 §14.3）。
- **草稿外部变更版本与失败恢复（P1-N03-B②）**：`chat.svelte.ts` 按会话键维护
  `draftVersionOf(key)` 与 `draftRestoreOf(key)`（最近一次失败恢复的前缀）；只有发送失败并回
  旧分段等外部写入递增版本并记录前缀，输入区自己的 `setDraftSegs` 不递增。桌面/移动输入区用
  `$effect` 监听当前会话版本（仅 `draftSeenKey === key` 且版本变化时触发，常规输入不重画、不丢
  光标），把 store 最新草稿（旧失败分段在前 + 期间新输入在后）合入 DOM；旧发送失败回调保留
  `composerTargetAlive` 守卫并复用同一合入路径，切换会话后由会话切换重画加载原会话最新草稿。
- **IME 组合保护**：组合期间（`composing` 或 `composerIsComposing(el)`）外部版本不重画 DOM，
  只挂起恢复前缀并通过 `paintWhenNotComposing` 延迟；组合期间 `syncDraft` 用
  `mergeRestoredDraft(prefix, DOM)` 把前缀拼在 DOM 前写回 store，组合结束后的延迟回调再把
  store 最新草稿整体画回 DOM（再次校验会话键/元素/代际），组合提交文本与旧失败分段都不丢；
  多次失败时前缀按新失败在前累加。六次复核补充：组合上下文按「会话键 + 输入元素 + 代际」
  绑定，切会话后旧组合上下文失效，旧尾部 `compositionend/input` 不再写入新会话（见 §14.2）。
- **保证范围**：覆盖桌面 `ConvoPanel` / 移动 `ChatScreen` 输入区的选图、粘贴、DOM 认领、发送
  失败恢复与移动 `pendingImages` 草稿插入；不声称对会话外其它异步路径做泛化 DOM 隔离。
- 回归：`scripts/test-live-send.mjs` 覆盖 `createAdoptionGate` 跨目标隔离与清理、`insertImagePicks`/
  `insertImages`/`adoptDomImages` 在 `live_probe` 挂起期间目标失效的放弃与 blob URL 回收、
  A→B→A 发送失败后 `draftVersionOf`/`draftRestoreOf` 前缀与 old+new+`+` 顺序、IME 组合期间外部
  返回的旧+组合文本合并、`setDraftSegs` 不递增版本。

### 12.3 Live 文件气泡与查看器入口（P1-N05）

- `composer.ts::isImageFileMsg(item)` 统一判据：`item.kind === 'file' && !item.isDir &&
  (item.live === true || isImageName(item.name))`。桌面 `ConvoPanel`、移动 `ChatScreen` 的
  `isImageMsg` 改用它；`chat.svelte.ts::quoteImagePath`、桌面/移动消息菜单的图片路径判断也统一
  走该判据，`.jfif`/无扩展名但 `live === true` 的已确认 Live 文件进入图片气泡、引用缩略图与
  查看器入口。
- 静态缩略图加载失败时 `ImagePreview` 直接渲染调用方提供的 fallback（没有拦截点击的包装层）；
  桌面/移动气泡的 Live fallback 按钮改为进入应用内 `ImageViewer`（非 Live 普通文件仍保持系统
  程序打开/普通 fallback）。查看器继续对 `live` 项显示「播放实况」按钮，可经
  `live_video_data_url` 尝试播放追加 MP4。
- 回归：`scripts/test-live-send.mjs` 覆盖 `isImageFileMsg`（`.jfif`/无扩展名 live、非 live 普通
  文件、目录、文本消息）、引用 `live-quote.jfif` 的 `quoteImagePath`/`quoteImageLive`、
  `ImagePreview` Live 项 SSR 渲染可点击入口与 LIVE 标记（非 Live 无 LIVE）、`ImageViewer` Live
  项保留「播放实况」。

### 12.4 验证记录

- `npm run check`：通过（svelte-check）。
- `node scripts/test-live-send.mjs`：通过（新增/更新用例见上）。
- `npm run check:i18n`：通过（未新增中文文案键，复用已有「看大图：{label}」等译文）。
- `npm run check:compat`：通过。
- Rust 未改，未运行 cargo。

## 13. 2026-12-26 五次复核后端修复（P0-NEW-01 / P1-NEW-03 / P1-NEW-05 / P1-NEW-11 / P1-NEW-10）

> 本节只记录后端 Rust / 文档侧已落地项（本轮未改 `src/**` 与 `ExportFilePlugin.kt`）。

- **P0-NEW-01 HEIF/AVIF 扩展长度头与序列品牌**：
  - 文件头嗅探与完整解析共用同一套 ISO `ftyp` 头规则：支持 `size32 == 1` 的 16 字节扩展长度头
    （与 `mp4_box_header`/`mp4_len` 一致），major/compatible brands 从实际 header 之后读取；
    `is_heif_ftyp` 不再假设 8 字节头，`still_image_ext` 也按解析出的真实品牌判定 `avif`/`heic`。
  - 凡带 HEIF/AVIF 品牌（`heic`/`heix`/`hevc`/`hevx`/`mif1`/`msf1`/`avif`/`avis`，major 或
    compatible）进入图片候选；`size32 == 0`、扩展头截断/声明长度不足/越出已读前缀/品牌列表
    结构异常等边界无法确定的可疑 `ftyp` 同样进入图片候选，绝不判 `not_image` 后原样发送。
    明确为 `isom`/`mp42` 等非 HEIF 品牌且完整可判的 `ftyp`（普通 MP4）仍为 `not_image`。
  - 静态白名单仅放行 major 为 `heic`/`heix`/`mif1`/`avif` 且 major 与 compatible 均不含序列/
    多帧品牌（`avis`/`msf1`/`hevc`/`hevx`）的容器；顶层盒子白名单与扩展头规则不变。扩展长度
    `ftyp` 的静态 HEIC/AVIF（含 `free`/`skip`）判 `still` 且 `live_prepare_static` 可原样拷贝；
    扩展或普通头 `ftyp+meta+mdat+mpvd`、额外 `moov`/多 `mdat`、序列品牌等一律 `unknown`
    （`invalid_image`），`live_prepare_static` 拒绝。
- **P1-NEW-03 静态源实际路径校验**：
  - `transfer::check_send_source_meta_with` 与静态暂存共用的 `check_send_source_path`
    （`live_prepare_static` / `live_extract_static`）新增实际路径归属校验：在词法路径限制之外
    `canonicalize` 源文件（覆盖父目录符号链接/junction/路径别名），按真实落点复检镜像目录、
    OrbDrop 数据目录（含子树，原件与规范化根都比对）与系统保留名；无法规范化/归属有歧义时
    保守拒绝。Windows 的 `\\?\`/`\\?\UNC\` 扩展前缀在路径包含比较与 `same_path` 中折叠后比较。
  - `check_send_source_path` 返回规范化真实路径，`live_extract_static` 与 `live_prepare_static`
    直接打开该规范路径读取源字节（一次打开句柄取元数据与内容），避免「校验一条路径、打开
    另一条路径」错位；普通目录的父链接（实际落点不在受限目录）仍可通过。
- **P1-NEW-05 `trex` 累计预算**：`check_moov` 把 `trex` 计数提升到整个 `moov` 累计（多个 `mvex`
  共享 `MAX_MP4_TREX_ENTRIES = 128` 额度，track_ID 仍须跨 `mvex` 不重复且可关联到 `trak`）；
  新增可提前终止的 `visit_moov_children`，超限立即停止扫描并严格拒绝/回退原文件（探测保持
  宽容）。单 `mvex` 正常分片文件与既有重复 ID/预算测试保持通过。
- **P1-NEW-11 启动清理候选筛选**：`paste::sweep_dir_protecting` 先通过纯词法的
  `protected_candidates` 只保留可能位于 `paste_dir()` 下的引用路径（同时识别原始目录与
  `canonicalize` 后的目录形式、Windows 大小写与扩展前缀），仅对这些有限候选做规范化比较；
  历史文件消息里无关的网络盘/不可用磁盘/其它目录路径不再触发 `canonicalize`，启动清理不会
  卡在无关路径上。被历史文件消息引用的过期暂存文件继续受保护，未引用过期文件按 7 天龄限回收。
- **P1-NEW-10 已知残余并发风险（记录为限制，不做全量快照复制）**：
  - `staticOnly` 只覆盖关闭实况发送且内容探测为 `not_image` 的**普通文件原路径**（前端把
    OrbDrop 与 LocalSend 按目标协议拆批，仅 OrbDrop 原路径批传 `staticOnly=true`）；
    校验在已打开的同一个文件句柄上先读有限文件头，能挡住清单建好后的路径替换/内容变成
    图片候选（六次复核前端拆批见 §14.1）。
  - 同一已打开文件在头部复核通过后仍可能被**原地修改**（非路径替换）。旧 HTTP `/push/download`
    端点与分块流端点按打开时大小/mtime 元数据流式读取，不做全量复制快照；并发原地修改是否被
    发现取决于端点/对端校验，不承诺强一致。大文件不因本项引入全量快照复制。
  - 关闭实况的**图片静态发送**通过 `live_prepare_static` 一次读取并写入独立暂存副本，发送的是
    暂存文件，不受源文件后续修改影响；开启实况时发送原文件路径，不在静态快照保护内。
- **验证记录（本轮实跑）**：`cargo check --tests` 通过；`--test-threads=1` 单测 `live`（84）、
  `live_convert`（27）、`export`（25）、`chat`（63）、`transfer`（91）、`group`（78）、
  `server`（112）、`paste`（13）全部通过；`cargo check --target aarch64-linux-android --lib`
  通过（NDK 29 clang 工具链环境）。

## 14. 2026-12-26 六次复核前端修复（P0-N01-B 遗留 / P1-NEW-06/07/08/09）

> 本轮只改 TS/Svelte、回归脚本与文档；未改 Rust、`ExportFilePlugin.kt` 的保存转换 /
> `DATE_TAKEN` 逻辑，也未提交（保持未暂存）。新增/修改：`src/lib/liveSend.ts`（注释口径）、
> `src/lib/fileSend.ts`、`src/lib/batchRetry.ts`、`src/lib/composer.ts`、
> `src/lib/composerDraft.ts`、`src/App.svelte`、`src/lib/components/ConvoPanel.svelte`、
> `src/mobile/store.svelte.ts`、`src/mobile/ChatScreen.svelte`、`scripts/test-live-send.mjs`。

### 14.1 混合协议目标按协议拆批（P0-N01-B 遗留）

- `src/lib/fileSend.ts` 新增 `splitTargetIds` / `sendItemsByProtocol` / `resendFileByProtocol`：
  桌面选文件、拖入会话、手动重发共用；移动 `sendFilesToConvo` 做同一套目标拆分（文件选择、
  群发、重发共用）；`src/lib/batchRetry.ts` 的失败设备重试也按目标协议与路径子批分组。
- **OrbDrop 目标**只收到 OrbDrop id：关闭实况的 `not_image` 原路径单独成批并传
  `staticOnly=true`；暂存静态图/普通文件批 `staticOnly=false`；开启实况的 Live 原文件
  `live=true`；原路径批不再因同一请求里存在 LocalSend 目标而降级为 `staticOnly=false`。
- **LocalSend 目标**保持现有 LocalSend 协议路径（后端仍经 `push_paths` 的 LocalSend 分支）：
  只传原路径，不探测 `live`、不调用 `live_prepare_static`、不带 `live=true/staticOnly=true`
  标记（字段为 false），也不把 OrbDrop 的暂存静态路径发给它；若 OrbDrop 子批失败/被拒绝，
  LocalSend 独立批仍按原路径发送并把 OrbDrop 错误上报。
- 混合协议失败重试：`batchRetry` 按协议/路径分组，各自 `push_paths`；LocalSend-only 重试不
  触发 `live_probe` / `live_prepare_static`，也不带 `staticOnly/live=true`。

### 14.2 IME 组合上下文隔离（P1-NEW-06）

- `src/lib/composer.ts` 将组合状态从 `WeakSet<HTMLElement>` 改为记录**组合开始时的
  `{key, el, epoch}` 目标**（`noteComposition(el, started, target)`）；新增
  `resetComposition(el)` 在桌面/移动切换会话或重置输入区目标时立即使旧上下文失效并清掉旧的
  延迟重画（deferred）；`composerIsComposing(el, target)` / `paintWhenNotComposing(el, paint, target)`
  均按目标判断，B 的新会话绘制不被 A 的组合状态延迟。
- 旧组合上下文失效后进入旧组合尾部窗口：`noteComposition(false)` 遇到目标不匹配或已无上下文时
  返回 false、不触碰当前会话 `composing` / 不排延迟重画；`isStaleCompositionInput(el, target, ev)`
  识别旧尾部 `input`（包含事件先于 effect 到达时发现活动上下文目标不符的兜底）并拒绝写入新会话
  DOM/草稿，桌面/移动 `onInput` 把 `InputEvent` 传入后，在未占用时按当前草稿重画恢复 B 输入区。
  旧尾部不再依赖固定 120ms 超时：按事件本身判定——`isComposing === true` 或 `inputType` 含
  `composition`（含 `insertFromComposition`）无论隔多久都按旧尾部拒绝；新会话的普通输入
  （非组合类）立即清掉尾部并正常同步；未传事件时按旧尾部保守拒绝直到 ended 且被消费。
- **真机限制**：Node 假 DOM 与辅助函数测试覆盖了 `compositionstart → 切会话 → 旧
  compositionend/input`、延迟超过旧窗口的组合类 `InputEvent` 与新会话普通 input 放行的模型序列；
  真实 WebView/Android IME 的 `compositionend` 与最后 `input` 事件顺序、`isComposing` 标记随
  ROM/浏览器不同，仍需真机验证，不将辅助测试视为真机 IME 完整保证。

### 14.3 认领/插图期间失败恢复延迟与连续 DOM 图片认领（P1-NEW-07/08）

- `createAdoptionGate()` 扩展 `noteInput` / `takePendingInput` / `beginWork` / `endWork` /
  `isBusy`：同目标认领期间到达新 `input` 置 pending 标记；粘贴、选图、`pendingImages` 插入
  也以 work 计数纳入忙碌判定。
- 抽取 `src/lib/composerDraft.ts::createComposerDraftController` 统一桌面/移动的草稿版本消费、
  IME 延迟合入与图片忙碌延迟（P1-NEW-07）：外部失败恢复版本在目标正在认领或插图（含 IME）
  期间只挂起 `{version, prefix}`，不重画 DOM；忙碌结束后 `finishAfterWork(target)` 先把最新
  DOM（含已认领图片路径与期间新输入）序列化并合并失败前缀写回 store，再把 store 最新草稿整体
  画回 DOM，最终保留 `old + new + 图片路径`；`pendingRestore` 版本去重与多次失败前缀顺序保持。
- `composer.ts::adoptDomImages` 支持 `AdoptDomImagesOptions`（`takePendingInput`、`maxPasses`，
  默认 `MAX_ADOPTION_PASSES = 16`）：每轮结束后重新 `querySelectorAll('img:not([data-path])')`，
  同目标认领期间又有新图片进入时继续认领直到无待认领节点或达到上限（P1-NEW-08）；目标失效时
  仍不写 DOM、回收已准备的 `blob:` URL 并返回 false。
- 桌面 `ConvoPanel` / 移动 `ChatScreen` 的选图、粘贴、DOM 认领、`pendingImages` 路径统一走
  上述 helper 与控制器；`[data-path]`、失效目标 URL 回收、会话/元素/代际校验保持原契约。

### 14.4 拆批重试部分成功记账（P1-NEW-09）

- `src/lib/batchRetry.ts::createFailedBatchRetrier` 为目标维护逐路径 pending 状态并在每个
  子批（Live 单文件、普通/暂存批、`staticOnly` 保护批、LocalSend 原路径批）成功后立即从未
  完成项移除、回写旧 `PushBatch`（`sourcePaths/sourceNames/count/targets/failed/done/waiting`），
  部分失败时旧卡只保留失败路径与仍失败的目标；下一轮只重发剩余失败项；全部成功才调用
  `dropBatch` 删除旧卡。并发点击用 `batchId` 锁拦截，且重试开始后仍按当前开关策略执行。
- 旧卡成功后更新是同步回写调用方 `pushBatches`（App 通过 `createFailedBatchRetrier` 注入），
  不再在只有全部子批成功时才删卡，也不会因先前成功过的暂存批在旧卡里残留而重复发送。

### 14.5 验证记录（本轮实跑）

- `npm run check`：通过（svelte-check 0 errors / 0 warnings）。
- `node scripts/test-live-send.mjs`：全部通过，新增/更新覆盖：`splitTargetIds`、混合
  OrbDrop+LocalSend `not_image`（关闭实况）OrbDrop `staticOnly:true` / LocalSend 独立无标记、
  开启实况 Live 仅推 OrbDrop `live:true`、混合失败隔离、移动 `sendFilesToConvo` 混合拆批、
  重发混合拆批、拆批重试部分成功仅剩保护文件/第二次不重复暂存批/并发锁/混合协议与
  LocalSend-only 重试、IME 切会话旧尾部拒绝与 B 重画、认领期失败恢复延迟最终
  `old+new+图片`、连续两张 DOM 图片认领两路径非空、失效目标不写 DOM 并回收 blob URL。
- `npm run check:i18n`、`npm run check:compat`：见本轮交付记录（均通过）。
- Rust 未改，未运行 cargo；真实 WebView/Android IME 事件顺序与真实 DOM 图片插入交互仍需真机
  验证，见 §14.2。

## 15. 2026-12-28 实况交互/缩略图/华为真机样张适配

### 15.1 华为真机 40 字节尾与 JPEG/MP4 间元数据间隙

真机样张（华为 Pura/Mate 系列 `IMG_*.jpg`，6.6 MB）的实际布局：

- JPEG 结束（EOI）到 MP4 起点之间有约 1.2 KiB 的**非零私有元数据/填充**（不是全 0）；
- MP4 之后只有 **40 字节**尾部：前 20 字节是帧/时间标签，后 20 字节是 `LIVE_<视频长度>`；
- `LIVE_<n>` 的 `n` 是真实 MP4 长度（从 `ftyp` 到 `mdat` 末尾），不含尾部 40 字节。

原实现只跳过 EOI 后最多 64 个 0 字节并在 256 字节内找 MP4，且 `known_tail_start` 固定按
60 字节剥尾，导致真机样张被判 `unknown("unconfirmed_trailer")`：列表/大图只能走整份
6.6 MB base64，应用内无法播放实况。现修复：

- `live.rs::huawei_tail_video`：解析最后 20 字节 `LIVE_<n>`，按尾部候选长度 40/60/20 与
  长度字段 `n` / `n-20` 组合反推视频起点，要求从起点到候选 MP4 末尾的完整盒子序列恰好
  闭合（`mp4_len(slice) == slice.len()`），同时兼容旧测试的 60B 尾与真机 40B 尾；
- EOI 后扫描窗口扩展到 32 KiB，只在窗口内找 `ftyp` 盒子起点并做完整 MP4 校验，兼容
  EOI 后存在非零厂商元数据间隙的布局；
- 真实 6.64 MB 样张实测：`live_probe = live/appendedMp4`，`live_still_data_url` 成功，
  `live_video_data_url` 成功（MP4 段 3,444,749 字节，不含尾部）。

### 15.2 缩略图命令 `image_thumb_data_url`

新增后端命令 `image_thumb_data_url(path) -> { url, live }`：

- 内容识别为 Live → `preview_still_bytes` 提取静态主图（保留 EXIF），再用 `image` crate
  解码、按 EXIF orientation 旋转、缩到最长边 480px 编码（JPEG 质量 82 / PNG 保持 PNG）；
- 普通 JPEG/PNG 同样缩小；GIF/WebP/BMP/TIFF/AVIF 等浏览器可直显格式回退原字节 data URL；
- 结果按 path + mtime + size 缓存在 `THUMB_CACHE`（256 条 / 24 MB 双预算）；
- `live` 字段用于识别旧版图片消息（没有 `live` 标记）里的实况照片。

前端：

- `ImagePreview` 列表气泡统一走 `imageThumb`，不再为每张 Live 缩略图加载整份 6.6 MB
  原文件；`detectedLive` 让旧图片消息也显示 LIVE 徽标。
- 输入框 Live 芯片预览与选图预览同样走缩略图通道，不再把整份 Live 文件塞进输入区。
- `ImageViewer` 先用缩略图秒开，再后台加载大图（Live 静态主图/普通整图），切换时保持
  画面不白屏；大图加载失败时保留缩略图而不是报「读不出来」。

### 15.3 输入区每张 Live 图片独立 LIVE 开关

- 移除输入区上方整条「含实况照片 / 发送实况照片」开关栏；改为每张 Live 图片芯片左上角的
  可点 LIVE 徽标，非 Live 图片不显示。**开启态**为高亮 LIVE 胶囊，**关闭态**变灰并带斜线，
  `aria-pressed`/title 同步「发送实况照片 / 仅发送静态图」；LocalSend 会话隐藏该开关。
- `ComposerSeg.sendLive?: boolean` 随 DOM `data-send-live` 往返并进入草稿/失败恢复；发送时
  每张 Live 独立决定：`sendLive !== false` 原文件 `push_paths(live=true)`，`sendLive === false`
  走 `live_prepare_static` 发静态主图，互不影响。旧草稿/测试缺省 `sendLive` 仍沿用全局
  `liveSendEnabled()` 以保持兼容。
- `toggleLiveSendChip` 只改该芯片 DOM 并同步草稿，不重画输入区/不丢光标。

### 15.4 长按播放可靠性

- 长按计时器不再要求按下瞬间已知 Live：到计时点时若探测未完成，直接尝试 `live_video_data_url`
  （是 Live 则播放，非 Live 则显示现有失败提示）；已知非 Live 不触发。
- 图片区一律禁用系统长按菜单/选中（`-webkit-touch-callout: none` + 无条件 `oncontextmenu`
  `preventDefault`），避免 Android WebView 的原生长按菜单抢在 480ms 之前打断播放。
- 查看器检测改由 `image_thumb_data_url` 的 `live` 字段驱动（快且覆盖旧图片消息），失败时回退
  `live_probe`。

## 16. 2026-12-28 实况图标开关与原图位置按住播放、首次预览加速

### 16.1 Live 图标开关（输入区 / 气泡 / 文件行）

- 输入区每张 Live 图片芯片左上角的开关由 `LIVE` 文字改为同心圆 Live 图标（`icons.ts` 的
  `livephoto`）：开启态深色圆底 + 白色图标，关闭态浅色圆底 + 深色图标并带斜线；
  `aria-pressed` / title / aria-label 仍同步「发送实况照片 / 仅发送静态图」。
- 消息缩略图、文件行、引用里的 `LIVE` 文字徽标同步改为同一 Live 图标；非 Live 不显示。

### 16.2 查看器：在原图位置上按住播放

- 去掉独立的黑色视频播放层、`controls` 进度条和底部的「播放实况 / 回到静态图」按钮。
- `<video>` 绝对定位叠在与 `<img>` 相同的 `.iv-media` 盒子里：宽高/位置完全一致、
  `object-fit: contain`、无边框/无底色/无控制条；隐藏时 `opacity: 0` 露出封面静态图。
- 按住图片达到 360ms（`LONG_PRESS_MS`）开始播放，松手 / 指针取消 / 移出立即 `pause()`、
  `currentTime = 0` 并隐藏视频，画面回到封面；按住期间不触发点击关闭大图。
- 打开 Live 大图时后台预取视频 data URL；预取失败不提前报错，真正按住加载失败才提示。

### 16.3 首次缩略图/大图预览加速

- 根因：缩略图生成用 `image` crate 解码完整 1200 万像素 JPEG，再缩放编码；开发构建（opt-level 0）
  实测真机 6.64 MB 样张首次缩略图约 3.6 秒，且所有缩略图与 Live 解析共用 `PARSE_SEM`（移动端 1 并发）。
- 后端 `live.rs`：
  - JPEG 缩略图/大图预览改由 `zune-jpeg` 原生缩放解码（1/8、1/4、3/8、1/2… 按目标边长选
    刚好不小于目标的最小比例），只解所需尺寸；解码后按 EXIF orientation 旋转并缩放/编码；
    失败回退原 `image` 全量解码；
  - `image_thumb_data_url` / 新增 `image_preview_data_url` 使用独立 `THUMB_SEM`（桌面 2–3、
    移动 2 并发），不再排在 Live 发送/播放的 `PARSE_SEM` 后；
  - 新增 `image_preview_data_url`：看大图返回最长边 1024 的显示尺寸预览（Live 仍取静态主图，
    JPEG/PNG 缩放后编码，其它格式回退原字节），带 `PREVIEW_CACHE`（12 条 / 32 MB）；
    `ImageViewer` 改为缩略图 + 预览并行加载，不再把整份 3–6 MB 静态主图 base64 进 WebView；
  - 开发构建对 `zune-jpeg` / `zune-core` / `image` / `png` 依赖开启 `opt-level = 2`
    （本 crate 仍保持 `debug = 1`），避免未优化 IDCT 拖慢 dev 首次出图。
- 实测真机 6.64 MB 样张（debug，`opt-level` 依赖优化后）：缩略图首次 175ms（原 3.6s，二次命中
  缓存 <1ms）；大图预览首次 260ms（二次 <1ms）。

## 17. 2026-12-31 vivo 双文件实况（JPG + 同目录同 stem MP4）适配

- 根因：vivo V2323A（S18，Funtouch 16 / Android 16，≤ X200 系列）的实况照片是两条独立 MediaStore
  记录：`DCIM/Camera/IMG_xxx.jpg` 与同 stem 的 `IMG_xxx.mp4`。JPG 在 EOI 后有约 435 字节私有尾
  （JSON `com.android.camera.moduleid=live_photo` / `com.android.camera.livephoto=<id>` +
  `cameralbum!` 配对块），没有 XMP/MPF/追加 MP4；MP4 为标准 `ftyp mp42 + moov + mdat`，尾部同样
  带 `cameralbum!` 与相同 livephoto ID。原 JPG 的 `live_probe` 语义不变（仍为
  `unknown("unconfirmed_trailer")`）。
- 后端 `live.rs::materialize_vivo_pair` + 命令 `live_materialize_paired(path) -> { path, size } | null`：
  - 识别：JPEG 完整解析到 EOI 且 EOI 后 ≤16 KiB 私有尾含 `cameralbum!` + `live_photo` + JSON ID；
    同目录同 stem、扩展名大小写不敏感的普通 `.mp4`（跳过符号链接/目录；JPEG ≤64 MiB、MP4 ≤64 MiB）；
    MP4 顶层盒子按白名单走完到第一个非 MP4 盒（vivo 尾）为止，`[..MP4 真实结束]` 通过
    `mp4_len(Strict)`，尾部 `cameralbum!` 的 livephoto ID（JSON 字段或原始 ID 字节）与 JPG 一致；
    不一致/缺失/损坏/普通 JPEG 尾垃圾/单文件实况一律 `null`，不抛错、不产出文件。
  - 合成：`JPEG[..=EOI] + MP4[..真实结束]`（剥掉两边 vivo 尾，不写 XMP）→ 暂存到
    `paste::paste_dir()`，文件名 `<原 stem>-live-<稳定哈希>.jpg`（源路径 + 两文件大小/mtime；
    重复选择同一张复用同一份，原子写入），随既有 7 天龄限清理与离线队列/聊天记录引用保护回收。
  - 合成后**整份文件总大小必须 ≤64 MiB**（与下游 `live_prepare_static` / 缩略图预览源读取 /
    相册转换上限一致）；JPEG 与 MP4 各自未超限但相加超过 64 MiB 时返回 `null`（保持原 `unknown`）。
  - 合成文件 `live_probe = live/appendedMp4`，`extract_static_bytes`/`prepare_static_path`/
    `extract_video_bytes` 复用现有单文件 Live 管线；协议不变。
- 前端：`api.ts::liveMaterializePaired(path)`（reject/非法返回 `null`）；`liveSend.ts::resolvePairedLiveEntry`
  是桌面/移动/输入区/文件选择/系统分享/重发/重试共用的无 DOM helper：只有探测为 `unknown` 才尝试
  配对合成，命中后替换路径、更新总大小并置 `live` 状态（保留原显示名），非 `unknown`/未配对保持
  原样。接入点：`composer.ts::insertImagePicks` 与 `stageSrc` 的 `content://` 暂存路径（含
  `adoptDomImages`）、`fileSend.ts`（选文件/拖入/重发）、`batchRetry.ts`（重试）、
  `mobile/store.svelte.ts`（`sendFilesToConvo` / `sendSharedToDevice`）；LocalSend 目标不探测、
  仍收原路径。**剪贴板/拖入的字节路径（`stageBlob`、`data:`）经 `save_pasted_image` 落盘为随机新名，
  同目录没有同 stem MP4，不参与配对**（探测 `unknown` 就保持 `unknown`，不声称支持配对）。
- 安卓原生（`UriStaging.copyPairedVivoVideo`，`PickFilePlugin` 选图 / `ShareTargetPlugin` 系统分享
  经 `copyToCache`、`PasteImagePlugin` 粘贴路径均调用）：拷完 JPG 且尾部确为 vivo 配对标记时，先看
  权限前提——已授予「所有文件访问」（共享项功能按需申请的那套，`SharedStorage.granted`）或已授予
  当前系统版本对应媒体读权限（API 33+ 同时具备 `READ_MEDIA_IMAGES` 与 `READ_MEDIA_VIDEO`，≤32 为
  `READ_EXTERNAL_STORAGE`）。照片选择器 URI 的 `DISPLAY_NAME` 会把文件名脱敏成 `<id>.jpg` 且不给
  `RELATIVE_PATH`，因此先按 URI 末尾 id 查 `MediaStore.Images` 的真实 `DISPLAY_NAME/RELATIVE_PATH`
  并用 `SIZE` 与暂存 JPG 核对（需要 `READ_MEDIA_IMAGES`），查不到再回退源 URI 查询；随后按
  `RELATIVE_PATH` + `DISPLAY_NAME`（拿不到相对路径时只按 `DISPLAY_NAME`）查 `MediaStore.Video` 同
  stem `.mp4`（需要 `READ_MEDIA_VIDEO`；保留 `SIZE <= 64 MiB` 过滤、最多 8 个候选、超过 64 MiB
  立即中止并删除临时文件的有界拷贝），拷到 JPG 同目录同 stem（`<jpg stem>.mp4`）并用 livephoto ID
  复核命中才接受；找不到/任何异常静默跳过，普通选图/分享/粘贴行为不变。
  `PasteImagePlugin.resolveImage` 的拷贝工作放后台线程，完成后回主线程 `resolve/reject`。
- 安卓权限申请（手机端首次选 vivo 实况 JPG 就会按需申请）：清单声明 `READ_MEDIA_IMAGES`、
  `READ_MEDIA_VIDEO` 与 `READ_EXTERNAL_STORAGE`（`maxSdkVersion="32"`）；三个入口插件
  （`PickFilePlugin` 选图 / `PasteImagePlugin` 输入法粘贴 / `ShareTargetPlugin` 系统分享）通过
  `@TauriPlugin(permissions = [Permission(alias = ...)])` + `requestPermissionForAlias` 在拷完
  JPG 后发现带 vivo 配对尾且 `canQueryPairedVideos` 为 false 时申请一次（API 33+ 同时请求
  `READ_MEDIA_IMAGES` + `READ_MEDIA_VIDEO`，≤32 请求 `READ_EXTERNAL_STORAGE`），**无论允许还是拒绝
  都继续 resolve 原结果**：允许则对这批 JPG 重试 `copyPairedVivoVideo`（芯片出现 LIVE 开关），拒绝
  则跳过配对、JPG 保持 `unknown`/无 LIVE、普通图片照常发送，不崩不卡。已授予「所有文件访问」或媒体
  权限时不弹任何框；不申请 `MANAGE_EXTERNAL_STORAGE`（仍归共享项按需引导，可作为替代授权）。
  **桌面端不受此限**：JPG 与同目录同名 `.mp4` 直接由 `live_materialize_paired` 配对合成。
- 限制（Probe vs Strict）：`materialize_vivo_pair_to` 对合成结果只做 Probe 级 `inspect` 校验，不验证
  严格转换前置条件；若源 JPG 带未确认 MPF / GainMap / 扩展 XMP / 未知动态段，仍可合成并用于原文件
  live 发送/播放/常态静态提取，但后续相册保存转换（Strict）或扩展 XMP 静态提取会按各自规则失败/
  回退。不因此拒绝正常 vivo 照片；已用未确认 MPF 用例固定「probe live 可，`inspect_strict`/相册转换
  不可」的当前行为。
- 输入区发送：OrbDrop 会话里以 Live 发送配对合成产物时 `push_paths` 传 `[seg.name]` 覆盖名（与
  气泡显示名一致，对端落盘不再用带 `-live-<hash>` 的暂存 basename）。LocalSend 会话的输入框
  （桌面/移动的选图与 DOM 认领路径）传 `allowPairedLive: false` 完全不调用配对合成，保持原 JPG
  路径与 `unknown`（避免 >8 MiB 合成容器发 LocalSend 图片消息失败/≤8 MiB 发了对端不支持的 Live）；
  文件选择/拖入/分享/重发等发送时入口的配对行为不变。
- 安卓原生健壮性：照片选择器脱敏名在有 `READ_MEDIA_IMAGES` 时回填 MediaStore 真实名作为暂存名
  与返回名（暂存字节 SIZE 与记录不一致时退回脱敏名）；配对入口按 JPEG 魔数 `FF D8` 判定（不依赖
  扩展名，粘贴 MIME 缺失落成 `.png` 也能识别）；`candidateVideoUris` 带 `RELATIVE_PATH` 查询 0 行
  时回退只按 `DISPLAY_NAME` 再查；暂存 mp4 用 `uniqueName` 落点不覆盖已有同名文件；三个入口插件
  的权限 pending 结果带对应 `invoke`，直接 resolve 路径清 pending、重入时先了结旧 pending、
  回调缺失时 `reject` 可读错误「选择结果已失效，请重试」，不留永不 resolve 的 invoke；vivo 原始
  ID 匹配（无 JSON 时）与 Rust 一致要求 ID ≥16 且前后不是 `[A-Za-z0-9_-]`。
- 输入区删芯片：块级容器（DIV/P/LI 等）边界不可跨越（光标在 `(div, 0)` 不删前面芯片）；非折叠
  选区删除后锚点脱离输入区时 `setCaretEnd` 兜底；新增向前删除（`deleteContentForward` / Delete）
  删除光标后的芯片。
- 验证：`cargo test --offline --lib live -- --test-threads=1`（含新增 vivo 配对/拒绝/总大小边界/未确认
  MPF/原始 ID 边界用例）、`node scripts/test-live-send.mjs`、`npm run check`、
  `gradlew.bat :app:compileUniversalDebugKotlin --offline`。
- 真机验证：vivo 手机端首次选 vivo 双文件实况 JPG 的完整链路（权限申请 → picker id 反查真实名 →
  拷贝配对 MP4 → Rust 合成 → 输入框芯片出现 LIVE 开关）已验证成功。
- 已知限制：vivo X300+ 单文件 VCamera/C2PA 形态未验证（不在本适配范围）；配对 MP4 上限 64 MiB
  （超过无法应用内播放）；不处理顶层盒 `size=0` 的 MP4 尾。
