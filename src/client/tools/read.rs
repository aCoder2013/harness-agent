use std::fs;
use std::path::Path;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::client::tool::{Tool, ToolError};

use super::file_hash::content_hash;

/// 按行号读取文件内容的工具
pub struct ReadTool;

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
    fn read_file_lines(path: &Path, start_line: usize, end_line: Option<usize>) -> Result<String, ToolError> {
        let content = fs::read_to_string(path).map_err(|e| {
            ToolError::Execution(format!("failed to read {}: {e}", path.display()))
        })?;

        let lines: Vec<&str> = content.lines().collect();
        let total = lines.len();

        if total == 0 {
            return Ok(format!("{} is empty (0 lines)\ncontent_hash: {}\n", path.display(), content_hash(&content)));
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
    fn name(&self) -> &str {
        "read"
    }

    fn description(&self) -> &str {
        "Read file contents by line range. Line numbers are 1-based and inclusive. \
         Returns content_hash for use with the edit tool."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Absolute or relative path to the file"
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
        })
    }

    fn execute(&self, arguments: &str) -> Result<String, ToolError> {
        let args: ReadArgs = serde_json::from_str(arguments).map_err(|e| {
            ToolError::InvalidArguments(format!("invalid JSON arguments: {e}"))
        })?;
        Self::read_file_lines(Path::new(&args.path), args.start_line, args.end_line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reads_line_range() {
        let dir = std::env::temp_dir().join("agent-demo-read-tool");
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
        let dir = std::env::temp_dir().join("agent-demo-read-tool");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("sample.txt");
        let mut file = fs::File::create(&path).unwrap();
        writeln!(file, "alpha").unwrap();
        writeln!(file, "beta").unwrap();

        let tool = ReadTool;
        let args = format!(
            r#"{{"path":"{}","start_line":1,"end_line":1}}"#,
            path.display()
        );
        let result = tool.execute(&args).unwrap();
        assert!(result.contains("1|alpha"));
    }
}
