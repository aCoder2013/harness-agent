mod handlers;
mod registry;

use crate::client::{ChatError, DeepSeek};
use crate::session_stats::SessionStats;

pub use registry::CommandDef;

/// 斜杠命令处理结果
pub enum SlashOutcome {
    /// 已处理，继续 REPL 循环
    Handled,
    /// 请求退出 REPL
    Quit,
    /// 非斜杠命令，应交给模型
    PassThrough,
}

/// 按前缀匹配斜杠命令（供 REPL 提示）
pub fn match_commands(input: &str) -> Vec<&'static CommandDef> {
    registry::match_by_prefix(input)
}

/// Tab 补全：唯一匹配返回完整内容，多匹配返回最长公共前缀
pub fn complete_command(input: &str) -> Option<String> {
    registry::complete(input)
}

/// Tab 补全到命令名后是否自动追加空格
pub fn suggest_trailing_space(buffer: &str) -> bool {
    registry::suggest_trailing_space(buffer)
}

/// 处理用户输入：退出词、斜杠命令，或透传给模型
pub async fn handle(
    input: &str,
    client: &mut DeepSeek,
    stats: &mut SessionStats,
) -> Result<SlashOutcome, ChatError> {
    let input = input.trim();

    if registry::is_quit_input(input) {
        return Ok(SlashOutcome::Quit);
    }
    if !input.starts_with('/') {
        return Ok(SlashOutcome::PassThrough);
    }

    let (cmd_token, args) = split_command(input);
    let Some(spec) = registry::lookup(cmd_token) else {
        eprintln!("\x1b[1;31m未知命令\x1b[0m: {cmd_token}（输入 /help 查看）");
        return Ok(SlashOutcome::Handled);
    };

    match handlers::dispatch(spec, args, client, stats).await? {
        handlers::HandlerOutcome::Handled => Ok(SlashOutcome::Handled),
        handlers::HandlerOutcome::Quit => Ok(SlashOutcome::Quit),
    }
}

fn split_command(input: &str) -> (&str, &str) {
    let mut parts = input.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("");
    let args = parts.next().unwrap_or("").trim_start();
    (cmd, args)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::session_stats::ReasoningEffort;

    fn sample_stats() -> SessionStats {
        SessionStats::new(
            "deepseek-chat",
            true,
            ReasoningEffort::High,
            Path::new("."),
        )
    }

    #[test]
    fn thinking_on_sets_high_effort() {
        let mut stats = sample_stats();
        stats.thinking = false;
        handlers::handle_thinking("on", &mut stats);
        assert!(stats.thinking);
        assert_eq!(stats.reasoning_effort, ReasoningEffort::High);
    }

    #[test]
    fn thinking_max_sets_effort() {
        let mut stats = sample_stats();
        handlers::handle_thinking("max", &mut stats);
        assert!(stats.thinking);
        assert_eq!(stats.reasoning_effort, ReasoningEffort::Max);
    }

    #[test]
    fn thinking_off_disables() {
        let mut stats = sample_stats();
        handlers::handle_thinking("off", &mut stats);
        assert!(!stats.thinking);
    }

    #[test]
    fn match_commands_filters_by_prefix() {
        let matches = match_commands("/mod");
        assert_eq!(matches.len(), 2);
        assert!(matches.iter().any(|c| c.name == "/model"));
        assert!(matches.iter().any(|c| c.name == "/models"));
    }

    #[test]
    fn suggest_trailing_space_from_registry() {
        assert!(suggest_trailing_space("/model"));
        assert!(suggest_trailing_space("/thinking"));
        assert!(!suggest_trailing_space("/help"));
        assert!(!suggest_trailing_space("/model deepseek-chat"));
    }

    #[test]
    fn split_command_separates_args() {
        assert_eq!(split_command("/model foo"), ("/model", "foo"));
        assert_eq!(split_command("/thinking  high"), ("/thinking", "high"));
        assert_eq!(split_command("/help"), ("/help", ""));
    }
}
