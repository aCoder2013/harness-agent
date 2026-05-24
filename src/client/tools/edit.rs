use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use super::file_hash::content_hash;
use crate::client::tool::{Tool, ToolError};

const DEFAULT_MAX_RETRIES: usize = 3;
const RETRY_DELAY_MS: u64 = 50;

/// 带乐观锁与自动重试的文件编辑工具
pub struct EditTool {
    workspace: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum EditOperation {
    ReplaceLines {
        start_line: usize,
        end_line: usize,
        /// 编辑前的行内容（不含行尾换行），用于冲突检测；强烈建议提供
        old_content: Option<String>,
        new_content: String,
    },
    SearchReplace {
        old_string: String,
        new_string: String,
        #[serde(default)]
        replace_all: bool,
    },
}

#[derive(Debug)]
struct EditArgs {
    path: String,
    expected_hash: Option<String>,
    max_retries: usize,
    operation: EditOperation,
}

fn required_str<'a>(v: &'a Value, field: &str) -> Result<String, ToolError> {
    v.get(field)
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            ToolError::InvalidArguments(format!(
                "missing required field `{field}` — every edit call must include it"
            ))
        })
}

fn parse_edit_args(arguments: &str) -> Result<EditArgs, ToolError> {
    let v: Value = serde_json::from_str(arguments).map_err(|e| {
        ToolError::InvalidArguments(format!("invalid JSON: {e}"))
    })?;

    let path = required_str(&v, "path")?;
    let mode = required_str(&v, "mode")?;
    let expected_hash = v
        .get("expected_hash")
        .and_then(|x| x.as_str())
        .map(str::to_string);
    let max_retries = v
        .get("max_retries")
        .and_then(|x| x.as_u64())
        .unwrap_or(DEFAULT_MAX_RETRIES as u64) as usize;

    let operation = match mode.as_str() {
        "replace_lines" => {
            let start_line = v.get("start_line").and_then(|x| x.as_u64()).ok_or_else(|| {
                ToolError::InvalidArguments("replace_lines requires start_line".into())
            })? as usize;
            let end_line = v.get("end_line").and_then(|x| x.as_u64()).ok_or_else(|| {
                ToolError::InvalidArguments("replace_lines requires end_line".into())
            })? as usize;
            let new_content = required_str(&v, "new_content")?;
            let old_content = v
                .get("old_content")
                .and_then(|x| x.as_str())
                .map(str::to_string);
            EditOperation::ReplaceLines {
                start_line,
                end_line,
                old_content,
                new_content,
            }
        }
        "search_replace" => EditOperation::SearchReplace {
            old_string: required_str(&v, "old_string")?,
            new_string: required_str(&v, "new_string")?,
            replace_all: v
                .get("replace_all")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        },
        other => {
            return Err(ToolError::InvalidArguments(format!(
                "unknown mode `{other}`; use replace_lines or search_replace"
            )));
        }
    };

    Ok(EditArgs {
        path,
        expected_hash,
        max_retries,
        operation,
    })
}

impl EditTool {
    pub fn new(workspace: PathBuf) -> Self {
        Self { workspace }
    }

    fn resolve_path(&self, path: &str) -> Result<PathBuf, ToolError> {
        let candidate = if Path::new(path).is_absolute() {
            PathBuf::from(path)
        } else {
            self.workspace.join(path)
        };

        let workspace = self.workspace.canonicalize().map_err(|e| {
            ToolError::Execution(format!("invalid workspace: {e}"))
        })?;

        if candidate.exists() {
            let canonical = candidate.canonicalize().map_err(|e| {
                ToolError::Execution(format!("invalid path {}: {e}", candidate.display()))
            })?;
            if !canonical.starts_with(&workspace) {
                return Err(ToolError::InvalidArguments(format!(
                    "path {} is outside workspace {}",
                    canonical.display(),
                    workspace.display()
                )));
            }
            return Ok(canonical);
        }

        let parent = candidate
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(&self.workspace);
        let parent = if parent.is_absolute() {
            parent.to_path_buf()
        } else {
            self.workspace.join(parent)
        };
        if parent.exists() {
            let parent = parent.canonicalize().map_err(|e| {
                ToolError::Execution(format!("invalid parent path: {e}"))
            })?;
            if !parent.starts_with(&workspace) {
                return Err(ToolError::InvalidArguments(format!(
                    "path {} is outside workspace",
                    candidate.display()
                )));
            }
        }

        Ok(candidate)
    }

    fn read_content(path: &Path) -> Result<String, ToolError> {
        fs::read_to_string(path).map_err(|e| {
            ToolError::Execution(format!("failed to read {}: {e}", path.display()))
        })
    }

    fn write_atomic(path: &Path, content: &str) -> Result<(), ToolError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                ToolError::Execution(format!("failed to create dir {}: {e}", parent.display()))
            })?;
        }
        let tmp = path.with_extension("agent-edit.tmp");
        fs::write(&tmp, content).map_err(|e| {
            ToolError::Execution(format!("failed to write {}: {e}", tmp.display()))
        })?;
        fs::rename(&tmp, path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            ToolError::Execution(format!("failed to rename to {}: {e}", path.display()))
        })
    }

    fn extract_lines(content: &str, start_line: usize, end_line: usize) -> Result<String, ToolError> {
        if start_line == 0 {
            return Err(ToolError::InvalidArguments(
                "start_line must be >= 1".into(),
            ));
        }
        let lines: Vec<&str> = content.lines().collect();
        if lines.is_empty() {
            return Ok(String::new());
        }
        if start_line > lines.len() {
            return Err(ToolError::InvalidArguments(format!(
                "start_line {start_line} exceeds file length {} lines",
                lines.len()
            )));
        }
        let end_line = end_line.max(start_line).min(lines.len());
        Ok(lines[(start_line - 1)..end_line].join("\n"))
    }

    fn apply_replace_lines(
        content: &str,
        start_line: usize,
        end_line: usize,
        new_content: &str,
    ) -> Result<String, ToolError> {
        if start_line == 0 {
            return Err(ToolError::InvalidArguments(
                "start_line must be >= 1".into(),
            ));
        }

        let ends_with_newline = content.ends_with('\n');
        let lines: Vec<&str> = content.lines().collect();
        let total = lines.len();

        if total == 0 && start_line > 1 {
            return Err(ToolError::InvalidArguments(
                "cannot replace lines in empty file with start_line > 1".into(),
            ));
        }

        let end_line = if total == 0 {
            0
        } else {
            end_line.max(start_line).min(total)
        };

        if start_line > total.saturating_add(1) {
            return Err(ToolError::InvalidArguments(format!(
                "start_line {start_line} is beyond file end ({total} lines)"
            )));
        }

        let mut result_lines: Vec<&str> = Vec::new();
        if start_line > 1 {
            result_lines.extend(&lines[..start_line - 1]);
        }
        if !new_content.is_empty() {
            result_lines.extend(new_content.lines());
        }
        if end_line > 0 && end_line <= total {
            result_lines.extend(&lines[end_line..]);
        }

        let mut result = result_lines.join("\n");
        if ends_with_newline && (!result.is_empty() || content.is_empty()) {
            result.push('\n');
        }
        Ok(result)
    }

    fn apply_search_replace(
        content: &str,
        old_string: &str,
        new_string: &str,
        replace_all: bool,
    ) -> Result<String, ToolError> {
        if old_string.is_empty() {
            return Err(ToolError::InvalidArguments("old_string must not be empty".into()));
        }

        let count = content.match_indices(old_string).count();
        if count == 0 {
            if content.contains(new_string) {
                return Ok(content.to_string());
            }
            return Err(ToolError::Execution(format!(
                "old_string not found in file; file may have changed — re-read with `read` and retry"
            )));
        }
        if !replace_all && count > 1 {
            return Err(ToolError::Execution(format!(
                "old_string appears {count} times; set replace_all=true or provide more context"
            )));
        }

        Ok(if replace_all {
            content.replace(old_string, new_string)
        } else {
            content.replacen(old_string, new_string, 1)
        })
    }

    fn try_apply(content: &str, op: &EditOperation) -> Result<String, ToolError> {
        match op {
            EditOperation::ReplaceLines {
                start_line,
                end_line,
                old_content,
                new_content,
            } => {
                if let Some(expected) = old_content {
                    let current = Self::extract_lines(content, *start_line, *end_line)?;
                    if current != *expected {
                        return Err(ToolError::Execution(format!(
                            "conflict: lines {start_line}-{end_line} changed.\n\
                             expected old_content:\n{expected}\n\
                             current content:\n{current}\n\
                             re-read the file and retry with updated old_content/expected_hash"
                        )));
                    }
                }
                Self::apply_replace_lines(content, *start_line, *end_line, new_content)
            }
            EditOperation::SearchReplace {
                old_string,
                new_string,
                replace_all,
            } => Self::apply_search_replace(content, old_string, new_string, *replace_all),
        }
    }

    fn edit_with_retry(&self, path: &Path, args: &EditArgs) -> Result<String, ToolError> {
        let max_retries = args.max_retries.max(1);

        for attempt in 0..max_retries {
            if attempt > 0 {
                thread::sleep(Duration::from_millis(RETRY_DELAY_MS * attempt as u64));
            }

            let content = if path.exists() {
                Self::read_content(path)?
            } else {
                String::new()
            };
            let current_hash = content_hash(&content);

            if let Some(expected) = &args.expected_hash {
                if current_hash != *expected && attempt == 0 {
                    // 哈希不一致：若锚点内容仍匹配则继续，否则进入重试
                    if !Self::anchor_still_valid(&content, &args.operation) {
                        if max_retries == 1 {
                            return Err(ToolError::Execution(format!(
                                "conflict: expected_hash mismatch (expected {expected}, current {current_hash}). \
                                 Anchor content also changed. Re-read file and retry."
                            )));
                        }
                        continue;
                    }
                }
            }

            match Self::try_apply(&content, &args.operation) {
                Ok(new_content) if new_content == content => {
                    return Ok(format!(
                        "no changes applied (already up to date)\ncontent_hash: {current_hash}"
                    ));
                }
                Ok(new_content) => {
                    Self::write_atomic(path, &new_content)?;
                    let new_hash = content_hash(&new_content);
                    let retry_note = if attempt > 0 {
                        format!("\nretries: {attempt}")
                    } else {
                        String::new()
                    };
                    return Ok(format!(
                        "success: wrote {}\ncontent_hash: {new_hash}{retry_note}",
                        path.display()
                    ));
                }
                Err(e) if attempt + 1 < max_retries => continue,
                Err(e) => return Err(e),
            }
        }

        Err(ToolError::Execution(format!(
            "edit failed after {max_retries} attempts due to concurrent modifications; re-read and retry"
        )))
    }

    fn anchor_still_valid(content: &str, op: &EditOperation) -> bool {
        match op {
            EditOperation::ReplaceLines {
                start_line,
                end_line,
                old_content: Some(old),
                ..
            } => Self::extract_lines(content, *start_line, *end_line)
                .map(|current| current == *old)
                .unwrap_or(false),
            EditOperation::ReplaceLines { .. } => false,
            EditOperation::SearchReplace { old_string, .. } => content.contains(old_string.as_str()),
        }
    }
}

impl Tool for EditTool {
    fn name(&self) -> &str {
        "edit"
    }

    fn description(&self) -> &str {
        "Edit a file with optimistic concurrency control. \
         REQUIRED on every call: path, mode, expected_hash (from read). \
         For replace_lines also provide start_line, end_line, old_content, new_content. \
         Never omit path, even when editing the same file again."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "REQUIRED. File path relative to workspace root, e.g. src/main.rs"
                },
                "expected_hash": {
                    "type": "string",
                    "description": "content_hash from the latest read tool output"
                },
                "max_retries": {
                    "type": "integer",
                    "description": "Max re-read/retry attempts on conflict (default 3)"
                },
                "mode": {
                    "type": "string",
                    "enum": ["replace_lines", "search_replace"],
                    "description": "replace_lines: replace a line range; search_replace: replace exact string"
                },
                "start_line": { "type": "integer", "description": "replace_lines: first line (1-based)" },
                "end_line": { "type": "integer", "description": "replace_lines: last line (1-based, inclusive)" },
                "old_content": {
                    "type": "string",
                    "description": "replace_lines: exact text at start_line..end_line before edit (from read)"
                },
                "new_content": { "type": "string", "description": "replace_lines: replacement text" },
                "old_string": { "type": "string", "description": "search_replace: text to find" },
                "new_string": { "type": "string", "description": "search_replace: replacement text" },
                "replace_all": {
                    "type": "boolean",
                    "description": "search_replace: replace all occurrences (default false)"
                }
            },
            "required": ["path", "mode", "expected_hash"]
        })
    }

    fn execute(&self, arguments: &str) -> Result<String, ToolError> {
        let args = parse_edit_args(arguments)?;
        let path = self.resolve_path(&args.path)?;
        self.edit_with_retry(&path, &args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_file(name: &str, lines: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join("agent-demo-edit-tool");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join(name);
        let mut f = fs::File::create(&path).unwrap();
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                write!(f, "\n").unwrap();
            }
            write!(f, "{line}").unwrap();
        }
        writeln!(f).unwrap();
        path
    }

    fn tool_with(path: &Path) -> EditTool {
        EditTool::new(path.parent().unwrap().to_path_buf())
    }

    #[test]
    fn missing_path_gives_clear_error() {
        let tool = EditTool::new(std::env::temp_dir());
        let err = tool
            .execute(
                r#"{"mode":"replace_lines","start_line":1,"end_line":1,"new_content":"x"}"#,
            )
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("path"), "expected path in error: {msg}");
    }

    #[test]
    fn replace_lines_success() {
        let path = temp_file("replace.txt", &["alpha", "beta", "gamma"]);
        let hash = content_hash(&fs::read_to_string(&path).unwrap());
        let tool = tool_with(&path);
        let args = format!(
            r#"{{
                "path":"{}",
                "expected_hash":"{hash}",
                "mode":"replace_lines",
                "start_line":2,
                "end_line":2,
                "old_content":"beta",
                "new_content":"BETA"
            }}"#,
            path.file_name().unwrap().to_string_lossy()
        );
        let result = tool.execute(&args).unwrap();
        assert!(result.contains("success"));
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("alpha"));
        assert!(content.contains("BETA"));
        assert!(!content.contains("beta\n"));
    }

    #[test]
    fn rejects_stale_old_content() {
        let path = temp_file("stale.txt", &["one", "two"]);
        let hash = content_hash(&fs::read_to_string(&path).unwrap());
        let tool = tool_with(&path);
        let args = format!(
            r#"{{
                "path":"{}",
                "expected_hash":"{hash}",
                "mode":"replace_lines",
                "start_line":1,
                "end_line":1,
                "old_content":"wrong",
                "new_content":"ONE"
            }}"#,
            path.file_name().unwrap().to_string_lossy()
        );
        assert!(tool.execute(&args).is_err());
    }

    #[test]
    fn search_replace_success() {
        let path = temp_file("search.txt", &["fn main() {}", "fn main() {}"]);
        let content = fs::read_to_string(&path).unwrap();
        let hash = content_hash(&content);
        let tool = tool_with(&path);
        let args = format!(
            r#"{{
                "path":"{}",
                "expected_hash":"{hash}",
                "mode":"search_replace",
                "old_string":"fn main() {{}}",
                "new_string":"fn main() {{ println!(\"hi\"); }}",
                "replace_all":true
            }}"#,
            path.file_name().unwrap().to_string_lossy()
        );
        tool.execute(&args).unwrap();
        let updated = fs::read_to_string(&path).unwrap();
        assert_eq!(updated.matches("println!").count(), 2);
    }

    #[test]
    fn retries_when_hash_stale_but_anchor_valid() {
        let path = temp_file("retry.txt", &["keep", "target", "tail"]);
        let tool = tool_with(&path);
        let stale_hash = content_hash("different content");
        let args = format!(
            r#"{{
                "path":"{}",
                "expected_hash":"{stale_hash}",
                "mode":"search_replace",
                "old_string":"target",
                "new_string":"TARGET",
                "max_retries":3
            }}"#,
            path.file_name().unwrap().to_string_lossy()
        );
        let result = tool.execute(&args).unwrap();
        assert!(result.contains("success"));
        assert!(fs::read_to_string(&path).unwrap().contains("TARGET"));
    }
}
