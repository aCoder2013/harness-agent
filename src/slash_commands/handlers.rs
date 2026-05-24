use crate::client::{ChatError, DeepSeek, ModelInfo};
use crate::session_stats::{ReasoningEffort, SessionStats};

use super::registry::{CommandDef, CommandKind, PLAIN_QUIT_TOKENS, REGISTRY, THINKING_ARGS};

pub enum HandlerOutcome {
    Handled,
    Quit,
}

pub async fn dispatch(
    spec: &CommandDef,
    args: &str,
    client: &mut DeepSeek,
    stats: &mut SessionStats,
) -> Result<HandlerOutcome, ChatError> {
    match spec.kind {
        CommandKind::Help => {
            print_help();
            Ok(HandlerOutcome::Handled)
        }
        CommandKind::Models => {
            let models = client.list_models().await?;
            print_models(&models, client.model(), stats);
            Ok(HandlerOutcome::Handled)
        }
        CommandKind::Model => {
            handle_model(args, client, stats);
            Ok(HandlerOutcome::Handled)
        }
        CommandKind::Thinking => {
            handle_thinking(args, stats);
            Ok(HandlerOutcome::Handled)
        }
        CommandKind::Quit => Ok(HandlerOutcome::Quit),
    }
}

fn handle_model(args: &str, client: &mut DeepSeek, stats: &mut SessionStats) {
    let id = args.trim();
    if id.is_empty() {
        println!(
            "\x1b[38;5;252m当前模型\x1b[0m: {} | \x1b[38;5;245m思考\x1b[0m: {}",
            client.model(),
            stats.thinking_label()
        );
        return;
    }
    client.set_model(id);
    stats.set_model(id);
    println!(
        "\x1b[38;5;252m已切换模型\x1b[0m: {id} | \x1b[38;5;245m思考\x1b[0m: {}",
        stats.thinking_label()
    );
}

pub fn handle_thinking(args: &str, stats: &mut SessionStats) {
    let arg = args.split_whitespace().next();
    match arg {
        None => {
            println!(
                "\x1b[38;5;252m思考模式\x1b[0m: {} | \x1b[38;5;245m强度\x1b[0m: {}",
                if stats.thinking { "开启" } else { "关闭" },
                stats.thinking_label()
            );
            println!("\x1b[2m切换: /thinking on|off|high|max\x1b[0m");
        }
        Some("on" | "enable" | "enabled") => {
            stats.thinking = true;
            stats.reasoning_effort = ReasoningEffort::High;
            println!(
                "\x1b[38;5;252m思考模式\x1b[0m: 开启 | \x1b[38;5;245m强度\x1b[0m: {}",
                stats.thinking_label()
            );
        }
        Some("off" | "disable" | "disabled") => {
            stats.thinking = false;
            println!("\x1b[38;5;252m思考模式\x1b[0m: 关闭");
        }
        Some("high") => {
            stats.thinking = true;
            stats.reasoning_effort = ReasoningEffort::High;
            println!("\x1b[38;5;252m思考模式\x1b[0m: 开启 | \x1b[38;5;245m强度\x1b[0m: high");
        }
        Some("max") => {
            stats.thinking = true;
            stats.reasoning_effort = ReasoningEffort::Max;
            println!("\x1b[38;5;252m思考模式\x1b[0m: 开启 | \x1b[38;5;245m强度\x1b[0m: max");
        }
        Some(other) => {
            let opts = THINKING_ARGS
                .iter()
                .copied()
                .filter(|a| !matches!(*a, "enable" | "disable"))
                .collect::<Vec<_>>()
                .join(", ");
            eprintln!("\x1b[1;31m未知参数\x1b[0m: {other}（可用: {opts}）");
        }
    }
}

fn print_help() {
    println!("\x1b[38;5;245m斜杠命令:\x1b[0m");
    for cmd in REGISTRY {
        let note = if cmd.kind == CommandKind::Quit {
            format!(
                "（也可用 {}）",
                PLAIN_QUIT_TOKENS.join(" / ")
            )
        } else {
            String::new()
        };
        println!(
            "  \x1b[38;5;252m{:<28}\x1b[0m {}{note}",
            cmd.usage, cmd.summary
        );
    }
    println!();
    println!("\x1b[38;5;245m快捷键:\x1b[0m");
    println!("  \x1b[38;5;245mCtrl+C\x1b[0m×2  等待输入时退出");
    println!("  \x1b[38;5;245mCtrl+C\x1b[0m    中断当前回合 / 取消输入");
    println!("  \x1b[38;5;245mCtrl+D\x1b[0m    退出（EOF）");
}

fn print_models(models: &[ModelInfo], current: &str, stats: &SessionStats) {
    if models.is_empty() {
        println!("\x1b[38;5;245m（无可用模型）\x1b[0m");
        return;
    }
    println!(
        "\x1b[38;5;245m可用模型\x1b[0m | \x1b[38;5;252m思考: {}\x1b[0m",
        stats.thinking_label()
    );
    for m in models {
        let mark = if m.id == current { " ← 当前" } else { "" };
        println!("  \x1b[38;5;252m{}\x1b[0m \x1b[2m({}){mark}\x1b[0m", m.id, m.owned_by);
    }
    println!("\x1b[2m切换: /model <id>  ·  思考: /thinking on|off|high|max\x1b[0m");
}
