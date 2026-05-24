use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::client::ToolCall;

/// 按 sessionId 写入 JSON Lines 会话日志（不输出 tracing 到控制台，避免干扰 REPL UI）
pub struct SessionLogger {
    session_id: String,
    log_path: PathBuf,
    file: Mutex<File>,
}

#[derive(Serialize)]
struct LogEvent<'a> {
    ts: DateTime<Utc>,
    session_id: &'a str,
    event: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    call_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    arguments: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<&'a [ToolCall]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'a str>,
}

impl SessionLogger {
    /// 创建新会话日志，文件位于 `{log_dir}/{session_id}.jsonl`
    pub fn new(log_dir: impl AsRef<Path>) -> std::io::Result<Self> {
        let log_dir = log_dir.as_ref();
        fs::create_dir_all(log_dir)?;

        let session_id = Uuid::new_v4().to_string();
        let log_path = log_dir.join(format!("{session_id}.jsonl"));
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)?;

        let logger = Self {
            session_id,
            log_path,
            file: Mutex::new(file),
        };

        logger.write_event(LogEvent {
            ts: Utc::now(),
            session_id: &logger.session_id,
            event: "session_start",
            content: None,
            tool: None,
            call_id: None,
            arguments: None,
            output: None,
            tool_calls: None,
            message: None,
        })?;

        Ok(logger)
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn log_path(&self) -> &Path {
        &self.log_path
    }

    pub fn user_message(&self, content: &str) -> std::io::Result<()> {
        self.write_event(LogEvent {
            ts: Utc::now(),
            session_id: &self.session_id,
            event: "user_message",
            content: Some(content),
            tool: None,
            call_id: None,
            arguments: None,
            output: None,
            tool_calls: None,
            message: None,
        })
    }

    pub fn reasoning(&self, content: &str) -> std::io::Result<()> {
        self.write_event(LogEvent {
            ts: Utc::now(),
            session_id: &self.session_id,
            event: "reasoning",
            content: Some(content),
            tool: None,
            call_id: None,
            arguments: None,
            output: None,
            tool_calls: None,
            message: None,
        })
    }

    pub fn llm_output(
        &self,
        content: Option<&str>,
        tool_calls: Option<&[ToolCall]>,
    ) -> std::io::Result<()> {
        self.write_event(LogEvent {
            ts: Utc::now(),
            session_id: &self.session_id,
            event: "llm_output",
            content,
            tool: None,
            call_id: None,
            arguments: None,
            output: None,
            tool_calls,
            message: None,
        })
    }

    pub fn tool_input(&self, tool: &str, call_id: &str, arguments: &str) -> std::io::Result<()> {
        self.write_event(LogEvent {
            ts: Utc::now(),
            session_id: &self.session_id,
            event: "tool_input",
            content: None,
            tool: Some(tool),
            call_id: Some(call_id),
            arguments: Some(arguments),
            output: None,
            tool_calls: None,
            message: None,
        })
    }

    pub fn tool_output(&self, tool: &str, call_id: &str, output: &str) -> std::io::Result<()> {
        self.write_event(LogEvent {
            ts: Utc::now(),
            session_id: &self.session_id,
            event: "tool_output",
            content: None,
            tool: Some(tool),
            call_id: Some(call_id),
            arguments: None,
            output: Some(output),
            tool_calls: None,
            message: None,
        })
    }

    pub fn error(&self, message: &str) -> std::io::Result<()> {
        self.write_event(LogEvent {
            ts: Utc::now(),
            session_id: &self.session_id,
            event: "error",
            content: None,
            tool: None,
            call_id: None,
            arguments: None,
            output: None,
            tool_calls: None,
            message: Some(message),
        })
    }

    pub fn session_end(&self) -> std::io::Result<()> {
        self.write_event(LogEvent {
            ts: Utc::now(),
            session_id: &self.session_id,
            event: "session_end",
            content: None,
            tool: None,
            call_id: None,
            arguments: None,
            output: None,
            tool_calls: None,
            message: None,
        })
    }

    fn write_event(&self, event: LogEvent<'_>) -> std::io::Result<()> {
        let line = serde_json::to_string(&event).map_err(std::io::Error::other)?;
        let mut file = self.file.lock().expect("session log mutex poisoned");
        writeln!(file, "{line}")?;
        file.flush()?;
        Ok(())
    }
}

/// 日志单行展示：优先格式化 JSON，过长内容截断
fn summarize_for_log(arguments: &str) -> String {
    const MAX_CHARS: usize = 512;

    let formatted = if let Ok(v) = serde_json::from_str::<serde_json::Value>(arguments) {
        serde_json::to_string(&v).unwrap_or_else(|_| arguments.to_string())
    } else {
        arguments.to_string()
    };

    if formatted.chars().count() <= MAX_CHARS {
        return formatted;
    }

    let truncated: String = formatted.chars().take(MAX_CHARS).collect();
    format!("{truncated}... ({} chars total)", formatted.chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_session_log_file() {
        let dir = std::env::temp_dir().join(format!("agent-demo-log-{}", Uuid::new_v4()));
        let logger = SessionLogger::new(&dir).unwrap();

        logger.user_message("hello").unwrap();
        logger
            .tool_input("read", "call_1", r#"{"path":"a.txt"}"#)
            .unwrap();
        logger.tool_output("read", "call_1", "file content").unwrap();
        logger.llm_output(Some("done"), None).unwrap();

        let content = fs::read_to_string(logger.log_path()).unwrap();
        assert!(content.contains("session_start"));
        assert!(content.contains("user_message"));
        assert!(content.contains("tool_input"));
        assert!(content.contains(r#""arguments":"#));
        assert!(content.contains("tool_output"));
        assert!(content.contains("llm_output"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn summarize_for_log_truncates_long_json() {
        let long = "x".repeat(600);
        let args = format!(r#"{{"path":"{long}"}}"#);
        let summary = super::summarize_for_log(&args);
        assert!(summary.contains("..."));
        assert!(summary.contains("chars total"));
        assert!(summary.chars().count() < args.chars().count());
    }
}
