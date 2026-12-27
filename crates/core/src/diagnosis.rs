//! 通用体检结果结构（`gld doctor` 与 `gld node doctor` 共用）。
//!
//! 独立于 `app` 门面存放，使最小 `node-core` 构建在不开启 `app-facade` 时
//! 依然能提供完整的节点自检输出。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DoctorLevel {
    /// 正常。
    Ok,
    /// 现在能用，但有风险或将来会出问题。
    Warn,
    /// 已经坏了或一定起不来。
    Fail,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorCheck {
    /// 归属：`环境`、`MCP 服务`、`全局入口`、`节点` 或项目名称。
    pub scope: String,
    pub label: String,
    pub level: DoctorLevel,
    pub detail: String,
    /// 怎么修；正常项为空。
    #[serde(default)]
    pub fix: String,
}

impl DoctorCheck {
    pub fn ok(scope: &str, label: &str, detail: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            label: label.into(),
            level: DoctorLevel::Ok,
            detail: detail.into(),
            fix: String::new(),
        }
    }

    pub fn warn(
        scope: &str,
        label: &str,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            scope: scope.into(),
            label: label.into(),
            level: DoctorLevel::Warn,
            detail: detail.into(),
            fix: fix.into(),
        }
    }

    pub fn fail(
        scope: &str,
        label: &str,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            scope: scope.into(),
            label: label.into(),
            level: DoctorLevel::Fail,
            detail: detail.into(),
            fix: fix.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnosis {
    pub checks: Vec<DoctorCheck>,
}

impl Diagnosis {
    pub fn count(&self, level: DoctorLevel) -> usize {
        self.checks
            .iter()
            .filter(|check| check.level == level)
            .count()
    }

    /// 没有任何 Fail 就算健康（Warn 不影响退出码）。
    pub fn is_healthy(&self) -> bool {
        self.count(DoctorLevel::Fail) == 0
    }
}
