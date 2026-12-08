//! 任务验收：拿命令的真实终态当证据，决定任务能不能进 completed（审查 D01）。
//!
//! 证据从哪来：任务期间用 exec_command 起的命令，dispatch 拿到结果时把命令终态、
//! 起跑时和结束时的工作区写进任务事件；转了后台的，之后 read_output /
//! write_stdin / kill_session 第一次看到它结束时再补一条（[`Harness::observe_command`]）。
//! 验收只认这些事件，不认调用方自己说的"测试过了"。
//!
//! 能证明什么、不能证明什么：能证明"这条命令在现在这份文件上跑过、退出 0"；
//! 不能证明这条命令测的东西有意义——`true` 也会退出 0。记录里留着命令原文，
//! 让看的人判断。

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::model::{
    CommandOutcome, HarnessEvent, TaskSession, TaskStatus, VerificationRecord, WorktreePosition,
};
use super::scan::{
    changed_files, git_is_ancestor, git_position, scan_worktree, timestamp, WorktreeScan,
};
use super::state::Harness;
use super::store::{HarnessError, HarnessResult};

/// 事件里记的一条命令证据。放在事件 `result_summary.evidence` 下。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandEvidence {
    pub command: CommandOutcome,
    /// 命令原文（已脱敏）。只有起命令的那条事件有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_text: Option<String>,
    /// 命令起来时的工作区。写前检查保证它就是任务当时记账的样子。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<WorktreePosition>,
    /// 看到命令终态时的工作区；还在跑时没有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<WorktreePosition>,
    /// 从起跑到看到终态之间变了的文件。命令自己写的缓存、快照会出现在这里。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_during_run: Vec<String>,
}

/// 一条被拒收的证据，以及为什么。
#[derive(Debug, Clone, Serialize)]
pub struct EvidenceProblem {
    pub session_id: String,
    pub code: &'static str,
    pub message: String,
}

/// 现在就能拿来验收的命令：跑完了、退出 0、之后工作区没变。
#[derive(Debug, Clone, Serialize)]
pub struct EvidenceCandidate {
    pub session_id: String,
    pub command: Option<String>,
}

pub struct FinishResult {
    pub task: TaskSession,
    /// 只读重放已经保存的终态，不是又验收了一次当前工作区。
    pub already_finished: bool,
    pub verification: Vec<VerificationRecord>,
    /// 非空时任务状态没动。
    pub rejected: Vec<EvidenceProblem>,
    pub candidates: Vec<EvidenceCandidate>,
    pub warnings: Vec<String>,
}

/// 候选最多列几条。
const CANDIDATES: usize = 10;

impl Harness {
    /// 收尾。三条路：
    ///
    /// - 带 `evidence_session_ids`：逐条核对，全过才进 `Completed`；有一条不过就整个
    ///   拒收，任务状态不动，`rejected` 里说清每条为什么。
    /// - `allow_unverified`：明确放弃正式验收，进 `CompletedUnverified`。
    /// - 都不带：进 `Verifying`（已在 Verifying 就留着），`candidates` 列出现在能用的证据。
    ///   以前只有这一条路，Verifying 之后除了 allow_unverified 没有出口（审查 D01）。
    pub fn finish_task(
        &self,
        task_id: &str,
        evidence_session_ids: &[String],
        allow_unverified: bool,
    ) -> HarnessResult<FinishResult> {
        let _lock = self.store.lock(&self.workspace_id)?;
        let task = self.task(task_id)?;
        if allow_unverified && !evidence_session_ids.is_empty() {
            return Err(HarnessError::new(
                "INVALID_ARGUMENT",
                "evidence_session_ids 和 allow_unverified 只能给一个",
            ));
        }
        if matches!(
            task.status,
            TaskStatus::Completed | TaskStatus::CompletedUnverified
        ) {
            // 回包丢了时调用方会重试。只重放已有结果：不改状态、不重复写事件，
            // 也不碰后来开始的新任务。不同验收方式、新证据不借重试混进旧任务。
            if (task.status == TaskStatus::Completed && allow_unverified)
                || (task.status == TaskStatus::CompletedUnverified
                    && !evidence_session_ids.is_empty())
            {
                return Err(HarnessError::new(
                    "INVALID_TASK_TRANSITION",
                    "任务已经结束，重试不能改变已保存的验收方式",
                ));
            }
            let verification = if evidence_session_ids.is_empty() {
                Vec::new()
            } else {
                let events = self.list_events(&task.id, 0, usize::MAX)?.into_items();
                let records = verification_records(&events);
                if evidence_session_ids.iter().any(|id| {
                    !records
                        .iter()
                        .any(|record| record.session_id.as_ref() == Some(id))
                }) {
                    return Err(HarnessError::new(
                        "INVALID_TASK_TRANSITION",
                        "任务已经结束，不能追加新的验收证据；不带证据可读取已保存的终态",
                    ));
                }
                records
            };
            return Ok(FinishResult {
                task,
                already_finished: true,
                verification,
                rejected: Vec::new(),
                candidates: Vec::new(),
                warnings: Vec::new(),
            });
        }
        if !matches!(task.status, TaskStatus::Active | TaskStatus::Verifying) {
            return Err(HarnessError::new(
                "INVALID_TASK_TRANSITION",
                format!(
                    "{:?} 的任务不能 finish：Paused / Failed 先 resume",
                    task.status
                ),
            ));
        }
        if allow_unverified {
            let task = self.set_status(task, TaskStatus::CompletedUnverified)?;
            return Ok(FinishResult {
                task,
                already_finished: false,
                verification: Vec::new(),
                rejected: Vec::new(),
                candidates: Vec::new(),
                warnings: Vec::new(),
            });
        }

        let log = self.list_events(&task.id, 0, usize::MAX)?;
        let unreadable_lines = log.unreadable.len();
        let events = log.into_items();
        let (scan, current) = self.scan_position();
        if evidence_session_ids.is_empty() {
            let candidates = candidates(&self.workspace_root, &events, &current);
            let task = if task.status == TaskStatus::Active {
                self.set_status(task, TaskStatus::Verifying)?
            } else {
                task
            };
            return Ok(FinishResult {
                task,
                already_finished: false,
                verification: Vec::new(),
                rejected: Vec::new(),
                candidates,
                warnings: Vec::new(),
            });
        }

        if current != self.expected_position(&task) {
            return Err(HarnessError::new(
                "BASELINE_STALE",
                "工作区和任务上次记账时不一致，有没认领的改动；先 task_manage action=refresh_baseline 看清并接纳，再验收",
            ));
        }

        let mut seen = HashSet::new();
        let mut records = Vec::new();
        let mut rejected = Vec::new();
        for session_id in evidence_session_ids {
            if !seen.insert(session_id.as_str()) {
                continue;
            }
            match accept_evidence(&self.workspace_root, &task, &events, session_id, &current) {
                Ok(record) => records.push(record),
                Err(problem) => rejected.push(problem),
            }
        }
        if !rejected.is_empty() {
            return Ok(FinishResult {
                candidates: candidates(&self.workspace_root, &events, &current),
                task,
                already_finished: false,
                verification: Vec::new(),
                rejected,
                warnings: Vec::new(),
            });
        }

        let mut warnings = Vec::new();
        for record in &records {
            self.record_event(
                &task.id,
                "verification_recorded",
                None,
                json!({"session_id": record.session_id}),
                json!({"ok": true, "verification": record}),
            )?;
            if !record.changed_during_run.is_empty() {
                warnings.push(format!(
                    "命令 {} 运行期间改了 {} 个文件（{}）：它测的是改之前的内容；如果改的不只是缓存，重跑一次再验收",
                    record.command,
                    record.changed_during_run.len(),
                    record.changed_during_run.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
                ));
            }
            if record.head != current.head {
                warnings.push(format!(
                    "命令 {} 跑在提交之前（HEAD {} → {}），之后的提交没改文件，证据照样算数",
                    record.command,
                    short_head(record.head.as_deref()),
                    short_head(current.head.as_deref())
                ));
            }
        }
        if !scan.is_complete() {
            warnings.push(format!(
                "有 {} 个文件没读到（{}），证据不覆盖它们",
                scan.unreadable.len(),
                scan.unreadable
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if unreadable_lines > 0 {
            // 坏行只会让证据变少（找不到、看不到终态都是拒收），不会让不该过的过；
            // 但看记录的人得知道记录不全。
            warnings.push(format!(
                "任务事件里有 {unreadable_lines} 行读不出来，那几行记的是什么已经不知道；行号见 task_manage action=events 的 unreadable_lines"
            ));
        }
        let mut task = if task.status == TaskStatus::Active {
            self.set_status(task, TaskStatus::Verifying)?
        } else {
            task
        };
        task.latest_verification_id = records.last().map(|record| record.id.clone());
        let task = self.set_status(task, TaskStatus::Completed)?;
        Ok(FinishResult {
            task,
            already_finished: false,
            verification: records,
            rejected: Vec::new(),
            candidates: Vec::new(),
            warnings,
        })
    }

    /// 现在工作区的位置（分支、HEAD、文件指纹）和这次没读到的文件（已排序的相对路径），
    /// 只读，不刷新 baseline。没读到的文件不在指纹里，列表非空时指纹对得上也不代表内容没变。
    pub fn current_position(&self) -> (WorktreePosition, Vec<String>) {
        let (scan, position) = self.scan_position();
        (position, scan.unreadable)
    }

    fn scan_position(&self) -> (WorktreeScan, WorktreePosition) {
        let scan = scan_worktree(&self.workspace_root);
        let (branch, head) = git_position(&self.workspace_root);
        let position = WorktreePosition {
            branch,
            head,
            fingerprint: scan.fingerprint(),
        };
        (scan, position)
    }

    /// 一条已接受的验收记录在 `current` 上还算不算数：命令非空、退出 0、测的是现在这份内容。
    ///
    /// `changed_during_run` 不拒收，和 finish 一样只报告。
    pub fn record_freshness(
        &self,
        record: &VerificationRecord,
        current: &WorktreePosition,
    ) -> Result<(), &'static str> {
        if record.command.trim().is_empty() {
            return Err("EVIDENCE_COMMAND_EMPTY");
        }
        if !record.passed || record.exit_code != Some(0) {
            return Err("EVIDENCE_FAILED");
        }
        let end = WorktreePosition {
            branch: record.branch.clone(),
            head: record.head.clone(),
            fingerprint: record.fingerprint.clone(),
        };
        if !same_content(&self.workspace_root, &end, current) {
            return Err("EVIDENCE_STALE");
        }
        Ok(())
    }

    /// 任务事件里全部已接受的验收记录。事件日志有读不了的行时报错，不当成“没有证据”。
    pub fn task_verification_records(
        &self,
        task_id: &str,
    ) -> HarnessResult<Vec<VerificationRecord>> {
        let log = self.list_events(task_id, 0, usize::MAX)?;
        if !log.unreadable.is_empty() {
            return Err(HarnessError::new(
                "EVIDENCE_LOG_UNREADABLE",
                format!(
                    "任务 {task_id} 的事件日志有 {} 行读不了，判断不了它的验收记录",
                    log.unreadable.len()
                ),
            ));
        }
        Ok(verification_records(&log.into_items()))
    }

    /// 后续调用第一次看到一条后台命令结束：把终态和当时的工作区记进任务事件。
    ///
    /// 只管当前任务期间用 exec_command 起的会话；同一条会话的终态只记一次。
    /// 返回有没有记。
    pub fn observe_command(
        &self,
        tool: &str,
        command: &CommandOutcome,
        state: &str,
    ) -> HarnessResult<bool> {
        let Some(session_id) = command.session_id.as_deref() else {
            return Ok(false);
        };
        if command.is_running() {
            return Ok(false);
        }
        let Some(task) = self.active_task()? else {
            return Ok(false);
        };
        let events = self.list_events(&task.id, 0, usize::MAX)?.into_items();
        match find_evidence(&events, session_id) {
            Some(known) if known.end.is_none() => {}
            _ => return Ok(false),
        }
        let scan = scan_worktree(&self.workspace_root);
        let (branch, head) = git_position(&self.workspace_root);
        let (expected, _) = self.expected_entries(&task)?;
        let evidence = CommandEvidence {
            command: command.clone(),
            command_text: None,
            start: None,
            end: Some(WorktreePosition {
                branch,
                head,
                fingerprint: scan.fingerprint(),
            }),
            changed_during_run: changed_files(&expected, &scan.entries)
                .into_iter()
                .map(|file| file.path)
                .collect(),
        };
        self.record_event(
            &task.id,
            "command_observed",
            Some(tool),
            json!({"session_id": session_id}),
            json!({"ok": true, "tool": tool, "state": state, "evidence": evidence}),
        )?;
        Ok(true)
    }
}

/// 验收记录里留下的命令原文：截到 500 个字符再脱敏。记录和对它做原文匹配的地方都经过这里，
/// 两边才对得上。
pub fn recorded_command_text(command: &str) -> String {
    const COMMAND_TEXT_CHARS: usize = 500;
    let mut text: String = command.chars().take(COMMAND_TEXT_CHARS).collect();
    crate::tools::history::redact_text(&mut text);
    text
}

/// 任务事件里被接受的验收记录，按时间先后。
pub fn verification_records(events: &[HarnessEvent]) -> Vec<VerificationRecord> {
    events
        .iter()
        .filter(|event| event.kind == "verification_recorded")
        .filter_map(|event| {
            serde_json::from_value(event.result_summary.get("verification")?.clone()).ok()
        })
        .collect()
}

/// 一条会话在这个任务里留下的证据，合并成最新的样子。
///
/// 起点必须是这个任务里 exec_command 的那条事件：别的任务、没开任务时起的命令、
/// 手写的 session_id 都找不到。
fn find_evidence(events: &[HarnessEvent], session_id: &str) -> Option<CommandEvidence> {
    let mut found: Option<CommandEvidence> = None;
    for event in events {
        let Some(evidence) = event
            .result_summary
            .get("evidence")
            .and_then(|value| serde_json::from_value::<CommandEvidence>(value.clone()).ok())
        else {
            continue;
        };
        if evidence.command.session_id.as_deref() != Some(session_id) {
            continue;
        }
        let started_here = event.kind == "operation_finished"
            && event.tool_name.as_deref() == Some("exec_command");
        match found.as_mut() {
            None if started_here => found = Some(evidence),
            None => {}
            Some(known) => {
                known.command = evidence.command;
                if evidence.end.is_some() {
                    known.end = evidence.end;
                    known.changed_during_run = evidence.changed_during_run;
                }
            }
        }
    }
    found
}

fn accept_evidence(
    root: &Path,
    task: &TaskSession,
    events: &[HarnessEvent],
    session_id: &str,
    current: &WorktreePosition,
) -> Result<VerificationRecord, EvidenceProblem> {
    let problem = |code, message: String| EvidenceProblem {
        session_id: session_id.to_string(),
        code,
        message,
    };
    let Some(evidence) = find_evidence(events, session_id) else {
        return Err(problem(
            "EVIDENCE_NOT_FOUND",
            "不是这个任务期间用 exec_command 起的命令（别的任务、没开任务时起的，或 id 写错了）"
                .into(),
        ));
    };
    let command = &evidence.command;
    if command.is_running() {
        return Err(problem(
            "EVIDENCE_NOT_FINISHED",
            "命令还没结束，或结束之后还没人读到；先 read_output 读到它结束".into(),
        ));
    }
    if !command.passed() {
        let how = match (command.status.as_str(), command.exit_code) {
            ("exited", Some(code)) => format!("退出码 {code}"),
            (status, _) => status.to_string(),
        };
        return Err(problem(
            "EVIDENCE_FAILED",
            format!("命令没有通过（{how}），失败、超时、被杀的命令不能当验收证据"),
        ));
    }
    match command.workspace_writes_since_start {
        Some(0) => {}
        Some(writes) => {
            return Err(problem(
                "EVIDENCE_STALE",
                format!("命令运行期间 gld 往工作区写过 {writes} 次，它测到的不是一份稳定的文件；改完之后重跑"),
            ))
        }
        None => {
            return Err(problem(
                "EVIDENCE_STALE",
                "说不清命令起跑之后 gld 有没有往工作区写过（比如 gld 重启过，这条结局是从运行记录读到的）；重跑一次再验收".into(),
            ))
        }
    }
    let Some(end) = evidence.end.as_ref() else {
        return Err(problem(
            "EVIDENCE_STALE",
            "没有记录命令结束时的工作区".into(),
        ));
    };
    if !same_content(root, end, current) {
        return Err(problem(
            "EVIDENCE_STALE",
            "命令结束之后工作区又变了，它测的不是现在的内容；重跑一次".into(),
        ));
    }
    Ok(VerificationRecord {
        id: Uuid::new_v4().simple().to_string(),
        task_id: task.id.clone(),
        command: evidence.command_text.clone().unwrap_or_default(),
        category: "command".into(),
        exit_code: command.exit_code.map(|code| code as i32),
        passed: true,
        change_id: None,
        session_id: Some(session_id.to_string()),
        fingerprint: end.fingerprint.clone(),
        branch: end.branch.clone(),
        head: end.head.clone(),
        changed_during_run: evidence.changed_during_run.clone(),
        created_at: timestamp(),
    })
}

/// 证据结束时和现在测的是不是同一份内容。位置完全一样当然算；只多了提交也算：分支没换、
/// 文件指纹没变、现在的 HEAD 是那时 HEAD 往前走出来的。"跑测试 → 提交 → finish"
/// 就是这样，以前整体比位置，提交没改文件也报 `EVIDENCE_STALE`，只能提交后再跑一遍（审查 §30）。
///
/// HEAD 往回走、换分支照旧不认：测试可能读 Git 历史（版本号、`git describe`），只放过最常见的那一种。
fn same_content(root: &Path, end: &WorktreePosition, current: &WorktreePosition) -> bool {
    if end == current {
        return true;
    }
    match (end.head.as_deref(), current.head.as_deref()) {
        (Some(then), Some(now)) => {
            end.fingerprint == current.fingerprint
                && end.branch == current.branch
                && git_is_ancestor(root, then, now)
        }
        _ => false,
    }
}

fn candidates(
    root: &Path,
    events: &[HarnessEvent],
    current: &WorktreePosition,
) -> Vec<EvidenceCandidate> {
    let mut sessions: Vec<&str> = Vec::new();
    for event in events {
        if event.kind != "operation_finished" || event.tool_name.as_deref() != Some("exec_command")
        {
            continue;
        }
        if let Some(session_id) = event.result_summary.pointer("/evidence/command/session_id") {
            if let Some(session_id) = session_id.as_str() {
                sessions.push(session_id);
            }
        }
    }
    sessions
        .into_iter()
        .rev()
        .filter_map(|session_id| {
            let evidence = find_evidence(events, session_id)?;
            let fresh = evidence.command.passed()
                && evidence.command.workspace_writes_since_start == Some(0)
                && evidence
                    .end
                    .as_ref()
                    .is_some_and(|end| same_content(root, end, current));
            fresh.then(|| EvidenceCandidate {
                session_id: session_id.to_string(),
                command: evidence.command_text,
            })
        })
        .take(CANDIDATES)
        .collect()
}

fn short_head(head: Option<&str>) -> &str {
    head.map_or("（无）", |head| head.get(..12).unwrap_or(head))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn harness() -> (tempfile::TempDir, tempfile::TempDir, Harness) {
        let workspace = tempfile::tempdir().unwrap();
        let storage = tempfile::tempdir().unwrap();
        fs::write(workspace.path().join("README.md"), "initial\n").unwrap();
        let harness = Harness::new(workspace.path().into(), storage.path().into()).unwrap();
        (workspace, storage, harness)
    }

    fn record(position: &WorktreePosition) -> VerificationRecord {
        VerificationRecord {
            id: "a".repeat(32),
            task_id: "b".repeat(32),
            command: "git --version".into(),
            category: "command".into(),
            exit_code: Some(0),
            passed: true,
            change_id: None,
            session_id: Some("session".into()),
            fingerprint: position.fingerprint.clone(),
            branch: position.branch.clone(),
            head: position.head.clone(),
            changed_during_run: Vec::new(),
            created_at: "1".into(),
        }
    }

    #[test]
    fn record_freshness_rejects_empty_failed_and_stale_records() {
        let (workspace, _storage, harness) = harness();
        let (current, _) = harness.current_position();
        let passed = record(&current);
        assert_eq!(harness.record_freshness(&passed, &current), Ok(()));

        let mut changed = passed.clone();
        changed.changed_during_run = vec!["target/cache".into()];
        assert_eq!(harness.record_freshness(&changed, &current), Ok(()));

        let mut empty = passed.clone();
        empty.command = "  ".into();
        assert_eq!(
            harness.record_freshness(&empty, &current),
            Err("EVIDENCE_COMMAND_EMPTY")
        );
        for (passed_flag, exit_code) in [(false, Some(0)), (true, Some(1)), (true, None)] {
            let mut failed = passed.clone();
            failed.passed = passed_flag;
            failed.exit_code = exit_code;
            assert_eq!(
                harness.record_freshness(&failed, &current),
                Err("EVIDENCE_FAILED")
            );
        }

        fs::write(workspace.path().join("README.md"), "changed\n").unwrap();
        let (now, _) = harness.current_position();
        assert_ne!(now, current);
        assert_eq!(
            harness.record_freshness(&passed, &now),
            Err("EVIDENCE_STALE")
        );
    }

    #[test]
    fn task_verification_records_reports_unreadable_logs() {
        let (_workspace, storage, harness) = harness();
        let task = harness.start_task("evidence").unwrap();
        let mut accepted = record(&harness.current_position().0);
        accepted.task_id = task.id.clone();
        harness
            .record_event(
                &task.id,
                "verification_recorded",
                Some("task_manage"),
                json!({}),
                json!({"verification": accepted}),
            )
            .unwrap();
        let records = harness.task_verification_records(&task.id).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, accepted.id);

        let log = find_file(storage.path(), &format!("{}.jsonl", task.id)).unwrap();
        let mut bytes = fs::read(&log).unwrap();
        bytes.extend_from_slice(b"not json\n");
        fs::write(&log, bytes).unwrap();
        let error = harness.task_verification_records(&task.id).unwrap_err();
        assert_eq!(error.code(), "EVIDENCE_LOG_UNREADABLE");
    }

    fn find_file(dir: &Path, name: &str) -> Option<std::path::PathBuf> {
        for entry in fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(found) = find_file(&path, name) {
                    return Some(found);
                }
            } else if path.file_name().is_some_and(|file| file == name) {
                return Some(path);
            }
        }
        None
    }
}
