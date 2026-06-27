mod client;
mod repl_input;
mod session_log;
mod session_stats;
mod slash_commands;
mod terminal_ui;
mod workspace;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;

use client::{
    AgentEvent, ChatError, ChatMessage, ChatToolOptions, DeepSeek, ToolRegistry,
    workspace_tool_registry,
};
use repl_input::{InputAction, ReplInput};
use session_log::SessionLogger;
use session_stats::{ReasoningEffort, SessionStats};
use slash_commands::SlashOutcome;
use terminal_ui::TerminalSession;

#[derive(Parser)]
#[command(
    name = "harness-agent",
    about = "Workspace coding agent with an extensible async tool harness"
)]
struct Cli {
    /// 工作区目录（默认为当前目录）
    #[arg(short, long)]
    dir: Option<PathBuf>,

    /// 会话日志目录（按 sessionId 存储为 .jsonl 文件；默认不写日志）
    #[arg(long)]
    log_dir: Option<PathBuf>,

    /// 关闭模型思考过程展示（仍可使用工具）
    #[arg(long)]
    no_thinking: bool,

    /// 思考强度：high（默认）或 max（Agent 复杂任务）
    #[arg(long, default_value = "high")]
    reasoning_effort: ReasoningEffort,

    /// 默认展开工具调用详情（等同 Cursor 中 ctrl+o expand）
    #[arg(long)]
    expand_tools: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let api_key = std::env::var("DEEPSEEK_API_KEY")
        .map_err(|_| "DEEPSEEK_API_KEY environment variable is not set")?;

    let session_log = cli.log_dir.as_ref().map(SessionLogger::new).transpose()?;

    let root = workspace::workspace_root(cli.dir);
    let context = workspace::build_context(&root);

    let mut client = DeepSeek::new(
        api_key,
        "https://api.deepseek.com/chat/completions".to_string(),
    )?;

    if let Ok(proxy) = std::env::var("HTTPS_PROXY").or_else(|_| std::env::var("https_proxy")) {
        eprintln!("Using proxy: {proxy}");
    }
    if let Some(log) = &session_log {
        eprintln!("Session log: {}", log.log_path().display());
    }

    let tools = workspace_tool_registry(root.clone());

    let system_prompt = format!(
        "You are a helpful coding assistant with access to the local workspace.\n\n\
         {context}\n\n\
         Available tools:\n\
         - `read`: read file contents by path and line range; returns content_hash\n\
         - `edit`: edit files with expected_hash from read (optimistic lock + auto retry on conflict)\n\
         - `bash`: run a single read-only shell command in the workspace \
         (ls, grep, git status/diff/log, cargo check/metadata/tree, etc.; rm/mv/curl/git commit are blocked)\n\
         Edit workflow: always `read` first → note content_hash and exact old_content → call `edit`. \
         Every edit call MUST include `path` (e.g. src/main.rs), even when editing the same file repeatedly.\n\
         Paths may be relative to the workspace root."
    );

    let mut messages = vec![ChatMessage::system(system_prompt)];
    let thinking = !cli.no_thinking;
    let effort = if thinking {
        cli.reasoning_effort
    } else {
        ReasoningEffort::High
    };
    let mut stats = SessionStats::new("deepseek-chat", thinking, effort, &root);
    stats.set_message_count(messages.len());

    let run_result = run_repl(
        &mut client,
        &mut messages,
        &tools,
        session_log.as_ref(),
        &mut stats,
        &root,
        cli.expand_tools,
    )
    .await;
    if let Some(log) = &session_log {
        let _ = log.session_end();
    }
    run_result
}

async fn run_repl(
    client: &mut DeepSeek,
    messages: &mut Vec<ChatMessage>,
    tools: &ToolRegistry,
    session_log: Option<&SessionLogger>,
    stats: &mut SessionStats,
    workspace: &std::path::Path,
    expand_tools: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    stats.workspace_display = workspace::display_path(workspace);
    stats.git_branch = workspace::git_branch(workspace);
    stats.update_context_estimate(messages);

    let mut input = ReplInput::new();

    loop {
        let action = input.read_line_cancellable(stats).await?;
        let line = match action {
            InputAction::Submit(text) => text,
            InputAction::Cancelled => continue,
            InputAction::Exit => break,
        };

        let input_text = recover_utf8_as_gbk_mojibake(line.trim());
        if input_text.is_empty() {
            continue;
        }

        match slash_commands::handle(&input_text, client, stats).await {
            Ok(SlashOutcome::Handled) => continue,
            Ok(SlashOutcome::Quit) => break,
            Ok(SlashOutcome::PassThrough) => {}
            Err(e) => {
                eprintln!("\n\x1b[1;31mx {e}\x1b[0m\n");
                continue;
            }
        }

        if let Some(log) = session_log {
            log.user_message(&input_text)?;
        }
        messages.push(ChatMessage::user(&input_text));
        stats.set_message_count(messages.len());
        stats.begin_turn();

        TerminalSession::start_turn(&input_text, expand_tools, stats.thinking);

        let turn_start = messages.len();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_flag = cancel.clone();

        let chat = client.chat_with_tools(
            messages,
            tools,
            ChatToolOptions {
                thinking: stats.thinking,
                reasoning_effort: stats.reasoning_effort,
                session_log,
                stats,
                cancel: &cancel,
                on_event: Some(&|event: AgentEvent| TerminalSession::emit(&event)),
            },
        );

        match tokio::select! {
            result = chat => result,
            _ = tokio::signal::ctrl_c() => {
                cancel_flag.store(true, Ordering::Relaxed);
                Err(ChatError::Interrupted)
            }
        } {
            Ok(_) => {}
            Err(ChatError::Interrupted) => {
                messages.truncate(turn_start);
                stats.set_message_count(messages.len());
                if let Some(log) = session_log {
                    log.error("interrupted by user")?;
                }
                eprintln!("\n\x1b[38;5;245m[interrupted]\x1b[0m\n");
            }
            Err(e) => {
                let err_msg = e.to_string();
                if let Some(log) = session_log {
                    log.error(&err_msg)?;
                }
                eprintln!("\n\x1b[1;31mx {err_msg}\x1b[0m\n");
                messages.pop();
                stats.set_message_count(messages.len());
            }
        }

        TerminalSession::finish_turn();
        stats.end_turn();
        stats.update_context_estimate(messages);
    }

    Ok(())
}

/// 终端→IME→PTY→tmux 链路有时会把 UTF-8 字节按 GBK 双字节对解码，再以 UTF-8
/// 重新编码后送给程序。最终程序拿到的是"合法 UTF-8、但内容是错的"字符串
/// （典型例子：用户输入 "当前" 实际抵达的是 "褰撳墠" 三个字）。
///
/// 还原方法：把字符串重新按 GBK 编码回字节流，再用 UTF-8 解码一次。
fn recover_utf8_as_gbk_mojibake(input: &str) -> String {
    if input.is_ascii() {
        return input.to_string();
    }

    let (encoded, _, had_unmappable) = encoding_rs::GBK.encode(input);
    if had_unmappable {
        return input.to_string();
    }

    match std::str::from_utf8(&encoded) {
        Ok(recovered) if !recovered.is_empty() && recovered != input => recovered.to_string(),
        _ => input.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::recover_utf8_as_gbk_mojibake;

    #[test]
    fn recovers_classic_utf8_as_gbk_mojibake() {
        let mojibake = "褰撳墠椤圭洰";
        let recovered = recover_utf8_as_gbk_mojibake(mojibake);
        assert_eq!(recovered, "当前项目");
    }

    #[test]
    fn keeps_pure_ascii_unchanged() {
        assert_eq!(recover_utf8_as_gbk_mojibake("hello world"), "hello world");
    }

    #[test]
    fn keeps_correct_chinese_unchanged() {
        let text = "比如这种乱码";
        assert_eq!(recover_utf8_as_gbk_mojibake(text), text);
    }

    #[test]
    fn handles_empty_input() {
        assert_eq!(recover_utf8_as_gbk_mojibake(""), "");
    }
}
