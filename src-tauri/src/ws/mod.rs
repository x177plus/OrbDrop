pub mod events;
pub mod session;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use rand::Rng;
use serde::Serialize;
use tauri::Emitter;
use tokio::sync::{mpsc, Notify};
use tokio::time::interval;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, error, info, warn};

use crate::credential;
use crate::state::{AppState, LinkIntent};
use crate::ws::events::WsEvent;

// ---------------------------------------------------------------------------
// WS Manager
// ---------------------------------------------------------------------------

/// 出站事件队列的容量（**有界**，两条会话（入站 `session.rs` / 拨号 `spawn_outbound_link`）
/// 共用这一个数）。
///
/// 为什么必须有界：消费方把 `write.send(..).await` **写在 `select!` 的臂里**（单任务
/// 结构，见 `run_inbound_session` 的说明）—— 写一阻塞，`rx` 就再没人 poll，队列静默长大。
/// 对端笔记本一休眠（TCP 窗口关死、没有 FIN）、进程被挂起，本机这边的聊天、广播共享项
/// （`share::watcher` 每批一条 `ShareChanged`）、推送进度就全堆在这条队列里；旧实现是无界
/// 通道，那是"几个 GB 的内存"和"客户端悄悄卡住"的区别。
///
/// 8 千这个数从**生产方最密的一次突发**倒推，不是随手取整：
///
/// - 最密的一批是共享变更：`share::watcher` 每个 300ms 窗口最多发
///   `MAX_PENDING` = 4096 条（那是"一批"的上界），而一次大目录复制期间可能同时有两个
///   共享项各发一批 —— 8192 正好装得下"两批满额"。
/// - 界取得比这更小，就会**在正常路径上掐线**（对端只是文件系统/网络喘了一下，
///   队列却因为一次合法突发而满），那正是要避免的事。界更大没有意义：真到"对端不读"，
///   内核发送缓冲（几十 KB~几 MB）先被填满，之后队列才开始积，积多少都救不回来。
/// - 内存上界：`ShareChanged` 这一档事件百字节级，8192 条 ≈ 1~2 MB / 会话，而会话数由
///   已配对设备数与连接上限约束 —— 从无界变成有界，且是"几百 KB 级"的有界。
///
/// 满了怎么办（策略只此一条）：`WsManager::send` 掐掉这条会话（`send` 返回 false =
/// 既有语义里的"此刻没有长连接"，调用方照旧退回 HTTP 那条路）。**不丢事件改投**：
/// 聊天消息/回执没有等价的 HTTP 兜底，丢一条就是用户看得见的消息消失。
pub(crate) const EVENT_QUEUE_CAPACITY: usize = 8192;

/// WebSocket 心跳间隔与连续失联次数：入站与出站会话共用，任何一侧都能在
/// 约 90 秒内发现半开连接（对端切网、进程被挂起、手机休眠时 TCP 不会立刻报错）。
pub(crate) const WS_PING_INTERVAL: Duration = Duration::from_secs(30);
/// 连续多少个心跳周期没收到对端任何消息（Pong / Text / Ping）就判链路已断。
pub(crate) const WS_MAX_MISSED_PONGS: u32 = 3;

/// One live WS session with a peer.
///
/// `gen` identifies the session for [`WsManager::unregister`]: only the session
/// that registered a slot may clear it. Without that, a dying session removes the
/// entry a newer session just installed — and since dropping the last sender is
/// what ends an inbound session, the two links then kill each other.
struct Session {
    gen: u64,
    /// 有界队列的发送端：容量与理由见 [`EVENT_QUEUE_CAPACITY`]。丢弃它 = 那条会话的
    /// `rx.recv()` 立刻返回 `None`（"本机断开"的既有收尾方式）。
    tx: mpsc::Sender<WsEvent>,
}

/// 拨号循环对外可见的状态。
///
/// `connected`（有没有会话）由 `has_connection` 说了算，这里补的是**"没连着的时候为什么"**：
/// 重拨策略里任何"停手"的决定都必须能自证，否则用户只看到"已配对"却不知道发生了什么，
/// 排障时也说不清（"重启后没接回来"就是因为这个说不清才查了半天）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum LinkState {
    /// 有实时 WS 会话。
    Connected,
    /// 正在拨号 / 退避重试中。
    Retrying,
    /// 对端此刻不在网上，等它出现（有证据再拨，不再空发 TCP）。
    Waiting,
    /// 停手了，`reason` 说明为什么（界面显示成人话）。
    Stopped { reason: StopReason },
}

/// 停手的原因。**只有明确拒绝才算停手**：网络抖动/对端没开机都是"等一等再试"。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StopReason {
    /// 对端点过「断开」：它的 403 是明确拒绝，再拨也不会变 —— 等它点「连接」拨过来，
    /// 或对端经 `/link/request` 发起连接、本机接受后由 [`crate::link::accept`] 撤销暂停。
    PeerDisconnected,
    /// 对端不认我们的 token（它清过数据 / 已经解除配对）：只能重新配对。
    TokenRejected,
    /// 对端的**证书指纹与本机钉住的不一致**：它换了机器 / 重装过 / 清过数据目录，
    /// 或者有人在中间冒名顶替。TLS 在 WS 握手之前就把连接拒了，所以这跟"网络抖动"
    /// 是两回事 —— 重试不会变好。出路同样只有重新配对（那次会重新钉一遍指纹）。
    IdentityChanged,
    /// 本机点过「断开」。
    LocalDisconnected,
    /// 对方拒绝了本机的连接请求（F-16 的同意制）：不是网络问题，本机不再拨 ——
    /// 用户想再试一次就再点一次「连接」（那会重新发一次请求）。
    PeerRejected,
}

/// 一条出站拨号循环的任务句柄 + 它的唤醒信号。
struct DialTask {
    handle: tokio::task::JoinHandle<()>,
    wake: Arc<DialWake>,
}

/// 单个对端的拨号唤醒信号：回前台 / 发消息要求"别等退避或待命睡眠，立刻重新评估"。
///
/// 等待侧先 `enable()` 订阅再检查 `requested`（见 [`wait_or_wake`]），所以既不会丢请求，
/// 也不会用 `notify_one` 的许可留下"下一次睡眠空转"的假唤醒。
struct DialWake {
    requested: AtomicBool,
    notify: Notify,
}

impl DialWake {
    fn new() -> Self {
        Self {
            requested: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }

    /// 记下"立刻重新评估"并叫醒正在等待的拨号循环（幂等：重复触发只算一次）。
    fn request(&self) {
        self.requested.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    /// 取走并清掉唤醒请求。
    fn take(&self) -> bool {
        self.requested.swap(false, Ordering::SeqCst)
    }
}

/// 睡 `dur`，或者被 [`DialWake`] 提前叫醒。`true` = 被唤醒（调用方重置退避后立刻重新评估）。
async fn wait_or_wake(wake: &DialWake, dur: Duration) -> bool {
    let notified = wake.notify.notified();
    tokio::pin!(notified);
    // 先订阅再检查标志：请求若发生在 `enable` 之前，下面的 `take` 会看到；发生在之后，
    // `notify_waiters` 会叫醒这个已注册的 future。
    notified.as_mut().enable();
    if wake.take() {
        return true;
    }
    tokio::select! {
        _ = tokio::time::sleep(dur) => false,
        _ = &mut notified => true,
    }
}

/// 拨号循环的退避与失败预算：抽出来是为了单测能直接钉住「唤醒后复位 / 离线进待命」。
struct DialRetry {
    /// 下一次失败后要睡的标称秒数（实际 sleep 会加 ±20% 抖动）。
    backoff: u64,
    /// 连续失败次数（连上即清零）：自动拨号据此从"退避重试"转入"待命"。
    fails: u32,
    /// 「转入待命」那句 info 只记一次，直到条件变化。
    idle_logged: bool,
}

impl DialRetry {
    fn new() -> Self {
        Self {
            backoff: 5,
            fails: 0,
            idle_logged: false,
        }
    }

    /// 清零退避与连续失败（连上 / 被唤醒重新评估）：回到刚启动时的"立刻试一轮"。
    fn reset(&mut self) {
        *self = Self::new();
    }

    /// 下一次退避的睡眠时长；用完把标称值翻倍（封顶 60s）。
    fn next_backoff(&mut self) -> Duration {
        let delay = jittered(self.backoff);
        self.backoff = (self.backoff * 2).min(60);
        delay
    }
}

pub struct WsManager {
    /// Peer connections: peer_id → live sessions (usually one; two when both
    /// sides dial at the same instant — they must coexist, not fight).
    senders: Mutex<HashMap<String, Vec<Session>>>,
    /// Task handles（for abort on unpair）+ 每个拨号循环的唤醒信号（回前台 / 发消息时用）。
    tasks: Mutex<HashMap<String, DialTask>>,
    /// Peers the user disconnected by hand（「断开」）: their dial-loop reconnects
    /// are turned away (403) until the user hits 「连接」 here or the peer asks to
    /// connect with its own 「连接」. Without this the peer's retry a second later
    /// would silently undo the click and the "断开" button would be a lie.
    ///
    /// 这是地址簿里 `PeerDevice::paused` 的**内存镜像**（启动时由 `AppState::new`
    /// 读回）：只活在本进程里的暂停拦不住重启后的对端拨号 —— 对方还记着上次的长连接，
    /// 本机这边却已经把"拒收"忘了。
    paused: Mutex<HashSet<String>>,
    /// Why a peer currently has no link（[`LinkState`]）. Absent = 没有拨号意图
    /// （比如只有长连接记忆但对端从没连过、或被解除配对清过）——界面什么都不用说。
    links: Mutex<HashMap<String, LinkState>>,
    /// 上一次「回到前台」真正执行恢复的时刻（[`FOREGROUND_RESUME_DEBOUNCE`] 防抖窗口）。
    foreground_resume_at: Mutex<Option<Instant>>,
    next_gen: AtomicU64,
}

impl WsManager {
    pub fn new() -> Self {
        Self {
            senders: Mutex::new(HashMap::new()),
            tasks: Mutex::new(HashMap::new()),
            paused: Mutex::new(HashSet::new()),
            links: Mutex::new(HashMap::new()),
            foreground_resume_at: Mutex::new(None),
            next_gen: AtomicU64::new(1),
        }
    }

    /// 记下/覆盖一台设备的拨号状态（`list_devices` 会带给界面）。
    pub fn set_link_state(&self, peer_id: &str, state: LinkState) {
        self.links.lock().insert(peer_id.to_string(), state);
    }

    /// 清掉状态：没有拨号意图了（解除配对、被拨号的会话结束等）。
    pub fn clear_link_state(&self, peer_id: &str) {
        self.links.lock().remove(peer_id);
    }

    pub fn link_state(&self, peer_id: &str) -> Option<LinkState> {
        self.links.lock().get(peer_id).copied()
    }

    /// 本机是否**已经知道**这段配对关系不成立了（界面正显示「需配对」）。
    ///
    /// 两个来源：拨号被对端 401（它不认本机这枚 token）、或证书指纹对不上 —— 判据与前端
    /// `DeviceTab::needsRepair` 同一套。给 `server::routes_pair` 用：这种状态下那枚老凭据
    /// 早已被对端删掉，再拿它当门槛只会把一次正常的重新配对挡成静默 401（对端点「配对」、
    /// 本机连提示都没有）。
    pub fn needs_repair(&self, peer_id: &str) -> bool {
        matches!(
            self.link_state(peer_id),
            Some(LinkState::Stopped {
                reason: StopReason::TokenRejected | StopReason::IdentityChanged
            })
        )
    }

    /// 这台设备是否已经有一个拨号循环在跑（含正在退避/待命的）。
    ///
    /// "对端上线"这类证据触发要用它去重：已经在跑的循环自己会动手，不该再叠一个
    /// （两个循环会互相 `abort_dial`、界面就是"连-断"狂闪）。
    pub fn has_dial_task(&self, peer_id: &str) -> bool {
        self.tasks
            .lock()
            .get(peer_id)
            .is_some_and(|t| !t.handle.is_finished())
    }

    /// 叫醒这台设备正在退避 / 待命的拨号循环（只置唤醒信号，不打断正在进行的连接尝试）。
    ///
    /// 返回 false = 没有存活的拨号循环（调用方自行决定是否按 auto 语义重拨）。
    fn wake_dial(&self, peer_id: &str) -> bool {
        let wake = {
            let mut tasks = self.tasks.lock();
            match tasks.get(peer_id) {
                Some(t) if !t.handle.is_finished() => Some(Arc::clone(&t.wake)),
                Some(_) => {
                    tasks.remove(peer_id);
                    None
                }
                None => None,
            }
        };
        if let Some(wake) = wake {
            wake.request();
            true
        } else {
            false
        }
    }

    /// 唤醒决策用的链路快照：`(当前链路状态, 是否有存活拨号循环)`。
    ///
    /// 两把锁按 `tasks → links` 的顺序一次取齐（与 `drop_all` 一致）：拨号循环总是
    /// 先写 `links` 再返回，任务结束在这之后，所以看到「任务已结束」时这里一定读得到
    /// 它最后写下的状态（尤其是 `Stopped`）。分开读会得到「没停手 + 没循环」的假快照，
    /// 进而按 `Restart` 覆盖掉刚写下的停手理由。
    fn wake_snapshot(&self, peer_id: &str) -> (Option<LinkState>, bool) {
        let tasks = self.tasks.lock();
        let links = self.links.lock();
        let has_dial_task = tasks
            .get(peer_id)
            .is_some_and(|t| !t.handle.is_finished());
        (links.get(peer_id).copied(), has_dial_task)
    }

    /// 自动拨号（`manual=false`）落地时的原子闸门：同一把 `links` 锁内确认这台设备
    /// **不是** `Stopped`，是则写入 `Retrying` 并返回 `true`；已是 `Stopped` 则原样
    /// 保留停手理由并返回 `false`。
    ///
    /// 不能交给调用方"先读后写"：`wake_policy` 判定（未停手）与 `dial_now` 落地之间，
    /// 拨号循环可能刚收到 401/403 写下 `Stopped`（`TokenRejected` / `IdentityChanged` /
    /// `PeerDisconnected` / `PeerRejected` 都不会设 `paused`），先读后写会把它覆盖成
    /// `Retrying` 再拨一轮。
    pub fn claim_auto_dial(&self, peer_id: &str) -> bool {
        let mut links = self.links.lock();
        if matches!(links.get(peer_id), Some(LinkState::Stopped { .. })) {
            return false;
        }
        links.insert(peer_id.to_string(), LinkState::Retrying);
        true
    }

    /// 「回到前台」恢复动作的防抖闸门（幂等）：窗口内的重复触发返回 false。
    ///
    /// `Resumed` 与 `Focused(true)` 在 Activity 回前台时几乎同时到达；前端的
    /// `visibilitychange` 与 `MainActivity.onResume` 也可能各补一枪。只认真实时间
    /// （`Instant`），窗口取 [`FOREGROUND_RESUME_DEBOUNCE`]。
    pub fn claim_foreground_resume(&self, now: Instant) -> bool {
        let mut last = self.foreground_resume_at.lock();
        if !foreground_resume_due(*last, now) {
            return false;
        }
        *last = Some(now);
        true
    }

    /// Send an event to a connected peer; returns false if not connected.
    ///
    /// 队列**有界**（[`EVENT_QUEUE_CAPACITY`]）。满 = 对端已经不读那条套接字了：消费方同
    /// 时也是写方（`write.send(..).await` 卡在 `select!` 的臂里），没人再 poll `rx`，
    /// 连"3 次丢 pong"那个兜底也卡在同一个任务里等不到。此时唯一正确的做法是**掐掉这条
    /// 会话**（丢掉它的 sender → 它的 `rx.recv()` 立刻返回 `None` → 会话自己收尾注销），
    /// 而不是继续往队列里塞 —— 塞下去只是把本机内存吃光，而且"没有长连接"那条既有语义
    /// （`send` 返回 false）正是调用方要的：回执/推送/共享变更照旧退回 HTTP 那条路。
    ///
    /// **不选"丢事件"那条策略**：聊天消息与回执没有等价的 HTTP 兜底（丢一条就是用户看得见
    /// 的消息消失），而掐线至少是"这段链路不成立"，两边都会在界面上如实说出来。
    pub fn send(&self, peer_id: &str, event: WsEvent) -> bool {
        let mut senders = self.senders.lock();
        let Some(sessions) = senders.get_mut(peer_id) else {
            return false;
        };
        // 新会话优先；它刚死掉时（还没注销）退回旧会话。
        while let Some(session) = sessions.last() {
            // `gen` 先取出来（日志要用），投递结果单独接住：`session` 的借用到此为止，
            // 下面那两个分支才能动 `sessions`。
            let gen = session.gen;
            let outcome = session.tx.try_send(event.clone());
            match outcome {
                Ok(()) => return true,
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    // 消费方已经没了（会话正在收尾）：这一格作废。
                    sessions.pop();
                }
                Err(mpsc::error::TrySendError::Full(_)) => {
                    // 停滞：这条会话不再读队列（见上面）。掐线，把"现在没有长连接"如实
                    // 交回给调用方 —— 日志每会话至多一次（这一格马上被丢掉）。
                    warn!(
                        %peer_id,
                        gen,
                        capacity = EVENT_QUEUE_CAPACITY,
                        "WS 出站队列已满（对端不再读取）：断开这条会话，调用方退回 HTTP"
                    );
                    sessions.pop();
                }
            }
        }
        senders.remove(peer_id);
        false
    }

    /// True if a channel is registered for the peer (connection exists).
    pub fn has_connection(&self, peer_id: &str) -> bool {
        self.senders
            .lock()
            .get(peer_id)
            .is_some_and(|s| !s.is_empty())
    }

    /// 此刻处于长连接的对端 id 集合。共享项可见性与变更广播都按这个集合算，
    /// 不再读「开播那一刻的快照」。
    pub fn connected_peers(&self) -> Vec<String> {
        self.senders
            .lock()
            .iter()
            .filter(|(_, s)| !s.is_empty())
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Register a session's channel; returns the generation to hand back to
    /// [`WsManager::unregister`].
    ///
    /// 入参是**有界**通道的发送端（[`EVENT_QUEUE_CAPACITY`]）：容量由会话自己建通道时定，
    /// 这里只是收下来（`send` 据此判"对端还读不读"）。
    pub fn register(&self, peer_id: &str, tx: mpsc::Sender<WsEvent>) -> u64 {
        let gen = self.next_gen.fetch_add(1, Ordering::Relaxed);
        let mut senders = self.senders.lock();
        let slot = senders.entry(peer_id.to_string()).or_default();
        let was_empty = slot.is_empty();
        slot.push(Session { gen, tx });
        drop(senders);
        if was_empty {
            info!(%peer_id, gen, "WS session registered (link up)");
        }
        gen
    }

    /// Unregister one session. Only the owner can clear its slot, and the peer
    /// stays connected while any other session is still alive.
    pub fn unregister(&self, peer_id: &str, gen: u64) {
        let mut senders = self.senders.lock();
        let Some(slot) = senders.get_mut(peer_id) else {
            return;
        };
        let before = slot.len();
        slot.retain(|s| s.gen != gen);
        let emptied = slot.is_empty();
        if emptied {
            senders.remove(peer_id);
        }
        drop(senders);
        if emptied && before > 0 {
            info!(%peer_id, gen, "WS session unregistered (link down)");
        }
    }

    fn register_task(
        &self,
        peer_id: &str,
        handle: tokio::task::JoinHandle<()>,
        wake: Arc<DialWake>,
    ) {
        self.tasks
            .lock()
            .insert(peer_id.to_string(), DialTask { handle, wake });
    }

    /// Kill the live session and the dial loop for a peer, keeping the pause flag.
    fn teardown(&self, peer_id: &str) {
        self.senders.lock().remove(peer_id);
        if let Some(t) = self.tasks.lock().remove(peer_id) {
            t.handle.abort();
        }
    }

    /// 掐掉正在跑的拨号循环（保留暂停标记）。手动「连接」要立刻发起一次新拨号，
    /// 不能干等一个还在指数退避里打转（或正被对端拒绝）的旧循环。
    pub fn abort_dial(&self, peer_id: &str) {
        if let Some(t) = self.tasks.lock().remove(peer_id) {
            t.handle.abort();
        }
    }

    /// Unpair: tear everything down and forget the manual-disconnect intent.
    pub fn drop_peer(&self, peer_id: &str) {
        self.paused.lock().remove(peer_id);
        self.teardown(peer_id);
        self.clear_link_state(peer_id);
    }

    /// 记下/清掉「断开」的暂停标记。
    ///
    /// 这只是**内存里的那一半**：落盘那份在地址簿的 `PeerDevice::paused`，由
    /// `AppState::set_link_intent` 一处写、`AppState::new` 在启动时读回（见那里的说明）。
    /// 直接改这里而不经过 `set_link_intent`，重启后这一台就又能被对端拨上来。
    pub fn set_paused(&self, peer_id: &str, paused: bool) {
        if paused {
            self.paused.lock().insert(peer_id.to_string());
        } else {
            self.paused.lock().remove(peer_id);
        }
    }

    /// User hit "断开": drop the link and turn away this peer's retries.
    pub fn pause(&self, peer_id: &str) {
        self.set_paused(peer_id, true);
        self.teardown(peer_id);
        self.set_link_state(
            peer_id,
            LinkState::Stopped {
                reason: StopReason::LocalDisconnected,
            },
        );
    }

    /// User hit "连接" — or the peer asked to connect with its own: let it dial.
    pub fn resume(&self, peer_id: &str) {
        self.set_paused(peer_id, false);
    }

    pub fn is_paused(&self, peer_id: &str) -> bool {
        self.paused.lock().contains(peer_id)
    }

    /// 本机切到「离线」（隐身）：把所有会话与拨号循环一起掐掉，**不碰暂停标记**。
    ///
    /// 暂停（「断开」）是"别接这台设备"的人为意图；离线是"别上网"的整体意图，两者互不
    /// 覆盖：切回在线时该被拒绝的自动重拨还要照旧被拒绝（`auto_connect` 记忆也一样保留，
    /// 见 `restore_links_on_startup`）。
    pub fn drop_all(&self) {
        let ids: HashSet<String> = {
            let senders = self.senders.lock();
            let tasks = self.tasks.lock();
            let links = self.links.lock();
            senders
                .keys()
                .chain(tasks.keys())
                .chain(links.keys())
                .cloned()
                .collect()
        };
        for peer_id in ids {
            info!(%peer_id, "dropping link (going offline)");
            self.teardown(&peer_id);
            self.clear_link_state(&peer_id);
        }
        // 暂停标记不动（那是每台设备的人为意图），**理由也一起留着**：切回在线后设备行
        // 还得说得出"为什么本机不接它的拨号"，否则用户只看到一行"已配对"（见 `LinkState`）。
        let paused: Vec<String> = self.paused.lock().iter().cloned().collect();
        for peer_id in paused {
            self.set_link_state(
                &peer_id,
                LinkState::Stopped {
                    reason: StopReason::LocalDisconnected,
                },
            );
        }
    }
}

impl Default for WsManager {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Tauri event helper
// ---------------------------------------------------------------------------

pub fn emit_ui(state: &AppState, event: &str, payload: &serde_json::Value) {
    if let Some(app) = state.app_handle.lock().as_ref() {
        let _ = app.emit(event, payload);
    }
}

/// Convenience: send to peer or warn.
pub fn send_to_peer(state: &AppState, peer_id: &str, event: WsEvent) {
    if !state.ws.send(peer_id, event) {
        warn!(%peer_id, "no WS session to peer");
    }
}

// ---------------------------------------------------------------------------
// Outbound link (we are the initiator — our device_id < peer's)
// ---------------------------------------------------------------------------

/// 用户点「连接」：发一次拨号，把到对端的长连接建起来（F-16）。
///
/// 长连接只由**用户点「连接」**或**启动时的恢复**发起：配对只确立"已配对"关系，不碰
/// 链路；mDNS 发现与 5s 探活都不自行拨号。两端都能点；`manual=1` 只保留给老版本对端
/// （新版本在用户点「连接」时会先走 `/link/request` 同意制，接受方撤销自己的暂停后才拨号）。
pub fn ensure_link_now(state: &Arc<AppState>, peer_id: &str) {
    dial_now(state, peer_id, true, false);
}

/// 重启后恢复上次的长连接（F-16）。
///
/// 地址簿里记着"关机时还连着"的已配对设备，这里逐个把链路拨回来，用户不用再点一次
/// 「连接」。**不带 `manual=1`**：这是本机自己的记忆，不是对端有人按了「连接」——
/// 对端点过「断开」时照旧被拒，不替它解除暂停。设备晚点上线也没关系：自动拨号先试
/// `AUTO_RETRY_ATTEMPTS` 次，之后转入待命，等对端被观测到在线（探活/mDNS）再动手。
pub fn restore_links_on_startup(state: &Arc<AppState>) {
    // 离线（隐身）时不拨号：链路必然建不起来（对端连不上本机），而且"离线"本身
    // 就是"现在不上网"的意思。切回在线时会再走一遍这里。
    if !state.is_online() {
        return;
    }
    // 先按配置收出"记得这条链"的目标（放锁），再按凭据库过滤关系 ——
    // 顺序与锁不交叉；`paired` 标记被写丢不该让重启恢复漏掉这台设备。
    let remembered: Vec<String> = state
        .config
        .lock()
        .peers
        .iter()
        .filter(|p| p.auto_connect)
        .map(|p| p.id.clone())
        .collect();
    let targets: Vec<String> = remembered
        .into_iter()
        .filter(|id| state.is_paired(id))
        .collect();
    for peer_id in targets {
        info!(%peer_id, "restoring long connection from the last session");
        dial_now(state, &peer_id, false, true);
    }
}

/// 单台设备把长连接接回来，语义同启动恢复（**不带** `manual=1`）。
///
/// 对端被重置过、device id 换了之后，这一行会迁到新 id（见
/// `state::apply_identity_reconcile`）：链路得跟着新 id 重新接上。这不是有人按了
/// 「连接」，所以对端点过「断开」时照旧被拒。
pub fn restore_link(state: &Arc<AppState>, peer_id: &str) {
    dial_now(state, peer_id, false, true);
}

/// 「对端重新出现在网上」这个**证据**触发一次接回（探活离线→在线、mDNS 重新发现）。
///
/// 待命状态（`LinkState::Waiting`）最短也要等一次 `IDLE_POLL` 才醒；由这个事实直接
/// 触发，接回是秒级的。只对"记着这次长连接"的设备动手；已经在跑的循环（退避 / 待命）
/// 由 [`wake_remembered_peer`] 直接唤醒并清零退避，不再被 `has_dial_task` 挡在门外干等。
pub fn redial_if_remembered(state: &Arc<AppState>, peer_id: &str) {
    wake_remembered_peer(state, peer_id, "peer back online");
}

/// 「回到前台」恢复动作的防抖窗口：回前台时 `Resumed` / `Focused(true)` / 前端可见性 /
/// 原生 `onResume` 几条路可能连着来，窗口内只执行一次。
const FOREGROUND_RESUME_DEBOUNCE: Duration = Duration::from_millis(800);

/// [`WsManager::claim_foreground_resume`] 的纯判据：距上次执行不足防抖窗口就不执行。
fn foreground_resume_due(last: Option<Instant>, now: Instant) -> bool {
    match last {
        Some(t) => now.saturating_duration_since(t) >= FOREGROUND_RESUME_DEBOUNCE,
        None => true,
    }
}

/// 回前台 / 发消息这类外部信号对一台设备的处置（纯策略，边界见单测）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WakeAction {
    /// 不打扰：已连接 / 被拉黑 / 未配对 / 未记着长连接 / 已暂停 / 明确停手。
    Skip,
    /// 已有拨号循环（退避或待命）：唤醒它并清零退避/失败计数，立刻重新评估。
    WakeLoop,
    /// 记着长连接但此刻没有存活的拨号循环（冷启动 / 循环已退出）：按 auto 语义重拨。
    Restart,
}

/// [`wake_policy`] 的输入快照（都是调用当下的事实，不做隐式放行）。
struct WakeInput {
    blocked: bool,
    paired: bool,
    /// `auto_connect`：这台设备"记着这次长连接"。
    remembered: bool,
    /// 用户点过「断开」（`PeerDevice::paused` 的内存镜像）。
    paused: bool,
    connected: bool,
    /// 明确停手（`LinkState::Stopped`：对端点过「断开」/ token 失效 / 指纹变了 / 本机断开）。
    stopped: bool,
    has_dial_task: bool,
}

/// 回前台 / 发消息要"立刻重新评估长连接"时的纯策略。
///
/// 只对「记着长连接（`auto_connect`）且已配对」的设备动手；任何停手理由都不绕过：
/// 被拉黑、用户「断开」暂停、对端明确拒绝/需重新配对（`Stopped`）、已经连着的一律跳过。
/// 有存活的循环就唤醒（重置退避），没有才新起一条（`auto=true`，不带 manual=1）。
fn wake_policy(input: &WakeInput) -> WakeAction {
    if input.blocked
        || !input.paired
        || !input.remembered
        || input.paused
        || input.connected
        || input.stopped
    {
        return WakeAction::Skip;
    }
    if input.has_dial_task {
        WakeAction::WakeLoop
    } else {
        WakeAction::Restart
    }
}

/// 对一台"记着长连接"的设备重新评估并立刻恢复链路（回前台 / 发消息 / 对端上线共用）。
///
/// 只按 `auto=true` 语义唤醒或重拨，不绕过任何停手理由。`trigger` 只用于日志。
fn wake_remembered_peer(state: &Arc<AppState>, peer_id: &str, trigger: &str) -> WakeAction {
    if !state.is_online() || crate::config::measure_mode() {
        return WakeAction::Skip;
    }
    // 先取配置快照并放锁，再问关系（`is_paired` 会锁 peers / 读凭据缓存，锁不交叉）。
    // 「关系」以凭据库为准：行的配对标记被写丢时，这条记忆照样能把链路接回来。
    let remembered = state
        .config
        .lock()
        .peers
        .iter()
        .any(|p| p.id == peer_id && p.auto_connect);
    // 同一拍取齐「是否停手」与「是否有存活拨号循环」：分开读会得出「没停手 + 没循环」
    // 的假快照（循环恰在两次读之间因 401/403 退出并写下 `Stopped`），绕过错过的停手理由。
    let (link_state, has_dial_task) = state.ws.wake_snapshot(peer_id);
    // 判定快照存下来给 `WakeLoop` 的兜底分支复用（不再二次读 `link_state`）。
    let stopped = matches!(link_state, Some(LinkState::Stopped { .. }));
    let action = wake_policy(&WakeInput {
        blocked: state.is_blocked(peer_id),
        paired: state.is_paired(peer_id),
        remembered,
        paused: state.ws.is_paused(peer_id),
        connected: state.ws.has_connection(peer_id),
        stopped,
        has_dial_task,
    });
    match action {
        WakeAction::Skip => {}
        WakeAction::WakeLoop => wake_loop(state, peer_id, trigger, stopped),
        WakeAction::Restart => {
            info!(%peer_id, trigger, "re-dialing remembered long connection now");
            dial_now(state, peer_id, false, true);
        }
    }
    action
}

/// `WakeLoop` 的落地：唤醒存活循环（清零退避/失败计数）；循环恰在判定与落地之间
/// 退出时，仅当**判定快照**不是 `Stopped` 才按 auto 语义重拨一次（不再二次读
/// `link_state`）。判定之后循环若因 401/403 写下 `Stopped`，`dial_now` 的自动闸门
/// （`claim_auto_dial`）会原子拦住并保留停手理由，不会绕过它。
fn wake_loop(state: &Arc<AppState>, peer_id: &str, trigger: &str, stopped_snapshot: bool) {
    if state.ws.wake_dial(peer_id) {
        info!(
            %peer_id,
            trigger,
            "waking outbound link now (backoff and failure budget reset)"
        );
    } else if !stopped_snapshot {
        // 竞态：判定时循环还在，落地时刚结束 —— 按 auto 语义重拨一次。
        info!(%peer_id, trigger, "dial loop ended before wake; re-dialing now");
        dial_now(state, peer_id, false, true);
    }
}

/// 回前台：对所有"记着长连接"的已配对设备逐个重新评估（返回实际动作的数量，供日志）。
fn wake_remembered_links(state: &Arc<AppState>, trigger: &str) -> usize {
    // 先抄出候选并放掉 config 锁；关系/暂停/拉黑等判据在 helper 里逐台看。
    let remembered: Vec<String> = state
        .config
        .lock()
        .peers
        .iter()
        .filter(|p| p.auto_connect)
        .map(|p| p.id.clone())
        .collect();
    let mut acted = 0usize;
    for peer_id in remembered {
        if wake_remembered_peer(state, &peer_id, trigger) != WakeAction::Skip {
            acted += 1;
        }
    }
    acted
}

/// 应用回到前台：立刻唤醒"记着长连接"的已配对设备 + 立刻跑一拍探活。
///
/// 移动端由 `WindowEvent::Resumed`、`WindowEvent::Focused(true)`、Android
/// `MainActivity.onResume`（经界面 `window.__orbdropForeground`）与前端 `visibilitychange`
/// 共同触发（见 `lib.rs` 的移动端窗口事件与 `app_foreground` 命令）。幂等且防抖：
/// `Resumed` 与 `Focused(true)` 在回前台时往往前后脚到达，防抖窗口内的重复触发只执行一次。
/// 真正的工作放在后台任务里，不阻塞窗口事件线程：
///
/// 1. 唤醒记忆中的拨号循环（清零退避/失败计数，`Waiting` 不必等 `IDLE_POLL`；已连接 /
///    暂停 / 停手 / 未配对 / 被拉黑跳过）。对端真离线时循环仍按 `AUTO_RETRY_ATTEMPTS`
///    试一轮后回到 `Waiting`，不会形成忙循环。
/// 2. 立刻跑一拍探活（不等 5s 定时器）刷新 `peer.online`；探测看到重新上线的设备会再经
///    `redial_if_remembered` 唤醒待命循环。
pub fn resume_on_foreground(state: &Arc<AppState>) {
    if !state.is_online() || crate::config::measure_mode() {
        debug!("app foregrounded: offline or measure mode, skip link recovery");
        return;
    }
    if !state.ws.claim_foreground_resume(Instant::now()) {
        debug!("app foregrounded: duplicate trigger within debounce window ignored");
        return;
    }
    let st = Arc::clone(state);
    crate::task::spawn("foreground resume", async move {
        let woken = wake_remembered_links(&st, "app foreground");
        info!(
            woken,
            "app foregrounded: waking remembered long connections, probing peers now"
        );
        crate::state::probe_peers_once(&st).await;
    });
}

/// 用户发消息时（长连接不在 / HTTP 兜底失败排队 / 界面停在「重连中」）对这台设备立刻唤醒
/// 长连接；语义与回前台完全一致，只针对这一台。
///
/// **只动记着长连接的已配对设备**：没建立过长连接意图（`auto_connect=false`）的设备不因发
/// 消息被强制拨号；已连接 / 被拉黑 / 已暂停 / 明确停手的一律跳过。
pub fn wake_link_on_send(state: &Arc<AppState>, peer_id: &str) {
    wake_remembered_peer(state, peer_id, "send message");
}

/// 一次拨号。`manual` / `auto` 见上面几个公开入口。
fn dial_now(state: &Arc<AppState>, peer_id: &str, manual: bool, auto: bool) {
    if state.is_blocked(peer_id) {
        return;
    }
    // 「断开」是本机明确意图：自动路径（manual=false）不得绕过它。手动「连接」在
    // `connect_peer` 里已经先 `ws.resume` 撤销暂停，这里只给自动路径兜底。
    if !manual && state.ws.is_paused(peer_id) {
        return;
    }
    // 行存在、且关系成立（行上的标记或凭据库任一）。只信行标记会让"标记被写丢"
    // 的设备在用户点「连接」时毫无反应。
    if state.get_peer(peer_id).is_none() || !state.is_paired(peer_id) {
        return;
    }
    if state.ws.has_connection(peer_id) {
        return;
    }
    // 一个设备一条链路：先掐掉可能还在退避里打转的旧循环，免得两条循环互踩。
    state.ws.abort_dial(peer_id);
    // 上一次的"停手理由"到此失效：用户点「连接」、对端上线、重启恢复都算重新开始。
    // 自动路径（manual=false）不得覆盖 `Stopped`：判定与落地之间循环可能刚收到
    // 401/403 写下停手理由（这些原因不设 `paused`），所以「不是 Stopped + 置 Retrying」
    // 必须在 `links` 锁内原子完成（`claim_auto_dial`）。手动「连接」是用户的明确指令，
    // 照旧无条件清掉停手理由。
    if manual {
        state.ws.set_link_state(peer_id, LinkState::Retrying);
    } else if !state.ws.claim_auto_dial(peer_id) {
        info!(%peer_id, "auto dial skipped: link is stopped, keeping the stop reason");
        return;
    }
    // 理由变了要当场告诉界面（`set_link_state` 自己不广播），否则上一次那枚「需配对」/
    // 「已停止」会一直赖在设备行上，看起来像"点了连接没反应"。
    state.emit_devices_changed();
    spawn_outbound_link(Arc::clone(state), peer_id.to_string(), manual, auto);
}

/// 自动拨号最多连续失败几次，之后转入**待命**（`AUTO_RETRY_ATTEMPTS` + `IDLE_POLL`）。
///
/// 用户点「连接」不受这个限制：他就在屏幕前等着，也随时能点「断开」。
const AUTO_RETRY_ATTEMPTS: u32 = 5;
/// 待命状态的检查节奏：不发 TCP，只看"对端现在算不算在线"（5s 探活 / mDNS 的结果）。
const IDLE_POLL: Duration = Duration::from_secs(15);

/// 这一轮该不该发起拨号（纯策略，边界见单测）。
///
/// - `auto = false`（用户点「连接」）：照拨 —— 那是一次明确的指令。
/// - `auto = true`（重启恢复 / 身份迁移后接回）：先按指数退避试 `AUTO_RETRY_ATTEMPTS` 次
///   （对端刚开机、地址刚变，这几下就能成）；之后只在**对端被观测到在线**时才动手。
///   对端压根没开机的那些分钟，反复发 TCP 只会每次都等满超时（Windows 上就是 10060）
///   再报一行 warn —— 等它出现在网上再拨才是准的；而且对方只要也记着这次长连接，
///   它启动时自己就会拨过来（两侧都记得 = 谁后上线谁拨）。
fn should_dial(auto: bool, fails: u32, peer_online: bool) -> bool {
    !auto || fails < AUTO_RETRY_ATTEMPTS || peer_online
}

/// 退避加 ±20% 抖动：多台设备（或多份实例）同时开机时错开，别在同一秒一起砸过来。
fn jittered(secs: u64) -> Duration {
    let spread = (secs / 5).max(1);
    let delta = rand::thread_rng().gen_range(0..=spread * 2) as i64 - spread as i64;
    Duration::from_secs((secs as i64 + delta).max(1) as u64)
}

/// 握手阶段的**明确拒绝**：这不是网络抖动，再拨多少次结果都一样，该停手并说明原因。
///
/// - `403` = 对端点过「断开」（它的 `events_ws_handler` 在暂停期间拒收自动重拨）；
/// - `401` = 它不认我们这枚 token（对方清过数据 / 已经解除配对）→ 得重新配对。
///
/// 其余（连接被拒、超时、DNS、TCP reset）都是"现在不行"，按退避继续试。
fn stop_reason_for(err: &tokio_tungstenite::tungstenite::Error) -> Option<StopReason> {
    let tokio_tungstenite::tungstenite::Error::Http(resp) = err else {
        return None;
    };
    match resp.status().as_u16() {
        403 => Some(StopReason::PeerDisconnected),
        401 => Some(StopReason::TokenRejected),
        _ => None,
    }
}

/// 拨号循环：由用户点「连接」或启动恢复进入，直到会话建立并保住。
fn spawn_outbound_link(state: Arc<AppState>, peer_id: String, manual: bool, auto: bool) {
    // One link per peer: a live channel means we are already linked. A loop still
    // running is aborted by `dial_now` first — two concurrent loops would
    // unregister each other's channel and flap the peer's online state.
    if state.ws.has_connection(&peer_id) {
        return;
    }

    let state_reg = state.clone();
    let pid_for_register = peer_id.clone();
    let wake = Arc::new(DialWake::new());
    let loop_wake = Arc::clone(&wake);
    let body = async move {
        let mut retry = DialRetry::new();
        // manual=1 只搭第一次尝试：它是给老版本对端的兼容信号（新版本靠 `/link/request`
        // 的确认撤销暂停），不能让自动重试一直带着它。
        let mut manual_pending = manual;

        loop {
            // 被回前台 / 发消息唤醒：退避与失败计数清零，未连上的立刻重新评估。
            if loop_wake.take() {
                retry.reset();
            }
            // 已经有一条链接就不要重复拨号（对端点「连接」拨上来、或双方同时拨）。
            // 两条链接各自持有 socket，重复拨号会让它们互相踩，界面就会"连-断"狂闪。
            if state.is_blocked(&peer_id) {
                info!(%peer_id, "peer blocked, outbound link stopped");
                state.ws.clear_link_state(&peer_id);
                return;
            }
            if state.ws.has_connection(&peer_id) {
                if wait_or_wake(&loop_wake, Duration::from_secs(1)).await {
                    retry.reset();
                }
                continue;
            }
            // Address and pairing are re-read every attempt: the address arrives
            // later (mDNS discovery, the pairing handshake) and can change under
            // DHCP, so a snapshot taken at spawn time would either dial nowhere
            // or dial a stale address forever.
            let peer = match state.get_peer(&peer_id) {
                Some(p) if state.is_paired(&peer_id) => p,
                _ => {
                    info!(%peer_id, "peer unpaired or gone, outbound link stopped");
                    state.ws.clear_link_state(&peer_id);
                    return;
                }
            };
            if peer.ip.is_empty() || peer.port == 0 {
                // Not discoverable yet — wait for the address without burning
                // the backoff (a doomed dial would just delay the real one).
                state.ws.set_link_state(&peer_id, LinkState::Waiting);
                if wait_or_wake(&loop_wake, Duration::from_secs(2)).await {
                    retry.reset();
                }
                continue;
            }
            // 自动拨号的待命闸门：够 AUTO_RETRY_ATTEMPTS 次失败、且对端此刻不算在线
            // （探活失败 / 没被 mDNS 发现），就别再发 TCP 了 —— 每次都要等满超时
            // （Windows 上是 10060）再报一行 warn，对端一开机它自己会拨过来，或者
            // 探活/mDNS 一看到它就放行下一轮。
            if !should_dial(auto, retry.fails, peer.online) {
                if !retry.idle_logged {
                    info!(
                        %peer_id,
                        attempts = retry.fails,
                        "自动拨号转入待命：对端未上线，等它出现在网上（或用户点「连接」）"
                    );
                    retry.idle_logged = true;
                }
                state.ws.set_link_state(&peer_id, LinkState::Waiting);
                // 待命睡眠可被唤醒提前打断：回前台 / 发消息 / 对端上线都不必干等 IDLE_POLL。
                if wait_or_wake(&loop_wake, IDLE_POLL).await {
                    retry.reset();
                }
                continue;
            }

            // 凭据库读失败 **不等于** "没配对"：那是机器级存储的瞬时故障（凭据管理器忙、
            // 同一台机器上多个实例并发读写）。把它当成"没有 token"会让这个循环**永久退出** ——
            // 用户看到的就是"重启后再也接不回来，也不报错"。所以按"这次尝试失败"处理：
            // 退避后重试、日志量有上限，且不清空这个循环已经建立的其它前提。
            let token = match credential::get_peer_token(&peer_id) {
                Ok(Some(t)) if !t.is_empty() => t,
                Ok(_) => {
                    // 本机真没有它的 token = 关系不在本机：只能重新配对，别再拨了。
                    warn!(%peer_id, "no token for this peer, outbound link stopped");
                    state.ws.set_link_state(
                        &peer_id,
                        LinkState::Stopped {
                            reason: StopReason::TokenRejected,
                        },
                    );
                    state.emit_devices_changed();
                    return;
                }
                Err(e) => {
                    retry.fails += 1;
                    if retry.fails <= AUTO_RETRY_ATTEMPTS {
                        warn!(
                            %peer_id,
                            "credential store read failed: {e}, retry {}s",
                            retry.backoff
                        );
                    } else {
                        debug!(%peer_id, "credential store read failed: {e}");
                    }
                    state.ws.set_link_state(&peer_id, LinkState::Retrying);
                    let delay = retry.next_backoff();
                    if wait_or_wake(&loop_wake, delay).await {
                        retry.reset();
                    }
                    continue;
                }
            };

            // manual=1 只在第一次尝试时带上：给老版本对端的一次性兼容信号，不是持续声明。
            let url = crate::net::peer_ws_url(
                peer.dial().0,
                peer.dial().1,
                &token,
                manual_pending,
                state.listening_port(),
            );
            manual_pending = false;
            state.ws.set_link_state(&peer_id, LinkState::Retrying);
            // 到对端要过 TLS，而"指纹对不上"发生在 WS 握手**之前** —— `stop_reason_for`
            // 只看得到 WS 层的错误，身份这一条只能在这里单独拦下来。
            let dialed =
                match crate::net::connect_ws(&url, peer.dial().0, peer.dial().1, &peer.dial_pin())
                    .await
                {
                    Err(crate::net::DialError::IdentityRejected) => {
                        warn!(%peer_id, "对端证书指纹与钉住的不一致：停手，需重新配对");
                        state.ws.set_link_state(
                            &peer_id,
                            LinkState::Stopped {
                                reason: StopReason::IdentityChanged,
                            },
                        );
                        state.emit_devices_changed();
                        return;
                    }
                    other => other,
                };
            match dialed {
                Ok(ws_stream) => {
                    info!(%peer_id, "outbound WS linked");
                    // 这条链路走的是 TLS：连上了就把这次见到的证书指纹补上（老记录、
                    // 或首次连上）。没有它，下一次拨号仍旧是"没见过这个地址"。
                    crate::state::remember_peer_fingerprint(&state, &peer_id, peer.dial().0);
                    state.set_peer_online(&peer_id, true);
                    // 长连接意图落盘（F-16）：链路一建立就记下，重启后自动接回来。
                    // 这一次写入同时清掉「断开」的暂停（`LinkIntent` 是同一个意图的两面）。
                    state.set_link_intent(&peer_id, LinkIntent::Wanted);
                    state.ws.set_link_state(&peer_id, LinkState::Connected);
                    // 连上了就把退避/失败计数清零：下次掉线重新享受完整的退避+重试预算。
                    // 连接尝试期间可能积下的唤醒请求也一并吃掉（已连上就是目标状态）。
                    retry.reset();
                    let _ = loop_wake.take();

                    let (mut write, mut read) = ws_stream.split();
                    // 队列**有界**：对端不读时（写卡在下面的 `select!` 臂里、`rx` 没人 poll）
                    // 它由 `WsManager::send` 掐线，不会无声长下去（容量与理由见
                    // `EVENT_QUEUE_CAPACITY`）。
                    let (tx, mut rx) = mpsc::channel::<WsEvent>(EVENT_QUEUE_CAPACITY);
                    let gen = state.ws.register(&peer_id, tx);
                    state.emit_devices_changed();
                    crate::clipboard_sync::on_link_up(&state, &peer_id);
                    // 同 `run_inbound_session`：链路上来了补一次已读回执。
                    crate::chat::flush_read_receipt(&state, &peer_id);
                    // 也是"对端现在收得到"这个证据：排队等它的消息该发出去了。
                    crate::chat::flush_queued(&state, &peer_id);
                    crate::transfer::flush_queued_pushes(&state, &peer_id);

                    let mut ping_interval = interval(WS_PING_INTERVAL);
                    // tokio::time::interval 的第一拍是立即触发的；先消费掉，避免刚建链就记一次「未回」。
                    ping_interval.tick().await;
                    let mut missed = 0u32;

                    'session: loop {
                        tokio::select! {
                            _ = ping_interval.tick() => {
                                if let Err(e) = write.send(Message::Ping(vec![].into())).await {
                                    warn!(%peer_id, "ping send: {e}");
                                    break 'session;
                                }
                                missed += 1;
                                if missed >= WS_MAX_MISSED_PONGS {
                                    warn!(%peer_id, count = missed, "WS heartbeat missed, closing");
                                    break 'session;
                                }
                            }
                            event = rx.recv() => {
                                let event = match event {
                                    Some(e) => e,
                                    None => break 'session,
                                };
                                let json = match serde_json::to_string(&event) {
                                    Ok(s) => s,
                                    Err(e) => { error!(%e, "WS serialize"); continue; }
                                };
                                if let Err(e) = write.send(Message::Text(json.into())).await {
                                    warn!(%peer_id, "write: {e}");
                                    break 'session;
                                }
                            }
                            msg = read.next() => {
                                match msg {
                                    Some(Ok(Message::Text(text))) => {
                                        missed = 0;
                                        if let Ok(event) = serde_json::from_str::<WsEvent>(&text) {
                                            let _ = session::handle_inbound(&state, &peer_id, event).await;
                                        }
                                    }
                                    Some(Ok(Message::Pong(_))) => { missed = 0; }
                                    Some(Ok(Message::Ping(data))) => {
                                        missed = 0;
                                        let _ = write.send(Message::Pong(data)).await;
                                    }
                                    Some(Ok(Message::Close(_))) | None => {
                                        info!(%peer_id, "outbound WS closed");
                                        break 'session;
                                    }
                                    Some(Err(e)) => {
                                        warn!(%peer_id, "read err: {e}");
                                        break 'session;
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }

                    // 尽力发一帧 Close：让对端立刻知道是正常断开，而不是等心跳判死。
                    let _ = tokio::time::timeout(
                        Duration::from_millis(200),
                        write.send(Message::Close(None)),
                    )
                    .await;
                    state.ws.unregister(&peer_id, gen);
                    state.emit_devices_changed();
                    if !state.ws.has_connection(&peer_id) {
                        crate::clipboard_sync::on_link_down(&state, &peer_id);
                    }
                    // Reachability is not ours to judge: a dropped link says
                    // nothing about whether the peer still answers HTTP (push
                    // works without WS). mDNS and the probe demote it if it is
                    // really gone.
                }
                Err(e) => {
                    // 明确拒绝（对端点过「断开」/ 不认我们的 token）：停手并留下理由，
                    // 继续拨只是每分钟往对端门口敲一次，永远不会变成连接。
                    let stop = match &e {
                        crate::net::DialError::Ws(inner) => stop_reason_for(inner),
                        _ => None,
                    };
                    if let Some(reason) = stop {
                        info!(%peer_id, error = %e, "link refused, giving up until the situation changes");
                        state
                            .ws
                            .set_link_state(&peer_id, LinkState::Stopped { reason });
                        // 停手理由要当场送到界面：不然这一行会一直停在「杂项」上，用户根本
                        // 看不出"为什么要重新配对"（`set_link_state` 自己不广播）。
                        state.emit_devices_changed();
                        return;
                    }
                    retry.fails += 1;
                    if auto && retry.fails > AUTO_RETRY_ATTEMPTS {
                        // 待命期间的偶发尝试（对端被探活看到在线，但链路仍连不上）：
                        // 一分钟一次，别再往日志里灌 warn。
                        debug!(%peer_id, "connect failed: {e}");
                    } else {
                        warn!(
                            %peer_id,
                            "connect failed: {e}, retry {}s",
                            retry.backoff
                        );
                    }
                    state.ws.set_link_state(&peer_id, LinkState::Retrying);
                    let delay = retry.next_backoff();
                    if wait_or_wake(&loop_wake, delay).await {
                        retry.reset();
                    }
                }
            }
        }
    };

    // 拨号任务的启动收口见 `task::spawn`：同步命令（主线程、没有 reactor）会退到 Tauri 的
    // 全局运行时，所以这里不再有"起不来"的分支。
    let handle = crate::task::spawn("outbound ws link", body);
    // peer_id was moved into the async block; register via the pre-cloned id.
    state_reg
        .ws
        .register_task(&pid_for_register, handle, wake);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 自动拨号的"待命"边界：够次数 + 对端不在线才停手；对端一上线立刻放行。
    /// 用户点「连接」永远放行（他就在屏幕前，随时能点「断开」）。
    #[test]
    fn auto_dial_backs_off_once_the_budget_is_spent_and_the_peer_is_absent() {
        // 用户点的：不受预算限制，也不看在线状态
        assert!(should_dial(false, 0, false));
        assert!(should_dial(false, AUTO_RETRY_ATTEMPTS, false));
        assert!(should_dial(false, 99, false));

        // 自动（重启恢复）：预算内照试（对端可能刚开机、地址可能刚变）
        assert!(should_dial(true, 0, false));
        assert!(should_dial(true, AUTO_RETRY_ATTEMPTS - 1, false));

        // 预算用尽且对端不在线 → 待命，不再发 TCP（每次都要等满超时才报 10060）
        assert!(!should_dial(true, AUTO_RETRY_ATTEMPTS, false));
        assert!(!should_dial(true, AUTO_RETRY_ATTEMPTS + 3, false));

        // 对端上线（探活成功 / mDNS 重新发现）→ 立刻放行下一轮
        assert!(should_dial(true, AUTO_RETRY_ATTEMPTS, true));
        assert!(should_dial(true, 99, true));
    }

    fn http_err(status: u16) -> tokio_tungstenite::tungstenite::Error {
        tokio_tungstenite::tungstenite::Error::Http(Box::new(
            tokio_tungstenite::tungstenite::http::Response::builder()
                .status(status)
                .body(None)
                .expect("build response"),
        ))
    }

    /// 只有**明确拒绝**才停手：403 = 对端点过「断开」，401 = 它不认我们的 token。
    /// 其余（服务端打嗝、连接被拒、超时、链路刚断）都是"现在不行"，必须继续退避重试 ——
    /// 把它们也当成停手，就等于把网络抖动升级成"再也连不回来"。
    #[test]
    fn only_explicit_refusals_stop_the_loop() {
        assert_eq!(
            stop_reason_for(&http_err(403)),
            Some(StopReason::PeerDisconnected)
        );
        assert_eq!(
            stop_reason_for(&http_err(401)),
            Some(StopReason::TokenRejected)
        );
        assert_eq!(stop_reason_for(&http_err(503)), None, "服务端打嗝不算停手");
        assert_eq!(
            stop_reason_for(&tokio_tungstenite::tungstenite::Error::ConnectionClosed),
            None,
            "链路断开要重连，不是停手"
        );
    }

    /// 抖动的意义：多台设备同时开机时别在同一秒一起砸过来；范围必须收在 ±20% 且 ≥1s。
    #[test]
    fn backoff_jitter_stays_within_twenty_percent() {
        for nominal in [5u64, 10, 20, 40, 60] {
            let spread = (nominal / 5).max(1);
            for _ in 0..200 {
                let got = jittered(nominal).as_secs();
                assert!(
                    (nominal - spread..=nominal + spread).contains(&got),
                    "{nominal}s 的抖动越界：{got}s"
                );
            }
        }
        let samples: std::collections::HashSet<u64> =
            (0..50).map(|_| jittered(60).as_secs()).collect();
        assert!(samples.len() > 1, "抖动得真的抖，不能退化成定值");
    }

    /// 界面按这个形状渲染（`src/lib/types.ts`）：改字段名 = 改前后端契约。
    #[test]
    fn link_state_serializes_for_the_ui() {
        let value = |s: LinkState| serde_json::to_value(s).unwrap();
        assert_eq!(
            value(LinkState::Connected),
            serde_json::json!({ "kind": "connected" })
        );
        assert_eq!(
            value(LinkState::Retrying),
            serde_json::json!({ "kind": "retrying" })
        );
        assert_eq!(
            value(LinkState::Waiting),
            serde_json::json!({ "kind": "waiting" })
        );
        assert_eq!(
            value(LinkState::Stopped {
                reason: StopReason::PeerDisconnected
            }),
            serde_json::json!({ "kind": "stopped", "reason": "peerDisconnected" })
        );
        assert_eq!(
            value(LinkState::Stopped {
                reason: StopReason::TokenRejected
            }),
            serde_json::json!({ "kind": "stopped", "reason": "tokenRejected" })
        );
        assert_eq!(
            value(LinkState::Stopped {
                reason: StopReason::LocalDisconnected
            }),
            serde_json::json!({ "kind": "stopped", "reason": "localDisconnected" })
        );
    }

    /// 「需配对」= **关系已经不成立**，只有两个理由算数；有人主动断开（本机/对端点「断开」）
    /// 不是。这道判定同时决定界面那颗红点、和"对端发来的配对邀请要不要放行"（见 `routes_pair`），
    /// 放宽一档就等于把主动断开也变成静默接受邀请。
    #[test]
    fn needs_repair_only_for_dead_relationships() {
        let ws = WsManager::new();
        assert!(
            !ws.needs_repair("peer-a"),
            "没有拨号状态 = 没有拨号意图，不算需配对"
        );
        ws.set_link_state("peer-a", LinkState::Retrying);
        assert!(!ws.needs_repair("peer-a"));
        ws.set_link_state("peer-a", LinkState::Connected);
        assert!(!ws.needs_repair("peer-a"));

        for reason in [StopReason::LocalDisconnected, StopReason::PeerDisconnected] {
            ws.set_link_state("peer-a", LinkState::Stopped { reason });
            assert!(
                !ws.needs_repair("peer-a"),
                "{reason:?} 是主动断开，不是关系失效"
            );
        }
        for reason in [StopReason::TokenRejected, StopReason::IdentityChanged] {
            ws.set_link_state("peer-a", LinkState::Stopped { reason });
            assert!(ws.needs_repair("peer-a"), "{reason:?} 才是需重新配对");
        }

        ws.clear_link_state("peer-a");
        assert!(!ws.needs_repair("peer-a"));
    }

    /// 出站队列**有界**、且满了就按停滞处理：掐线（`send` 返回 false → 调用方退回 HTTP），
    /// 绝不继续往队列里堆。容量之内那一段同时钉住"正常路径一条不丢"。
    #[test]
    fn a_full_queue_disconnects_the_session_instead_of_growing() {
        let ws = WsManager::new();
        let (tx, rx) = mpsc::channel::<WsEvent>(EVENT_QUEUE_CAPACITY);
        ws.register("peer-a", tx);
        let event = WsEvent::PeerOffline {
            peer_id: "peer-a".into(),
        };

        for i in 0..EVENT_QUEUE_CAPACITY {
            assert!(
                ws.send("peer-a", event.clone()),
                "容量之内第 {i} 条不该失败"
            );
        }
        assert_eq!(rx.len(), EVENT_QUEUE_CAPACITY, "容量之内一条都不该丢");
        assert!(ws.has_connection("peer-a"), "还没满，链路照旧算在册");

        assert!(
            !ws.send("peer-a", event),
            "满了必须掐线（返回 false = 既有语义里的「此刻没有长连接」）"
        );
        assert!(
            !ws.has_connection("peer-a"),
            "掐线 = 注销这条会话（调用方据此退回 HTTP）"
        );
        assert_eq!(rx.len(), EVENT_QUEUE_CAPACITY, "队列自己不再长");
    }

    fn base_wake_input() -> WakeInput {
        WakeInput {
            blocked: false,
            paired: true,
            remembered: true,
            paused: false,
            connected: false,
            stopped: false,
            has_dial_task: true,
        }
    }

    /// 回前台 / 发消息的唤醒边界：只动记着长连接且已配对的设备；已连接、暂停、停手、
    /// 拉黑、未配对、没有长连接意图的一律不打扰；有循环就唤醒，没有才重拨。
    #[test]
    fn wake_policy_targets_only_remembered_paired_idle_links() {
        assert_eq!(wake_policy(&base_wake_input()), WakeAction::WakeLoop);
        assert_eq!(
            wake_policy(&WakeInput {
                has_dial_task: false,
                ..base_wake_input()
            }),
            WakeAction::Restart
        );

        let skipped = [
            ("被拉黑", WakeInput { blocked: true, ..base_wake_input() }),
            ("未配对", WakeInput { paired: false, ..base_wake_input() }),
            (
                "没记着长连接",
                WakeInput { remembered: false, ..base_wake_input() },
            ),
            ("用户点过「断开」", WakeInput { paused: true, ..base_wake_input() }),
            ("已经连着", WakeInput { connected: true, ..base_wake_input() }),
            (
                "明确停手（对端断开 / 需重新配对）",
                WakeInput { stopped: true, ..base_wake_input() },
            ),
            (
                "没有存活循环也不能绕过暂停",
                WakeInput {
                    paused: true,
                    has_dial_task: false,
                    ..base_wake_input()
                },
            ),
        ];
        for (why, input) in skipped {
            assert_eq!(
                wake_policy(&input),
                WakeAction::Skip,
                "{why} 不该被回前台 / 发消息唤醒"
            );
        }
    }

    /// 唤醒把退避与失败预算清零（重新按 auto 预算试一轮）；对端一直离线时预算用尽后
    /// 停回待命 —— 不能形成立刻 TCP 重拨的忙循环。
    #[test]
    fn wake_resets_backoff_and_budget_and_offline_returns_to_waiting() {
        let mut retry = DialRetry::new();
        for i in 1..=AUTO_RETRY_ATTEMPTS {
            retry.fails += 1;
            let delay = retry.next_backoff();
            assert!(delay >= Duration::from_secs(1), "第 {i} 次失败退避至少 1s");
        }
        assert_eq!(retry.backoff, 60, "退避翻倍封顶 60s");
        assert_eq!(retry.fails, AUTO_RETRY_ATTEMPTS);
        assert!(
            !should_dial(true, retry.fails, false),
            "离线时预算用尽必须回待命，不能忙循环"
        );
        assert!(should_dial(true, retry.fails, true), "对端在线时立刻放行");

        // 回前台 / 发消息唤醒：退避与连续失败清零，即使对端还没被探活看到也按预算试一轮。
        retry.reset();
        assert_eq!(retry.fails, 0);
        assert_eq!(retry.backoff, 5);
        assert!(should_dial(true, retry.fails, false));
    }

    /// 唤醒信号必须能打断 15s 待命 / 60s 退避睡眠，且不会留下过期许可让下一次睡眠空转。
    #[tokio::test]
    async fn dial_wake_interrupts_waits_without_leaving_spurious_wakeups() {
        let wake = DialWake::new();
        wake.request();
        let started = Instant::now();
        assert!(wait_or_wake(&wake, Duration::from_secs(60)).await);
        assert!(started.elapsed() < Duration::from_secs(1));

        // 请求已经消费：下一次等待照常睡满（没有被过期许可立刻叫醒）。
        let started = Instant::now();
        assert!(!wait_or_wake(&wake, Duration::from_millis(30)).await);
        assert!(started.elapsed() >= Duration::from_millis(20));

        // 等待期间被请求：同样立刻返回。
        let wake = Arc::new(DialWake::new());
        let waiter = Arc::clone(&wake);
        let task =
            tokio::spawn(async move { wait_or_wake(&waiter, Duration::from_secs(60)).await });
        tokio::task::yield_now().await;
        wake.request();
        let woken = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("wake must interrupt the sleep quickly")
            .expect("waiter task panicked");
        assert!(woken);
    }

    /// `Resumed` 与 `Focused(true)`（以及前端可见性 / 原生 onResume）往往连着触发：
    /// 防抖窗口内只执行一次，过了窗口才重新执行。
    #[test]
    fn foreground_resume_is_debounced_for_a_burst_of_triggers() {
        let ws = WsManager::new();
        let t0 = Instant::now();
        assert!(ws.claim_foreground_resume(t0), "首次触发必须执行");
        assert!(
            !ws.claim_foreground_resume(t0 + Duration::from_millis(50)),
            "Resumed 后紧跟的 Focused(true) 必须被合并"
        );
        assert!(!ws.claim_foreground_resume(
            t0 + FOREGROUND_RESUME_DEBOUNCE - Duration::from_millis(1)
        ));
        assert!(
            ws.claim_foreground_resume(t0 + FOREGROUND_RESUME_DEBOUNCE),
            "过了防抖窗口的新一轮回前台要执行"
        );
        assert!(!ws.claim_foreground_resume(
            t0 + FOREGROUND_RESUME_DEBOUNCE + Duration::from_millis(100)
        ));
    }

    /// 唤醒只给已注册循环打信号，不新起任务；没有循环的设备返回 false（由调用方决定重拨）。
    #[tokio::test]
    async fn wake_dial_signals_the_registered_loop_without_respawning() {
        let ws = WsManager::new();
        let wake = Arc::new(DialWake::new());
        let handle = tokio::spawn(std::future::pending::<()>());
        ws.register_task("peer-a", handle, Arc::clone(&wake));
        assert!(ws.has_dial_task("peer-a"));
        assert!(ws.wake_dial("peer-a"));
        assert!(wake.take(), "唤醒信号要打在已注册的循环上");
        assert!(
            !ws.wake_dial("peer-other"),
            "没有循环的 peer 不该假装唤醒成功"
        );
        ws.abort_dial("peer-a");
        assert!(!ws.has_dial_task("peer-a"));
    }

    fn wake_test_state(tag: &str) -> (Arc<AppState>, String) {
        let dir = crate::test_support::TestDir::new(tag);
        std::fs::create_dir_all(&dir).unwrap();
        let state = Arc::new(AppState::new(
            crate::config::test_config(),
            dir.join("config.toml"),
        ));
        let peer_id = format!("peer-wake-{}", uuid::Uuid::new_v4().simple());
        let token = "cd".repeat(32);
        crate::credential::set_peer(&peer_id, &token).unwrap();
        state.add_peer_book(crate::config::PeerDevice {
            id: peer_id.clone(),
            name: "PC".into(),
            ip: "127.0.0.1".into(),
            port: 1,
            online: false,
            paired: true,
            auto_connect: true,
            paused: false,
            relay: None,
        });
        (state, peer_id)
    }

    /// `WakeLoop` 兜底复用判定快照（`stopped`），不再二次读 `link_state`：
    /// - 判定时未停手（stopped=false）但循环恰在落地前退出并写下 `Stopped` → 兜底走
    ///   `dial_now(auto)`，其原子闸门拒绝覆盖停手理由，也不新起循环；
    /// - 判定时已停手（stopped=true）→ 即使此刻 `link_state` 不是 `Stopped` 且没有存活
    ///   循环，也不该兜底重拨。
    #[tokio::test]
    async fn wake_loop_fallback_uses_the_decision_snapshot_and_never_overrides_stopped() {
        let (state, peer_id) = wake_test_state("ws_wake_fallback");

        // 竞态：判定快照非 Stopped，随后循环因 401 写下 TokenRejected 并退出（无任务）。
        state.ws.set_link_state(
            &peer_id,
            LinkState::Stopped {
                reason: StopReason::TokenRejected,
            },
        );
        wake_loop(&state, &peer_id, "test", false);
        assert_eq!(
            state.ws.link_state(&peer_id),
            Some(LinkState::Stopped {
                reason: StopReason::TokenRejected
            }),
            "自动重拨不得把明确停手理由覆盖成 Retrying"
        );
        assert!(
            !state.ws.has_dial_task(&peer_id),
            "已停手的设备不得再起拨号循环"
        );

        // 判定快照已停手：即使此刻状态不是 Stopped 且没有循环，也不兜底重拨。
        state.ws.set_link_state(&peer_id, LinkState::Waiting);
        wake_loop(&state, &peer_id, "test", true);
        assert_eq!(
            state.ws.link_state(&peer_id),
            Some(LinkState::Waiting),
            "判定时已停手不该被兜底分支改写"
        );
        assert!(
            !state.ws.has_dial_task(&peer_id),
            "判定时已停手不得兜底重拨"
        );

        let _ = crate::credential::remove_peer(&peer_id);
    }

    /// 自动路径（wake / 回前台 / 待命重拨）绝不覆盖 `Stopped`（这些理由都不设 paused），
    /// 手动「连接」仍然能清掉停手理由重新拨号。
    #[tokio::test]
    async fn auto_dial_keeps_every_stopped_reason_and_manual_clears_it() {
        let (state, peer_id) = wake_test_state("ws_auto_stopped");
        for reason in [
            StopReason::TokenRejected,
            StopReason::IdentityChanged,
            StopReason::PeerDisconnected,
            StopReason::PeerRejected,
        ] {
            state.ws.set_link_state(&peer_id, LinkState::Stopped { reason });
            // 判定（wake_policy）走 Skip：连 wake 路径都不该碰它。
            assert_eq!(
                wake_remembered_peer(&state, &peer_id, "test"),
                WakeAction::Skip
            );
            // 竞态兜底：判定时未停手、落地前才写下 Stopped → dial_now 自动路径必须原子拒绝。
            dial_now(&state, &peer_id, false, true);
            assert_eq!(
                state.ws.link_state(&peer_id),
                Some(LinkState::Stopped { reason }),
                "{reason:?} 被自动重拨覆盖了"
            );
            assert!(
                !state.ws.has_dial_task(&peer_id),
                "{reason:?} 停手后不得起拨号循环"
            );
        }
        // 手动「连接」是用户的明确指令：清掉停手理由并进入重拨。
        state.ws.set_link_state(
            &peer_id,
            LinkState::Stopped {
                reason: StopReason::TokenRejected,
            },
        );
        dial_now(&state, &peer_id, true, false);
        assert_eq!(state.ws.link_state(&peer_id), Some(LinkState::Retrying));
        assert!(state.ws.has_dial_task(&peer_id));
        state.ws.abort_dial(&peer_id);
        let _ = crate::credential::remove_peer(&peer_id);
    }

    /// 发消息唤醒与回前台同一套判据：没建立过长连接意图的已配对设备不因发消息被强制拨号，
    /// 记着长连接的设备立刻起循环；点过「断开」的不会被发消息绕过。
    #[tokio::test]
    async fn send_wake_only_dials_remembered_paired_peers() {
        let dir = crate::test_support::TestDir::new("ws_send_wake");
        std::fs::create_dir_all(&dir).unwrap();
        let state = Arc::new(AppState::new(
            crate::config::test_config(),
            dir.join("config.toml"),
        ));
        let peer_id = format!("peer-send-{}", uuid::Uuid::new_v4().simple());
        let token = "ab".repeat(32);
        crate::credential::set_peer(&peer_id, &token).unwrap();
        state.add_peer_book(crate::config::PeerDevice {
            id: peer_id.clone(),
            name: "PC".into(),
            ip: "127.0.0.1".into(),
            port: 1,
            online: false,
            paired: true,
            auto_connect: false,
            paused: false,
            relay: None,
        });

        // 没记着长连接（auto_connect=false）：发消息不得强行拨号。
        wake_link_on_send(&state, &peer_id);
        assert!(!state.ws.has_dial_task(&peer_id));
        assert_eq!(state.ws.link_state(&peer_id), None);

        // 记着长连接：发消息立刻按 auto 语义起循环（不带 manual，状态进「重连中」）。
        state.set_link_intent(&peer_id, LinkIntent::Wanted);
        wake_link_on_send(&state, &peer_id);
        assert!(
            state.ws.has_dial_task(&peer_id),
            "记着长连接的对端发消息应立刻起拨号循环"
        );
        assert_eq!(state.ws.link_state(&peer_id), Some(LinkState::Retrying));

        // 点过「断开」：即使旧任务存在也已被停掉，发消息不得绕过暂停重新拨号。
        state.ws.pause(&peer_id);
        state.set_link_intent(&peer_id, LinkIntent::Paused);
        wake_link_on_send(&state, &peer_id);
        assert!(
            !state.ws.has_dial_task(&peer_id),
            "「断开」暂停的对端不该因发消息被拨号"
        );

        state.ws.abort_dial(&peer_id);
        let _ = crate::credential::remove_peer(&peer_id);
    }
}
