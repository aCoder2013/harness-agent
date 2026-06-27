use std::cell::RefCell;
use std::io::{self, Write};

use serde_json::Value;

use crate::client::AgentEvent;
use crate::session_stats::truncate_display;

thread_local! {
    static UI: RefCell<Option<TerminalSession>> = const { RefCell::new(None) };
}

// 极简调色板，避免视觉过载
const DIM: &str = "\x1b[2m";
const GRAY: &str = "\x1b[38;5;245m";
const CYAN: &str = "\x1b[38;5;39m";
const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";

/// 当前正在输出的语义段落
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum Section {
    /// 还没有任何段落（user query 之后立即进入此状态）
    None,
    Thinking,
    Tools,
    Content,
}

/// Claude Code / Codex 风格的紧凑会话 UI：
/// `> query` → `~ Thinking …` → `· tool 调用` → 回答正文。
/// 所有控制信号（Round/Decision/TokensUpdated）一律静音。
pub struct TerminalSession {
    verbose_tools: bool,
    show_thinking: bool,
    section: Section,
    /// 当前光标是否在行首（用于流式 dim 块的换行缩进）
    at_line_start: bool,
    /// 最近一次写入未以 '\n' 结尾
    incomplete_line: bool,
    /// FinalResponse 与 ContentDelta 二选一即可
    content_streamed: bool,
}

impl TerminalSession {
    pub fn start_turn(user_input: &str, verbose_tools: bool, show_thinking: bool) {
        let session = Self {
            verbose_tools,
            show_thinking,
            section: Section::None,
            at_line_start: true,
            incomplete_line: false,
            content_streamed: false,
        };
        UI.with(|ui| *ui.borrow_mut() = Some(session));
        Self::print_user_query(user_input);
    }

    pub fn emit(event: &AgentEvent) {
        UI.with(|ui| {
            if let Some(s) = ui.borrow_mut().as_mut() {
                s.on_event(event);
            }
        });
    }

    pub fn finish_turn() {
        UI.with(|ui| {
            if let Some(mut s) = ui.borrow_mut().take() {
                s.close_current();
                // 与下一轮输入区之间留一行空
                println!();
                let _ = io::stdout().flush();
            }
        });
    }

    fn on_event(&mut self, event: &AgentEvent) {
        match event {
            // 静音：纯控制信号，没有可读价值
            AgentEvent::Round(round) => {
                let _ = round;
            }
            AgentEvent::TokensUpdated(tokens) => {
                let _ = tokens;
            }
            AgentEvent::ReasoningDelta(text) => {
                if !self.show_thinking || text.is_empty() {
                    return;
                }
                self.enter(Section::Thinking);
                self.write_dim_indented(text);
            }
            AgentEvent::ContentDelta(text) => {
                if text.is_empty() {
                    return;
                }
                self.enter(Section::Content);
                self.stream_plain(text);
                self.content_streamed = true;
            }
            AgentEvent::ToolInvoke { name, arguments } => {
                self.enter(Section::Tools);
                if self.verbose_tools {
                    self.print_tool_verbose(name, arguments);
                } else {
                    self.print_tool_compact(name, arguments);
                }
            }
            AgentEvent::ToolOutput { name, output } => {
                if self.verbose_tools {
                    self.print_tool_output_verbose(name, output);
                }
            }
            AgentEvent::FinalResponse(text) => {
                if !self.content_streamed && !text.trim().is_empty() {
                    self.enter(Section::Content);
                    self.stream_plain(text);
                }
            }
        }
    }

    // -------- section 切换 --------

    fn enter(&mut self, next: Section) {
        if self.section == next {
            return;
        }
        self.close_current();
        self.blank_line();
        self.section = next;
        if next == Section::Thinking {
            self.write_line(format!("  {DIM}~ Thinking{RESET}"));
            // 进入 dim 流式模式
            print!("{DIM}");
            self.incomplete_line = true;
            self.at_line_start = true;
            let _ = io::stdout().flush();
        }
    }

    fn close_current(&mut self) {
        if self.section == Section::Thinking {
            // 关闭 dim 上下文
            if self.incomplete_line {
                println!("{RESET}");
            } else {
                print!("{RESET}");
            }
            self.incomplete_line = false;
            self.at_line_start = true;
        } else {
            self.end_line();
        }
        let _ = io::stdout().flush();
    }

    // -------- 输出原语 --------

    fn print_user_query(text: &str) {
        let line = text.lines().next().unwrap_or(text).trim();
        let display = truncate_display(line, 100);
        println!("{BOLD}{CYAN}>{RESET} {BOLD}{display}{RESET}");
        let _ = io::stdout().flush();
    }

    fn write_line(&mut self, line: impl AsRef<str>) {
        self.end_line();
        println!("{}", line.as_ref());
        self.at_line_start = true;
        let _ = io::stdout().flush();
    }

    fn blank_line(&mut self) {
        self.end_line();
        println!();
        self.at_line_start = true;
        let _ = io::stdout().flush();
    }

    fn end_line(&mut self) {
        if self.incomplete_line {
            println!();
            self.incomplete_line = false;
            self.at_line_start = true;
        }
    }

    /// 思考流：dim 颜色 + 每行 2 空格缩进
    fn write_dim_indented(&mut self, text: &str) {
        for ch in text.chars() {
            if self.at_line_start {
                print!("  ");
                self.at_line_start = false;
            }
            if ch == '\n' {
                println!();
                self.at_line_start = true;
            } else {
                print!("{ch}");
            }
        }
        let _ = io::stdout().flush();
        self.incomplete_line = !self.at_line_start;
    }

    /// 回答正文：直接流式输出，无缩进无颜色
    fn stream_plain(&mut self, text: &str) {
        print!("{text}");
        let ends_nl = text.ends_with('\n');
        self.incomplete_line = !ends_nl;
        self.at_line_start = ends_nl;
        let _ = io::stdout().flush();
    }

    // -------- 工具渲染 --------

    fn print_tool_compact(&mut self, name: &str, arguments: &str) {
        let summary = tool_summary(name, arguments);
        if summary.is_empty() {
            self.write_line(format!("  {GRAY}·{RESET} {BOLD}{name}{RESET}"));
        } else {
            self.write_line(format!(
                "  {GRAY}·{RESET} {BOLD}{name}{RESET} {DIM}{summary}{RESET}"
            ));
        }
    }

    fn print_tool_verbose(&mut self, name: &str, arguments: &str) {
        self.write_line(format!("  {GRAY}·{RESET} {BOLD}{name}{RESET}"));
        print_tool_args(arguments);
    }

    fn print_tool_output_verbose(&mut self, _name: &str, output: &str) {
        print_tool_output(output);
    }
}

// -------- 自由函数 --------

/// 抽取工具调用的关键参数作为摘要
fn tool_summary(name: &str, arguments: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(arguments) else {
        return String::new();
    };
    let Some(obj) = v.as_object() else {
        return String::new();
    };
    // 主参数：read/edit → path；bash → command；其它回退到第一个字符串字段
    let primary = match name {
        "read" | "edit" => obj.get("path").and_then(|v| v.as_str()).map(String::from),
        "bash" => obj
            .get("command")
            .and_then(|v| v.as_str())
            .map(String::from),
        _ => None,
    };
    if let Some(p) = primary {
        return truncate_display(p.lines().next().unwrap_or(&p), 80);
    }
    for (_, v) in obj {
        if let Some(s) = v.as_str() {
            return truncate_display(s.lines().next().unwrap_or(s), 80);
        }
    }
    String::new()
}

fn print_tool_args(arguments: &str) {
    let Ok(v) = serde_json::from_str::<Value>(arguments) else {
        for line in arguments.lines() {
            println!("    {DIM}{line}{RESET}");
        }
        return;
    };
    let Some(obj) = v.as_object() else {
        println!("    {DIM}{v}{RESET}");
        return;
    };
    for (key, val) in obj {
        print_tool_arg_field(key, val);
    }
}

fn print_tool_arg_field(key: &str, val: &Value) {
    const MAX_INLINE: usize = 100;
    const MAX_MULTILINE: usize = 10;

    match val {
        Value::String(s) if s.contains('\n') => {
            println!("    {GRAY}{key}{RESET}");
            let lines: Vec<&str> = s.lines().collect();
            let show = lines.len().min(MAX_MULTILINE);
            for line in &lines[..show] {
                println!("      {DIM}{line}{RESET}");
            }
            if lines.len() > MAX_MULTILINE {
                println!("      {DIM}… +{} 行{RESET}", lines.len() - MAX_MULTILINE);
            }
        }
        Value::String(s) => {
            let truncated = truncate_display(s, MAX_INLINE);
            println!("    {GRAY}{key}{RESET} {DIM}{truncated}{RESET}");
        }
        other => println!("    {GRAY}{key}{RESET} {DIM}{other}{RESET}"),
    }
}

fn print_tool_output(output: &str) {
    const MAX: usize = 12;
    let lines: Vec<&str> = output.lines().collect();
    let total = lines.len();
    let show = total.min(MAX);
    for line in &lines[..show] {
        println!("    {DIM}{line}{RESET}");
    }
    if total > MAX {
        println!("    {DIM}… +{} 行{RESET}", total - MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_summary_uses_primary_arg() {
        assert_eq!(
            tool_summary("read", r#"{"path":"src/main.rs","start_line":1}"#),
            "src/main.rs"
        );
        assert_eq!(
            tool_summary("bash", r#"{"command":"cargo check"}"#),
            "cargo check"
        );
    }

    #[test]
    fn tool_summary_falls_back_to_first_string() {
        assert_eq!(tool_summary("foo", r#"{"x":"hello"}"#), "hello");
    }

    #[test]
    fn tool_summary_handles_invalid_json() {
        assert_eq!(tool_summary("read", "not json"), "");
    }

    #[test]
    fn lifecycle_runs_without_panic() {
        TerminalSession::start_turn("hello", false, true);
        TerminalSession::emit(&AgentEvent::Round(1));
        TerminalSession::emit(&AgentEvent::ReasoningDelta("plan...\n".into()));
        TerminalSession::emit(&AgentEvent::ToolInvoke {
            name: "read".into(),
            arguments: r#"{"path":"a.txt"}"#.into(),
        });
        TerminalSession::emit(&AgentEvent::ContentDelta("done".into()));
        TerminalSession::finish_turn();
    }
}
