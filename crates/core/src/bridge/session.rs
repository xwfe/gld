//! 远端连接的生命周期：按需打开、一个成员一条、空闲了收掉。
//!
//! hub 路由只管「这次该找谁」，连接活多久是这里的事。
//!
//! 三条规矩来自 RFC-0002 5.4，改代码时哪条都别松：
//!
//! 1. **按需打开，不预热。**ccnm 的 bridge 在 MCP 握手之前就去拿 Runtime 的
//!    写锁了（coding 模式）。hub 一启动就把所有成员连上，等于替所有人先把
//!    远端的写锁占住。
//! 2. **一个成员一条连接，调用串行。**`read_output` 这类引用只在开出它的那条
//!    连接里有效；同一条连接上并发调用，远端的 writer guard 也不允许。
//! 3. **远端 I/O 绝不在全局锁里做。**连接表的锁只用来「拿到某个成员的槽位」，
//!    真正等远端回话时它已经放开了——否则一个 SSH 黑洞会把整个 hub 卡死
//!    （验收项 H05）。
//!
//! ## 预算是多少，为什么是这个数
//!
//! | 名字 | 值 | 为什么 |
//! | --- | --- | --- |
//! | [`HANDSHAKE_TIMEOUT`] | 30 秒 | bridge 要先 SSH 连过去、在对面把进程起起来。本机 ccnm 通常一秒内，跨机看网络 |
//! | [`CALL_TIMEOUT`] | 60 秒 | 只读工具在远端本身是毫秒级，这个预算基本全留给网络和一次读的传输量 |
//! | [`IDLE_AFTER`] | 5 分钟 | 一轮对话里模型连着读文件的间隔远小于它；超过就说明这轮结束了，不该白占一条 SSH |
//! | [`CLOSE_GRACE`] | 20 秒 | 等对面自己收尾释放写锁的时间，到点才动手杀 |
//!
//! coding 另有一个 [`CODING_IDLE_AFTER`]（2 分钟），比只读的短，因为它占着
//! 远端工作树的写锁；这条连接上还挂着后台命令时改用
//! [`CODING_IDLE_WITH_BACKGROUND`]（10 分钟），否则两分钟就把别人正跑着的
//! 构建收掉了。握手、单次调用和关闭宽限两种模式共用。
//!
//! **[`CALL_TIMEOUT`] 是 hub 自己的预算，远端不知道它。**所以两个往远端发的
//! 时间参数要在这边先压住：`wait_ms` 超了就拒
//! （[`remote_tools::MAX_WAIT_MS`](super::tools::MAX_WAIT_MS)），前台
//! `exec_command` 不给期限就替它填一个
//! （[`MAX_FOREGROUND_TIMEOUT_MS`](super::tools::MAX_FOREGROUND_TIMEOUT_MS)）
//! ——ccnm 的默认期限是 120 秒，比这里的预算长一倍，撞上去就是连接被丢、
//! coding 会话结束、远端把这个会话的后台命令全停掉。
//!
//! ## coding 会话
//!
//! coding 不是"换个模式再调一次"，是一段**写租约**：
//!
//! - [`Connections::begin_coding`] 开一条 `--mode coding` 的连接并发一个随机
//!   句柄。开连接这一步就把远端的写锁拿了（ccnm 协议 4.4），所以别人占着时
//!   这里直接失败，不排队也不降级。
//! - 句柄**不是授权**：每次调用都要把主体、成员、连接代次重新对一遍
//!   （RFC 5.3）。对不上一律报同一个错，不帮人区分"存在但不属于你"。
//! - 传输层一断，会话就结束，**绝不偷偷重开**。重开是新会话，新的
//!   `output_ref` 空间（ccnm 协议 6.3「没有 resume」）；悄悄重开会让调用方
//!   手里的 ref 指向不存在的东西，而它看起来一切正常。
//! - read 和 coding 是**两条独立连接**。让只读调用去挤 coding
//!   那条的话，一次 `remote_read_file` 就能把别人的写会话连同 `output_ref`
//!   一起弄没。

mod coding;

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use self::coding::Lease;

pub use gld_transport::capabilities::{Offered, RemoteGeneration};

use super::member::{CcnmMember, Mode};
use super::peer::{ChildTransport, Peer, PeerError, Transport};

pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
pub const CALL_TIMEOUT: Duration = Duration::from_secs(60);
pub const IDLE_AFTER: Duration = Duration::from_secs(5 * 60);

/// 关一条连接时，等对面自己收尾多久才动手杀。
///
/// **不能比远端收尾要的时间短。**ccnm 读到 EOF 之后要停掉这个会话起的所有
/// 命令才退出：每条先 TERM、2 秒后 KILL，一个信号都够不着的等 10 秒才放弃
/// （它的 `jobs::STOP_GIVE_UP`）。原来这里给 5 秒，正常情况够——真实组合测试
/// （`tests/ccnm_background_lifecycle.rs`）在机器忙的时候跑出了不够的那次：
/// gld 到点 `SIGKILL` 了 ccnm，而 **ccnm 一旦被强杀，它起的进程组就没人收**，
/// 那个 `sleep 60` 的 ppid 变成 1，留在远端；远端写锁的 `held` 标记也还在，
/// 要人工恢复。所以宁可多等：这个等待几乎从不用满（正常几百毫秒），而用满
/// 之后的代价是远端留孤儿。
pub const CLOSE_GRACE: Duration = Duration::from_secs(20);

/// coding 会话闲多久就收掉。
///
/// 比只读的 5 分钟短，因为它**占着远端工作树的写锁**：闲着不放等于挡住那台
/// 机器上所有想写这个项目的人（包括 ccnm 自己的 Managed session）。一轮
/// patch → test → 看结果 从不会停两分钟；真停了就说明这轮结束了。
///
/// 跑着的**前台** `exec_command` 不受它影响：调用在途时槽位的锁拿不到，
/// [`is_idle`] 一律判为"不闲"。后台命令不一样，见
/// [`CODING_IDLE_WITH_BACKGROUND`]。
pub const CODING_IDLE_AFTER: Duration = Duration::from_secs(2 * 60);

/// 这条连接上还有后台命令没被停掉时，coding 会话闲多久才收。
///
/// **两分钟对后台命令是错的判据。**`run_in_background` 起的命令一返回就不再
/// 是"在途调用"，[`is_idle`] 那两道判断都看不见它：槽位没人持有、锁拿
/// 得到、`last_used` 停在启动那一刻。于是模型起一个构建、转头去想别的事，
/// 两分钟后下一个请求进来找槽位，就顺手把这条连接收了——远端 ccnm 在连接结束
/// 时会停掉这个会话起的所有命令，那个构建就这么没了，而且没人说过一句话。
///
/// 所以有后台命令挂着的时候换一个长阈值。它**不是**"任务可以永远跑"：写锁还
/// 占着别人的工作树，十分钟是个有尽头的数，正好也是 ccnm 前台命令的最长期限。
/// 真要长活的服务，那是 Runtime 上 systemd / launchd 的事，不是一条 MCP 连接
/// 能担的（ccnm 协议第 6 节：session-bound，没有租约也没有跨连接恢复）。
pub const CODING_IDLE_WITH_BACKGROUND: Duration = Duration::from_secs(10 * 60);

/// 同一个 coding 会话上已经有调用在跑时，第二个调用等多久才报"忙"。
///
/// 会话内的调用必须串行（RFC-0002 5.4：不能在同一 writer 内并发 patch 与
/// exec），但**串行不等于无限排队**。远端的 `exec_command` 最长能跑 10 分钟，
/// 让第二个请求在锁上干等 10 分钟，Web 那头的 HTTP 早就断了——RFC 5.2 专门
/// 警告过这件事。等一小会儿盖住"前一个刚好要结束"，之后明确回一句"还在跑"，
/// 比挂着强。
const CODING_BUSY_GRACE: Duration = Duration::from_secs(2);

/// 握手时报给远端的客户端名，会进 ccnm 那边的日志。
const CLIENT_NAME: &str = "gld-hub";

/// 怎么把一条通往远端的通道开出来。
///
/// 抽出来是为了测试能塞合成通道进去：连接的开关、代次、空闲回收这些逻辑
/// 不需要真的起 SSH 才能验（验收项 H1「用合成 stdio peer 验证」）。
pub trait Open: Send + Sync {
    fn open(&self, member: &CcnmMember, mode: Mode) -> Result<Box<dyn Transport>, PeerError>;
}

/// 真起一个 `ccnm mcp bridge` 子进程。argv 全部来自成员配置，见
/// [`CcnmMember::bridge_argv`]。
pub struct Spawn;

impl Open for Spawn {
    fn open(&self, member: &CcnmMember, mode: Mode) -> Result<Box<dyn Transport>, PeerError> {
        let (program, args) = member.bridge_argv(mode);
        Ok(Box::new(ChildTransport::spawn(&program, &args)?))
    }
}

/// 一条开着的连接。
struct Live {
    peer: Peer<Box<dyn Transport>>,
    last_used: Instant,
    /// 对面握手时报的工具表。
    offered: Offered,
    /// 这条连接上起了多少个后台命令还没被显式停掉。
    ///
    /// 只看**请求**：`exec_command` 带 `run_in_background: true` 成功了就 +1，
    /// `stop_command` 成功了就 -1。不去解析远端结果的文本——那是 ccnm 的契约，
    /// 措辞一变这边就会跟着错，而这个数只用来挑一个空闲阈值
    /// （[`CODING_IDLE_WITH_BACKGROUND`]），不精确的代价是连接多活一会儿。
    ///
    /// 因此它是个**上界**：命令自己跑完了没人来 `stop_command`，数就一直挂着。
    /// 长阈值到点照样回收，所以挂着的锁有明确尽头。
    background: usize,
}

/// 丢掉一条连接就等于关掉它：先让对面读到 EOF，再等它退出。
///
/// 写成 `Drop` 而不是到处显式调 close，是因为回收的路径有好几条——空闲到期、
/// 配置变了、成员被移出 hub、hub 关掉——每条都记得关一次迟早会漏一条，
/// 漏掉的后果是远端的写锁留着 `held` 标记，要人工恢复。
impl Drop for Live {
    fn drop(&mut self) {
        self.peer.shutdown(CLOSE_GRACE);
    }
}

/// 只读连接可以在断线后重开，但不能沿用另一个主体或另一份配置开的连接。
struct ReadSlot {
    serial: u64,
    principal: String,
    member: CcnmMember,
    connection: Arc<Mutex<Option<Live>>>,
}

/// 在途请求也持有槽位引用，不能把它正要使用的连接当成空闲。
fn is_idle(connection: &Mutex<Option<Live>>, after: Duration, with_background: Duration) -> bool {
    connection.try_lock().is_ok_and(|guard| {
        guard.as_ref().is_none_or(|live| {
            let limit = if live.background > 0 {
                with_background
            } else {
                after
            };
            live.last_used.elapsed() >= limit
        })
    })
}

/// 一次调用对「这条连接上挂着几个后台命令」的影响。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackgroundChange {
    None,
    Started,
    Stopped,
}

impl BackgroundChange {
    fn apply(self, count: usize) -> usize {
        match self {
            BackgroundChange::None => count,
            BackgroundChange::Started => count + 1,
            // 停一个早就自己结束的命令也走这里。数只是个上界（见
            // [`Live::background`]），减多了顶多让连接早点被回收，不会让它
            // 多占着别人的写锁。
            BackgroundChange::Stopped => count.saturating_sub(1),
        }
    }
}

/// 只看请求，不看结果——理由见 [`Live::background`]。
fn background_change(tool: &str, arguments: &Value) -> BackgroundChange {
    match tool {
        "exec_command" if arguments.get("run_in_background") == Some(&Value::Bool(true)) => {
            BackgroundChange::Started
        }
        "stop_command" => BackgroundChange::Stopped,
        _ => BackgroundChange::None,
    }
}

/// MCP 结果里的 `isError`：这个工具没干成。跟传输层的错是两回事。
fn is_tool_error(result: &Value) -> bool {
    result.get("isError") == Some(&Value::Bool(true))
}

/// hub 手里所有远端连接。
pub struct Connections {
    opener: Box<dyn Open>,
    idle_after: Duration,
    coding_idle_after: Duration,
    coding_idle_with_background: Duration,
    coding_busy_grace: Duration,
    handshake_timeout: Duration,
    call_timeout: Duration,
    reads: Mutex<HashMap<String, ReadSlot>>,
    next_serial: AtomicU64,
    /// 以成员而非句柄为键：即使正在握手，这个成员也只有一个写者。
    writers: Mutex<HashMap<String, Lease>>,
}

/// coding 会话出的岔子。
///
/// 跟 [`PeerError`] 分开，因为「句柄不认」和「远端断了」对调用方是两件事：
/// 前者重新 begin 一次就行，后者要先搞清楚远端到底做了没有。
#[derive(Debug)]
pub enum CodingError {
    /// 这个句柄在这里没用：不存在、不是你的、不是这个成员的，或者配置已经变了。
    /// **四种情况报同一个错**，不帮人区分「存在但不属于你」。
    NoSuchSession,
    /// 句柄本来是对的，但它那条连接已经没了（空闲回收、断线、成员被摘掉）。
    /// 没有 resume：要接着写就重新 begin，旧的 `output_ref` 全部作废。
    SessionEnded,
    /// 这个会话上还有一个调用没跑完。会话内串行，不并发。
    Busy,
    /// 另一个主体已经占有这个成员的写槽，不影响它的连接。
    WriterBusy,
    Peer(PeerError),
}

impl std::fmt::Display for CodingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // 不区分已回收、从未存在和属于别人的句柄。
            CodingError::NoSuchSession => write!(
                f,
                "that coding handle is not open on this workspace -- either it was never opened \
                 here, or the session has ended and anything it had running in the background on \
                 that machine was stopped with it; call remote_coding_begin for a new one"
            ),
            CodingError::SessionEnded => write!(
                f,
                "that coding session has ended, so anything it had running in the background on \
                 that machine was stopped with it and its output_ref values are gone; \
                 call remote_coding_begin for a new one"
            ),
            CodingError::Busy => write!(
                f,
                "another call is still running on this coding session; remote sessions run one call at a time, so wait for it to finish"
            ),
            CodingError::WriterBusy => write!(f, "the writing session on this workspace is held by another caller or is closing; try again after it is released"),
            CodingError::Peer(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for CodingError {}

impl Connections {
    /// 真连远端用这个。
    pub fn new() -> Self {
        Self::with_opener(Box::new(Spawn))
    }

    pub fn with_opener(opener: Box<dyn Open>) -> Self {
        Connections {
            opener,
            idle_after: IDLE_AFTER,
            coding_idle_after: CODING_IDLE_AFTER,
            coding_idle_with_background: CODING_IDLE_WITH_BACKGROUND,
            coding_busy_grace: CODING_BUSY_GRACE,
            handshake_timeout: HANDSHAKE_TIMEOUT,
            call_timeout: CALL_TIMEOUT,
            reads: Mutex::new(HashMap::new()),
            next_serial: AtomicU64::new(0),
            writers: Mutex::new(HashMap::new()),
        }
    }

    /// 改预算。给测试用，也给以后做成配置留个口子。
    pub fn with_budgets(mut self, idle_after: Duration, call_timeout: Duration) -> Self {
        self.idle_after = idle_after;
        self.coding_idle_after = idle_after;
        self.handshake_timeout = call_timeout;
        self.call_timeout = call_timeout;
        self
    }

    /// 挂着后台命令时的空闲阈值。默认 [`CODING_IDLE_WITH_BACKGROUND`]；
    /// 测试把它调到几十毫秒，免得为了验这条真的等十分钟。
    ///
    /// **[`with_budgets`](Self::with_budgets) 不动它**：那条改的是普通空闲
    /// 阈值，而这两个数要能分开设，否则测不出"有后台命令时用的是另一个"。
    pub fn with_background_idle(mut self, after: Duration) -> Self {
        self.coding_idle_with_background = after;
        self
    }

    /// 会话内第二个调用等多久才报"忙"。默认 [`CODING_BUSY_GRACE`]；
    /// 测试把它调到几十毫秒，免得为了验这条真的等两秒。
    pub fn with_coding_busy_grace(mut self, grace: Duration) -> Self {
        self.coding_busy_grace = grace;
        self
    }

    /// 在这个成员的连接上调一个远端工具，没连就先连。
    ///
    /// `principal` 是调用方的主体标识（`AuthContext::tag()`）。它进代次，
    /// 所以**两个不同的主体拿到的是两条连接**，不是共用一条按成员 id 缓存的
    /// ——RFC-0002 5.3「不能只按 workspace ID 缓存长期 bridge」。它是已经脱敏
    /// 的短标识，不含任何凭据。
    ///
    /// 返回的是远端 MCP result 原样，包括 `isError: true`——那是工具自己说
    /// 这次没成，不是连接出问题（验收项 H04）。
    pub fn call(
        &self,
        principal: &str,
        member: &CcnmMember,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, PeerError> {
        self.reap_idle(Some(&member.id), None);
        let (slot, old) = {
            let mut reads = self.reads.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(slot) = reads
                .get(&member.id)
                .filter(|slot| slot.member == *member && slot.principal == principal)
            {
                (slot.connection.clone(), None)
            } else {
                let connection = Arc::new(Mutex::new(None));
                let old = reads.insert(
                    member.id.clone(),
                    ReadSlot {
                        serial: self.next_serial.fetch_add(1, Ordering::Relaxed),
                        principal: principal.to_owned(),
                        member: member.clone(),
                        connection: connection.clone(),
                    },
                );
                (connection, old)
            }
        };
        drop(old);
        let mut guard = slot.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_none() {
            *guard = Some(self.connect(member, Mode::Read)?);
        }
        let result = guard
            .as_mut()
            .expect("刚刚连上")
            .call(tool, arguments, self.call_timeout);
        if result.as_ref().is_err_and(connection_lost) {
            let dead = guard.take();
            drop(guard);
            drop(dead);
        }
        result
    }

    /// 成员离开或 Hub 停止，读连接与写租约一起退出。
    pub fn retain(&self, keep: &[String]) {
        self.retain_slots(|_, member| keep.contains(&member.id));
    }

    /// 读取成员配置之前取分界。慢请求拿着旧名单回来时，不能收掉期间新建的连接。
    pub(crate) fn before_member_snapshot(&self) -> u64 {
        self.next_serial.load(Ordering::Relaxed)
    }

    pub(crate) fn reconcile_members(
        &self,
        before: u64,
        still_configured: impl Fn(&CcnmMember) -> bool,
    ) {
        self.retain_slots(|serial, member| serial >= before || still_configured(member));
    }

    fn retain_slots(&self, keep: impl Fn(u64, &CcnmMember) -> bool) {
        let reads = detach_if(&self.reads, |_, slot| !keep(slot.serial, &slot.member));
        // 关闭中的连接仍占远端写锁，不能因新成员名单提前交给下一代。
        let writers = detach_if(&self.writers, |_, lease| {
            !lease.is_closing() && !keep(lease.serial, &lease.member)
        });
        drop((reads, writers));
    }

    /// 换代检查不清理写租约：后台命令可能还依赖它。只读连接的关闭不阻塞换代轮询。
    pub fn holds_member(&self, member_id: &str) -> bool {
        let (detached, reading) = {
            let mut reads = self.reads.lock().unwrap_or_else(|p| p.into_inner());
            let idle = reads
                .get(member_id)
                .is_some_and(|slot| self.read_idle(slot));
            let detached = if idle { reads.remove(member_id) } else { None };
            (detached, reads.contains_key(member_id))
        };
        if let Some(detached) = detached {
            std::thread::spawn(move || drop(detached));
        }
        reading
            || self
                .writers
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .contains_key(member_id)
    }

    pub fn close_all(&self) {
        self.retain(&[]);
        // 执行代可能在此后立即退出，不能把已开始的远端收尾留在阻塞线程里。
        self.finish_closing_writers();
    }

    pub fn open_count(&self) -> usize {
        let reads = self.reads.lock().unwrap_or_else(|p| p.into_inner()).len();
        reads + self.coding_count()
    }

    fn read_idle(&self, slot: &ReadSlot) -> bool {
        Arc::strong_count(&slot.connection) == 1
            && is_idle(&slot.connection, self.idle_after, self.idle_after)
    }

    fn reap_idle(&self, keep_read: Option<&str>, keep_writer: Option<&str>) {
        drop(detach_if(&self.reads, |id, slot| {
            Some(id.as_str()) != keep_read && self.read_idle(slot)
        }));
        drop(detach_if(&self.writers, |id, lease| {
            Some(id.as_str()) != keep_writer
                && Arc::strong_count(&lease.connection) == 1
                && is_idle(
                    &lease.connection,
                    self.coding_idle_after,
                    self.coding_idle_with_background,
                )
        }));
    }

    /// 开一条连接：握手，再读一次对面的工具表。任何一步不成都把刚起的进程
    /// 收掉，不留孤儿。
    ///
    /// 工具表是这条连接的一部分（见 [`Offered`]），所以在这里读，而不是每次
    /// 调用都问一遍：一条连接对着的是同一个远端进程，它的工具不会中途变。
    fn connect(&self, member: &CcnmMember, mode: Mode) -> Result<Live, PeerError> {
        let transport = self.opener.open(member, mode)?;
        let mut peer = Peer::new(transport);
        let opened = peer
            .initialize(CLIENT_NAME, self.handshake_timeout)
            .and_then(|_| peer.list_tools(self.handshake_timeout));
        match opened {
            Ok(tools) => {
                // 能力代次就是"握手报的 serverInfo + 这份工具表"，两样都在这儿，
                // 一起存进 `Offered`：拒绝的时候要说清是照着谁判的（跨仓 X10）。
                let offered = Offered::from_handshake(&tools, peer.server_info());
                Ok(Live {
                    peer,
                    last_used: Instant::now(),
                    offered,
                    background: 0,
                })
            }
            Err(error) => {
                peer.shutdown(CLOSE_GRACE);
                Err(error)
            }
        }
    }
}

impl Live {
    fn call(
        &mut self,
        tool: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<Value, PeerError> {
        self.offered.check(tool, &arguments)?;
        let change = background_change(tool, &arguments);
        let result = self.peer.call_tool(tool, arguments, timeout);
        if !result.as_ref().is_err_and(connection_lost) {
            self.last_used = Instant::now();
        }
        if result.as_ref().is_ok_and(|value| !is_tool_error(value)) {
            self.background = change.apply(self.background);
        }
        result
    }
}

/// 能力不支持时没有发请求；远端明确拒绝也不表示连接断了。
fn connection_lost(error: &PeerError) -> bool {
    !matches!(
        error,
        PeerError::Unsupported { .. } | PeerError::Remote { .. }
    )
}

/// Live 的析构会等子进程退出，交给调用方在表锁外释放。
fn detach_if<K: Eq + Hash, V>(
    table: &Mutex<HashMap<K, V>>,
    remove: impl FnMut(&K, &mut V) -> bool,
) -> Vec<V> {
    table
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .extract_if(remove)
        .map(|(_, value)| value)
        .collect()
}

impl Default for Connections {
    fn default() -> Self {
        Self::new()
    }
}

/// 在 `grace` 之内拿到锁，拿不到就返回 `None`。
///
/// `std::sync::Mutex` 没有带超时的 lock，所以是轮询。间隔 20 毫秒：一次远端
/// 调用最快也要几十毫秒，比这更密只是白转 CPU。
fn lock_within(
    slot: &Mutex<Option<Live>>,
    grace: Duration,
) -> Option<std::sync::MutexGuard<'_, Option<Live>>> {
    let deadline = Instant::now() + grace;
    loop {
        match slot.try_lock() {
            Ok(guard) => return Some(guard),
            // 上一个持有者 panic 了。锁里的东西可能是半截状态，但这里唯一
            // 的"半截"是那条连接，而它坏了会在下一次调用时被丢掉。
            Err(std::sync::TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{self, RecvTimeoutError};

    /// 合成通道：握手照答，`tools/call` 回一句话，记下自己被关过没有。
    struct Fake {
        opened_with: Vec<String>,
        pending: Option<String>,
        closed: Arc<AtomicUsize>,
        /// 这个远端报自己有哪些工具。
        offers: Vec<Value>,
        /// 调用一律超时，用来验「传输层坏了就丢连接」。
        black_hole: bool,
        hold: Option<Hold>,
        tool_calls: Arc<AtomicUsize>,
    }

    /// 通道这头：第一次工具调用进门先报一声，然后停住，等测试放行才回。
    struct Hold {
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }

    /// 测试那头：`entered` 收到信号时，第一个调用正拿着会话锁停在远端；
    /// 丢掉 `release` 就放它回来。
    struct Held {
        entered: mpsc::Receiver<()>,
        release: mpsc::Sender<()>,
    }

    fn hold_next(gate: &Mutex<Option<Hold>>) -> Held {
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        *gate.lock().expect("hold") = Some(Hold {
            entered: entered_tx,
            release: release_rx,
        });
        Held { entered, release }
    }

    /// 停住的调用最多等这么久。只有测试本身出问题时才会等满：比如实现退化成
    /// 排队，第二个调用会一直等锁，到点放行后它拿到锁、断言失败，而不是让整个
    /// `cargo test` 挂住。
    const HOLD_AT_MOST: Duration = Duration::from_secs(10);

    impl Transport for Fake {
        fn send_line(&mut self, line: &str) -> std::io::Result<()> {
            self.opened_with.push(line.to_string());
            let request: Value = serde_json::from_str(line).expect("请求是 JSON");
            let Some(id) = request.get("id").cloned() else {
                return Ok(()); // 通知，没有回复
            };
            let method = request["method"].as_str().unwrap_or("");
            if method == "tools/call" {
                self.tool_calls.fetch_add(1, Ordering::SeqCst);
                if let Some(hold) = self.hold.take() {
                    let _ = hold.entered.send(());
                    let _ = hold.release.recv_timeout(HOLD_AT_MOST);
                }
                if self.black_hole {
                    return Ok(());
                }
            }
            let result = match method {
                "initialize" => json!({
                    "protocolVersion": super::super::peer::PROTOCOL_VERSION,
                    "serverInfo": { "name": "ccnm", "version": "0.7.1" }
                }),
                // 握手之后 gld 会问一次远端有哪些工具（`Offered`）。
                "tools/list" => json!({ "tools": self.offers.clone() }),
                _ => json!({
                    "content": [{ "type": "text", "text": request["params"]["name"] }],
                    "isError": false
                }),
            };
            self.pending =
                Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string());
            Ok(())
        }

        fn recv_line(&mut self, timeout: Duration) -> Result<Option<String>, RecvTimeoutError> {
            match self.pending.take() {
                Some(line) => Ok(Some(line)),
                None => {
                    std::thread::sleep(timeout.min(Duration::from_millis(20)));
                    Err(RecvTimeoutError::Timeout)
                }
            }
        }

        fn shutdown(&mut self, _grace: Duration) {
            self.closed.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// 记下开了几次、每次拿到的 argv 是什么。
    struct Recording {
        argv: Mutex<Vec<(String, Vec<String>)>>,
        closed: Arc<AtomicUsize>,
        /// 远端报的工具表。默认是和白名单同代的那份；装老版本时改它。
        offers: Mutex<Vec<Value>>,
        black_hole: bool,
        /// 交给下一条开出来的连接，用来制造"上一个还在跑"。
        hold: Mutex<Option<Hold>>,
        opening: Mutex<Option<Hold>>,
        /// 真正到达远端的工具调用次数。
        tool_calls: Arc<AtomicUsize>,
    }

    impl Recording {
        fn new() -> Arc<Self> {
            Arc::new(Recording {
                argv: Mutex::new(Vec::new()),
                closed: Arc::new(AtomicUsize::new(0)),
                offers: Mutex::new(crate::bridge::tools::offered_by_current_ccnm()),
                black_hole: false,
                hold: Mutex::new(None),
                opening: Mutex::new(None),
                tool_calls: Arc::new(AtomicUsize::new(0)),
            })
        }
        /// 让下一条连接上的第一次工具调用停在远端，直到测试放行。
        fn hold_first_call(&self) -> Held {
            hold_next(&self.hold)
        }
        /// 装一个老版本的远端：这个工具它没有。
        fn without_tool(&self, missing: &str) {
            self.offers
                .lock()
                .expect("offers")
                .retain(|tool| tool["name"] != json!(missing));
        }
        /// 装一个老版本的远端：这个工具它不收这个参数。
        fn without_argument(&self, tool: &str, argument: &str) {
            for offered in self.offers.lock().expect("offers").iter_mut() {
                if offered["name"] == json!(tool) {
                    offered["inputSchema"]["properties"]
                        .as_object_mut()
                        .expect("properties")
                        .remove(argument);
                }
            }
        }
        fn opens(&self) -> usize {
            self.argv.lock().expect("argv").len()
        }
        fn closes(&self) -> usize {
            self.closed.load(Ordering::SeqCst)
        }
        fn tool_calls(&self) -> usize {
            self.tool_calls.load(Ordering::SeqCst)
        }
    }

    impl Open for Arc<Recording> {
        fn open(&self, member: &CcnmMember, mode: Mode) -> Result<Box<dyn Transport>, PeerError> {
            self.argv
                .lock()
                .expect("argv")
                .push(member.bridge_argv(mode));
            let opening = self.opening.lock().expect("opening").take();
            if let Some(hold) = opening {
                hold.entered.send(()).unwrap();
                hold.release.recv_timeout(HOLD_AT_MOST).expect("放行握手");
            }
            Ok(Box::new(Fake {
                opened_with: Vec::new(),
                pending: None,
                closed: self.closed.clone(),
                offers: self.offers.lock().expect("offers").clone(),
                black_hole: self.black_hole,
                hold: self.hold.lock().expect("hold").take(),
                tool_calls: self.tool_calls.clone(),
            }))
        }
    }

    const ANYONE: &str = "reader";
    static OWNER: std::sync::LazyLock<crate::auth::CallerId> =
        std::sync::LazyLock::new(crate::auth::CallerId::local_operator);

    fn oauth_owner(client: &str) -> crate::auth::CallerId {
        use crate::auth::{
            AuthContext, CredentialKind, Grant, GrantPermissions, GrantStatus, McpSubject,
            ProjectScope,
        };
        AuthContext::verified_mcp(
            "hub",
            Grant {
                id: "shared-grant".into(),
                name: "shared".into(),
                scope: ProjectScope::AllProjects,
                permissions: GrantPermissions {
                    write: true,
                    ..Default::default()
                },
                status: GrantStatus::Active,
            },
            CredentialKind::OAuth,
            McpSubject::OAuth {
                client_id: client.into(),
            },
        )
        .unwrap()
        .id()
        .clone()
    }

    fn member(id: &str) -> CcnmMember {
        CcnmMember {
            id: id.into(),
            name: id.into(),
            ccnm_bin: "ccnm".into(),
            node: "work".into(),
            workspace: "proj".into(),
            max_mode: Mode::Read,
        }
    }

    fn connections(recorder: &Arc<Recording>) -> Connections {
        Connections::with_opener(Box::new(recorder.clone()))
            .with_budgets(IDLE_AFTER, Duration::from_millis(200))
    }

    /// 第一次调用才连；第二次复用同一条，不重连。
    #[test]
    fn a_connection_opens_on_the_first_call_and_is_reused() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        assert_eq!(recorder.opens(), 0, "还没人调用就不该连");

        for _ in 0..3 {
            let result = pool
                .call(ANYONE, &member("m1"), "read_file", json!({}))
                .expect("调用");
            assert_eq!(result["content"][0]["text"], json!("read_file"));
        }
        assert_eq!(recorder.opens(), 1, "三次调用只该连一次");
        assert_eq!(pool.open_count(), 1);
    }

    /// 两个成员各连各的：一个成员的连接不会被拿去服务另一个。
    #[test]
    fn each_member_gets_its_own_connection() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        pool.call(ANYONE, &member("m1"), "read_file", json!({}))
            .expect("m1");
        pool.call(ANYONE, &member("m2"), "read_file", json!({}))
            .expect("m2");
        assert_eq!(recorder.opens(), 2);
        assert_eq!(pool.open_count(), 2);
    }

    /// 成员配置改了，旧连接必须作废重开——它是按旧配置、旧权限开的。
    #[test]
    fn changing_the_member_config_opens_a_new_generation() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let mut m = member("m1");
        pool.call(ANYONE, &m, "read_file", json!({})).expect("先");

        m.workspace = "another-project".into();
        pool.call(ANYONE, &m, "read_file", json!({})).expect("后");

        assert_eq!(recorder.opens(), 2, "换了 workspace 却在复用旧连接");
        assert_eq!(recorder.closes(), 1, "旧连接没被关掉");
        let argv = recorder.argv.lock().expect("argv");
        assert_eq!(argv[0].1[2], "proj");
        assert_eq!(argv[1].1[2], "another-project");
    }

    /// 换一个主体也是新一代：一条 bridge 属于某个主体，不是属于某个成员 id
    /// （RFC-0002 5.3「不能只按 workspace ID 缓存长期 bridge」）。
    #[test]
    fn another_principal_does_not_inherit_the_connection() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let m = member("m1");
        pool.call("oauth:hub:chatgpt", &m, "read_file", json!({}))
            .expect("第一个主体");
        pool.call("oauth:hub:claude", &m, "read_file", json!({}))
            .expect("另一个主体");
        assert_eq!(recorder.opens(), 2, "两个主体共用了一条 bridge");
        assert_eq!(recorder.closes(), 1, "旧主体那条没被关掉");

        // 同一个主体再来还是复用，不是每次都重开。
        pool.call("oauth:hub:claude", &m, "read_file", json!({}))
            .expect("同一个主体");
        assert_eq!(recorder.opens(), 2);
    }

    /// 工作区换代前只收闲够了的只读连接。写会话闲多久都不收：上面可能有转到后台的命令，一断就停。
    #[test]
    fn asking_before_a_handoff_closes_only_idle_read_connections() {
        let recorder = Recording::new();
        let quick = connections(&recorder).with_budgets(Duration::ZERO, Duration::from_secs(5));
        let (a, b) = (member("a"), member("b"));
        quick.call(ANYONE, &a, "read_file", json!({})).expect("读");
        assert!(!quick.holds_member("b"), "b 没开过连接");
        assert_eq!(recorder.closes(), 0, "问 b 不该收 a");
        assert!(!quick.holds_member("a"), "只读连接闲够了就不算占着");
        let deadline = Instant::now() + Duration::from_secs(5);
        while recorder.closes() == 0 {
            assert!(Instant::now() < deadline, "闲着的只读连接没被收掉");
            std::thread::sleep(Duration::from_millis(10));
        }

        let patient = connections(&recorder);
        patient
            .call(ANYONE, &b, "read_file", json!({}))
            .expect("读");
        assert!(patient.holds_member("b"), "刚用过，不算闲");

        let closes = recorder.closes();
        let mut writer = member("w");
        writer.max_mode = Mode::Coding;
        let coding = connections(&recorder).with_budgets(Duration::ZERO, Duration::from_secs(5));
        coding.begin_coding(&OWNER, &writer).expect("开写会话");
        assert!(coding.holds_member("w"), "写会话不能因为换代被收");
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(recorder.closes(), closes, "写会话被关了");
    }

    /// read 和 coding 是**两条**连接，不是一条换模式。
    ///
    /// 合成一条的代价：一次只读调用就会把别人的写会话连同 output_ref 一起
    /// 挤掉，而调用方看起来一切正常。
    #[test]
    fn reading_and_coding_are_two_separate_connections() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let mut m = member("m1");
        m.max_mode = Mode::Coding;

        pool.call(ANYONE, &m, "read_file", json!({})).expect("读");
        let handle = pool.begin_coding(&OWNER, &m).expect("开写会话");
        assert_eq!(recorder.opens(), 2, "该是两条连接");

        // 再读一次：走的还是那条 read 连接，不重开，也不碰写会话。
        pool.call(ANYONE, &m, "read_file", json!({})).expect("再读");
        assert_eq!(recorder.opens(), 2, "只读调用不该动 coding 那条");
        pool.call_coding(&OWNER, &m, &handle, "apply_patch", json!({}))
            .expect("写会话还在");
        assert_eq!(recorder.closes(), 0, "谁也不该被挤掉");
    }

    /// 闲过期限的连接在下一次请求时被收掉，不是等到进程退出。
    #[test]
    fn an_idle_connection_is_closed_on_the_next_request() {
        let recorder = Recording::new();
        let pool = Connections::with_opener(Box::new(recorder.clone()))
            .with_budgets(Duration::from_millis(30), Duration::from_millis(200));
        pool.call(ANYONE, &member("idle"), "read_file", json!({}))
            .expect("idle 成员");
        assert_eq!(pool.open_count(), 1);

        std::thread::sleep(Duration::from_millis(60));
        pool.call(ANYONE, &member("busy"), "read_file", json!({}))
            .expect("另一个成员");

        assert_eq!(
            pool.open_count(),
            1,
            "过期的那条该被收掉：{}",
            pool.open_count()
        );
        assert_eq!(recorder.closes(), 1, "收掉了却没关");
    }

    /// 超时之后这条连接不能再用：下一次调用要重连，不能接着读上一次的残留。
    #[test]
    fn a_transport_failure_throws_the_connection_away() {
        let mut recorder = Recording::new();
        Arc::get_mut(&mut recorder).expect("独占").black_hole = true;
        let pool = connections(&recorder);

        let err = pool
            .call(ANYONE, &member("m1"), "read_file", json!({}))
            .expect_err("应该超时");
        assert!(matches!(err, PeerError::Timeout { .. }), "{err}");
        assert_eq!(recorder.closes(), 1, "坏掉的连接没被关");

        let _ = pool.call(ANYONE, &member("m1"), "read_file", json!({}));
        assert_eq!(recorder.opens(), 2, "没重连，还在用那条坏的");
    }

    /// 成员被移出 hub：连接立刻收掉，不等它自己闲过期。
    #[test]
    fn a_member_that_left_the_hub_loses_its_connection() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        pool.call(ANYONE, &member("stays"), "read_file", json!({}))
            .expect("stays");
        pool.call(ANYONE, &member("leaves"), "read_file", json!({}))
            .expect("leaves");

        pool.retain(&["stays".to_string()]);

        assert_eq!(pool.open_count(), 1);
        assert_eq!(recorder.closes(), 1);
        pool.close_all();
        assert_eq!(pool.open_count(), 0);
        assert_eq!(recorder.closes(), 2);
    }

    // ---- coding 会话 ----

    fn coding_member(id: &str) -> CcnmMember {
        let mut m = member(id);
        m.max_mode = Mode::Coding;
        m
    }

    #[test]
    fn concurrent_begins_for_one_owner_publish_one_handle() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let member = coding_member("shared");
        let start = std::sync::Barrier::new(6);
        std::thread::scope(|s| {
            let workers: Vec<_> = (0..6)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        pool.begin_coding(&OWNER, &member).unwrap()
                    })
                })
                .collect();
            let handles: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
            assert!(handles.iter().all(|h| h == &handles[0]));
        });
        assert_eq!((recorder.opens(), pool.coding_count()), (1, 1));
    }

    #[test]
    fn an_idle_writer_can_be_reclaimed_without_traffic_on_another_member() {
        let recorder = Recording::new();
        let pool = connections(&recorder).with_budgets(Duration::ZERO, CALL_TIMEOUT);
        let member = coding_member("shared");
        let first = pool.begin_coding(&OWNER, &member).unwrap();
        let next = pool.begin_coding(&oauth_owner("next"), &member).unwrap();
        assert_ne!(first, next);
        assert_eq!(
            (recorder.opens(), recorder.closes(), pool.coding_count()),
            (2, 1, 1)
        );
    }

    #[test]
    fn an_opening_writer_cannot_be_taken_or_published_after_member_removal() {
        let recorder = Recording::new();
        let held = hold_next(&recorder.opening);
        let pool = connections(&recorder);
        let member = coding_member("shared");
        let first = oauth_owner("first");
        let second = oauth_owner("second");
        std::thread::scope(|s| {
            let opening = s.spawn(|| pool.begin_coding(&first, &member));
            held.entered.recv_timeout(HOLD_AT_MOST).expect("开始握手");
            assert!(matches!(
                pool.begin_coding(&second, &member),
                Err(CodingError::WriterBusy)
            ));
            assert_eq!(recorder.opens(), 1);
            pool.retain(&[]);
            let new = pool.begin_coding(&second, &member).unwrap();
            held.release.send(()).unwrap();
            assert!(matches!(
                opening.join().unwrap(),
                Err(CodingError::SessionEnded)
            ));
            pool.call_coding(&second, &member, &new, "read_output", json!({}))
                .unwrap();
        });
        assert_eq!(
            (recorder.opens(), recorder.closes(), pool.coding_count()),
            (2, 1, 1)
        );
    }

    #[test]
    fn grant_revocation_retires_opening_and_in_flight_writers_before_they_drain() {
        let recorder = Recording::new();
        let pool = Arc::new(connections(&recorder));
        let owner = oauth_owner("revoked");
        let keep = coding_member("keep");
        let keep_handle = pool.begin_coding(&OWNER, &keep).unwrap();
        let busy = coding_member("busy");
        let call_gate = recorder.hold_first_call();
        let handle = pool.begin_coding(&owner, &busy).unwrap();
        let pending = coding_member("pending");
        let open_gate = hold_next(&recorder.opening);
        std::thread::scope(|s| {
            let call =
                s.spawn(|| pool.call_coding(&owner, &busy, &handle, "read_output", json!({})));
            call_gate.entered.recv_timeout(HOLD_AT_MOST).unwrap();
            let opening = s.spawn(|| pool.begin_coding(&owner, &pending));
            open_gate.entered.recv_timeout(HOLD_AT_MOST).unwrap();
            pool.revoke_grant_writers(owner.grant_id().unwrap());

            let before = pool.before_member_snapshot();
            pool.reconcile_members(before, |member| member == &keep);
            assert!(
                pool.holds_member(&busy.id) && pool.holds_member(&pending.id),
                "换代时不能把仍在收尾的连接当成已释放"
            );
            assert!(matches!(
                pool.call_coding(&owner, &busy, &handle, "read_output", json!({})),
                Err(CodingError::NoSuchSession)
            ));
            for member in [&pending, &busy] {
                assert!(matches!(
                    pool.begin_coding(&OWNER, member),
                    Err(CodingError::WriterBusy)
                ));
            }
            pool.call_coding(&OWNER, &keep, &keep_handle, "read_output", json!({}))
                .unwrap();
            let shutdown = s.spawn(|| {
                pool.close_all();
                recorder.closes()
            });
            let deadline = Instant::now() + HOLD_AT_MOST;
            while recorder.closes() == 0 {
                assert!(Instant::now() < deadline, "停 Hub 尚未关闭未撤销的会话");
                std::thread::yield_now();
            }
            open_gate.release.send(()).unwrap();
            assert!(matches!(
                opening.join().unwrap(),
                Err(CodingError::SessionEnded)
            ));
            drop(call_gate.release);
            call.join().unwrap().unwrap();
            assert_eq!(shutdown.join().unwrap(), 3, "停 Hub 返回前应完成远端关闭");
        });
        assert_eq!(pool.coding_count(), 0);
        assert_eq!(recorder.tool_calls(), 2);
    }

    #[test]
    fn ending_a_busy_writer_drains_only_that_lease() {
        let recorder = Recording::new();
        let held = recorder.hold_first_call();
        let pool = connections(&recorder).with_coding_busy_grace(HOLD_AT_MOST);
        let member = coding_member("shared");
        let a = oauth_owner("a");
        let b = oauth_owner("b");
        let first = pool.begin_coding(&a, &member).unwrap();
        std::thread::scope(|s| {
            let call = s.spawn(|| pool.call_coding(&a, &member, &first, "read_output", json!({})));
            held.entered.recv_timeout(HOLD_AT_MOST).unwrap();
            assert!(matches!(
                pool.begin_coding(&b, &member),
                Err(CodingError::WriterBusy)
            ));
            pool.end_coding(&b, &member, &first);
            assert_eq!(pool.begin_coding(&a, &member).unwrap(), first);
            let deadline = Instant::now() + HOLD_AT_MOST;
            let queued =
                s.spawn(|| pool.call_coding(&a, &member, &first, "read_output", json!({})));
            // 表、在途调用和排队调用都拿到了原连接，这时才让 end 进门。
            while Arc::strong_count(&pool.writers.lock().unwrap()[&member.id].connection) < 3 {
                assert!(Instant::now() < deadline, "第二个调用未入队");
                std::thread::yield_now();
            }
            let end = s.spawn(|| pool.end_coding(&a, &member, &first));
            loop {
                match pool.begin_coding(&a, &member) {
                    Err(CodingError::WriterBusy) => break,
                    Ok(h) => assert_eq!(h, first),
                    other => panic!("unexpected begin: {other:?}"),
                }
                assert!(Instant::now() < deadline, "end 未进入关闭阶段");
                std::thread::yield_now();
            }
            assert!(matches!(
                pool.call_coding(&a, &member, &first, "read_output", json!({})),
                Err(CodingError::NoSuchSession)
            ));
            assert!(matches!(
                pool.begin_coding(&b, &member),
                Err(CodingError::WriterBusy)
            ));
            // 一个成员的关闭不能堵住其他成员的握手。
            let other = coding_member("independent");
            let independent = pool.begin_coding(&b, &other).unwrap();
            pool.end_coding(&b, &other, &independent);
            drop(held.release);
            call.join().unwrap().unwrap();
            end.join().unwrap();
            assert!(matches!(
                queued.join().unwrap(),
                Err(CodingError::SessionEnded)
            ));
        });
        let next = pool.begin_coding(&b, &member).unwrap();
        assert_ne!(next, first);
        pool.end_coding(&a, &member, &first);
        assert!(matches!(
            pool.call_coding(&a, &member, &first, "read_output", json!({})),
            Err(CodingError::NoSuchSession)
        ));
        pool.call_coding(&b, &member, &next, "read_output", json!({}))
            .unwrap();
        assert_eq!(
            (recorder.opens(), recorder.closes(), recorder.tool_calls()),
            (3, 2, 2)
        );
    }

    /// 句柄是随机的，两次开出来不一样——模型猜不到别人的。
    #[test]
    fn every_session_gets_its_own_unguessable_handle() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let m = coding_member("m1");
        let first = pool.begin_coding(&OWNER, &m).expect("第一次");
        pool.end_coding(&OWNER, &m, &first);
        let second = pool.begin_coding(&OWNER, &m).expect("第二次");
        assert_ne!(first, second);
        assert!(first.starts_with("rc-") && first.len() > 20, "{first}");
        pool.end_coding(&OWNER, &m, &first);
        assert!(matches!(
            pool.call_coding(&OWNER, &m, &first, "read_output", json!({})),
            Err(CodingError::NoSuchSession)
        ));
        pool.call_coding(&OWNER, &m, &second, "read_output", json!({}))
            .unwrap();
        assert_eq!((recorder.opens(), recorder.closes()), (2, 1));
    }

    /// 句柄不是授权：主体、成员、代次每次都重对一遍（RFC-0002 5.3）。
    /// 三种不符报**同一个**错，不帮人区分"存在但不属于你"。
    #[test]
    fn a_handle_is_not_authority_on_its_own() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let m = coding_member("m1");
        let other = coding_member("m2");
        let owner = oauth_owner("owner");
        let other_client = oauth_owner("another");
        let handle = pool.begin_coding(&owner, &m).expect("开会话");

        for (label, principal, member) in [
            ("换个主体", &other_client, &m),
            ("换个成员", &owner, &other),
        ] {
            let err = pool
                .call_coding(principal, member, &handle, "apply_patch", json!({}))
                .expect_err(label);
            assert!(matches!(err, CodingError::NoSuchSession), "{label}: {err}");
        }
        // 编一个句柄同样不认。
        let err = pool
            .call_coding(&owner, &m, "rc-made-up", "apply_patch", json!({}))
            .expect_err("编的句柄");
        assert!(matches!(err, CodingError::NoSuchSession), "{err}");

        // 原主原成员照常能用。
        pool.call_coding(&owner, &m, &handle, "apply_patch", json!({}))
            .expect("自己的句柄还好着");
    }

    /// 成员配置改了，旧句柄作废——它是按旧配置、旧权限开的。
    #[test]
    fn changing_the_member_config_invalidates_the_handle() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let mut m = coding_member("m1");
        let handle = pool.begin_coding(&OWNER, &m).expect("开会话");

        m.workspace = "another-project".into();
        let err = pool
            .call_coding(&OWNER, &m, &handle, "apply_patch", json!({}))
            .expect_err("该不认了");
        assert!(matches!(err, CodingError::NoSuchSession), "{err}");
    }

    #[test]
    fn a_delayed_membership_check_cannot_evict_a_new_generation() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let old = coding_member("m1");
        let first = pool.begin_coding(&OWNER, &old).unwrap();
        let before = pool.before_member_snapshot();
        let mut new = old.clone();
        new.workspace = "another".into();
        pool.reconcile_members(before, |member| member == &new);
        let next = pool.begin_coding(&OWNER, &new).unwrap();
        pool.reconcile_members(before, |member| member == &old);
        pool.end_coding(&OWNER, &old, &first);
        assert!(matches!(
            pool.begin_coding(&OWNER, &old),
            Err(CodingError::SessionEnded)
        ));
        pool.call_coding(&OWNER, &new, &next, "read_output", json!({}))
            .unwrap();
        assert_eq!((recorder.opens(), recorder.closes()), (2, 1));
    }

    /// 传输层断了：会话就此结束，**不偷偷重开**。
    ///
    /// 重开是新会话（ccnm 协议 6.3「没有 resume」）：新的保留输出目录、新的
    /// output_ref 空间。悄悄重开会让调用方手里的 output_ref 指向不存在的东西，
    /// 而它看起来一切正常。
    #[test]
    fn a_broken_connection_ends_the_session_instead_of_silently_reopening() {
        let mut recorder = Recording::new();
        Arc::get_mut(&mut recorder).expect("独占").black_hole = true;
        let pool = connections(&recorder);
        let m = coding_member("m1");
        let handle = pool.begin_coding(&OWNER, &m).expect("开会话");
        assert_eq!(pool.coding_count(), 1);

        let err = pool
            .call_coding(&OWNER, &m, &handle, "exec_command", json!({}))
            .expect_err("该超时");
        assert!(
            matches!(err, CodingError::Peer(PeerError::Timeout { .. })),
            "{err}"
        );

        // 同一个句柄再用：不认了，而且没有偷偷开第二条连接。
        let opens_before = recorder.opens();
        let again = pool
            .call_coding(&OWNER, &m, &handle, "exec_command", json!({}))
            .expect_err("句柄该没了");
        assert!(matches!(again, CodingError::NoSuchSession), "{again}");
        assert_eq!(recorder.opens(), opens_before, "不该偷偷重开");
        assert_eq!(pool.coding_count(), 0);
    }

    /// 关掉会话要真的把连接关掉，写锁得还回去。幂等：重复关不报错。
    #[test]
    fn ending_a_session_closes_the_connection_and_is_idempotent() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let m = coding_member("m1");
        let handle = pool.begin_coding(&OWNER, &m).expect("开会话");
        assert_eq!(recorder.closes(), 0);

        pool.end_coding(&OWNER, &m, &handle);
        assert_eq!(recorder.closes(), 1, "连接没关，远端写锁还占着");
        assert_eq!(pool.coding_count(), 0);

        pool.end_coding(&OWNER, &m, &handle);
        assert_eq!(recorder.closes(), 1, "重复关不该再动一次");

        let err = pool
            .call_coding(&OWNER, &m, &handle, "apply_patch", json!({}))
            .expect_err("关了就不能再用");
        assert!(matches!(err, CodingError::NoSuchSession), "{err}");
    }

    /// 会话闲过期限被回收之后，句柄报的是"会话结束了"，不是"句柄不对"——
    /// 这两句话对调用方的意思不一样：后者是它拿错了，前者是它得重新开一个。
    #[test]
    fn an_idle_session_is_reclaimed_and_says_so() {
        let recorder = Recording::new();
        let pool = Connections::with_opener(Box::new(recorder.clone()))
            .with_budgets(Duration::from_millis(30), Duration::from_millis(200));
        let m = coding_member("m1");
        let handle = pool.begin_coding(&OWNER, &m).expect("开会话");

        std::thread::sleep(Duration::from_millis(60));
        // 另一个成员的请求触发回收扫描。
        pool.call(ANYONE, &member("someone-else"), "read_file", json!({}))
            .expect("别人的调用");

        let err = pool
            .call_coding(&OWNER, &m, &handle, "apply_patch", json!({}))
            .expect_err("该被回收了");
        assert!(
            matches!(err, CodingError::NoSuchSession | CodingError::SessionEnded),
            "{err}"
        );
        assert_eq!(pool.coding_count(), 0, "句柄不能留着");
        assert!(recorder.closes() >= 1, "连接该关掉，写锁该还回去");
    }

    /// 挂着后台命令的时候，两分钟那个阈值不算数。
    ///
    /// `run_in_background` 的调用一返回就不再是"在途调用"：槽位没人持有、锁
    /// 拿得到、`last_used` 停在启动那一刻。原来这三样加起来就等于"闲着"，于是
    /// 模型起一个构建、转头去想别的事，两分钟后别人的请求一进来就把这条连接
    /// 收了，远端随即停掉那个构建——而且没人说过一句话。
    #[test]
    fn a_background_command_holds_the_session_past_the_plain_idle_limit() {
        let recorder = Recording::new();
        let pool = Connections::with_opener(Box::new(recorder.clone()))
            .with_budgets(Duration::from_millis(30), Duration::from_millis(200))
            .with_background_idle(Duration::from_secs(60));
        let m = coding_member("m1");
        let handle = pool.begin_coding(&OWNER, &m).expect("开会话");
        pool.call_coding(
            &OWNER,
            &m,
            &handle,
            "exec_command",
            json!({ "cmd": ["npm", "run", "dev"], "run_in_background": true }),
        )
        .expect("起后台命令");

        std::thread::sleep(Duration::from_millis(60));
        pool.call(ANYONE, &member("someone-else"), "read_file", json!({}))
            .expect("别人的调用触发回收扫描");

        // 普通阈值（30 毫秒）早过了，长阈值（60 秒）还早：会话该留着。
        pool.call_coding(
            &OWNER,
            &m,
            &handle,
            "read_output",
            json!({ "output_ref": "r-1" }),
        )
        .expect("挂着后台命令的会话不该被收掉");
    }

    /// 停掉它之后，会话回到原来那个短阈值——长阈值不是"从此不收"。
    ///
    /// 顺带验一句话：会话被收之后的报错要说清楚后台命令也跟着没了，不然模型
    /// 只知道"会话结束了"，会以为那个构建还在远端跑。
    #[test]
    fn stopping_the_background_command_puts_the_short_idle_limit_back() {
        let recorder = Recording::new();
        let pool = Connections::with_opener(Box::new(recorder.clone()))
            .with_budgets(Duration::from_millis(30), Duration::from_millis(200))
            .with_background_idle(Duration::from_secs(60));
        let m = coding_member("m1");
        let handle = pool.begin_coding(&OWNER, &m).expect("开会话");
        pool.call_coding(
            &OWNER,
            &m,
            &handle,
            "exec_command",
            json!({ "cmd": ["npm", "run", "dev"], "run_in_background": true }),
        )
        .expect("起后台命令");
        pool.call_coding(
            &OWNER,
            &m,
            &handle,
            "stop_command",
            json!({ "output_ref": "r-1" }),
        )
        .expect("停掉它");

        std::thread::sleep(Duration::from_millis(60));
        pool.call(ANYONE, &member("someone-else"), "read_file", json!({}))
            .expect("别人的调用触发回收扫描");

        let err = pool
            .call_coding(&OWNER, &m, &handle, "apply_patch", json!({}))
            .expect_err("没有后台命令挂着了，该按短阈值收掉");
        assert!(
            matches!(err, CodingError::NoSuchSession | CodingError::SessionEnded),
            "{err}"
        );
        assert!(
            err.to_string().contains("background"),
            "话里要说清后台命令也没了：{err}"
        );
    }

    /// 成员被移出 hub：连接和句柄一起作废。
    #[test]
    fn removing_the_member_also_kills_its_coding_handle() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let m = coding_member("m1");
        let handle = pool.begin_coding(&OWNER, &m).expect("开会话");

        pool.retain(&[]);

        assert_eq!(pool.coding_count(), 0);
        let err = pool
            .call_coding(&OWNER, &m, &handle, "apply_patch", json!({}))
            .expect_err("成员都没了");
        assert!(matches!(err, CodingError::NoSuchSession), "{err}");
    }

    /// 开会话用的是 `--mode coding` 的 argv，跟只读那条分得清清楚楚。
    #[test]
    fn a_coding_session_asks_the_bridge_for_coding_mode() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let m = coding_member("m1");
        pool.begin_coding(&OWNER, &m).expect("开会话");
        let argv = recorder.argv.lock().expect("argv");
        assert!(
            argv[0]
                .1
                .ends_with(&["--mode".to_string(), "coding".to_string()]),
            "{:?}",
            argv[0].1
        );
    }

    /// 成员上限是只读时，连接层照样只会开 read——`bridge_argv` 那道取低还在。
    /// hub 会更早一步拦掉，这里钉的是"就算漏过来了也升不了权"。
    #[test]
    fn a_read_only_member_cannot_be_opened_for_coding() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        let m = member("m1"); // max_mode = Read
        pool.begin_coding(&OWNER, &m).expect("连接本身能建");
        let argv = recorder.argv.lock().expect("argv");
        assert!(
            argv[0]
                .1
                .ends_with(&["--mode".to_string(), "read".to_string()]),
            "只读成员绝不能被开成 coding：{:?}",
            argv[0].1
        );
    }

    /// 同一个会话上的两个调用**串行**：第二个等一小会儿之后明确回"忙"，
    /// 而且**根本没发到远端**（RFC-0002 5.4：不能在同一 writer 内并发
    /// patch 与 exec）。
    ///
    /// 先后顺序靠 `entered` 信号定，不能靠睡。这里原来是第一个调用在远端睡
    /// 300 毫秒、测试睡 60 毫秒再发第二个，赌的是"60 毫秒后第一个已经拿着锁、
    /// 而且还没放"。CI 的 macOS runner 核少、调度抖动大，线程晚两三百毫秒被
    /// 调度就会错开：第一个起晚了，第二个先跑完；或者第二个起晚了，第一个已经
    /// 放锁。两个调用都成功，挂在"后到的该被挡住"上。
    #[test]
    fn a_second_call_on_one_session_waits_briefly_then_says_busy() {
        let recorder = Recording::new();
        let held = recorder.hold_first_call();
        let pool = Connections::with_opener(Box::new(recorder.clone()))
            .with_coding_busy_grace(Duration::from_millis(40));
        let m = coding_member("m1");
        let handle = pool.begin_coding(&OWNER, &m).expect("开会话");

        let (first, second) = std::thread::scope(|scope| {
            let a =
                scope.spawn(|| pool.call_coding(&OWNER, &m, &handle, "exec_command", json!({})));
            held.entered
                .recv_timeout(HOLD_AT_MOST)
                .expect("第一个调用没到远端");
            let b = pool.call_coding(&OWNER, &m, &handle, "apply_patch", json!({}));
            drop(held.release);
            (a.join().expect("第一个"), b)
        });

        assert!(first.is_ok(), "先到的该正常跑完：{first:?}");
        let err = second.expect_err("后到的该被挡住");
        assert!(matches!(err, CodingError::Busy), "{err}");
        assert_eq!(recorder.tool_calls(), 1, "被挡住的那个不该也发到远端");

        // "忙"是暂时的，不是会话作废了：前一个完事之后照样能用。
        pool.call_coding(&OWNER, &m, &handle, "apply_patch", json!({}))
            .expect("前一个跑完就该通了");
        assert_eq!(recorder.tool_calls(), 2);
    }

    /// 等的是**一小会儿**，不是无限排队。远端 exec 最长 10 分钟，挂在锁上
    /// 那么久，Web 那头的 HTTP 早断了。
    ///
    /// 顺序同样靠信号定，原因见上一条。两头都不用墙钟上限：
    /// - 不排队：第一个调用停在远端，直到第二个返回才放行。第二个能回来"忙"，
    ///   就说明它是自己放弃的；排队的话它得等放行、拿到锁、成功返回。
    /// - 真等了一小会儿：至少等满配置的宽限，盖住"前一个刚好要结束"。
    ///   `lock_within` 过了期限才放弃，这个下限多慢的机器上都成立。
    ///
    /// 原来断言"等了不到 400 毫秒"，想借时间证明没排在睡 600 毫秒的第一个调用
    /// 后面；机器一卡，40 毫秒的轮询就能被拖过 400 毫秒，照样误报。
    #[test]
    fn the_busy_wait_is_bounded() {
        let grace = Duration::from_millis(40);
        let recorder = Recording::new();
        let held = recorder.hold_first_call();
        let pool =
            Connections::with_opener(Box::new(recorder.clone())).with_coding_busy_grace(grace);
        let m = coding_member("m1");
        let handle = pool.begin_coding(&OWNER, &m).expect("开会话");

        std::thread::scope(|scope| {
            scope.spawn(|| {
                let _ = pool.call_coding(&OWNER, &m, &handle, "exec_command", json!({}));
            });
            held.entered
                .recv_timeout(HOLD_AT_MOST)
                .expect("第一个调用没到远端");
            let started = Instant::now();
            let second = pool.call_coding(&OWNER, &m, &handle, "apply_patch", json!({}));
            let waited = started.elapsed();
            drop(held.release);
            let err = second.expect_err("第一个还停在远端，第二个该自己放弃而不是排队");
            assert!(matches!(err, CodingError::Busy), "{err}");
            assert!(waited >= grace, "只等了 {waited:?} 就报忙，没等满宽限");
        });
    }

    /// 开的是公开的 bridge 子命令，argv 全来自配置。
    #[test]
    fn the_bridge_is_started_with_the_configured_argv_only() {
        let recorder = Recording::new();
        let pool = connections(&recorder);
        pool.call(ANYONE, &member("m1"), "read_file", json!({}))
            .expect("调用");
        let argv = recorder.argv.lock().expect("argv");
        assert_eq!(argv[0].0, "ccnm");
        assert_eq!(
            argv[0].1,
            vec!["mcp", "bridge", "proj", "--node", "work", "--mode", "read"]
        );
    }
    /// 远端这一版没有的工具：**在这边就拒**，一个字节都不发出去。
    ///
    /// 拒得早不是为了省一次往返，是因为发过去也白发：ccnm 会回一个
    /// "tool not found" 的协议错，而模型看到的是一句不知所云的 JSON-RPC
    /// 错误码，猜不到问题出在"那台机器上的 ccnm 太老"。
    #[test]
    fn a_tool_the_remote_does_not_have_never_leaves_this_machine() {
        let recorder = Recording::new();
        recorder.without_tool("stop_command");
        let connections = connections(&recorder);
        let member = member("prod");

        let error = connections
            .call(
                ANYONE,
                &member,
                "stop_command",
                json!({ "output_ref": "r-1" }),
            )
            .expect_err("老版本远端没有这个工具");
        assert!(
            matches!(&error, PeerError::Unsupported { tool, argument: None, .. } if tool == "stop_command"),
            "{error}"
        );
        assert!(error.to_string().contains("Upgrade ccnm"), "{error}");
        assert_eq!(recorder.tool_calls(), 0, "不该真的发出去");

        // 连接还是好的：同一条连上的别的工具照常。
        assert!(
            connections
                .call(ANYONE, &member, "read_file", json!({ "path": "a.rs" }))
                .is_ok(),
            "拒一次不该把连接弄丢"
        );
        assert_eq!(recorder.opens(), 1, "也不该为此重连");
    }

    /// 远端这一版不收的参数：同样拒。
    ///
    /// 这条比上一条更要紧：ccnm 的参数结构体不拒绝不认识的字段，所以老版本
    /// 收到 `run_in_background` 会**悄悄忽略**它，前台跑满 timeout，而模型
    /// 以为自己起了一个后台命令。
    #[test]
    fn an_argument_the_remote_would_silently_ignore_is_refused() {
        let recorder = Recording::new();
        recorder.without_argument("exec_command", "run_in_background");
        let connections = connections(&recorder);
        let member = member("prod");

        let error = connections
            .call(
                ANYONE,
                &member,
                "exec_command",
                json!({ "cmd": ["sleep", "30"], "run_in_background": true }),
            )
            .expect_err("老版本远端不收这个参数");
        assert!(
            matches!(
                &error,
                PeerError::Unsupported { tool, argument: Some(argument), .. }
                    if tool == "exec_command" && argument == "run_in_background"
            ),
            "{error}"
        );
        assert!(
            error.to_string().contains("would have ignored it"),
            "{error}"
        );
        // 拒绝的话一直是"升级那台机器上的 ccnm"。**对面现在是哪一版**也得说，
        // 否则没法判断"我升过了吗"，也没法判断"是不是连错机器了"（跨仓 X10）。
        assert!(
            error.to_string().contains("ccnm 0.7.1"),
            "拒绝要说清是照着对面哪一版判的：{error}"
        );
        let PeerError::Unsupported { remote, .. } = &error else {
            unreachable!()
        };
        assert_eq!(remote.server_name.as_deref(), Some("ccnm"));
        assert_eq!(remote.server_version.as_deref(), Some("0.7.1"));
        // 工具数跟着这条连接握手时读到的那份表走，不写死——夹具改了它也该跟着变。
        assert!(remote.tool_count > 0, "{remote:?}");
        assert_eq!(remote.digest.len(), 16, "摘要要有值：{remote:?}");
        assert_eq!(recorder.tool_calls(), 0);

        // 不带那个参数的同一个工具照常。
        assert!(connections
            .call(ANYONE, &member, "exec_command", json!({ "cmd": ["true"] }))
            .is_ok());
    }

    /// 工具表是握手的一部分：连一次读一次，之后每次调用不再多问。
    #[test]
    fn the_tool_list_is_read_once_per_connection() {
        let recorder = Recording::new();
        let connections = connections(&recorder);
        let member = member("prod");
        for _ in 0..3 {
            connections
                .call(ANYONE, &member, "read_file", json!({ "path": "a.rs" }))
                .expect("读");
        }
        assert_eq!(recorder.opens(), 1);
        assert_eq!(recorder.tool_calls(), 3, "三次调用，不多不少");
    }
}
