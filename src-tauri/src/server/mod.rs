use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, Query, State, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Router;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tower_http::cors::{Any, CorsLayer};
use tower_http::timeout::RequestBodyTimeoutLayer;
use tracing::{info, warn};

use crate::state::AppState;
use crate::ws;

mod auth;
pub(crate) mod json_stream;
pub mod proxy;
mod routes_chat;
pub(crate) mod routes_dav;
mod routes_discover;
mod routes_file;
mod routes_history;
mod routes_link;
mod routes_pair;
mod routes_pake;
mod routes_push;
mod routes_relay;
mod routes_share_link;
mod routes_shares;
mod routes_stat;
mod routes_tree;

pub use auth::Caller;
pub use routes_file::file_handler;
pub use routes_shares::shares_handler;
pub use routes_stat::stat_handler;
pub use routes_tree::{list_entries, tree_handler};

/// 本机网卡上的全部地址（含回环、含 IPv6）。
///
/// 与 `local_ipv4_addresses` 分开是因为用途不同：那个是"要给用户看/要给对端播"的
/// 内网地址（回环不算），这个是判"一个来源地址是不是我自己"用的 —— 回环必须在内
/// （见 `net::observed_dial_target`）。
pub fn interface_addresses() -> Vec<std::net::IpAddr> {
    if_addrs::get_if_addrs()
        .map(|list| list.into_iter().map(|i| i.addr.ip()).collect())
        .unwrap_or_default()
}

/// 本机在局域网上的 IPv4 地址（非回环），**按"该先报哪个"排好序**。
///
/// 一块网卡一个地址：有线 + 无线 + VPN 同时开着就会有 2~3 个。界面（左下角
/// 「端口 · IP」）只显示第一个，其余在悬停提示里列全 —— 那一条 footer 装不下三四个地址。
/// 排序：私有网段（家用/办公局域网）→ 其他全局地址 → 链路本地（169.254，通常是没拿到
/// DHCP 的残留）；同级按地址升序，保证每次刷新顺序一样、不跳。
pub fn local_ipv4_addresses() -> Vec<String> {
    let mut addrs: Vec<std::net::Ipv4Addr> = if_addrs::get_if_addrs()
        .map(|list| {
            list.into_iter()
                .filter_map(|i| match i.addr {
                    if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() => Some(v4.ip),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    addrs.sort_by_key(|ip| (ip_rank(ip), u32::from(*ip)));
    addrs.dedup();
    addrs.into_iter().map(|ip| ip.to_string()).collect()
}

/// 显示优先级：私有网段 0、其他全局地址 1、链路本地 2。
fn ip_rank(ip: &std::net::Ipv4Addr) -> u8 {
    if ip.is_link_local() {
        2
    } else if ip.is_private() {
        0
    } else {
        1
    }
}

/// 推送那条路允许的请求体上限（清单/回执）。
///
/// axum 的默认值是 2MB，而一份"推整个目录"的清单按每条 ~70 字节算，2MB 只够 3 万条 ——
/// 更大的目录会在邀请那一步 413。长连接那条路的帧上限本来就是 64MB（tungstenite 默认），
/// 这里与它对齐，两条通道的能力才一致。
const MANIFEST_BODY_LIMIT: usize = 64 << 20;

/// `/push/report` 只收 push_response / push_progress / push_done 三种小事件；以前也跟着清单
/// 放开到 64 MiB，公开面上白白多了一个大 JSON 解析入口。
const REPORT_BODY_LIMIT: usize = 256 << 10;

/// 同进程同时解析的公开大 body 上限（仅局域网来源；回环本机/测试不限）。
/// 只给邀请/上传邀请的 64 MiB 清单解析用；`/push/stream` 走独立许可池，两者互不挤占。
const MAX_LARGE_PUBLIC_BODIES: usize = 8;

/// `/push/stream` 同时保持的流式响应上限（独立于邀请清单的 8 个许可）。
///
/// 正常接收端最多 `MAX_RECEIVE_SESSIONS(2) × transfer_workers 上限(8) = 16` 路块请求
/// 同时在飞；64 是 4 倍余量（重试/暂停恢复/多个来源同时来拉）。超出的请求**排队等待**
/// 而不是 429，许可覆盖整个响应体写出过程（由 [`PermitHeldBodyStream`] 持有到 body 结束），
/// 既给正常块请求背压，又把并发流数量有界地限制在可防滥用的范围。
const MAX_PUBLIC_STREAM_INFLIGHT: usize = 64;

/// 单层目录列表（`/tree`、DAV `PROPFIND`/目录 `GET`）最多返回多少项。
/// 正常共享目录远低于这个数；超限时明确报错，避免把整棵大目录拼进内存/响应。
pub(crate) const MAX_DIR_LIST_ENTRIES: usize = 10_000;
static LARGE_PUBLIC_BODY_PERMITS: LazyLock<tokio::sync::Semaphore> =
    LazyLock::new(|| tokio::sync::Semaphore::new(MAX_LARGE_PUBLIC_BODIES));
static PUBLIC_STREAM_PERMITS: LazyLock<Arc<tokio::sync::Semaphore>> =
    LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(MAX_PUBLIC_STREAM_INFLIGHT)));

struct PublicWindowRate {
    per_minute: u32,
    buckets: parking_lot::Mutex<HashMap<IpAddr, (Instant, u32)>>,
}

impl PublicWindowRate {
    fn allow(&self, ip: IpAddr) -> bool {
        // 回环是本机 UI/测试，不走这道闸（也避免同机多实例互相限）。
        if ip.is_loopback() {
            return true;
        }
        let mut map = self.buckets.lock();
        let now = Instant::now();
        map.retain(|_, (at, _)| now.duration_since(*at) < Duration::from_secs(60));
        let entry = map.entry(ip).or_insert((now, 0));
        if now.duration_since(entry.0) >= Duration::from_secs(60) {
            *entry = (now, 0);
        }
        if entry.1 >= self.per_minute {
            return false;
        }
        entry.1 += 1;
        true
    }
}

/// 未配对设备每小时/分钟刷配对邀请、推送邀请的上限（正常用户个位数，不影响体验）。
static PUBLIC_INVITE_RATE: LazyLock<PublicWindowRate> = LazyLock::new(|| PublicWindowRate {
    per_minute: 30,
    buckets: parking_lot::Mutex::new(HashMap::new()),
});

pub(crate) fn allow_public_invite(ip: IpAddr) -> bool {
    PUBLIC_INVITE_RATE.allow(ip)
}

/// `/relay/open` 在进入外部身份核实前的按来源限流：每个探测最多几秒，不能无限发起。
static RELAY_VERIFY_RATE: LazyLock<PublicWindowRate> = LazyLock::new(|| PublicWindowRate {
    per_minute: 20,
    buckets: parking_lot::Mutex::new(HashMap::new()),
});

pub(crate) fn allow_public_relay_verify(ip: IpAddr) -> bool {
    RELAY_VERIFY_RATE.allow(ip)
}

/// 公开大 body 邀请路由在解析正文前的按来源限流；一次传输只发一条邀请，正常远低于 60/分钟。
///
/// **不要套到 `/push/stream` 上**：流式数据面每个 4 MiB 块就是一条 POST，大文件在局域网
/// 一秒能发几十条；60/分钟会在第 60 块（约 240 MiB）后把后续请求全部 429，直接卡死传输。
static LARGE_BODY_RATE: LazyLock<PublicWindowRate> = LazyLock::new(|| PublicWindowRate {
    per_minute: 60,
    buckets: parking_lot::Mutex::new(HashMap::new()),
});

/// 公开大 body 路由的并发闸：先占名额再让 handler 读正文（`json_stream` 流式解析，仍要按
/// 目标结构大小占内存），避免几十路同时把 64 MiB 清单解析成目标结构。回环直接放行。
async fn limit_large_public_body(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if addr.ip().is_loopback() {
        return next.run(req).await;
    }
    if !LARGE_BODY_RATE.allow(addr.ip()) {
        return (StatusCode::TOO_MANY_REQUESTS, "请求过于频繁，请稍后再试").into_response();
    }
    let Ok(_permit) = LARGE_PUBLIC_BODY_PERMITS.try_acquire() else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "请求过于频繁，请稍后再试",
        )
            .into_response();
    };
    next.run(req).await
}

/// 持有流式数据面并发许可的响应体：许可活到响应体被完全写出/丢弃为止。
struct PermitHeldBodyStream {
    inner: axum::body::BodyDataStream,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl futures_util::Stream for PermitHeldBodyStream {
    type Item = Result<axum::body::Bytes, axum::Error>;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Self::Item>> {
        futures_util::Stream::poll_next(Pin::new(&mut self.inner), cx)
    }
}

/// `/push/stream` 的并发闸：独立许可池 + **等待许可**，不按每分钟请求数限流、也不因
/// 正常并发直接 429。
///
/// 流式数据面的请求数随文件大小线性增长（4 MiB/块），必须让局域网高速传输通过；正常
/// 接收端最多 2 会话 × 8 workers = 16 路同时在飞（旧实现与邀请路由共用 8 个许可并
/// `try_acquire`，正常并发也会偶发 429）。这里：
/// - 用独立于邀请清单解析的 64 个许可，互不挤占；
/// - 槽位满时排队等待（背压），不会把合法块请求打成 429；
/// - 许可随响应体一起释放，真正限制同时存在的流式响应数量（有界防滥用）；
/// - 请求体仍受 `DefaultBodyLimit::max(MANIFEST_BODY_LIMIT)`（64 MiB）、30s 空闲超时与
///   handler 里的认证/邀请白名单约束；回环本机/测试直接放行。
async fn limit_public_stream(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if addr.ip().is_loopback() {
        return next.run(req).await;
    }
    let Ok(permit) = PUBLIC_STREAM_PERMITS.clone().acquire_owned().await else {
        // 信号量只在进程关闭时关闭；给一个明确的 503 而不是 429。
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "服务暂不可用，请稍后再试",
        )
            .into_response();
    };
    let resp = next.run(req).await;
    let (parts, body) = resp.into_parts();
    let guarded = PermitHeldBodyStream {
        inner: body.into_data_stream(),
        _permit: permit,
    };
    Response::from_parts(parts, Body::from_stream(guarded))
}

/// `/push/upload/invite` 只允许已配对设备，认人只看 Authorization 头 —— 在开始流式读取/解析
/// 64 MiB JSON 之前就先挡住没有有效 token 的来源（handler 里还会继续核对 sender.id）。
async fn require_pair_token_before_body(
    State(state): State<Arc<AppState>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let ok = auth::bearer_token(req.headers())
        .and_then(|token| ws::session::peer_id_from_token(&state, &token))
        .is_some();
    if !ok {
        return (
            StatusCode::UNAUTHORIZED,
            "需要已配对设备的 token".to_string(),
        )
            .into_response();
    }
    next.run(req).await
}

/// 图片消息那条路由的体积上限：`blobs::MAX_IMAGE_BYTES` 的 base64（4/3）再加一点信封余量
/// （`id`/`name`/`sender`/JSON 那几格）。
const IMAGE_BODY_LIMIT: usize = (crate::blobs::MAX_IMAGE_BYTES as usize / 3 + 1) * 4 + (64 << 10);

/// 公开路由读取请求体的**空闲**上限：连续这么久一个字节都没收到就掐掉这条请求。
///
/// 公开面（配对/推送/会话/群聊）必须整包读完才能认人 —— 未配对设备没有 token 可带，
/// 认人规则写在 handler 里（见 `routes_push::authorize`）。hyper 只设了请求头超时
/// （`net::serve_http` 的 `header_read_timeout`），进入 body 后计时器就停了：一条连接
/// 发完头后挂在 body 半路，可以**永久**占着 `net` 的并发名额（远程 448 条）。
///
/// 30s 的依据：局域网正常清单是 KB 级、图片是 MB 级，块间不会停顿这么久；真碰上
/// Wi-Fi 漫游/休眠，失败一次由上层重试，比"静默占死名额"好。这是**块间空闲**计时，
/// 不是整请求超时：慢链路上只要还在持续出字节就不会被砍，handler 里的推送等待与
/// `/push/stream` 的响应流也不受影响。
const PUBLIC_BODY_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Build the axum Router with all routes, including the WS /events
/// endpoint (outside the auth layer).
fn build_router(state: Arc<AppState>) -> Router {
    build_router_with_body_idle_timeout(state, PUBLIC_BODY_IDLE_TIMEOUT)
}

/// LocalSend 兼容面的路由本体（**只**含 `/api/localsend/*`，不含请求体空闲时限）。
///
/// 两处挂载：
/// 1. 主 HTTP 监听（`public_routes` 里 merge，之后会被统一套上 `RequestBodyTimeoutLayer`）；
/// 2. **独立的 TCP 53317 监听**（[`localsend_standalone_router`]）。协议的默认 HTTP 端口
///    就是 53317，而第三方实现（真机：localsend-go 系）发送时把它**写死**、不读公告里的
///    `port`；只监听主端口时，它们能被我方发现、我方也能发给它们，但它们永远发不过来。
///
/// 默认关闭时 handlers 统一 404，所以这条路由挂在哪个端口都受同一个开关约束。
pub(crate) fn localsend_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/localsend/v1/info",
            axum::routing::get(crate::localsend::server::info),
        )
        .route(
            "/api/localsend/v2/info",
            axum::routing::get(crate::localsend::server::info),
        )
        .route(
            "/api/localsend/v1/register",
            axum::routing::post(crate::localsend::server::register),
        )
        .route(
            "/api/localsend/v2/register",
            axum::routing::post(crate::localsend::server::register),
        )
        .route(
            "/api/localsend/v2/prepare-upload",
            axum::routing::post(crate::localsend::server::prepare_upload)
                .layer(axum::extract::DefaultBodyLimit::max(MANIFEST_BODY_LIMIT)),
        )
        .route(
            "/api/localsend/v2/upload",
            axum::routing::post(crate::localsend::server::upload),
        )
        .route(
            "/api/localsend/v2/cancel",
            axum::routing::post(crate::localsend::server::cancel),
        )
}

/// 独立监听（TCP 53317）用的路由：请求体空闲时限与公开面同一档。
pub(crate) fn localsend_standalone_router(state: Arc<AppState>) -> Router {
    localsend_routes()
        .layer(RequestBodyTimeoutLayer::new(PUBLIC_BODY_IDLE_TIMEOUT))
        .with_state(state)
}

/// 装配路由器。`body_idle_timeout` 单独做参数只为测试能换小值把它跑完；
/// 生产值见 [`PUBLIC_BODY_IDLE_TIMEOUT`]。
fn build_router_with_body_idle_timeout(
    state: Arc<AppState>,
    body_idle_timeout: Duration,
) -> Router {
    // **只允许本机自己的前端来源**，不再是 `*`。
    //
    // 回环那条路是免认证的（本机 UI 自验用，见 `auth_middleware`），而 `*` 意味着**任何**
    // 网页都能读到 /shares、/tree、/file 的响应 —— 用户访问的恶意页面于是能枚举并下载
    // 共享文件（Chrome 的 Private Network Access 会拦，Firefox/Safari 目前不拦）。
    // 白名单只收本机来源：`localhost`（dev 的 vite 在 1420）、`tauri.localhost`（Tauri v2
    // 在 Windows 上的 webview 来源）。别的来源跨域读不到任何东西。
    let cors = CorsLayer::new()
        .allow_origin(tower_http::cors::AllowOrigin::predicate(
            |origin: &axum::http::HeaderValue, _req: &axum::http::request::Parts| {
                is_trusted_origin(origin.to_str().unwrap_or_default())
            },
        ))
        .allow_methods(Any)
        .allow_headers(Any);

    // Public routes (no auth): pairing, info, WS upgrade.
    // 推送的两端也在公开面上：未绑定设备没有 token 可带（F-50），
    // 各自的认人规则写在 handler 里（routes_push::authorize / push_invite_handler）。
    let public_routes = Router::new()
        .route("/pair/info", axum::routing::get(routes_pair::pair_info))
        // LocalSend v2.2 兼容面（可选；默认关闭时 handler 统一 404）。
        // 与 OrbDrop 的 `/pair/*` 完全独立：没有 token/配对，授权靠每文件 token + 用户确认。
        //
        // 单独抽成 [`localsend_routes`]，因为同一份路由还要挂在 **TCP 53317** 上：
        // 第三方实现（真机：localsend-go 系）发送时把目标端口写死成 53317，不读公告里的
        // `port` —— 只挂在主端口时，它们永远"发不过来"（见 `localsend::start_http`）。
        .merge(localsend_routes())
        // 「手动添加」的另一半（F-11）：被添加的一方据此也建一行（低信任，与 mDNS 公告同档；
        // 自称已配对设备仍要出示 token）。添加方那边 best-effort。
        .route("/pair/hello", axum::routing::post(routes_pair::pair_hello))
        .route("/pair", axum::routing::post(routes_pair::pair_handshake))
        // PAKE 配对（6 位码只做口令，不上网）。老版本的 `/pair` 仍保留给旧客户端。
        .route(
            "/pair/pake/start",
            axum::routing::post(routes_pake::pake_start_handler),
        )
        .route(
            "/pair/pake/finish",
            axum::routing::post(routes_pake::pake_finish_handler),
        )
        .route(
            "/pair/invite",
            axum::routing::post(routes_pair::pair_invite_handler),
        )
        .route(
            "/pair/invite/withdraw",
            axum::routing::post(routes_pair::pair_invite_withdraw_handler),
        )
        // 长连接请求（F-16 的同意制）：对端点「连接」时来问本机一句，随它挂在本机通知里
        // 等用户点头（见 `crate::link`）。同样是公开面：请求的送达本来就不该要求先有链路。
        .route(
            "/link/request",
            axum::routing::post(routes_link::link_request_handler),
        )
        .route(
            "/link/request/withdraw",
            axum::routing::post(routes_link::link_withdraw_handler),
        )
        .route(
            "/link/paused",
            axum::routing::post(routes_link::link_paused_handler),
        )
        // 免配对下载链接（右键「复制下载链接」）：**公开面**，认人规则在 handler 里
        // （共享项开着广播才服务）。浏览器没有 Bearer token，不能挂在 `auth_routes` 上。
        // 路径尾部可以带一个**文件名**（URL 最后一段，给按路径取名的浏览器兜底）；
        // handler 只取 `/s/` 之后的第一段当 shareId，后面的段忽略。
        .route(
            "/s/{*rest}",
            axum::routing::get(routes_share_link::share_link_handler),
        )
        .route("/events", axum::routing::get(events_ws_handler))
        .route(
            "/push/invite",
            // axum 对 `Json` 提取器有一条 **2MB 默认上限**（`DefaultBodyLimit`），而这条
            // 路由的请求体里装着**整份文件清单**（每条 `{"path":…,"size":…}` 约 70 字节）。
            // 2MB 只够 3 万条：再大一点的目录会在"邀请"这一步直接 413，表现成"推不过去"
            // 且看不出为什么。清单是发送方自己算出来的、有对端同意/取消两道闸，把它放开
            // 到 64MB（与长连接那条路的 tungstenite 帧上限同量级）是安全且必要的。
            axum::routing::post(routes_push::push_invite_handler)
                .layer(axum::extract::DefaultBodyLimit::max(MANIFEST_BODY_LIMIT))
                .layer(axum::middleware::from_fn(limit_large_public_body)),
        )
        // 上传到共享项：新路由（老版本 404 → 发送方报"对端版本不支持"）。
        // 认证比普通邀请更严：必须已配对 + token 身份与 sender.id 一致，见 handler。
        .route(
            "/push/upload/invite",
            axum::routing::post(routes_push::push_upload_invite_handler)
                .layer(axum::extract::DefaultBodyLimit::max(MANIFEST_BODY_LIMIT))
                .layer(axum::middleware::from_fn(limit_large_public_body))
                .layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    require_pair_token_before_body,
                )),
        )
        .route(
            "/push/report",
            axum::routing::post(routes_push::push_report_handler)
                .layer(axum::extract::DefaultBodyLimit::max(REPORT_BODY_LIMIT)),
        )
        .route(
            "/push/download",
            axum::routing::get(routes_push::push_download_handler),
        )
        .route(
            // 新数据面：一批块任务 + 分帧记录流（老对端不会来，见 `InboundInvite::supports_stream`）。
            "/push/stream",
            // 数据面不能套 60/分钟的邀请限流（否则第 60 块 ≈ 240 MiB 后 429 卡死）；
            // 只保留并发闸与请求体上限，见 `limit_public_stream`。
            axum::routing::post(routes_push::push_stream_handler)
                .layer(axum::extract::DefaultBodyLimit::max(MANIFEST_BODY_LIMIT))
                .layer(axum::middleware::from_fn(limit_public_stream)),
        )
        // 会话（聊天）没有长连接时的那一跳：同样挂在公开路由上、自己认人
        // （未绑定设备没有 token 可带），判断规则与 `/push/invite` 一模一样。
        // 中转（F-106 / S-09）：请本机替它连另一台设备（端点由本机开、本机盲转）。
        //
        // **挂在公开路由上**（F-107 §12.1）：S-09 的语义放宽成"开着就允许，不限已配对设备"，
        // 而未配对设备本来就没有 token 可带 —— 所以认人规则写在 handler 里：凭据优先，
        // 没有凭据就必须自报身份并被核实（见 `routes_relay::relay_open`）。
        .route("/relay/open", axum::routing::post(routes_relay::relay_open))
        // 反向路由记录（F-107 §10）：**同样在公开面上**、自己认人 —— 要送达的那一侧
        // （被中转的 B）通常从来没跟锚点配过（见 `routes_relay::relay_route`）。
        .route(
            "/relay/route",
            axum::routing::post(routes_relay::relay_route),
        )
        .route(
            "/chat/message",
            axum::routing::post(routes_chat::chat_message_handler),
        )
        // 图片消息：体里装着那张图的字节（base64），所以只有这一条会话路由要把体积上限
        // 抬高一档 —— axum 默认的 2MB 会把一张两兆的截图直接 413 掉（发送方那边只看到
        // "没打通"）。与 `blobs::MAX_IMAGE_BYTES` 对齐（base64 后 4/3，另留一点信封余量）。
        .route(
            "/chat/image",
            axum::routing::post(routes_chat::chat_image_handler)
                .layer(axum::extract::DefaultBodyLimit::max(IMAGE_BODY_LIMIT)),
        )
        .route(
            "/chat/read",
            axum::routing::post(routes_chat::chat_read_handler),
        )
        // 群聊三条同样走公开路由 + 自己认人：群成员**不需要配对**（D6=b），所以不能挪到
        // `auth_routes` 里（那条路要求 token 反解出身份）。
        // `/chat/group` 的体积上限与 `/chat/image` 同一档：群里发图片时，体里也装着那张图
        // 的字节（见 `routes_chat::GroupTextBody`）。
        .route(
            "/chat/group",
            axum::routing::post(routes_chat::group_text_handler)
                .layer(axum::extract::DefaultBodyLimit::max(IMAGE_BODY_LIMIT)),
        )
        .route(
            "/chat/group-read",
            axum::routing::post(routes_chat::group_read_handler),
        )
        .route(
            "/chat/group-roster",
            axum::routing::post(routes_chat::group_roster_handler),
        )
        .route(
            "/chat/group-sync",
            axum::routing::post(routes_chat::group_sync_ask_handler),
        )
        .route(
            "/chat/group-sync-post",
            axum::routing::post(routes_chat::group_sync_post_handler),
        )
        .route(
            "/chat/group-ack",
            axum::routing::post(routes_chat::group_ack_handler),
        )
        // 群消息的**拒收回执**（收方 → 发送方）：没有长连接时它只能反拨回来，
        // 理由（`declined` 那一档）就靠这一跳带回去。
        .route(
            "/chat/group-reject",
            axum::routing::post(routes_chat::group_text_reject_handler),
        )
        // 公开面先把 body 读完才认人（未配对设备没有 token 可带），而 hyper 的
        // `header_read_timeout` 只管请求头。按**块间空闲**计时：连续这么久没有新字节
        // 就掐掉这条请求，body 停在半路不再能永久占着并发名额。只包请求体，不碰响应流。
        .layer(RequestBodyTimeoutLayer::new(body_idle_timeout));

    // Beyond Compare 的 WebDAV 入口：让 BC 连**本机**（回环），由这里加密转发到对端。
    // 挂在公开路由上是因为它自己校验凭据（它要的挑战/凭据形状必须与对端 DAV 面一致，
    // 而 `auth_middleware` 对回环是直接免认证的 —— 那是给本机 UI 自验用的，不能用在这里）。
    // handler 内部另有一道"只认回环"的闸门。
    //
    // **不能挂 CORS 层**（和 `/dav` 同一条理由）：tower-http 的 CORS 会把**所有** OPTIONS
    // 抢答成它自己的 preflight 响应（`200` + `Access-Control-Allow-Methods: *`），而 BC 正是
    // 用 `OPTIONS` 协商 DAV 能力（要看到 `DAV: 1,2`）——被抢答就等于"这不是 WebDAV"，
    // 远端目录在 BC 里直接加载不了。profile 的 BaseURL 指的就是这里（`server::proxy::base_url`），
    // 所以这条路是 BC 的**唯一**入口，它被吞掉 BC 就整体不可用。
    let proxy_routes = Router::new()
        .route(
            "/proxy/{peer_id}",
            axum::routing::any(proxy::dav_proxy_root),
        )
        .route(
            "/proxy/{peer_id}/",
            axum::routing::any(proxy::dav_proxy_root),
        )
        .route(
            "/proxy/{peer_id}/{*rest}",
            axum::routing::any(proxy::dav_proxy),
        )
        // 与公开面同一道请求体空闲时限：BC 上传时挂在半路同样不能永久占连接。
        .layer(RequestBodyTimeoutLayer::new(PUBLIC_BODY_IDLE_TIMEOUT));

    // Authenticated routes (auth middleware).
    let auth_routes = Router::new()
        .route("/tree", axum::routing::get(routes_tree::tree_handler))
        .route(
            "/history",
            axum::routing::get(routes_history::history_handler),
        )
        .route("/stat", axum::routing::get(routes_stat::stat_handler))
        .route("/unpair", axum::routing::post(routes_pair::unpair))
        .route("/file", axum::routing::get(routes_file::file_handler))
        // 对端右侧（设备页）的「删除文件」：只删文件，不删目录/共享项根。
        .route(
            "/entry",
            axum::routing::delete(routes_file::delete_entry_handler),
        )
        .route("/shares", axum::routing::get(routes_shares::shares_handler))
        // 跨网段发现（F-10 延伸）：已配对对端来取「本机此刻看得见的设备」（整份视野）。
        .route("/discover", axum::routing::get(routes_discover::discover))
        // 中转（F-106）：已配对对端来请本机替它连另一台设备（端点由本机开、本机盲转）。
        // F-107 起 `/relay/open` 与 `/relay/route` 都移到公开路由（未配对设备也能借 / 也能收到
        // 记录，认人规则在 handler 里），见 `public_routes`。
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::auth_middleware,
        ));

    let http_routes = Router::new()
        .merge(public_routes)
        .merge(auth_routes)
        .layer(cors);

    // WebDAV 面（F-41 ~ F-43）：Beyond Compare 直连共享项。
    // **不能挂 CORS 层**（同 `proxy_routes` 那条）：tower-http 的 CORS 会把 OPTIONS 直接
    // 抢答成 preflight 响应，而 BC 正是用 `OPTIONS` 协商 DAV 能力（`DAV: 1,2`）。
    // 路径命名空间用 shareId：共享项名字带空格/中文且会和上面的 REST 路由抢前缀。
    //
    // 这里**不挂 `DefaultBodyLimit`**（与 `/push/*` 那几条不同）：那一层只对走
    // `into_limited_body()` 的提取器生效，而 DAV 的 `PUT` 是在 `routes_dav::write_response`
    // 里直接吃 `req.into_body().into_data_stream()`（为了流式落盘，不把整份文件读进内存），
    // 上限挂在这儿等于不生效。PUT 的体积上限因此写在 `write_response` 里
    // （`PUT_BODY_LIMIT`，`Content-Length` 预检 + 流上 `take` 双保险）。
    let dav_routes = Router::new()
        .route(
            "/dav/{share_id}",
            axum::routing::any(routes_dav::dav_share_root),
        )
        // BC 对目录用带尾斜杠的地址（实测 `PROPFIND /dav/sub/`），根目录同理：
        // `/dav/<shareId>` 与 `/dav/<shareId>/` 都得能路由，否则目录级请求直接 404。
        .route(
            "/dav/{share_id}/",
            axum::routing::any(routes_dav::dav_share_root),
        )
        .route(
            "/dav/{share_id}/{*path}",
            axum::routing::any(routes_dav::dav_share_sub),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::auth_middleware,
        ))
        // 与大公开面同一道请求体空闲时限（PUT 流式上传挂在半路也要被回收）。
        .layer(RequestBodyTimeoutLayer::new(PUBLIC_BODY_IDLE_TIMEOUT));

    // CORS 层只盖在"本机 UI 用的那几条 REST 路由"上（见上面对 `proxy_routes` 的说明）：
    // BC 的两个面（`/proxy` 与 `/dav`）都在它之外单挂，OPTIONS 才能原样到对端。
    http_routes
        .merge(proxy_routes)
        .merge(dav_routes)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            presence_middleware,
        ))
        .with_state(state)
}

/// 一项文件内容的版本标识：`<大小>-<mtime 纳秒>`。
///
/// 写回的条件提交两端都用它：`/stat` 报给发送方，接收端在原子改名之前再算一次。
/// 它必须对**同一次写入**稳定，对任何内容/时间变化敏感；纳秒精度能挡住"同一秒内
/// 同大小保存"这一类秒级时间戳看不出来的改动。它不是密码学哈希，恶意伪造不在
/// 威胁模型里（共享项本来就只有已配对 + 长连接设备可见）。
pub(crate) fn rev_for_metadata(meta: &std::fs::Metadata) -> String {
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|age| age.as_nanos())
        .unwrap_or(0);
    format!("{:x}-{:x}", meta.len(), mtime_ns)
}

/// 把相对路径里的空段与 `.` 归一掉（结果为空 = 共享项根）；`..` 原样保留，交给
/// [`safe_relative_share_path`] 拒绝。删除这些**落盘动作**要在拼接前先归一，
/// 否则 `DELETE /entry?path=./` 会绕过"不能删共享项根"的分支指到根自身。
pub(crate) fn normalized_share_path(rel: &str) -> String {
    rel.split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// `/file`、`/tree`、`/stat` 的 `path` 查询参数必须是**共享项内的相对路径**。
///
/// 这几条 handler 原来直接 `share_root.join(rel)` 再 `canonicalize`。在 Windows 上，
/// 绝对路径/UNC 会让 `join` 清空基址，`canonicalize` 于是会真的去打开
/// `\\attacker\share\...` —— 在本机发起 SMB 认证（NTLM 泄露），然后才被前缀检查拒掉。
/// 这里先把非法形态挡在 `join` 之前；合法相对路径（含平台本来允许的 `:`/反斜杠名）
/// 原样放行。
pub(crate) fn safe_relative_share_path(rel: &str) -> bool {
    if rel.contains('\0') {
        return false;
    }
    if rel.is_empty() {
        return true;
    }
    let path = std::path::Path::new(rel);
    if path.is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::Component;
        if path
            .components()
            .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
        {
            return false;
        }
    }
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return false;
        }
        #[cfg(windows)]
        {
            // 冒号 = 盘符或 NTFS ADS；结尾点/空格会被 Win32 吃掉（`".. "` 于是变回 `..`）；
            // 保留设备名（`CON` / `NUL.txt`）不是普通文件。
            if part.contains(':')
                || part.ends_with('.')
                || part.ends_with(' ')
                || crate::transfer::resume::is_reserved_device_name(part)
            {
                return false;
            }
        }
    }
    true
}

/// 点开头的文件名/目录名在远程共享面上默认视为隐藏。
///
/// 这里只认名字本身（`.`/`..` 由调用方按路径段处理）；与 `/tree`、ZIP 过滤使用同一口径。
pub(crate) fn is_hidden_component(name: &str) -> bool {
    name.starts_with('.')
}

/// `rel` 是否包含隐藏路径段。空路径与 `.` 代表共享项根，不算隐藏。
pub(crate) fn share_path_has_hidden_component(rel: &str) -> bool {
    rel.split(['/', '\\'])
        .any(|part| !part.is_empty() && part != "." && is_hidden_component(part))
}

/// OrbDrop 自己写到共享项里的临时/隔离文件（不是用户资料）。
///
/// 新建的 PUT 临时名、覆盖备份、旧版本 `.orbdrop-part`、镜像隔离项都不应出现在
/// `/tree`、共享链接 ZIP、DAV 列表、更新记录或变更广播里；即使共享项打开了「包含隐藏文件」
/// 也不暴露内部文件。
pub(crate) fn is_internal_temp_component(name: &str) -> bool {
    name.contains(".orbdrop-part")
        || name.contains(".orbdrop-old-")
        || name.contains(".orbdrop-replace-")
        || name.starts_with(".orbdrop-put-")
        || name.starts_with(".orbdrop-corrupt-")
}

pub(crate) fn share_path_has_internal_temp_component(rel: &str) -> bool {
    rel.split(['/', '\\'])
        .any(|part| !part.is_empty() && part != "." && is_internal_temp_component(part))
}

/// 共享项远程访问的可见性：路径语法合法、不是内部临时文件，且共享项开了「包含隐藏文件」
/// 或路径不含隐藏段。
pub(crate) fn share_rel_path_visible(rel: &str, include_hidden: bool) -> bool {
    safe_relative_share_path(rel)
        && !share_path_has_internal_temp_component(rel)
        && (include_hidden || !share_path_has_hidden_component(rel))
}

/// 共享项免配对下载链接的路径段。命令层拼 URL 与公开路由用同一个拼法。
pub fn share_link_path(share_id: &str) -> String {
    format!("/s/{share_id}")
}

/// 下载时给浏览器的文件名：目录补 `.zip`（本身已叫 `.zip` 的不重复补）。
///
/// 头里的 `Content-Disposition` 与 URL 最后一段共用这一份拼法 —— URL 那一段是给
/// **只按路径取文件名**的浏览器/下载器兜底的，见 `routes_share_link` 的模块注释。
pub(crate) fn share_download_name(display_name: &str, is_dir: bool) -> String {
    let name = if display_name.trim().is_empty() {
        "download"
    } else {
        display_name
    };
    if is_dir {
        if name.to_ascii_lowercase().ends_with(".zip") {
            name.to_string()
        } else {
            format!("{name}.zip")
        }
    } else {
        name.to_string()
    }
}

/// 这个 `Origin` 是不是**本机自己的界面**发出来的。
///
/// 用途有两处（两处都不能用 `*`）：① CORS 白名单 —— 只把响应交给自己的来源；② 回环免认证
/// 的闸门 —— 带**外来** Origin 的回环请求（来自用户浏览器里的某个网页）不算"本机 UI"。
///
/// 判据只看**主机名**：`localhost` / `*.localhost`（含 `tauri.localhost`）/ `127.0.0.1` /
/// `::1`。端口与协议不管 —— dev 的 vite 在 1420、Tauri 在 Windows 上用 `http://tauri.localhost`、
/// macOS/Linux 上是 `tauri://localhost`，钉死某一个都会在某条路上把自己挡掉。
pub(crate) fn is_trusted_origin(origin: &str) -> bool {
    fn host_of(origin: &str) -> Option<&str> {
        let rest = origin.split_once("://")?.1;
        let authority = rest.split('/').next().unwrap_or(rest);
        // IPv6 是 `[::1]:1420` 这种形状。
        if let Some(bracketed) = authority.strip_prefix('[') {
            return bracketed.split(']').next();
        }
        Some(authority.split(':').next().unwrap_or(authority))
    }
    match host_of(origin) {
        Some(host) => {
            host == "localhost"
                || host.ends_with(".localhost")
                || host == "127.0.0.1"
                || host == "::1"
        }
        None => false,
    }
}

/// 本机切到「离线」（隐身）时，对**一切**入站请求回 503。
///
/// 这是"隐身"的另一半：mDNS 那边已经注销广播（对端发现不到本机），但对端每 5 秒还在
/// 打本机的 `/pair/info` 探活 —— 只要还应答，它就把本机当"在线"（`error_for_status`
/// 之外的任何 200 都算）。所以整条链路一起关：REST、DAV、推送、配对邀请、WS 升级
/// （`/events` 也在这张路由表里，层在最外面，升级之前就被拦下）。
///
/// 服务器**不停**：切回在线要立刻可用，而 503 与"连不上"对调用方是两种信号 ——
/// 非 200 即离线（`state::probe_step`），够用。
async fn presence_middleware(
    State(state): State<Arc<AppState>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if !state.is_online() {
        return (StatusCode::SERVICE_UNAVAILABLE, "Offline").into_response();
    }
    // F-71：拉黑设备从对端看来只是「本机离线」。凭据在拉黑时已删除，这里靠黑名单里
    // 留的旧 token 哈希 / 证书指纹认出它，连公开的 `/pair/info`、`/discover` 和
    // `/events?token=` 也在进入 handler 前统一回 503，避免 401 把它推向「需配对」。
    let cert_fp = req
        .extensions()
        .get::<crate::net::ClientCertFingerprint>()
        .and_then(|c| c.0.clone());
    let token = auth::request_auth_token(req.headers()).or_else(|| events_query_token(req.uri()));
    if let Some(peer_id) = state.blocked_peer_for_identity(token.as_deref(), cert_fp.as_deref()) {
        info!(%peer_id, "blocked peer request presented as offline (503)");
        return (StatusCode::SERVICE_UNAVAILABLE, "Offline").into_response();
    }
    next.run(req).await
}

/// `/events?token=...` 把 token 放在 query 里；只在 WS 路径上读，避免误伤 LocalSend
/// 上传接口里同名的单文件 ticket 参数。
fn events_query_token(uri: &axum::http::Uri) -> Option<String> {
    if uri.path() != "/events" {
        return None;
    }
    uri.query()?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == "token" && !value.is_empty()).then(|| value.to_string())
    })
}

/// WS upgrade handler — validates the token in the query string before
/// accepting the upgrade.
///
/// 本机点「断开」是一个**暂停**（落盘在地址簿 `paused`）：暂停期间拒绝一切对端拨入，
/// 包括带 `manual=1` 的拨号。对端用户点「连接」必须先走 `POST /link/request`，本机
/// 用户在通知里点「接受」后 [`crate::link::accept`] 会撤销暂停并回 200，对端才拨号。
/// `manual=1` 仍由老版本客户端携带（也继续发给老版本对端），但本端不再用它绕过确认制。
async fn events_ws_handler(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Query(params): Query<HashMap<String, String>>,
    ws: WebSocketUpgrade,
) -> Response {
    let token = params.get("token").cloned().unwrap_or_default();
    // 拨号方的服务端口（`net::peer_ws_url` 带上来的）。IP 只能取这条连接的 TCP 来源，
    // 端口只能由对端自报 —— 两者合起来才是"本机现在怎么拨它"。老版本不带，回落成
    // 地址簿里记着的旧端口（`AppState::learn_link_endpoint`）。
    let listen_port = params
        .get("port")
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p != 0)
        .unwrap_or(0);

    // 拉黑设备的旧 token 已经不在凭据库，但在黑名单里留着哈希：按「本机离线」503
    // 处理，让对端保持「已配对 · 离线」，而不是把 WS 拒绝成 401/403（那会变成需配对）。
    if let Some(peer_id) = state.blocked_peer_for_identity(Some(&token), None) {
        info!(%peer_id, "WS upgrade refused: blocked peer presented as offline");
        return (StatusCode::SERVICE_UNAVAILABLE, "Offline").into_response();
    }
    // 必须能反解出身份才放行。这里**没有**"本机一台设备都没配对就放行"的 P0 后门：
    // 那会让一个刚被解除配对的对端拿旧 token 连上、还被登记成本机的 "self" ——
    // 对端显示"长连接"，本机却把它当"未绑定"，共享可见性也全乱。
    let peer_id = match ws::session::peer_id_from_token(&state, &token) {
        Some(peer_id) => peer_id,
        None => {
            info!("WS upgrade refused: unknown or revoked token");
            return (StatusCode::UNAUTHORIZED, "Invalid token").into_response();
        }
    };

    if state.is_blocked(&peer_id) {
        info!(%peer_id, "WS upgrade refused: blocked peer presented as offline");
        return (StatusCode::SERVICE_UNAVAILABLE, "Offline").into_response();
    }

    if state.ws.is_paused(&peer_id) {
        info!(%peer_id, "link refused: locally paused (需本机用户通过连接请求确认)");
        return (StatusCode::FORBIDDEN, "Paused").into_response();
    }

    ws.on_upgrade(move |socket| async move {
        ws::session::run_inbound_session(state, peer_id, addr, listen_port, socket).await;
    })
    .into_response()
}

// The auth module needs `credential` — declared at the top of this file.

// ---------------------------------------------------------------------------
// Server lifecycle (unchanged from P0)
// ---------------------------------------------------------------------------

/// 起监听。**真实用法**：绑 `0.0.0.0` —— 对端要能拨进来。
pub async fn start_server(state: Arc<AppState>, base_port: u16) -> Result<u16, String> {
    // 测量模式强制只绑回环：资源采样脚本不应把临时实例暴露到局域网。
    if crate::config::measure_mode() {
        return start_server_at(state, base_port, IpAddr::V4(Ipv4Addr::LOCALHOST)).await;
    }
    start_server_at(state, base_port, IpAddr::V4(Ipv4Addr::UNSPECIFIED)).await
}

/// **测试**用的监听入口：只绑回环。
///
/// 为什么要有它：测试实例的配置来自 `Config::default()`（设备名 = `%COMPUTERNAME%`、设备
/// id 每次新取，见 `config::test_config`）。绑 `0.0.0.0` 时，一套 `cargo test` 下来局域网
/// 上会短时间冒出一串**与本机同名、id 各不同**的设备；对端每轮探活问到这些地址，判据是
/// "这个地址上换了设备"，于是它地址簿里那一行被作废、界面写「地址未知」（真机反馈：一台
/// 设备上冒出一屏同名设备）。测试从来只拨 `127.0.0.1`，绑回环就够 —— 顺带把测试实例从
/// 局域网上摘干净。
///
/// 例外只有一类：需要模拟"**来自另一台设备**"的请求的用例（它们拨本机的内网地址，绕开
/// "回环 = 本机 UI"的免鉴权分支，见 `local_lan_ip`）—— 那些服务器必须绑 `0.0.0.0`，
/// 仍用 `start_server`；它们的身份同样走 `config::test_config`，不会与真机撞名。
pub async fn start_server_loopback(state: Arc<AppState>, base_port: u16) -> Result<u16, String> {
    start_server_at(state, base_port, IpAddr::V4(Ipv4Addr::LOCALHOST)).await
}

async fn start_server_at(state: Arc<AppState>, base_port: u16, ip: IpAddr) -> Result<u16, String> {
    let app = build_router(state.clone());
    // 监听方向要一份 TLS 配置：没有身份就没有加密，宁可就起不来。
    let identity = crate::net::load_or_create_identity()?;
    let tls = crate::net::server_config(&identity);

    // `saturating_add`：`base_port` 是 u16（配置里手写成 65530 也合法），`+ 10` 会溢出 panic
    // —— 而这条路径是"启动监听"，panic 等于应用起不来。溢出时退化成"只试到 65535"。
    let last = base_port.saturating_add(10);
    for port in base_port..=last {
        let addr = SocketAddr::new(ip, port);
        match TcpListener::bind(addr).await {
            Ok(listener) => {
                let (tx, rx) = oneshot::channel::<()>();
                *state.server_shutdown.lock() = Some(tx);

                let task_handle: tokio::task::JoinHandle<()> = tokio::spawn(async move {
                    // 自己跑 accept 循环（`net::serve`）：这个端口上要同时接两种连接 ——
                    // 对端走 TLS，明文只留给回环（本机 UI 自验、BC 的 WebDAV 入口）。
                    // `axum::serve` 只能整条监听都是同一种，所以这里换成手写的那个。
                    crate::net::serve(listener, app, tls, async {
                        rx.await.ok();
                    })
                    .await;
                });
                *state.server_task.lock() = Some(task_handle);

                state
                    .server_port
                    .store(port, std::sync::atomic::Ordering::SeqCst);
                info!(port, "HTTP server started");
                return Ok(port);
            }
            Err(e) if port < last => {
                // 端口顺延是正常回退（另一份实例/别的程序占着），最终绑定成功仍记 INFO；
                // 只有全部端口都失败才会返回 Err。别把这种重试记成 ERROR。
                warn!(port, "port busy, trying next: {e}");
                continue;
            }
            Err(e) => {
                return Err(format!("端口 {base_port}~{last} 均被占用: {e}"));
            }
        }
    }
    Err("unreachable port probe logic".into())
}

pub async fn stop_server(state: &AppState) {
    let tx = state.server_shutdown.lock().take();
    if let Some(tx) = tx {
        let _ = tx.send(());
    }
    let handle = state.server_task.lock().take();
    if let Some(h) = handle {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), h).await;
    }
    state
        .server_port
        .store(0, std::sync::atomic::Ordering::SeqCst);
    info!("HTTP server stopped");
}

pub async fn ensure_server(state: Arc<AppState>) -> Result<u16, String> {
    let current_port = state.server_port.load(std::sync::atomic::Ordering::SeqCst);
    let base_port = state.config.lock().port;

    if current_port == 0 || current_port < base_port || current_port > base_port.saturating_add(10)
    {
        if current_port != 0 {
            stop_server(&state).await;
        }
        start_server(state, base_port).await
    } else {
        Ok(current_port)
    }
}

// Existing test module — kept for reference.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{test_config, ShareItem};
    use crate::state::AppState;
    use reqwest::StatusCode;

    fn temp_share_dir() -> crate::test_support::TestDir {
        let dir = crate::test_support::TestDir::new("test");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("hello.txt"), b"hello world").unwrap();
        std::fs::write(dir.join("sub").join("nested.txt"), b"nested content").unwrap();
        dir
    }

    fn make_state(root: impl AsRef<std::path::Path>) -> Arc<AppState> {
        // 身份走 `test_config`：`Config::default()` 的设备名就是本机名（见那一份说明）。
        let mut config = test_config();
        let share = ShareItem::new(root.as_ref().to_path_buf());
        config.shares.push(share);
        let cfg = crate::test_support::TestFile::new("test_config", "config.toml");
        let state = AppState::new(config, cfg.pathbuf());
        state.hold_test_dir(cfg.guard());
        Arc::new(state)
    }

    async fn start_test_server() -> (Arc<AppState>, u16, crate::test_support::TestDir) {
        let root = temp_share_dir();
        let state = make_state(root.clone());
        let port = start_server_loopback(state.clone(), 3990)
            .await
            .expect("server start");
        (state, port, root)
    }

    #[tokio::test]
    async fn tree_lists_one_level() {
        let (_state, port, root) = start_test_server().await;
        let share_id = _state.config.lock().shares[0].id.clone();

        let resp = reqwest::get(format!(
            "http://127.0.0.1:{port}/tree?share={share_id}&path="
        ))
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json: serde_json::Value = resp.json().await.unwrap();
        let entries = json["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2, "root should contain hello.txt and sub");
        let names: Vec<&str> = entries
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"hello.txt"));
        assert!(names.contains(&"sub"));

        let resp = reqwest::get(format!(
            "http://127.0.0.1:{port}/tree?share={share_id}&path=sub"
        ))
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json: serde_json::Value = resp.json().await.unwrap();
        let entries = json["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["name"], "nested.txt");
        assert_eq!(entries[0]["isDir"], false);

        stop_server(&_state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn tree_rejects_path_traversal() {
        let (_state, port, root) = start_test_server().await;
        let share_id = _state.config.lock().shares[0].id.clone();

        let resp = reqwest::get(format!(
            "http://127.0.0.1:{port}/tree?share={share_id}&path=..%2F.."
        ))
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        stop_server(&_state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn file_reads_with_offset_and_len() {
        let (_state, port, root) = start_test_server().await;
        let share_id = _state.config.lock().shares[0].id.clone();

        let resp = reqwest::get(format!(
            "http://127.0.0.1:{port}/file?share={share_id}&path=hello.txt"
        ))
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.bytes().await.unwrap();
        assert_eq!(body.as_ref(), b"hello world");

        let resp = reqwest::get(format!(
            "http://127.0.0.1:{port}/file?share={share_id}&path=hello.txt&offset=6&len=5"
        ))
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.bytes().await.unwrap();
        assert_eq!(body.as_ref(), b"world");

        let resp = reqwest::get(format!(
            "http://127.0.0.1:{port}/file?share={share_id}&path=hello.txt&offset=999"
        ))
        .await
        .unwrap();
        // 越过 EOF 必须是明确错误：回 200 空包会被下载端当成 EOF，把截断文件当成功发布。
        assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);

        let resp = reqwest::get(format!(
            "http://127.0.0.1:{port}/file?share=nonexistent&path=hello.txt"
        ))
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        stop_server(&_state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn shares_endpoint_lists_shares_over_loopback() {
        let (_state, port, root) = start_test_server().await;

        let resp = reqwest::get(format!("http://127.0.0.1:{port}/shares"))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json: serde_json::Value = resp.json().await.unwrap();
        let items = json["shares"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["isDir"], true);
        assert_eq!(items[0]["available"], true);
        // 卡片副标题那两个数：目录给**直接**子项数（fixture 是 `hello.txt` + `sub` 两项 ——
        // 递归数会得到 3，这个断言就是为了挡住"顺手递归"），大小则不给（那要遍历整棵树）。
        assert_eq!(items[0]["itemCount"], 2);
        assert_eq!(items[0]["size"], serde_json::Value::Null);
        assert!(
            items[0].get("path").is_none(),
            "本机绝对路径不下发：本机 UI 走 list_shares 命令，对端只要 name/isDir"
        );

        stop_server(&_state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn port_probing_bumps_to_free_port() {
        let root = temp_share_dir();
        let state = make_state(root.clone());

        let occupied = std::net::TcpListener::bind("127.0.0.1:3995").unwrap();
        let port = start_server_loopback(state.clone(), 3990)
            .await
            .expect("server start");
        assert!(
            port >= 3990 && port <= 3995,
            "should probe within range, got {port}"
        );
        let _ = occupied;

        stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// 公开路由的请求体空闲超时：发完头之后挂在 body 半路的请求必须被收尾，不能永久
    /// 占着连接名额。这里用 150ms 的测试值跑**同一份路由装配**（`build_router_with_body_idle_timeout`），
    /// 证明 layer 确实挂在公开面上、且错误在提取阶段就回来（400），不会进 handler。
    #[tokio::test]
    async fn a_stalled_public_body_is_cut_off() {
        use axum::body::Body;
        use futures_util::StreamExt;
        use tower::ServiceExt;

        let root = temp_share_dir();
        let state = make_state(root.clone());
        let app = build_router_with_body_idle_timeout(state, Duration::from_millis(150));

        // 先给一个字节（提取器开始读），之后永远没有下一块 —— 模拟"发完头就挂住"。
        let stalled = futures_util::stream::once(async {
            Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"{"))
        })
        .chain(futures_util::stream::pending());
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/pair/hello")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                [127, 0, 0, 1],
                50001,
            ))))
            .body(Body::from_stream(stalled))
            .unwrap();

        let resp = tokio::time::timeout(Duration::from_secs(10), app.oneshot(req))
            .await
            .expect("body 停住超过阈值必须收尾，不能永久占着连接")
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "提取器拿到 body 错误 → 400；重点是它回来了"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 回环免认证**只给本机自己的界面**：带外来 Origin 的回环请求要凭据（P1-3）。
    ///
    /// 否则任何网页都能无凭据读走 /shares、/file（`access-control-allow-origin: *` 还会
    /// 把响应交给它），甚至用 PUT/DELETE /dav 改写共享文件。
    #[tokio::test]
    async fn loopback_needs_no_token_but_a_foreign_origin_does() {
        let (state, port, root) = start_test_server().await;
        let url = format!("http://127.0.0.1:{port}/shares");
        let client = reqwest::Client::new();

        // ① 无 Origin（curl / 本机进程 / Rust 侧 loopback 调用）：照旧免认证。
        let bare = client.get(&url).send().await.unwrap();
        assert_eq!(bare.status(), StatusCode::OK, "本机 UI 的那条路不能变");

        // ② 本机自己的来源：放行，且 CORS 只回给这个来源（不再是 `*`）。
        let ours = client
            .get(&url)
            .header(axum::http::header::ORIGIN, "http://localhost:1420")
            .send()
            .await
            .unwrap();
        assert_eq!(ours.status(), StatusCode::OK);
        assert_eq!(
            ours.headers()
                .get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("http://localhost:1420"),
            "只回白名单里的那个来源，不能是 *"
        );

        // ③ 外来网页的来源：不再算"本机 UI" → 要凭据（401），CORS 也不给它放行头。
        let foreign = client
            .get(&url)
            .header(axum::http::header::ORIGIN, "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(
            foreign.status(),
            StatusCode::UNAUTHORIZED,
            "网页从回环发起的请求必须出示凭据"
        );
        assert!(
            foreign
                .headers()
                .get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .is_none(),
            "外来来源不该拿到 CORS 放行头"
        );

        stop_server(&state).await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn share_relative_paths_reject_absolute_unc_and_parent_segments() {
        for ok in ["", "a.txt", "sub/a.txt", "sub//a.txt", "./a.txt", "中文 文件.txt"] {
            assert!(safe_relative_share_path(ok), "正常相对路径不能误伤: {ok:?}");
        }
        for bad in ["/etc/passwd", "..", "../a", "a/../../b", "a\0b"] {
            assert!(!safe_relative_share_path(bad), "必须拒绝: {bad:?}");
        }
        #[cfg(windows)]
        {
            for bad in [
                r"C:\Windows\Temp\pwn.exe",
                r"C:foo",
                r"\\server\share\pwn.exe",
                r"\Windows",
                r"a:b",
                r"a/.. /b",
                r"CON",
                r"sub/NUL.txt",
            ] {
                assert!(!safe_relative_share_path(bad), "必须拒绝: {bad:?}");
            }
            for ok in [r"sub\a.txt", r"a\b"] {
                assert!(safe_relative_share_path(ok), "Windows 反斜杠相对路径应允许");
            }
        }
        #[cfg(unix)]
        {
            for ok in ["12:30.log", r"a\b", "C:foo"] {
                assert!(safe_relative_share_path(ok), "Unix 合法名字不能误伤: {ok:?}");
            }
        }
    }

    #[test]
    fn hidden_path_policy_defaults_to_hidden_and_can_be_enabled_per_share() {
        assert!(is_hidden_component(".env"));
        assert!(is_hidden_component(".git"));
        assert!(!is_hidden_component("README.md"));

        for root in ["", ".", "./"] {
            assert!(
                !share_path_has_hidden_component(root),
                "根路径不应被当成隐藏: {root:?}"
            );
        }
        assert!(share_path_has_hidden_component("sub/../x"));
        assert!(share_path_has_hidden_component(".env"));
        assert!(share_path_has_hidden_component("project/.git/config"));
        assert!(share_path_has_hidden_component(r"project\.git\config"));
        assert!(!share_path_has_hidden_component("project/visible.txt"));

        assert!(share_rel_path_visible("visible.txt", false));
        assert!(!share_rel_path_visible(".env", false));
        assert!(!share_rel_path_visible("project/.git/config", false));
        assert!(share_rel_path_visible(".env", true));
        assert!(share_rel_path_visible("project/.git/config", true));
        assert!(!share_rel_path_visible("../outside", true), "隐藏开关不能关闭路径语法检查");
        for temp in [
            ".orbdrop-put-x.part",
            "project/f.orbdrop-part",
            "project/f.orbdrop-old-1",
            "project/f.orbdrop-replace-1",
            ".orbdrop-corrupt-1",
        ] {
            assert!(share_path_has_internal_temp_component(temp), "{temp}");
            assert!(
                !share_rel_path_visible(temp, true),
                "内部临时文件即使开了包含隐藏文件也不能暴露: {temp}"
            );
        }
    }

    #[test]
    fn only_local_origins_are_trusted() {
        for ok in [
            "http://localhost:1420",
            "tauri://localhost",
            "http://tauri.localhost",
            "https://tauri.localhost",
            "http://127.0.0.1:3890",
            "http://[::1]:3890",
        ] {
            assert!(is_trusted_origin(ok), "{ok} 应当被信任");
        }
        for bad in [
            "https://evil.example",
            "http://evil.example:1420",
            "https://localhost.evil.example",
            "null",
            "",
            "http://192.168.1.5:1420",
        ] {
            assert!(!is_trusted_origin(bad), "{bad} 不该被信任");
        }
    }

    /// LocalSend 路由的最小冒烟：info 能回本机信息，register 能把对端登记进 LocalSend 表。
    /// 走回环明文（`net::serve` 只对回环放行明文），与现有 HTTP 测试同一套。
    #[tokio::test]
    async fn localsend_info_and_register_are_mounted() {
        let mut config = test_config();
        config.localsend_enabled = true;
        let name = config.device_name.clone();
        let cfg = crate::test_support::TestFile::new("ls_cfg", "config.toml");
        let state = Arc::new(AppState::new(config, cfg.pathbuf()));
        let port = start_server_loopback(state.clone(), 4390)
            .await
            .expect("server start");

        let info: serde_json::Value = reqwest::get(format!(
            "http://127.0.0.1:{port}/api/localsend/v2/info"
        ))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        assert_eq!(info["alias"], name);
        let own_fp = info["fingerprint"].as_str().unwrap_or_default();
        assert!(!own_fp.is_empty());
        // 对端自报的指纹必须**与本机不同**：和本机相同会命中 `register` 的
        // 「来自本机自身，忽略登记」那道闸（同机第三方 LocalSend 拨回自己），
        // 于是这一行永远不会出现 —— 测的就不是"登记"这条路径了。
        let peer_fp = "0123456789abcdef".repeat(4);
        assert_ne!(peer_fp, own_fp.to_ascii_lowercase());

        let resp = reqwest::Client::new()
            .post(format!(
                "http://127.0.0.1:{port}/api/localsend/v2/register"
            ))
            .json(&serde_json::json!({
                "alias": "LocalSend Peer",
                "version": "2.2",
                "deviceModel": "Test",
                "deviceType": "desktop",
                "fingerprint": peer_fp,
                "port": 53317,
                "protocol": "https",
                "download": false,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let id = crate::localsend::id_for_fingerprint(&peer_fp);
        let peer = state.localsend.get(&id).expect("注册后应出现 LocalSend 行");
        assert_eq!(peer.alias, "LocalSend Peer");
        assert_eq!(peer.port, 53317);

        stop_server(&state).await;
    }

    /// 开关关闭时 LocalSend 路由必须是 404，而不是把参数错误/401 暴露出去。
    #[tokio::test]
    async fn localsend_routes_are_404_when_disabled() {
        let root = temp_share_dir();
        let state = make_state(root.clone());
        let port = start_server_loopback(state.clone(), 4395)
            .await
            .expect("server start");
        let resp = reqwest::get(format!(
            "http://127.0.0.1:{port}/api/localsend/v2/info"
        ))
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }

    /// 一次完整的 LocalSend 上传：prepare-upload（等 UI 同意）→ upload → 落盘。
    /// 用回环明文（同一套公开路由），证明会话、token、流式写盘这条链路是通的。
    #[tokio::test]
    async fn localsend_prepare_upload_round_trip() {
        let download = crate::test_support::TestDir::new("ls_dl");
        std::fs::create_dir_all(&download).unwrap();
        let mut config = test_config();
        config.localsend_enabled = true;
        config.download_dir = download.pathbuf();
        config.device_subdir = false;
        let cfg = crate::test_support::TestFile::new("ls_cfg", "config.toml");
        let state = Arc::new(AppState::new(config, cfg.pathbuf()));
        let port = start_server_loopback(state.clone(), 4391)
            .await
            .expect("server start");

        // 没有 UI：轮询 pending，像用户点「接收」一样放行。
        let accept_state = state.clone();
        let accept = tokio::spawn(async move {
            for _ in 0..100 {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let invite = accept_state
                    .localsend
                    .sessions
                    .pending
                    .lock()
                    .keys()
                    .next()
                    .cloned();
                if let Some(id) = invite {
                    let _ = accept_state
                        .localsend
                        .sessions
                        .accept_pending(&accept_state, &id, None);
                    return;
                }
            }
        });

        let client = reqwest::Client::new();
        let resp = client
            .post(format!(
                "http://127.0.0.1:{port}/api/localsend/v2/prepare-upload"
            ))
            .json(&serde_json::json!({
                "info": {
                    "alias": "LocalSend Test",
                    "version": "2.2",
                    "deviceModel": "Test",
                    "deviceType": "desktop",
                    "fingerprint": "00112233445566778899aabbccddeeff",
                    "port": 53317,
                    "protocol": "https",
                    "download": false,
                },
                "files": {
                    "f1": {
                        "id": "f1",
                        "fileName": "hello.txt",
                        "size": 5,
                        "fileType": "text/plain",
                    }
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = resp.json().await.unwrap();
        let session = body["sessionId"].as_str().unwrap();
        let token = body["files"]["f1"].as_str().unwrap();

        let up = client
            .post(format!(
                "http://127.0.0.1:{port}/api/localsend/v2/upload?sessionId={session}&fileId=f1&token={token}"
            ))
            .body("hello")
            .send()
            .await
            .unwrap();
        assert_eq!(up.status(), StatusCode::OK);
        let saved = download.join("hello.txt");
        assert_eq!(std::fs::read(&saved).unwrap(), b"hello");

        let _ = accept.await;
        stop_server(&state).await;
        let _ = std::fs::remove_dir_all(download);
    }

    /// 文本消息**始终自动落进会话**：不建 pending、不需要用户点接收。
    #[tokio::test]
    async fn localsend_auto_accepts_text_into_the_conversation() {
        let dir = crate::test_support::TestDir::new("ls_text");
        std::fs::create_dir_all(&dir).unwrap();
        let mut config = test_config();
        config.localsend_enabled = true;
        config.download_dir = dir.join("downloads");
        config.device_subdir = false;
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));
        let port = start_server_loopback(state.clone(), 4402)
            .await
            .expect("server start");

        let fingerprint = "ab".repeat(32);
        let client = reqwest::Client::new();
        let resp = client
            .post(format!(
                "http://127.0.0.1:{port}/api/localsend/v2/prepare-upload"
            ))
            .json(&serde_json::json!({
                "info": {
                    "alias": "LocalSend Text",
                    "version": "2.2",
                    "deviceModel": "Test",
                    "deviceType": "desktop",
                    "fingerprint": fingerprint,
                    "port": 53317,
                    "protocol": "https",
                    "download": false,
                },
                "files": {
                    "f1": {
                        "id": "f1",
                        "fileName": "message.txt",
                        "size": 5,
                        "fileType": "text/plain",
                        "preview": "你好",
                    }
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert!(
            state.localsend.sessions.pending.lock().is_empty(),
            "自动接收的文本不应留下 pending 邀请"
        );

        let peer_id = crate::localsend::id_for_fingerprint(&fingerprint);
        let convo = state
            .chat
            .snapshot()
            .convos
            .into_iter()
            .find(|c| c.peer_id == peer_id)
            .expect("文本消息应落进会话");
        assert_eq!(convo.messages.len(), 1);
        assert_eq!(convo.messages[0].text, "你好");
        assert!(!convo.messages[0].from_me);

        stop_server(&state).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 整批图片自动接收：返回上传 token，收完后落成图片消息（不是文件卡）。
    #[tokio::test]
    async fn localsend_auto_accepts_images_as_messages() {
        let dir = crate::test_support::TestDir::new("ls_img");
        std::fs::create_dir_all(&dir).unwrap();
        let mut config = test_config();
        config.localsend_enabled = true;
        config.download_dir = dir.join("downloads");
        config.device_subdir = false;
        let state = Arc::new(AppState::new(config, dir.join("config.toml")));
        let port = start_server_loopback(state.clone(), 4403)
            .await
            .expect("server start");

        let fingerprint = "cd".repeat(32);
        let image = b"fake-png-bytes";
        let client = reqwest::Client::new();
        let resp = client
            .post(format!(
                "http://127.0.0.1:{port}/api/localsend/v2/prepare-upload"
            ))
            .json(&serde_json::json!({
                "info": {
                    "alias": "LocalSend Image",
                    "version": "2.2",
                    "deviceModel": "Test",
                    "deviceType": "desktop",
                    "fingerprint": fingerprint,
                    "port": 53317,
                    "protocol": "https",
                    "download": false,
                },
                "files": {
                    "f1": {
                        "id": "f1",
                        "fileName": "photo.png",
                        "size": image.len(),
                        "fileType": "image/png",
                    }
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = resp.json().await.unwrap();
        let session = body["sessionId"].as_str().unwrap();
        let token = body["files"]["f1"].as_str().unwrap();

        let up = client
            .post(format!(
                "http://127.0.0.1:{port}/api/localsend/v2/upload?sessionId={session}&fileId=f1&token={token}"
            ))
            .body(image.to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(up.status(), StatusCode::OK);

        let peer_id = crate::localsend::id_for_fingerprint(&fingerprint);
        let convo = state
            .chat
            .snapshot()
            .convos
            .into_iter()
            .find(|c| c.peer_id == peer_id)
            .expect("图片应落进会话");
        assert_eq!(convo.messages.len(), 1);
        assert!(convo.messages[0].image);
        assert_eq!(convo.messages[0].name, "photo.png");
        assert!(!convo.messages[0].path.is_empty(), "图片内容应已落到 blobs");
        assert!(
            !dir.join("downloads").join("photo.png").exists(),
            "自动接收的图片不应落进下载目录"
        );

        stop_server(&state).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 第三方实现的入站请求：没有客户端证书，自报的又是设备 UUID。若这台设备已经通过
    /// 公告登记过（同一 `ip:port`），会话必须归到那一行，而不是再造一个以来源 IP 为
    /// id 的“第二台设备”。
    #[tokio::test]
    async fn localsend_inbound_identity_reuses_the_discovered_endpoint() {
        let download = crate::test_support::TestDir::new("ls_id");
        std::fs::create_dir_all(&download).unwrap();
        let mut config = test_config();
        config.localsend_enabled = true;
        config.download_dir = download.pathbuf();
        config.device_subdir = false;
        let cfg = crate::test_support::TestFile::new("ls_id_cfg", "config.toml");
        let state = Arc::new(AppState::new(config, cfg.pathbuf()));
        let port = start_server_loopback(state.clone(), 4397)
            .await
            .expect("server start");

        // 公告登记出来的那一行（发现阶段已经学到证书指纹）。
        let cert = "ab".repeat(32);
        let id = crate::localsend::id_for_fingerprint(&cert);
        state
            .localsend
            .upsert(crate::localsend::LocalSendPeer {
                id: id.clone(),
                fingerprint: cert.clone(),
                alias: "D0622-localsend".to_string(),
                device_model: Some("Windows".to_string()),
                device_type: Some("desktop".to_string()),
                ip: "127.0.0.1".to_string(),
                port: 53317,
                protocol: "https".to_string(),
                download: false,
                online: true,
                seen_at: std::time::Instant::now(),
                last_seen: std::time::Instant::now(),
                certified: true,
            });

        let accept_state = state.clone();
        let accept = tokio::spawn(async move {
            for _ in 0..100 {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let invite = accept_state
                    .localsend
                    .sessions
                    .pending
                    .lock()
                    .keys()
                    .next()
                    .cloned();
                if let Some(invite_id) = invite {
                    let _ = accept_state
                        .localsend
                        .sessions
                        .accept_pending(&accept_state, &invite_id, None);
                    return;
                }
            }
        });

        let resp = reqwest::Client::new()
            .post(format!(
                "http://127.0.0.1:{port}/api/localsend/v2/prepare-upload"
            ))
            .json(&serde_json::json!({
                "info": {
                    "alias": "D0622-localsend",
                    "version": "2.1",
                    "deviceModel": "Windows",
                    "deviceType": "desktop",
                    "fingerprint": "e44e30d3-4553-4d9e-bdc1-c14b6b384f75",
                    "port": 53317,
                    "protocol": "https",
                    "download": false,
                },
                "files": {
                    "f1": {
                        "id": "f1",
                        "fileName": "hello.txt",
                        "size": 5,
                        "fileType": ".txt",
                    }
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        assert!(
            state.localsend.get(&id).is_some(),
            "会话应归到公告登记的那一行"
        );
        assert!(
            state
                .localsend
                .get(&crate::localsend::id_for_fingerprint("127.0.0.1"))
                .is_none(),
            "不应多出一条以来源 IP 为 id 的设备"
        );

        let _ = accept.await;
        stop_server(&state).await;
        let _ = std::fs::remove_dir_all(download);
    }

    /// 出站：`push_paths` 选中一个 LocalSend 目标 → 客户端 prepare/upload → 对端落盘。
    /// 两个 `AppState` 在同一进程里，接收端仍走真实的 HTTPS 服务与同一套会话/token。
    #[tokio::test]
    async fn localsend_outbound_round_trip() {
        let download = crate::test_support::TestDir::new("ls_out");
        let src_dir = crate::test_support::TestDir::new("ls_src");
        std::fs::create_dir_all(&download).unwrap();
        std::fs::create_dir_all(&src_dir).unwrap();
        let src = src_dir.join("hello.txt");
        std::fs::write(&src, b"world").unwrap();

        let mut rcfg = test_config();
        rcfg.localsend_enabled = true;
        rcfg.download_dir = download.pathbuf();
        rcfg.device_subdir = false;
        let rcfg_file = crate::test_support::TestFile::new("ls_rcv_cfg", "config.toml");
        let receiver = Arc::new(AppState::new(rcfg, rcfg_file.pathbuf()));
        let rport = start_server_loopback(receiver.clone(), 4392)
            .await
            .expect("receiver server start");

        let mut scfg = test_config();
        scfg.localsend_enabled = true;
        let scfg_file = crate::test_support::TestFile::new("ls_snd_cfg", "config.toml");
        let sender = Arc::new(AppState::new(scfg, scfg_file.pathbuf()));

        // 同一进程共用 identity.pem：指纹一致；这里只手动塞一条“对端”行，不经过发现。
        let fp = crate::net::local_fingerprint().unwrap().to_ascii_lowercase();
        let peer = crate::localsend::LocalSendPeer {
            id: crate::localsend::id_for_fingerprint(&fp),
            fingerprint: fp,
            alias: "LocalSend Receiver".to_string(),
            device_model: Some("Test".to_string()),
            device_type: Some("desktop".to_string()),
            ip: "127.0.0.1".to_string(),
            port: rport,
            protocol: "https".to_string(),
            download: false,
            online: true,
            seen_at: std::time::Instant::now(),
            last_seen: std::time::Instant::now(),
            certified: true,
        };
        let peer_id = peer.id.clone();
        sender.localsend.upsert(peer);

        // 接收端没有 UI：像用户点「接收」一样轮询放行。
        let accept_state = receiver.clone();
        let accept = tokio::spawn(async move {
            for _ in 0..200 {
                tokio::time::sleep(Duration::from_millis(25)).await;
                let invite = accept_state
                    .localsend
                    .sessions
                    .pending
                    .lock()
                    .keys()
                    .next()
                    .cloned();
                if let Some(id) = invite {
                    let _ = accept_state
                        .localsend
                        .sessions
                        .accept_pending(&accept_state, &id, None);
                    return;
                }
            }
        });

        let batch = crate::transfer::push_paths(
            sender.clone(),
            vec![src.to_string_lossy().into_owned()],
            vec![peer_id],
            None,
            None,
            false,
            false,
        )
        .await
        .expect("push_paths");
        let mut done = false;
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if let Some(view) = sender.push.batch_snapshot(&batch.batch_id) {
                if view.waiting == 0 {
                    done = view.targets.iter().any(|t| t.state == "done");
                    break;
                }
            }
        }
        assert!(done, "LocalSend 出站应走到 done");
        assert_eq!(std::fs::read(download.join("hello.txt")).unwrap(), b"world");

        let _ = accept.await;
        stop_server(&receiver).await;
        let _ = std::fs::remove_dir_all(download);
        let _ = std::fs::remove_dir_all(src_dir);
    }

    /// 出站文本：官方形状（`preview`）→ 接收端自动接收并落进会话。
    #[tokio::test]
    async fn localsend_outbound_text_uses_preview_and_lands_in_the_conversation() {
        let dir = crate::test_support::TestDir::new("ls_txt");
        std::fs::create_dir_all(&dir).unwrap();
        let mut rcfg = test_config();
        rcfg.localsend_enabled = true;
        rcfg.download_dir = dir.join("downloads");
        rcfg.device_subdir = false;
        let receiver = Arc::new(AppState::new(rcfg, dir.join("receiver.toml")));
        let rport = start_server_loopback(receiver.clone(), 4404)
            .await
            .expect("receiver server start");

        let mut scfg = test_config();
        scfg.localsend_enabled = true;
        let sender = Arc::new(AppState::new(scfg, dir.join("sender.toml")));

        let fp = crate::net::local_fingerprint().unwrap().to_ascii_lowercase();
        let peer = crate::localsend::LocalSendPeer {
            id: crate::localsend::id_for_fingerprint(&fp),
            fingerprint: fp.clone(),
            alias: "LocalSend Receiver".to_string(),
            device_model: Some("Test".to_string()),
            device_type: Some("desktop".to_string()),
            ip: "127.0.0.1".to_string(),
            port: rport,
            protocol: "https".to_string(),
            download: false,
            online: true,
            seen_at: std::time::Instant::now(),
            last_seen: std::time::Instant::now(),
            certified: true,
        };

        crate::localsend::client::send_text(&sender, &peer, "hello over preview")
            .await
            .expect("send_text");

        let peer_id = crate::localsend::id_for_fingerprint(&fp);
        let convo = receiver
            .chat
            .snapshot()
            .convos
            .into_iter()
            .find(|c| c.peer_id == peer_id)
            .expect("接收端应落一条 LocalSend 文本");
        assert_eq!(convo.messages.len(), 1);
        assert_eq!(convo.messages[0].text, "hello over preview");

        stop_server(&receiver).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 连续发多条文本：出站 lane 必须按用户顺序、一条一条跑。
    ///
    /// 文本现在始终自动接收（没有「先同意」那一档），不再靠接收端的单会话槽串行；
    /// 这里直接盯 lane：同一台设备的 job 不重叠，接收端看到的顺序与发送顺序一致。
    #[tokio::test]
    async fn localsend_outbound_text_is_serialized_per_peer() {
        let dir = crate::test_support::TestDir::new("ls_serial");
        std::fs::create_dir_all(&dir).unwrap();
        let mut rcfg = test_config();
        rcfg.localsend_enabled = true;
        rcfg.download_dir = dir.join("downloads");
        rcfg.device_subdir = false;
        let receiver = Arc::new(AppState::new(rcfg, dir.join("receiver.toml")));
        let rport = start_server_loopback(receiver.clone(), 4406)
            .await
            .expect("receiver server start");

        let mut scfg = test_config();
        scfg.localsend_enabled = true;
        let sender = Arc::new(AppState::new(scfg, dir.join("sender.toml")));
        let fp = crate::net::local_fingerprint().unwrap().to_ascii_lowercase();
        let peer = crate::localsend::LocalSendPeer {
            id: crate::localsend::id_for_fingerprint(&fp),
            fingerprint: fp.clone(),
            alias: "LocalSend Receiver".to_string(),
            device_model: Some("Test".to_string()),
            device_type: Some("desktop".to_string()),
            ip: "127.0.0.1".to_string(),
            port: rport,
            protocol: "https".to_string(),
            download: false,
            online: true,
            seen_at: std::time::Instant::now(),
            last_seen: std::time::Instant::now(),
            certified: true,
        };

        let running = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let peak = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let outcomes = Arc::new(std::sync::Mutex::new(Vec::<Result<(), String>>::new()));
        let texts = ["one", "two", "three"];
        for text in texts {
            let job_state = sender.clone();
            let job_peer = peer.clone();
            let outcomes = outcomes.clone();
            let running = running.clone();
            let peak = peak.clone();
            sender.localsend.enqueue_outbound(
                &peer.id,
                Box::pin(async move {
                    use std::sync::atomic::Ordering;
                    let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    let outcome =
                        crate::localsend::client::send_text(&job_state, &job_peer, text).await;
                    running.fetch_sub(1, Ordering::SeqCst);
                    outcomes.lock().unwrap().push(outcome);
                }),
            );
        }

        let mut settled = false;
        for _ in 0..250 {
            if outcomes.lock().unwrap().len() == texts.len() {
                settled = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(settled, "三条文本都应在 lane 上收尾");

        let outcomes = outcomes.lock().unwrap();
        assert_eq!(outcomes.len(), texts.len());
        for outcome in outcomes.iter() {
            assert!(outcome.is_ok(), "每条都应送达：{outcome:?}");
        }
        drop(outcomes);
        assert_eq!(
            peak.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "同一台设备的出站必须一条一条跑"
        );

        let peer_id = crate::localsend::id_for_fingerprint(&fp);
        let convo = receiver
            .chat
            .snapshot()
            .convos
            .into_iter()
            .find(|c| c.peer_id == peer_id)
            .expect("接收端应有会话");
        let got: Vec<&str> = convo
            .messages
            .iter()
            .map(|m| m.text.as_str())
            .collect();
        assert_eq!(got, texts, "接收端应看到与发送顺序一致的文本");

        stop_server(&receiver).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 出站图片：LocalSend 文件传输 → 接收端自动接收为图片消息（无文件卡）。
    #[tokio::test]
    async fn localsend_outbound_image_lands_as_an_image_message() {
        let dir = crate::test_support::TestDir::new("ls_oimg");
        std::fs::create_dir_all(&dir).unwrap();
        let mut rcfg = test_config();
        rcfg.localsend_enabled = true;
        rcfg.download_dir = dir.join("downloads");
        rcfg.device_subdir = false;
        let receiver = Arc::new(AppState::new(rcfg, dir.join("receiver.toml")));
        let rport = start_server_loopback(receiver.clone(), 4405)
            .await
            .expect("receiver server start");

        let mut scfg = test_config();
        scfg.localsend_enabled = true;
        let sender = Arc::new(AppState::new(scfg, dir.join("sender.toml")));
        let fp = crate::net::local_fingerprint().unwrap().to_ascii_lowercase();
        let peer = crate::localsend::LocalSendPeer {
            id: crate::localsend::id_for_fingerprint(&fp),
            fingerprint: fp.clone(),
            alias: "LocalSend Receiver".to_string(),
            device_model: Some("Test".to_string()),
            device_type: Some("desktop".to_string()),
            ip: "127.0.0.1".to_string(),
            port: rport,
            protocol: "https".to_string(),
            download: false,
            online: true,
            seen_at: std::time::Instant::now(),
            last_seen: std::time::Instant::now(),
            certified: true,
        };

        crate::localsend::client::send_image(&sender, &peer, "photo.png", b"fake-png")
            .await
            .expect("send_image");

        let peer_id = crate::localsend::id_for_fingerprint(&fp);
        let convo = receiver
            .chat
            .snapshot()
            .convos
            .into_iter()
            .find(|c| c.peer_id == peer_id)
            .expect("接收端应落一条 LocalSend 图片消息");
        assert_eq!(convo.messages.len(), 1);
        assert!(convo.messages[0].image);
        assert_eq!(convo.messages[0].name, "photo.png");
        assert!(!convo.messages[0].path.is_empty());

        stop_server(&receiver).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn public_window_rates_bypass_loopback_and_cap_lan_sources() {
        let ip: IpAddr = "203.0.113.201".parse().unwrap();
        assert!(allow_public_invite("127.0.0.1".parse().unwrap()));
        for _ in 0..30 {
            assert!(allow_public_invite(ip));
        }
        assert!(!allow_public_invite(ip), "第 31 次应被限流");
        assert!(
            allow_public_invite("127.0.0.1".parse().unwrap()),
            "回环本机/测试不受限"
        );
    }

    /// 回归：`/push/stream` 是逐块数据面，不能套 60 次/分钟的公开邀请限流。
    /// 旧实现第 61 次请求起返回 429，4 MiB 块正好在第 60 块（约 240 MiB）后卡死大文件传输。
    #[tokio::test]
    async fn push_stream_is_not_subject_to_the_public_invite_rate_limit() {
        use axum::body::Body;
        use tower::ServiceExt;

        let root = temp_share_dir();
        let state = make_state(root.clone());
        let app = build_router_with_body_idle_timeout(state, Duration::from_secs(5));
        let ip: IpAddr = "203.0.113.202".parse().unwrap();

        for n in 1..=70u16 {
            let req = axum::http::Request::builder()
                .method("POST")
                .uri("/push/stream")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .extension(axum::extract::ConnectInfo(SocketAddr::new(ip, 50_000 + n)))
                .body(Body::from("{}"))
                .unwrap();
            let resp = app.clone().oneshot(req).await.unwrap();
            assert_ne!(
                resp.status(),
                StatusCode::TOO_MANY_REQUESTS,
                "第 {n} 次 /push/stream 不该被邀请限流 429"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// 回归：正常并发（接收端上限 2 会话 × 8 worker = 16 路）的 `/push/stream` 不能因
    /// 并发闸只有 8 个许可而返回 429；独立许可池 64 路 + 等待语义下全部请求都应被受理
    /// （`{}` 是非法请求体 → 400，但绝不能是 429/503）。
    #[tokio::test]
    async fn push_stream_allows_sixteen_concurrent_chunk_requests_without_429() {
        use axum::body::Body;
        use tower::ServiceExt;

        let root = temp_share_dir();
        let state = make_state(root.clone());
        let app = build_router_with_body_idle_timeout(state, Duration::from_secs(5));
        let ip: IpAddr = "203.0.113.203".parse().unwrap();

        let mut handles = Vec::new();
        for n in 0..16u16 {
            let app = app.clone();
            handles.push(tokio::spawn(async move {
                let req = axum::http::Request::builder()
                    .method("POST")
                    .uri("/push/stream")
                    .header(axum::http::header::CONTENT_TYPE, "application/json")
                    .extension(axum::extract::ConnectInfo(SocketAddr::new(
                        ip,
                        51_000 + n,
                    )))
                    .body(Body::from("{}"))
                    .unwrap();
                let resp = app.oneshot(req).await.unwrap();
                (n, resp.status())
            }));
        }
        for h in handles {
            let (n, status) = h.await.unwrap();
            assert_ne!(
                status,
                StatusCode::TOO_MANY_REQUESTS,
                "第 {n} 路并发 /push/stream 不该返回 429"
            );
            assert_ne!(
                status,
                StatusCode::SERVICE_UNAVAILABLE,
                "正常并发下 /push/stream 不该被并发闸拒绝"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// F-71：拉黑后本机对旧 token 的入站请求按「本机离线」503，不暴露 401/403；
    /// 对端因此保持「已配对 · 离线」。解除拉黑后旧 token 再也认不出，`/pair/info`
    /// 恢复 200 且 pairedAs=null，对端自动降级为「需配对」。
    #[tokio::test]
    async fn blocked_peer_old_token_is_masked_as_offline_until_unblock() {
        let root = temp_share_dir();
        let state = make_state(root.clone());
        let token = "ab".repeat(32);
        let fp = "cd".repeat(32);
        crate::credential::set_peer_credential("blocked-peer", &token, &fp).unwrap();
        state.add_peer_book(crate::config::PeerDevice {
            id: "blocked-peer".into(),
            name: "手机".into(),
            ip: "10.0.0.9".into(),
            port: 3890,
            online: true,
            paired: true,
            ..Default::default()
        });
        crate::block_peer_impl(&state, "blocked-peer").expect("block");
        let port = start_server_loopback(state.clone(), 3991)
            .await
            .expect("server start");
        let client = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{port}");
        let info = format!("{base}/pair/info");

        assert_eq!(
            client
                .get(&info)
                .bearer_auth(&token)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "拉黑设备的探活必须伪装成本机离线 503，否则对端会判 token 失效"
        );
        assert_eq!(
            client.get(&info).send().await.unwrap().status(),
            StatusCode::OK,
            "其他设备仍应看到本机在线"
        );
        assert_eq!(
            client
                .get(format!("{base}/discover"))
                .bearer_auth(&token)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "拉黑设备的 /discover 同样按离线处理"
        );
        assert_eq!(
            client
                .get(format!("{base}/events?token={token}"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "拉黑设备的 WS 升级也按离线处理"
        );

        crate::unblock_peer_impl(&state, "blocked-peer").expect("unblock");
        let after = client
            .get(&info)
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(after.status(), StatusCode::OK, "解除拉黑后旧 token 不再被伪装");
        let body: serde_json::Value = after.json().await.unwrap();
        assert!(
            body["pairedAs"].is_null(),
            "对端问 /pair/info 得到 online + pairedAs=null，自动降级为未匹配"
        );

        stop_server(&state).await;
        let _ = std::fs::remove_dir_all(root);
    }
}
