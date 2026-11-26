use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use serde_json::Value;

use super::{connection_lost, lock_within, CcnmMember, CodingError, Connections, Live, Mode};
use crate::auth::CallerId;

type Link = Arc<Mutex<Option<Live>>>;

/// 归属和阶段都在成员表锁内核对；握手、工具调用和关闭只占这一条连接的锁。
pub(super) struct Lease {
    pub(super) serial: u64,
    owner: CallerId,
    pub(super) member: CcnmMember,
    pub(super) connection: Link,
    state: State,
}

enum State {
    Opening,
    Open(String),
    Closing,
}

impl Lease {
    pub(super) fn is_closing(&self) -> bool {
        matches!(self.state, State::Closing)
    }

    fn drain_target(&self) -> (String, Link) {
        (self.member.id.clone(), self.connection.clone())
    }

    fn handle(&self) -> Result<Option<String>, CodingError> {
        match &self.state {
            State::Opening => Ok(None),
            State::Open(handle) => Ok(Some(handle.clone())),
            State::Closing => Err(CodingError::WriterBusy),
        }
    }

    fn matches(&self, owner: &CallerId, member: &CcnmMember, handle: &str) -> bool {
        self.owner == *owner
            && self.member == *member
            && matches!(&self.state, State::Open(h) if h == handle)
    }
}

/// 同一个成员可先后持有多条连接；过时的操作只能收尾自己的那条。
fn current<'a>(
    writers: &'a mut HashMap<String, Lease>,
    id: &str,
    connection: &Link,
) -> Option<&'a mut Lease> {
    writers
        .get_mut(id)
        .filter(|lease| Arc::ptr_eq(&lease.connection, connection))
}

impl Connections {
    fn writers(&self) -> MutexGuard<'_, HashMap<String, Lease>> {
        self.writers.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn begin_coding(
        &self,
        owner: &CallerId,
        member: &CcnmMember,
    ) -> Result<String, CodingError> {
        self.reap_idle(None, None);
        let connection = {
            let mut writers = self.writers();
            let lease = writers.entry(member.id.clone()).or_insert_with(|| Lease {
                serial: self
                    .next_serial
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                owner: owner.clone(),
                member: member.clone(),
                connection: Arc::new(Mutex::new(None)),
                state: State::Opening,
            });
            if lease.member != *member {
                // 配置变化由 Hub 对照完整成员表收回，不能用过期的 begin 替换新连接。
                return Err(CodingError::SessionEnded);
            }
            if lease.owner != *owner {
                return Err(CodingError::WriterBusy);
            }
            if let Some(handle) = lease.handle()? {
                if let Ok(mut guard) = lease.connection.try_lock() {
                    if let Some(live) = guard.as_mut() {
                        live.last_used = Instant::now();
                    }
                }
                return Ok(handle);
            }
            lease.connection.clone()
        };

        let mut live = connection.lock().unwrap_or_else(|p| p.into_inner());
        // 同一主体可同时 begin；先拿锁的去握手，后到的复用结果，不新开。
        if let Some(handle) = current(&mut self.writers(), &member.id, &connection)
            .ok_or(CodingError::SessionEnded)?
            .handle()?
        {
            return Ok(handle);
        }
        let peer = match self.connect(member, Mode::Coding) {
            Ok(peer) => peer,
            Err(error) => {
                self.remove_writer(&member.id, &connection);
                return Err(CodingError::Peer(error));
            }
        };
        let mut writers = self.writers();
        // 握手时可能已按 GrantId 撤销。即使连接仍是同一条，也不能再发布句柄。
        let lease = current(&mut writers, &member.id, &connection)
            .filter(|lease| matches!(lease.state, State::Opening))
            .ok_or(CodingError::SessionEnded)?;
        let handle = format!("rc-{}", uuid::Uuid::new_v4().simple());
        *live = Some(peer);
        lease.state = State::Open(handle.clone());
        Ok(handle)
    }

    pub fn call_coding(
        &self,
        owner: &CallerId,
        member: &CcnmMember,
        handle: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, CodingError> {
        let connection = self
            .writers()
            .get(&member.id)
            .filter(|lease| lease.matches(owner, member, handle))
            .map(|lease| lease.connection.clone())
            .ok_or(CodingError::NoSuchSession)?;
        self.reap_idle(None, Some(&member.id));
        let mut live = lock_within(&connection, self.coding_busy_grace).ok_or(CodingError::Busy)?;
        // 排队期间可能已经 end、收回或重新 begin，不能把旧调用转给下一任。
        if !current(&mut self.writers(), &member.id, &connection)
            .is_some_and(|lease| matches!(lease.state, State::Open(_)))
        {
            return Err(CodingError::SessionEnded);
        }
        let result = live.as_mut().ok_or(CodingError::SessionEnded)?.call(
            tool,
            arguments,
            self.call_timeout,
        );
        if result.as_ref().is_err_and(connection_lost) {
            if let Some(lease) = current(&mut self.writers(), &member.id, &connection) {
                lease.state = State::Closing;
            }
            self.finish_close(&member.id, &connection, live);
        }
        result.map_err(CodingError::Peer)
    }

    pub fn end_coding(&self, owner: &CallerId, member: &CcnmMember, handle: &str) {
        let connection = {
            let mut writers = self.writers();
            let Some(lease) = writers
                .get_mut(&member.id)
                .filter(|l| l.matches(owner, member, handle))
            else {
                return;
            };
            lease.state = State::Closing;
            lease.connection.clone()
        };
        self.drain_writer(&member.id, &connection);
    }

    /// 返回前使该 grant 的所有写句柄失效；连接实际关闭可晚于返回。
    pub fn revoke_grant_writers(self: &Arc<Self>, grant_id: &str) {
        let closing: Vec<_> = self
            .writers()
            .values_mut()
            .filter(|lease| lease.owner.grant_id() == Some(grant_id) && !lease.is_closing())
            .map(|lease| {
                lease.state = State::Closing;
                lease.drain_target()
            })
            .collect();
        // 先让所有匹配的句柄失效。远端收尾可能比宿主的控制请求等得久，
        // 一个成员的在途调用也不该拖住另一个成员的后台命令。
        for (id, connection) in closing {
            let pool = Arc::clone(self);
            crate::async_rt::handle().spawn_blocking(move || pool.drain_writer(&id, &connection));
        }
    }

    pub(super) fn finish_closing_writers(&self) {
        let closing: Vec<_> = self
            .writers()
            .values()
            .filter(|lease| lease.is_closing())
            .map(Lease::drain_target)
            .collect();
        for (id, connection) in closing {
            self.drain_writer(&id, &connection);
        }
    }

    fn drain_writer(&self, id: &str, connection: &Link) {
        let live = connection.lock().unwrap_or_else(|p| p.into_inner());
        self.finish_close(id, connection, live);
    }

    fn finish_close(&self, id: &str, connection: &Link, mut live: MutexGuard<'_, Option<Live>>) {
        // 远端释放写锁前保留 Closing，其他 begin 报忙；不持有连接表锁。
        drop(live.take());
        self.remove_writer(id, connection);
    }

    fn remove_writer(&self, id: &str, connection: &Link) {
        let mut writers = self.writers();
        if current(&mut writers, id, connection).is_some() {
            writers.remove(id);
        }
    }

    pub fn coding_count(&self) -> usize {
        self.writers().len()
    }
}
