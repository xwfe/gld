use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use fs2::FileExt;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::error::{AppError, AppResult};

use super::model::{
    PlanningLink, PlanningLinkKind, PlanningLinkStatus, PlanningLinkTarget, PLANNING_SCHEMA_VERSION,
};
use super::{PlanningState, PLANNING_RELATIVE_PATH};

/// 按文件路径分的写锁。
///
/// Planning 的每次改动都是"读整个 JSON → 改 → 写回整个 JSON"。MCP 那侧没有
/// 任何串行化（Actions 那侧有 write_lock，两边一直不对称），而 ChatGPT / Claude
/// 会并行发工具调用，于是同一个文件被多个线程同时读改写。
///
/// 实测 12 个并发 create_goal：只剩 1 个落盘，其余报 `goal not found`
/// （自己刚写的状态被别人整体覆盖）或 `EOF while parsing a string`
/// （读到了另一个线程正写到一半的文件）。
///
/// 锁按路径分，不同工作区之间互不影响。
fn lock_for(path: &Path) -> MutexGuard<'static, ()> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, &'static Mutex<()>>>> = OnceLock::new();
    let registry = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mutex = {
        let mut map = registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(path.to_path_buf())
            // 锁要和进程同寿：guard 会跨 map 的生命周期存活，所以泄漏一个
            // Mutex（每个工作区一个，数量有限）比引用计数简单也更难出错。
            .or_insert_with(|| Box::leak(Box::new(Mutex::new(()))))
    };
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Clone)]
pub struct PlanningStore {
    path: PathBuf,
}

impl PlanningStore {
    pub fn new(workspace_root: &Path) -> Self {
        Self {
            path: workspace_root.join(PLANNING_RELATIVE_PATH),
        }
    }

    pub fn load(&self) -> AppResult<PlanningState> {
        let _guard = lock_for(&self.path);
        self.load_unlocked()
    }

    /// 读 → 改 → 写，整段持锁。
    ///
    /// 只让 `save` 加锁是不够的：两个调用各自读到同一份旧状态，
    /// 后写的那个会把先写的改动整个盖掉，而两边都报成功。
    pub fn update<R>(
        &self,
        mutate: impl FnOnce(&mut PlanningState) -> AppResult<R>,
    ) -> AppResult<R> {
        let _guard = lock_for(&self.path);
        self.ensure_planning_dir()?;
        let _file_lock = self.lock_state_file()?;
        let mut state = self.load_unlocked()?;
        state.revision = state.revision.saturating_add(1);
        let result = mutate(&mut state)?;
        self.save_unlocked(&mut state)?;
        Ok(result)
    }

    /// 和 `update` 一样持锁读改写，但闭包返回 `false` 时不推进 revision、不写盘。
    /// 幂等关联用它：重复声明返回原记录，状态和 revision 都不该动。
    pub fn update_if_changed<R>(
        &self,
        mutate: impl FnOnce(&mut PlanningState) -> AppResult<(R, bool)>,
    ) -> AppResult<R> {
        let _guard = lock_for(&self.path);
        let _file_lock = if self.path.parent().is_some_and(Path::exists) {
            Some(self.lock_state_file()?)
        } else {
            None
        };
        let mut state = self.load_unlocked()?;
        let (result, changed) = mutate(&mut state)?;
        if changed {
            state.revision = state.revision.saturating_add(1);
            self.ensure_planning_dir()?;
            self.save_unlocked(&mut state)?;
        }
        Ok(result)
    }

    fn lock_state_file(&self) -> AppResult<fs::File> {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.with_file_name("state.lock"))?;
        FileExt::lock_exclusive(&file)?;
        Ok(file)
    }

    /// 在 `.gld/` 里放一个只忽略它自己的 `.gitignore`。
    ///
    /// 这个目录是 gld 在项目里的落脚点，默认不该进版本库——不然每次 AI 动一下
    /// Planning 状态，用户的 `git status` 里就多一条改动。
    ///
    /// 为什么不去改项目根的 `.gitignore`：那是用户的文件（gld 自己把它列为
    /// "关键文件"，连 AI 用 patch 改都要 confirm），工具不该偷偷往里加行；
    /// 而且没有 `.gitignore` 的项目还得凭空建一个。放在自己目录里，效果一样，
    /// 谁都不碰。
    ///
    /// 想让团队共享 Goal / Plan 的话，把这个文件删掉即可：它只在 `.gld/`
    /// 被创建的那一刻写一次，之后不会再补回来。
    fn ignore_self_in_git(gld_dir: &std::path::Path) {
        let marker = gld_dir.join(".gitignore");
        if marker.exists() {
            return;
        }
        // 失败不影响正事：状态照样存，只是没被忽略。
        let _ = fs::write(&marker, "# gld 在这个项目里的本地状态，默认不进版本库\n*\n");
    }

    fn load_unlocked(&self) -> AppResult<PlanningState> {
        if !self.path.exists() {
            return Ok(PlanningState::default());
        }
        let raw = fs::read_to_string(&self.path)?;
        let state: PlanningState = serde_json::from_str(&raw)?;
        let mut state = match state.schema_version {
            1 => migrate_v1(state),
            // v3 只多了可选的验收字段；v2 读进来直接当 v3 用，下次写入才落成 v3。
            2 => {
                reject_v2_task_ids(&state)?;
                let mut state = state;
                state.schema_version = PLANNING_SCHEMA_VERSION;
                Ok(state)
            }
            3 => {
                reject_v2_task_ids(&state)?;
                Ok(state)
            }
            other => Err(AppError::Message(format!(
                "PLANNING_SCHEMA_UNSUPPORTED: unsupported schema_version {other}"
            ))),
        }?;
        redact_check_commands(&mut state);
        Ok(state)
    }

    fn ensure_planning_dir(&self) -> AppResult<()> {
        if let Some(parent) = self.path.parent() {
            // 只在第一次建出 `.gld/` 时放忽略文件。目录已经在了就不碰——
            // 用户可能是有意删掉它来让 Goal / Plan 进版本库的，每次都补回去
            // 等于不让人改主意。
            let gld_dir = parent.parent().unwrap_or(parent);
            let first_time = !gld_dir.exists();
            fs::create_dir_all(parent)?;
            if first_time {
                Self::ignore_self_in_git(gld_dir);
            }
        }
        Ok(())
    }

    fn save_unlocked(&self, state: &mut PlanningState) -> AppResult<()> {
        redact_check_commands(state);
        let raw = serde_json::to_string_pretty(state)?;
        // 先写临时文件再改名。直接 fs::write 会先把原文件截断成 0 字节，
        // 此时进程被杀（或另一个进程正在读）就只剩半个 JSON——
        // 这个文件在用户的项目目录里，坏了等于 Goal / Plan 全丢。
        let tmp = self
            .path
            .with_extension(format!("json.tmp.{}", std::process::id()));
        fs::write(&tmp, format!("{raw}\n"))?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

fn redact_check_commands(state: &mut PlanningState) {
    for link in &mut state.links {
        if link.kind == PlanningLinkKind::Check {
            link.command = link.redacted_command();
        }
    }
}

fn migrate_v1(mut state: PlanningState) -> AppResult<PlanningState> {
    if !state.links.is_empty() {
        return Err(AppError::Message(
            "PLANNING_SCHEMA_UNSUPPORTED: v1 state must not contain links".into(),
        ));
    }
    let mut links = Vec::new();
    for plan in &mut state.plans {
        let mut migrated_task_ids = HashSet::new();
        for task_id in plan.task_ids.drain(..) {
            if !migrated_task_ids.insert(task_id.clone()) {
                continue;
            }
            links.push(PlanningLink {
                id: migrated_link_id(&plan.id, &task_id),
                kind: PlanningLinkKind::Task,
                target: PlanningLinkTarget {
                    plan_id: Some(plan.id.clone()),
                    goal_id: None,
                    criterion_id: None,
                },
                required: Some(true),
                task_id: Some(task_id),
                title: None,
                command: None,
                path: None,
                requirement_id: None,
                reason: None,
                source: json!({"kind": "migrated_v1"}),
                plan_revision: Some(plan.revision),
                status: PlanningLinkStatus::Declared,
                created_at: plan.updated_at.clone(),
                revoked_at: None,
                revoked_source: None,
                approval: None,
            });
        }
    }
    state.links = links;
    state.schema_version = PLANNING_SCHEMA_VERSION;
    Ok(state)
}

fn reject_v2_task_ids(state: &PlanningState) -> AppResult<()> {
    if state.plans.iter().any(|plan| !plan.task_ids.is_empty()) {
        return Err(AppError::Message(
            "PLANNING_SCHEMA_UNSUPPORTED: schema 2 must not keep plan.task_ids".into(),
        ));
    }
    Ok(())
}

fn migrated_link_id(plan_id: &str, task_id: &str) -> String {
    let digest = Sha256::digest(format!("planning-link-v1\n{plan_id}\n{task_id}").as_bytes());
    let hex = format!("{digest:x}");
    hex[..32].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, RecvTimeoutError};
    use std::time::Duration;

    #[test]
    fn updates_wait_for_the_file_lock() {
        for conditional in [false, true] {
            let dir = tempfile::tempdir().expect("tempdir");
            let store = PlanningStore::new(dir.path());
            store.update_if_changed(|_| Ok(((), false))).unwrap();
            assert!(!dir.path().join(".gld").exists());
            let planning_dir = store.path.parent().unwrap();
            fs::create_dir_all(planning_dir).unwrap();
            let lock = fs::File::create(planning_dir.join("state.lock")).unwrap();
            FileExt::lock_exclusive(&lock).unwrap();

            let (started_tx, started_rx) = channel();
            let (done_tx, done_rx) = channel();
            let writer = store.clone();
            let thread = std::thread::spawn(move || {
                started_tx.send(()).unwrap();
                let result = if conditional {
                    writer.update_if_changed(|_| Ok(((), true)))
                } else {
                    writer.update(|_| Ok(()))
                };
                done_tx.send(result).unwrap();
            });
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let waiting = done_rx.recv_timeout(Duration::from_millis(200));
            drop(lock);
            assert!(matches!(waiting, Err(RecvTimeoutError::Timeout)));
            done_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            thread.join().unwrap();
            assert_eq!(store.load().unwrap().revision, 1);
        }
    }

    /// 并发读改写不能丢更新，也不能读到写了一半的文件。
    #[test]
    fn concurrent_updates_do_not_lose_writes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = PlanningStore::new(dir.path());
        const WRITERS: u64 = 16;

        std::thread::scope(|scope| {
            for _ in 0..WRITERS {
                let store = store.clone();
                scope.spawn(move || {
                    store
                        .update(|state| {
                            // revision 由 update 自己递增，这里只要确认每次
                            // 改动都基于上一次的结果，没有被整体覆盖。
                            Ok(state.revision)
                        })
                        .expect("并发 update 不该失败");
                });
            }
        });

        assert_eq!(
            store.load().expect("load").revision,
            WRITERS,
            "每次 update 都该在上一次的基础上 +1；数值偏小说明有更新被覆盖了"
        );
    }

    /// `.gld/` 默认不进版本库：项目里不该因为 AI 动了下 Planning 就多出改动。
    #[test]
    fn the_state_directory_ignores_itself_in_git() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = PlanningStore::new(dir.path());

        store.update(|_| Ok(())).expect("写状态");

        let marker = dir.path().join(".gld/.gitignore");
        let content = fs::read_to_string(&marker).expect("应当写了忽略文件");
        assert!(content.contains('*'), "忽略规则不对：{content}");
    }

    /// 删掉它就是"我要把 Goal / Plan 提交上去"，不能每次写状态又给补回来。
    #[test]
    fn removing_the_ignore_file_is_respected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = PlanningStore::new(dir.path());
        store.update(|_| Ok(())).expect("第一次写");
        let marker = dir.path().join(".gld/.gitignore");
        fs::remove_file(&marker).expect("删掉忽略文件");

        store.update(|_| Ok(())).expect("再写一次");

        assert!(!marker.exists(), "被删掉的忽略文件又被补回来了");
    }

    /// 落盘要么是完整的旧内容，要么是完整的新内容，不存在中间态。
    #[test]
    fn a_reader_never_sees_a_half_written_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = PlanningStore::new(dir.path());
        store.update(|_| Ok(())).expect("seed");
        let path = dir.path().join(PLANNING_RELATIVE_PATH);

        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..200 {
                    store.update(|_| Ok(())).expect("writer");
                }
            });
            scope.spawn(|| {
                for _ in 0..200 {
                    // 绕开锁直接读文件，模拟另一个进程在读。
                    if let Ok(raw) = fs::read_to_string(&path) {
                        serde_json::from_str::<PlanningState>(&raw).expect("读到的必须是完整 JSON");
                    }
                }
            });
        });
    }

    #[test]
    fn v1_task_ids_migrate_in_memory_and_only_write_as_v3() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = PlanningStore::new(dir.path());
        let path = dir.path().join(PLANNING_RELATIVE_PATH);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = r#"{"schema_version":1,"revision":7,"plans":[{"id":"plan-1","title":"P","objective":"O","status":"draft","task_ids":["0123456789abcdef0123456789abcdef","0123456789abcdef0123456789abcdef","ffffffffffffffffffffffffffffffff"],"revision":3,"created_at":"1","updated_at":"1"}]}"#;
        fs::write(&path, raw).unwrap();

        let state = store.load().expect("v1 load migrates");
        assert_eq!(state.schema_version, 3);
        assert!(state.plans[0].task_ids.is_empty());
        assert_eq!(state.links.len(), 2, "duplicate task_ids migrate once");
        assert!(state
            .links
            .iter()
            .all(|link| link.kind == PlanningLinkKind::Task));
        assert!(state
            .links
            .iter()
            .all(|link| link.source["kind"] == "migrated_v1"));
        assert!(state.links.iter().all(|link| link.plan_revision == Some(3)));
        assert!(state.links.iter().all(|link| link.created_at == "1"));
        let link_ids = state
            .links
            .iter()
            .map(|link| link.id.clone())
            .collect::<Vec<_>>();
        let again = store.load().expect("second v1 load is stable");
        assert_eq!(
            again
                .links
                .iter()
                .map(|link| link.id.clone())
                .collect::<Vec<_>>(),
            link_ids,
            "migration ids must not change between reads"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            raw,
            "load must not rewrite"
        );

        store.update(|_| Ok(())).expect("write migrates");
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["schema_version"], 3);
        assert!(saved["plans"][0].get("task_ids").is_none());
        let saved_links = saved["links"].as_array().unwrap();
        let saved_ids = saved_links
            .iter()
            .map(|link| link["id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(saved_ids, link_ids, "written migration keeps the same ids");
    }

    #[test]
    fn v2_state_loads_without_rewrite_and_writes_as_v3() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = PlanningStore::new(dir.path());
        let path = dir.path().join(PLANNING_RELATIVE_PATH);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = r#"{"schema_version":2,"revision":4,"goals":[{"id":"goal-1","title":"G","objective":"O","status":"awaiting_acceptance","created_at":"1","updated_at":"1","review_requested_at":"2"}],"links":[{"id":"link-1","kind":"waiver","target":{"goal_id":"goal-1"},"requirement_id":"link-0","reason":"r","source":{"authority":"mcp"},"plan_revision":null,"status":"declared","created_at":"1","revoked_at":null,"revoked_source":null}]}"#;
        fs::write(&path, raw).unwrap();

        let state = store.load().expect("v2 load");
        assert_eq!(state.schema_version, 3);
        assert!(state.goals[0].review_request.is_none());
        assert!(state.goals[0].acceptance.is_none());
        assert!(state.goals[0].last_rejection.is_none());
        assert!(state.links[0].approval.is_none());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            raw,
            "load must not rewrite"
        );

        store.update(|_| Ok(())).expect("write migrates");
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["schema_version"], 3);
        assert!(saved["goals"][0].get("review_request").is_none());
        assert!(saved["links"][0].get("approval").is_none());
        assert_eq!(store.load().unwrap().schema_version, 3);
    }

    #[test]
    fn unsupported_corrupt_and_unknown_schema_fail_without_rewrite() {
        for (name, raw) in [
            ("unsupported", r#"{"schema_version":4}"#),
            ("corrupt", r#"{"schema_version":"#),
            ("unknown", r#"{"schema_version":2,"surprise":true}"#),
            (
                "v2_task_ids",
                r#"{"schema_version":2,"plans":[{"id":"plan-1","title":"P","objective":"O","status":"draft","task_ids":["0123456789abcdef0123456789abcdef"],"revision":1,"created_at":"1","updated_at":"1"}]}"#,
            ),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let store = PlanningStore::new(dir.path());
            let path = dir.path().join(PLANNING_RELATIVE_PATH);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, raw).unwrap();
            assert!(store.load().is_err(), "{name} must fail");
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                raw,
                "{name} must not rewrite"
            );
        }
    }

    #[test]
    fn v1_state_that_already_has_links_is_rejected() {
        let mut state = PlanningState {
            schema_version: 1,
            ..Default::default()
        };
        state.links.push(PlanningLink {
            id: "link-1".into(),
            kind: PlanningLinkKind::Check,
            target: PlanningLinkTarget {
                plan_id: Some("plan-1".into()),
                goal_id: None,
                criterion_id: None,
            },
            required: Some(true),
            task_id: None,
            title: Some("check".into()),
            command: None,
            path: None,
            requirement_id: None,
            reason: None,
            source: serde_json::json!({"kind": "test"}),
            plan_revision: None,
            status: PlanningLinkStatus::Declared,
            created_at: "1".into(),
            revoked_at: None,
            revoked_source: None,
            approval: None,
        });
        assert!(migrate_v1(state).is_err());
    }

    #[test]
    fn update_if_changed_only_writes_when_the_closure_reports_a_change() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = PlanningStore::new(dir.path());
        store.update(|_| Ok(())).expect("seed");
        let path = dir.path().join(PLANNING_RELATIVE_PATH);
        let before = fs::read(&path).unwrap();

        store.update_if_changed(|_| Ok(((), false))).expect("no-op");
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(store.load().unwrap().revision, 1);

        store
            .update_if_changed(|state| {
                state.links.push(PlanningLink {
                    id: "link-1".into(),
                    kind: PlanningLinkKind::Check,
                    target: PlanningLinkTarget {
                        plan_id: Some("plan-1".into()),
                        goal_id: None,
                        criterion_id: None,
                    },
                    required: Some(true),
                    task_id: None,
                    title: Some("check".into()),
                    command: None,
                    path: None,
                    requirement_id: None,
                    reason: None,
                    source: serde_json::json!({"kind":"test"}),
                    plan_revision: Some(1),
                    status: PlanningLinkStatus::Declared,
                    created_at: "1".into(),
                    revoked_at: None,
                    revoked_source: None,
                    approval: None,
                });
                Ok(((), true))
            })
            .expect("changed");
        assert_eq!(store.load().unwrap().revision, 2);
    }
}
