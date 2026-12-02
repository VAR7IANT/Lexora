use crate::{Candidate, Commit, EngineError, InputContext};

/// 引擎描述信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineInfo {
    pub name: &'static str,
    pub version: String,
}

/// 一次候选查询。
#[derive(Clone, Copy, Debug)]
pub struct Query<'a> {
    /// 当前组字串（小写 ASCII 拼音或短语编码）。
    pub input: &'a str,
    /// 最多返回的候选数量。
    pub limit: usize,
    pub context: &'a InputContext,
    /// 上一次提交的文本，用于上下文排序。只在内存中，敏感场景必须为 `None`。
    pub previous: Option<&'a str>,
}

impl<'a> Query<'a> {
    pub fn new(input: &'a str, limit: usize, context: &'a InputContext) -> Self {
        Self {
            input,
            limit,
            context,
            previous: None,
        }
    }

    /// 设置上下文；若当前场景不允许保留上下文，则忽略。
    pub fn with_previous(mut self, previous: Option<&'a str>) -> Self {
        self.previous = if self.context.may_keep_context() {
            previous
        } else {
            None
        };
        self
    }
}

/// 基础输入引擎。
///
/// 实现必须：不进行网络访问；不把输入写入日志；查询在热状态下尽量满足
/// P95 ≤ 20ms 的目标（见 `docs/benchmark.md`，目标待验证）。
pub trait Engine: Send {
    fn info(&self) -> EngineInfo;

    /// 返回按分数降序排列、不超过 `query.limit` 条的候选。
    fn candidates(&mut self, query: &Query<'_>) -> Result<Vec<Candidate>, EngineError>;

    /// 通知引擎一次上屏。只有在 `ctx.may_learn()` 为真时实现才可以学习。
    fn on_commit(&mut self, _commit: &Commit, _ctx: &InputContext) {}

    /// 清除会话内的临时状态（组字串、上下文）。
    fn reset(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FieldKind;

    #[test]
    fn previous_dropped_in_sensitive_context() {
        let ctx = InputContext::new(FieldKind::Password, false);
        let q = Query::new("ni", 5, &ctx).with_previous(Some("你好"));
        assert_eq!(q.previous, None);
        let ctx = InputContext::default();
        let q = Query::new("ni", 5, &ctx).with_previous(Some("你好"));
        assert_eq!(q.previous, Some("你好"));
    }
}
