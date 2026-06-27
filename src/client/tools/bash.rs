use std::path::PathBuf;
use std::process::{Command, Output};

use serde::Deserialize;
use serde_json::json;

use crate::client::tool::{Tool, ToolError, ToolInvocation, ToolMetadata, ToolOutput};

const MAX_OUTPUT_BYTES: usize = 64 * 1024;

/// 仅允许无风险、只读类 shell 命令
pub struct BashTool {
    workspace: PathBuf,
}

#[derive(Debug, Deserialize)]
struct BashArgs {
    command: String,
}

/// 允许直接执行的基础命令
const ALLOWED_COMMANDS: &[&str] = &[
    "ls", "cat", "head", "tail", "wc", "find", "tree", "file", "stat", "du", "pwd", "grep", "rg",
    "fd", "nl", "sort", "uniq", "basename", "dirname", "realpath", "readlink", "which", "echo",
];

/// git 只读子命令
const ALLOWED_GIT_SUBCOMMANDS: &[&str] = &[
    "status",
    "log",
    "diff",
    "show",
    "branch",
    "remote",
    "rev-parse",
    "describe",
    "tag",
    "stash",
    "blame",
    "shortlog",
    "reflog",
    "grep",
];

/// cargo 只读/分析类子命令
const ALLOWED_CARGO_SUBCOMMANDS: &[&str] = &["check", "metadata", "tree", "doc", "fmt", "clippy"];

/// find 禁止的危险参数
const FORBIDDEN_FIND_FLAGS: &[&str] = &["-exec", "-execdir", "-delete", "-ok", "-okdir", "-fprint"];

impl BashTool {
    pub fn new(workspace: PathBuf) -> Self {
        Self { workspace }
    }

    fn validate_and_run(&self, command: &str) -> Result<String, ToolError> {
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return Err(ToolError::InvalidArguments(
                "command must not be empty".into(),
            ));
        }

        Self::reject_shell_operators(trimmed)?;
        let parts = shell_words::split(trimmed)
            .map_err(|e| ToolError::InvalidArguments(format!("invalid command syntax: {e}")))?;
        if parts.is_empty() {
            return Err(ToolError::InvalidArguments(
                "command must not be empty".into(),
            ));
        }

        Self::validate_command(&parts)?;
        let output = self.run_command(&parts)?;
        Ok(format_output(&output))
    }

    fn reject_shell_operators(command: &str) -> Result<(), ToolError> {
        const FORBIDDEN: &[char] = &[';', '&', '|', '>', '<', '`', '$', '\n', '\r'];
        if let Some(ch) = command.chars().find(|c| FORBIDDEN.contains(c)) {
            return Err(ToolError::InvalidArguments(format!(
                "shell operator `{ch}` is not allowed; only a single read-only command is supported"
            )));
        }
        Ok(())
    }

    fn validate_command(parts: &[String]) -> Result<(), ToolError> {
        let program = &parts[0];
        if program.contains('/') || program.contains('\\') {
            return Err(ToolError::InvalidArguments(
                "command must be a bare program name, not a path".into(),
            ));
        }

        match program.as_str() {
            "git" => Self::validate_git(parts),
            "cargo" => Self::validate_cargo(parts),
            cmd if ALLOWED_COMMANDS.contains(&cmd) => Self::validate_simple(cmd, parts),
            cmd => Err(ToolError::InvalidArguments(format!(
                "command `{cmd}` is not allowed; allowed: {}, git, cargo",
                ALLOWED_COMMANDS.join(", ")
            ))),
        }
    }

    fn validate_git(parts: &[String]) -> Result<(), ToolError> {
        let sub = parts
            .get(1)
            .ok_or_else(|| ToolError::InvalidArguments("git requires a subcommand".into()))?;
        if !ALLOWED_GIT_SUBCOMMANDS.contains(&sub.as_str()) {
            return Err(ToolError::InvalidArguments(format!(
                "git subcommand `{sub}` is not allowed"
            )));
        }
        if sub == "config" {
            return Err(ToolError::InvalidArguments(
                "git config is not allowed".into(),
            ));
        }
        Self::reject_dangerous_args(parts)
    }

    fn validate_cargo(parts: &[String]) -> Result<(), ToolError> {
        let sub = parts
            .get(1)
            .ok_or_else(|| ToolError::InvalidArguments("cargo requires a subcommand".into()))?;
        if !ALLOWED_CARGO_SUBCOMMANDS.contains(&sub.as_str()) {
            return Err(ToolError::InvalidArguments(format!(
                "cargo subcommand `{sub}` is not allowed"
            )));
        }
        if sub == "fmt" && !parts.iter().any(|a| a == "--check") {
            return Err(ToolError::InvalidArguments(
                "cargo fmt is only allowed with --check".into(),
            ));
        }
        if parts
            .iter()
            .any(|a| a == "--fix" || a == "--allow-dirty" || a == "--allow-staged")
        {
            return Err(ToolError::InvalidArguments(
                "mutating cargo flags are not allowed".into(),
            ));
        }
        Self::reject_dangerous_args(parts)
    }

    fn validate_simple(program: &str, parts: &[String]) -> Result<(), ToolError> {
        if program == "find" {
            for arg in parts.iter().skip(1) {
                for flag in FORBIDDEN_FIND_FLAGS {
                    if arg == *flag || arg.starts_with(&format!("{flag}=")) {
                        return Err(ToolError::InvalidArguments(format!(
                            "find flag `{flag}` is not allowed"
                        )));
                    }
                }
            }
        }
        Self::reject_dangerous_args(parts)
    }

    fn reject_dangerous_args(parts: &[String]) -> Result<(), ToolError> {
        const BLOCKED: &[&str] = &[
            "rm",
            "mv",
            "cp",
            "chmod",
            "chown",
            "curl",
            "wget",
            "ssh",
            "sudo",
            "kill",
            "pkill",
            "touch",
            "mkdir",
            "rmdir",
            "truncate",
            "dd",
            "tee",
            "sh",
            "bash",
            "zsh",
            "eval",
            "exec",
            "source",
            "write",
            "install",
            "publish",
            "push",
            "commit",
            "reset",
            "checkout",
            "clean",
            "remove",
            "uninstall",
        ];
        for arg in parts.iter().skip(1) {
            if BLOCKED.iter().any(|b| arg == *b || arg.ends_with(b)) {
                return Err(ToolError::InvalidArguments(format!(
                    "argument `{arg}` is not allowed"
                )));
            }
            if arg.starts_with('-') && arg.contains('=') {
                let value = arg.split('=').nth(1).unwrap_or("");
                if BLOCKED.contains(&value) {
                    return Err(ToolError::InvalidArguments(format!(
                        "argument `{arg}` is not allowed"
                    )));
                }
            }
        }
        Ok(())
    }

    fn run_command(&self, parts: &[String]) -> Result<Output, ToolError> {
        let program = &parts[0];
        let args: Vec<&str> = parts.iter().skip(1).map(String::as_str).collect();

        Command::new(program)
            .args(&args)
            .current_dir(&self.workspace)
            .output()
            .map_err(|e| ToolError::Execution(format!("failed to run `{program}`: {e}")))
    }
}

fn format_output(output: &Output) -> String {
    let exit = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    let mut result = format!("exit_code: {exit}\n");
    if !stdout.is_empty() {
        result.push_str("stdout:\n");
        result.push_str(&truncate_output(&stdout));
        result.push('\n');
    }
    if !stderr.is_empty() {
        result.push_str("stderr:\n");
        result.push_str(&truncate_output(&stderr));
        result.push('\n');
    }
    if stdout.is_empty() && stderr.is_empty() {
        result.push_str("(no output)\n");
    }
    result
}

fn truncate_output(text: &str) -> String {
    if text.len() <= MAX_OUTPUT_BYTES {
        return text.to_string();
    }
    // 注意：text.len() 是字节数，MAX_OUTPUT_BYTES 也是字节阈值。
    // 直接 `&text[..MAX_OUTPUT_BYTES]` 会在 UTF-8 多字节字符中间切断，
    // 对中文等非 ASCII 内容会直接 panic 或破坏后续解码（显示成乱码）。
    // 这里向下退到最近的 UTF-8 字符边界。
    let mut end = MAX_OUTPUT_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}...\n(truncated, total {} bytes)",
        &text[..end],
        text.len()
    )
}

impl Tool for BashTool {
    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            "bash",
            "Run a single read-only shell command in the workspace. \
             Supports ls, cat, grep, rg, find, git (read-only), cargo check/metadata/tree/doc/fmt --check/clippy, etc. \
             Mutating or dangerous commands (rm, mv, curl, git commit, etc.) are blocked.",
            json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "A single read-only command, e.g. \"ls -la src\", \"git status\", \"cargo check\""
                    }
                },
                "required": ["command"]
            }),
        )
    }

    fn execute(&self, invocation: ToolInvocation<'_>) -> Result<ToolOutput, ToolError> {
        let args: BashArgs = invocation.parse_args()?;
        self.validate_and_run(&args.command)
            .map(ToolOutput::success)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool() -> BashTool {
        BashTool::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")))
    }

    #[test]
    fn allows_ls() {
        let result = tool().validate_and_run("ls src").unwrap();
        assert!(result.contains("exit_code: 0"));
        assert!(result.contains("main.rs") || result.contains("stdout:"));
    }

    #[test]
    fn allows_git_status() {
        let result = tool().validate_and_run("git status --short").unwrap();
        assert!(result.contains("exit_code:"));
    }

    #[test]
    fn blocks_rm() {
        let err = tool().validate_and_run("rm -rf .").unwrap_err();
        assert!(matches!(err, ToolError::InvalidArguments(_)));
    }

    #[test]
    fn blocks_shell_pipe() {
        let err = tool().validate_and_run("ls | rm x").unwrap_err();
        assert!(matches!(err, ToolError::InvalidArguments(_)));
    }

    #[test]
    fn blocks_git_commit() {
        let err = tool().validate_and_run("git commit -m x").unwrap_err();
        assert!(matches!(err, ToolError::InvalidArguments(_)));
    }

    #[test]
    fn blocks_cargo_fmt_without_check() {
        let err = tool().validate_and_run("cargo fmt").unwrap_err();
        assert!(matches!(err, ToolError::InvalidArguments(_)));
    }

    #[test]
    fn blocks_find_exec() {
        let err = tool()
            .validate_and_run("find . -name '*.rs' -exec rm {} \\;")
            .unwrap_err();
        assert!(matches!(err, ToolError::InvalidArguments(_)));
    }
}
