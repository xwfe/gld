use std::path::{Path, PathBuf};

use super::App;
use gld_policy::GrantStatus;

use crate::error::{AppError, AppResult};
use crate::harness::Harness;
use crate::planning::{
    Goal, GoalStatus, Plan, PlanStatus, PlanningLink, PlanningMode, PlanningService, PlanningState,
};

pub use gld_protocol::planning::PlanStepUpdate;

impl App {
    pub fn planning_state(&self, id: &str) -> AppResult<PlanningState> {
        self.planning_service(id)?.state()
    }

    pub async fn set_planning_mode_local(
        &self,
        id: &str,
        mode: PlanningMode,
    ) -> AppResult<PlanningState> {
        self.set_planning_mode_with_cleanup(id, mode, |path| {
            Ok(crate::tools::workspace_runtime::runtime_for(path).terminate_all_sessions())
        })
        .await
    }

    /// 先保存模式；进入 Plan 模式时，再清理仍在运行的命令会话。
    pub async fn set_planning_mode_with_cleanup(
        &self,
        id: &str,
        mode: PlanningMode,
        cleanup: impl FnOnce(&Path) -> Result<usize, String> + Send + 'static,
    ) -> AppResult<PlanningState> {
        let path = self.workspace_root(id)?;
        let state = PlanningService::new(&path).set_mode(mode)?;
        if mode == PlanningMode::Plan {
            let failed = |error: String| {
                AppError::Message(format!(
                    "已切到 plan 模式，但停止工作区里还在跑的命令时出错：{error}"
                ))
            };
            // 清理会同步等待进程退出，不能在 Tokio 异步线程上阻塞。
            tokio::task::spawn_blocking(move || cleanup(&path))
                .await
                .map_err(|error| failed(error.to_string()))?
                .map_err(failed)?;
        }
        Ok(state)
    }

    pub fn create_goal(
        &self,
        id: &str,
        title: &str,
        objective: &str,
        success_criteria: Vec<String>,
        constraints: Vec<String>,
    ) -> AppResult<Goal> {
        self.planning_service(id)?
            .create_goal(title, objective, success_criteria, constraints)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_goal(
        &self,
        id: &str,
        goal_id: &str,
        title: Option<String>,
        objective: Option<String>,
        status: Option<GoalStatus>,
        constraints: Option<Vec<String>>,
        completed_criteria_ids: Option<Vec<String>>,
        focus: Option<bool>,
    ) -> AppResult<Goal> {
        self.planning_service(id)?.update_goal(
            goal_id,
            title,
            objective,
            status,
            constraints,
            completed_criteria_ids,
            focus,
        )
    }

    pub fn create_plan(
        &self,
        id: &str,
        goal_id: Option<String>,
        title: &str,
        objective: &str,
        steps: Vec<String>,
    ) -> AppResult<Plan> {
        self.planning_service(id)?
            .create_plan(goal_id, title, objective, steps)
    }

    pub fn update_plan(
        &self,
        id: &str,
        plan_id: &str,
        status: Option<PlanStatus>,
        step_updates: Vec<PlanStepUpdate>,
        focus: Option<bool>,
    ) -> AppResult<Plan> {
        let updates = step_updates
            .into_iter()
            .map(|update| (update.step_id, update.status, update.notes))
            .collect();
        self.planning_service(id)?
            .update_plan(plan_id, status, updates, focus)
    }

    /// 验收前在当前快照上复核；提请来自 grant 时，该 grant 必须仍存在且有效。
    pub fn accept_goal_review(&self, id: &str, goal_id: &str) -> AppResult<Goal> {
        let harness = self.acceptance_harness(id)?;
        self.planning_service(id)?.accept_goal_review(
            goal_id,
            operator_source(),
            &harness,
            &|grant_id| self.grant_is_active(grant_id),
        )
    }

    pub fn reject_goal_review(
        &self,
        id: &str,
        goal_id: &str,
        feedback: Option<String>,
    ) -> AppResult<Goal> {
        self.planning_service(id)?
            .reject_goal_review(goal_id, feedback)
    }

    pub fn accept_plan_review(&self, id: &str, plan_id: &str) -> AppResult<Plan> {
        let harness = self.acceptance_harness(id)?;
        self.planning_service(id)?.accept_plan_review(
            plan_id,
            operator_source(),
            &harness,
            &|grant_id| self.grant_is_active(grant_id),
        )
    }

    fn acceptance_harness(&self, id: &str) -> AppResult<Harness> {
        let harness_error = |error: crate::harness::HarnessError| {
            AppError::Message(format!("cannot open Harness for acceptance: {error}"))
        };
        Harness::new(
            self.workspace_root(id)?,
            Harness::default_root().map_err(harness_error)?,
        )
        .map_err(harness_error)
    }

    /// 授权存储读不了时按无效处理，宁可让人重新提请也不放过已撤销的 grant。
    fn grant_is_active(&self, grant_id: &str) -> bool {
        self.access_store()
            .and_then(|store| store.snapshot())
            .is_ok_and(|snapshot| {
                snapshot
                    .by_grant_id(grant_id)
                    .is_some_and(|record| record.grant.status == GrantStatus::Active)
            })
    }

    pub fn reject_plan_review(
        &self,
        id: &str,
        plan_id: &str,
        feedback: Option<String>,
    ) -> AppResult<Plan> {
        self.planning_service(id)?
            .reject_plan_review(plan_id, feedback)
    }

    /// 只有本机命令行能批准 waiver；MCP 没有对应动作。
    pub fn approve_waiver(&self, id: &str, link_id: &str) -> AppResult<PlanningLink> {
        self.planning_service(id)?
            .approve_waiver(link_id, operator_source())
    }

    pub fn reject_waiver(
        &self,
        id: &str,
        link_id: &str,
        reason: Option<String>,
    ) -> AppResult<PlanningLink> {
        self.planning_service(id)?
            .reject_waiver(link_id, reason, operator_source())
    }

    fn planning_service(&self, id: &str) -> AppResult<PlanningService> {
        Ok(PlanningService::new(&self.workspace_root(id)?))
    }

    pub(super) fn workspace_root(&self, id: &str) -> AppResult<PathBuf> {
        let profile = self.profile_by_id(id)?;
        PathBuf::from(&profile.path)
            .canonicalize()
            .map_err(|error| {
                AppError::Message(format!("工作区目录不可用：{}（{error}）", profile.path))
            })
    }
}

/// 本机命令行经守护进程过来的批准 / 驳回，来源固定是 operator。
fn operator_source() -> serde_json::Value {
    serde_json::json!({"authority": "operator"})
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::app::{GrantCreate, WorkspaceCreateOptions};
    use crate::planning::ReviewOutcome;

    #[test]
    fn acceptance_checks_the_real_grant_that_requested_review() {
        crate::home::isolate_for_tests();
        let access_home = tempfile::tempdir().expect("access home");
        let project = tempfile::tempdir().expect("project");
        let app = App::load().expect("load app");
        app.set_access_store_for_test(std::sync::Arc::new(
            crate::auth::AccessStore::open_in(access_home.path()).expect("access store"),
        ));
        let id = app
            .create_workspace(project.path(), WorkspaceCreateOptions::default())
            .expect("create workspace")
            .id;
        let mut spec = GrantCreate::new("planning-review");
        spec.all = true;
        let grant_id = app.create_grant(spec, None).expect("grant").grant.id;

        let service = app.planning_service(&id).expect("service");
        let harness = app.acceptance_harness(&id).expect("harness");
        let source = json!({"authority": "mcp", "grant_id": grant_id});
        let plans: Vec<String> = ["first", "second"]
            .into_iter()
            .map(|title| {
                let plan = service
                    .create_plan(None, title, "Objective", vec!["Step".into()])
                    .expect("plan");
                let ReviewOutcome::Requested(plan) = service
                    .request_plan_review(&plan.id, "ready", source.clone(), &harness)
                    .expect("request")
                else {
                    panic!("a plan without declarations is requested as before")
                };
                plan.id
            })
            .collect();

        // 轮换凭据不换 grant_id，提请验收时的授权仍算有效。
        app.rotate_token_grant(&grant_id, None).expect("rotate");
        let accepted = app.accept_plan_review(&id, &plans[0]).expect("accept");
        assert_eq!(accepted.status, PlanStatus::Archived);

        app.remove_grant_local(&grant_id).expect("revoke");
        let path = project.path().join(crate::planning::PLANNING_RELATIVE_PATH);
        let before = std::fs::read(&path).unwrap();
        let error = app.accept_plan_review(&id, &plans[1]).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("REVIEW_AUTHORIZATION_CHANGED"),
            "{error}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let state = app.planning_state(&id).expect("state");
        let second = state.plans.iter().find(|plan| plan.id == plans[1]).unwrap();
        assert_eq!(second.status, PlanStatus::AwaitingAcceptance);
        assert!(second.acceptance.is_none());
    }
}
