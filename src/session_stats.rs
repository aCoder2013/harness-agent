use crate::client::{ChatMessage, TokenUsage};

/// deepseek 默认上下文窗口 1M tokens
pub const DEFAULT_CONTEXT_WINDOW: u32 = 1_000_000;

/// [思考强度](https://api-docs.deepseek.com/zh-cn/guides/thinking_mode)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReasoningEffort {
    #[default]
    High,
    Max,
}

impl ReasoningEffort {
    pub fn api_value(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Max => "max",
        }
    }

    pub fn label(self) -> &'static str {
        self.api_value()
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "high" => Some(Self::High),
            "max" => Some(Self::Max),
            _ => None,
        }
    }
}

impl std::str::FromStr for ReasoningEffort {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s).ok_or_else(|| format!("expected high or max, got {s}"))
    }
}

/// 会话级 token / 上下文统计
#[derive(Debug, Clone)]
pub struct SessionStats {
    pub model: String,
    pub thinking: bool,
    pub reasoning_effort: ReasoningEffort,
    pub context_window: u32,
    /// 最近一次 API 请求的 prompt tokens（≈ 当前上下文占用）
    pub current_context_tokens: u32,
    pub last_prompt_tokens: u32,
    pub last_completion_tokens: u32,
    pub session_prompt_tokens: u64,
    pub session_completion_tokens: u64,
    pub message_count: usize,
    pub user_turns: u32,
    pub api_calls: u32,
    pub tool_calls: u32,
    pub status: SessionStatus,
    pub workspace_display: String,
    pub git_branch: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    Ready,
    Running,
}

impl SessionStats {
    pub fn new(
        model: impl Into<String>,
        thinking: bool,
        reasoning_effort: ReasoningEffort,
        workspace: &std::path::Path,
    ) -> Self {
        Self {
            model: model.into(),
            thinking,
            reasoning_effort,
            context_window: DEFAULT_CONTEXT_WINDOW,
            current_context_tokens: 0,
            last_prompt_tokens: 0,
            last_completion_tokens: 0,
            session_prompt_tokens: 0,
            session_completion_tokens: 0,
            message_count: 0,
            user_turns: 0,
            api_calls: 0,
            tool_calls: 0,
            status: SessionStatus::Ready,
            workspace_display: crate::workspace::display_path(workspace),
            git_branch: crate::workspace::git_branch(workspace),
        }
    }

    pub fn set_message_count(&mut self, count: usize) {
        self.message_count = count;
    }

    pub fn set_model(&mut self, model: impl Into<String>) {
        self.model = model.into();
    }

    /// 思考模式展示标签（statusline / /models）
    pub fn thinking_label(&self) -> &'static str {
        if self.thinking {
            self.reasoning_effort.label()
        } else {
            "off"
        }
    }

    pub fn begin_turn(&mut self) {
        self.user_turns += 1;
        self.status = SessionStatus::Running;
    }

    pub fn end_turn(&mut self) {
        self.status = SessionStatus::Ready;
    }

    pub fn record_tool_call(&mut self) {
        self.tool_calls += 1;
    }

    pub fn record_usage(&mut self, usage: &TokenUsage) {
        self.last_prompt_tokens = usage.prompt_tokens;
        self.last_completion_tokens = usage.completion_tokens;
        self.current_context_tokens = usage.prompt_tokens;
        self.session_prompt_tokens += usage.prompt_tokens as u64;
        self.session_completion_tokens += usage.completion_tokens as u64;
        self.api_calls += 1;
    }

    pub fn update_context_estimate(&mut self, messages: &[ChatMessage]) {
        if self.api_calls == 0 {
            self.current_context_tokens = estimate_messages_tokens(messages);
        }
    }

    pub fn context_used_pct(&self) -> f32 {
        if self.context_window == 0 {
            return 0.0;
        }
        (self.current_context_tokens as f32 / self.context_window as f32).min(1.0) * 100.0
    }

    /// Cursor 风格底部 statusline（两行，ASCII 分隔符避免 GBK 终端乱码）
    pub fn format_footer_lines(&self) -> [String; 2] {
        let branch = self.git_branch.as_deref().unwrap_or("-");
        [
            format!(
                "{} | thinking:{} | {:.1}%",
                self.model_display(),
                self.thinking_label(),
                self.context_used_pct()
            ),
            format!("{} | {branch}", self.workspace_display),
        ]
    }

    fn model_display(&self) -> &str {
        &self.model
    }
}

pub fn display_width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

pub fn truncate_display(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if display_width(text) <= max_width {
        return text.to_string();
    }
    let budget = max_width.saturating_sub(1);
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

/// 粗略估算：混合文本约 4 字符 / token
pub fn estimate_messages_tokens(messages: &[ChatMessage]) -> u32 {
    let chars: usize = messages
        .iter()
        .map(message_char_count)
        .sum();
    (chars / 4).max(1) as u32
}

fn message_char_count(msg: &ChatMessage) -> usize {
    let mut n = msg.role.len();
    if let Some(content) = &msg.content {
        n += content.len();
    }
    if let Some(reasoning) = &msg.reasoning_content {
        n += reasoning.len();
    }
    if let Some(calls) = &msg.tool_calls {
        for call in calls {
            n += call.function.name.len() + call.function.arguments.len();
        }
    }
    if let Some(id) = &msg.tool_call_id {
        n += id.len();
    }
    n
}

pub fn fmt_tokens_u64(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn sample_stats() -> SessionStats {
        let mut stats = SessionStats::new(
            "deepseek-chat",
            true,
            ReasoningEffort::High,
            Path::new(env!("CARGO_MANIFEST_DIR")),
        );
        stats.message_count = 5;
        stats.record_usage(&TokenUsage {
            prompt_tokens: 16_000,
            completion_tokens: 500,
            total_tokens: 16_500,
            prompt_cache_hit_tokens: 0,
            prompt_cache_miss_tokens: 16_000,
        });
        stats
    }

    #[test]
    fn records_usage_and_context_pct() {
        let stats = sample_stats();
        assert!((stats.context_used_pct() - 1.6).abs() < 0.2);
        assert_eq!(stats.last_completion_tokens, 500);
    }

    #[test]
    fn footer_contains_model_and_workspace() {
        let stats = sample_stats();
        let [line1, line2] = stats.format_footer_lines();
        assert!(line1.contains("deepseek-chat"));
        assert!(line1.contains("thinking:"));
        assert!(line1.contains('%'));
        assert!(line2.contains('|'));
    }

    #[test]
    fn truncate_respects_display_width() {
        let s = truncate_display("hello world", 8);
        assert!(display_width(&s) <= 8);
        assert!(s.ends_with('…'));
    }
}
