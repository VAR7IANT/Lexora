use serde::{Deserialize, Serialize};

/// 平台前端报告的输入框类型。
///
/// 各平台从系统 API 获取（TSF InputScope、NSTextInputClient、EditorInfo.inputType、
/// UITextContentType、Fcitx5 capability flags）。应用可能没有正确标记，因此该识别
/// 只是尽力而为，不能宣传为绝对可靠。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    /// 普通文本。
    #[default]
    Normal,
    /// 密码框。
    Password,
    /// 支付信息（卡号、安全码等）。
    Payment,
    /// 一次性验证码。
    OneTimeCode,
    /// 平台标记的其他隐私输入（如浏览器隐身模式、`IME_FLAG_NO_PERSONALIZED_LEARNING`）。
    Private,
    /// 网址。
    Url,
    /// 邮箱地址。
    Email,
    /// 纯数字 / 电话号码。
    Number,
}

impl FieldKind {
    /// 是否属于敏感字段：禁止学习、持久化、同步与上下文保留。
    pub const fn is_sensitive(self) -> bool {
        matches!(
            self,
            Self::Password | Self::Payment | Self::OneTimeCode | Self::Private
        )
    }

    /// 在该字段中是否应启用中文输入。密码类字段通常由系统直接切到英文键盘。
    pub const fn wants_chinese(self) -> bool {
        matches!(self, Self::Normal | Self::Private)
    }
}

/// 一次输入会话的上下文。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputContext {
    pub field: FieldKind,
    /// 用户开启的一键隐私模式。
    pub privacy_mode: bool,
}

/// 是否允许把一次提交用于个性化学习，以及不允许的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LearningDecision {
    Allowed,
    /// 隐私模式已开启。
    PrivacyMode,
    /// 敏感输入框。
    SensitiveField,
}

impl InputContext {
    pub fn new(field: FieldKind, privacy_mode: bool) -> Self {
        Self {
            field,
            privacy_mode,
        }
    }

    /// 个性化学习（词频、新词）是否允许。
    pub fn learning(&self) -> LearningDecision {
        if self.field.is_sensitive() {
            LearningDecision::SensitiveField
        } else if self.privacy_mode {
            LearningDecision::PrivacyMode
        } else {
            LearningDecision::Allowed
        }
    }

    pub fn may_learn(&self) -> bool {
        self.learning() == LearningDecision::Allowed
    }

    /// 是否可以把上一次提交作为预测上下文。敏感场景下上下文只存在于当前按键处理中。
    pub fn may_keep_context(&self) -> bool {
        self.may_learn()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_fields_never_learn() {
        for f in [
            FieldKind::Password,
            FieldKind::Payment,
            FieldKind::OneTimeCode,
            FieldKind::Private,
        ] {
            let ctx = InputContext::new(f, false);
            assert_eq!(ctx.learning(), LearningDecision::SensitiveField);
            assert!(!ctx.may_keep_context());
        }
    }

    #[test]
    fn privacy_mode_blocks_learning() {
        let ctx = InputContext::new(FieldKind::Normal, true);
        assert_eq!(ctx.learning(), LearningDecision::PrivacyMode);
        assert!(InputContext::default().may_learn());
    }
}
