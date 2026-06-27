use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::json;

use crate::client::tool::{
    Tool, ToolError, ToolInvocation, ToolMetadata, ToolOutput, WorkspaceGuard,
};

use super::file_hash::content_hash;

/// 按行号读取文件内容的工具
pub struct ReadTool {
    guard: WorkspaceGuard,
}

#[derive(Debug, Deserialize)]
struct ReadArgs {
    path: String,
    #[serde(default = "default_start_line")]
    start_line: usize,
    end_line: Option<usize>,
}

fn default_start_line() -> usize {
    1
}

impl ReadTool {
    pub fn new(workspace: PathBuf) -> Self {
        Self {
            guard: WorkspaceGuard::new(workspace),
        }
    }

    fn read_file_lines(
        path: &Path,
        start_line: usize,
        end_line: Option<usize>,
    ) -> Result<String, ToolError> {
        let content = fs::read_to_string(path)
            .map_err(|e| ToolError::Execution(format!("failed to read {}: {e}", path.display())))?;

        let lines: Vec<&str> = content.lines().collect();
        let total = lines.len();

        if total == 0 {
            return Ok(format!(
                "{} is empty (0 lines)\ncontent_hash: {}\n",
                path.display(),
                content_hash(&content)
            ));
        }

        if start_line == 0 {
            return Err(ToolError::InvalidArguments(
                "start_line must be >= 1 (1-based)".into(),
            ));
        }

        if start_line > total {
            return Ok(format!(
                "{} has {total} lines; start_line {start_line} is beyond end",
                path.display()
            ));
        }

        let end_line = end_line.unwrap_or(total).max(start_line).min(total);
        let hash = content_hash(&content);
        let mut output = format!(
            "{} (lines {start_line}-{end_line} of {total}):\n",
            path.display()
        );

        for (idx, line) in lines
            .iter()
            .enumerate()
            .skip(start_line - 1)
            .take(end_line - start_line + 1)
        {
            output.push_str(&format!("{:>6}|{line}\n", idx + 1));
        }

        output.push_str(&format!("\ncontent_hash: {hash}\n"));
        Ok(output)
    }
}

impl Tool for ReadTool {
    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            "read",
            "Read workspace file contents by line range. Line numbers are 1-based and inclusive. \
             Returns content_hash for use with the edit tool.",
            json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "File path relative to the workspace root"
                    },
                    "start_line": {
                        "type": "integer",
                        "description": "First line to read (1-based, inclusive). Defaults to 1."
                    },
                    "end_line": {
                        "type": "integer",
                        "description": "Last line to read (1-based, inclusive). Defaults to the last line of the file."
                    }
                },
                "required": ["path"]
            }),
        )
    }

    fn execute(&self, invocation: ToolInvocation<'_>) -> Result<ToolOutput, ToolError> {
        let args: ReadArgs = invocation.parse_args()?;
        let path = self.guard.resolve_existing_file(&args.path)?;
        Self::read_file_lines(&path, args.start_line, args.end_line).map(ToolOutput::success)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reads_line_range() {
        let dir = std::env::temp_dir().join("agent-demo-read-tool-range");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("sample.txt");
        let mut file = fs::File::create(&path).unwrap();
        writeln!(file, "alpha").unwrap();
        writeln!(file, "beta").unwrap();
        writeln!(file, "gamma").unwrap();

        let result = ReadTool::read_file_lines(&path, 2, Some(3)).unwrap();
        assert!(result.contains("2|beta"));
        assert!(result.contains("3|gamma"));
        assert!(!result.contains("1|alpha"));
    }

    #[test]
    fn execute_via_trait() {
        let dir = std::env::temp_dir().join("agent-demo-read-tool-execute");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("sample.txt");
        let mut file = fs::File::create(&path).unwrap();
        writeln!(file, "alpha").unwrap();
        writeln!(file, "beta").unwrap();

        let tool = ReadTool::new(dir.clone());
        let args = format!(
            r#"{{"path":"{}","start_line":1,"end_line":1}}"#,
            path.file_name().unwrap().to_string_lossy()
        );
        let result = tool
            .execute(ToolInvocation { arguments: &args })
            .unwrap()
            .content;
        assert!(result.contains("1|alpha"));
    }

    #[test]
    fn rejects_paths_outside_workspace() {
        let dir = std::env::temp_dir().join("agent-demo-read-tool-workspace");
        let _ = fs::create_dir_all(&dir);
        let tool = ReadTool::new(dir);
        let err = tool
            .execute(ToolInvocation {
                arguments: r#"{"path":"/etc/passwd"}"#,
            })
            .unwrap_err();
        assert!(matches!(err, ToolError::InvalidArguments(_)));
    }
}
