use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// 工具执行错误
#[derive(Debug)]
pub enum ToolError {
    NotFound(String),
    InvalidArguments(String),
    Execution(String),
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(name) => write!(f, "tool not found: {name}"),
            Self::InvalidArguments(msg) => write!(f, "invalid arguments: {msg}"),
            Self::Execution(msg) => write!(f, "execution failed: {msg}"),
        }
    }
}

impl std::error::Error for ToolError {}

#[derive(Debug, Clone)]
pub struct ToolMetadata {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

impl ToolMetadata {
    pub fn new(name: impl Into<String>, description: impl Into<String>, parameters: Value) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            parameters,
        }
    }

    pub fn to_api_definition(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name,
                "description": self.description,
                "parameters": self.parameters
            }
        })
    }
}

#[derive(Debug, Clone)]
pub struct ToolInvocation<'a> {
    pub arguments: &'a str,
}

impl ToolInvocation<'_> {
    pub fn parse_args<T: DeserializeOwned>(&self) -> Result<T, ToolError> {
        serde_json::from_str(self.arguments)
            .map_err(|e| ToolError::InvalidArguments(format!("invalid JSON arguments: {e}")))
    }
}

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub content: String,
    pub is_error: bool,
}

impl ToolOutput {
    pub fn success(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
        }
    }
}

/// 通用工具接口，对应 DeepSeek API 的 function tool 定义。
///
/// 每个工具只关心自己的参数与业务逻辑；注册、API schema 导出、路径边界、
/// 错误包装和执行分发由 harness 层统一处理。
pub trait Tool: Send + Sync {
    fn metadata(&self) -> ToolMetadata;
    fn execute(&self, invocation: ToolInvocation<'_>) -> Result<ToolOutput, ToolError>;

    fn name(&self) -> String {
        self.metadata().name
    }
}

#[derive(Debug, Clone)]
pub struct ToolHarnessConfig {
    pub max_rounds: usize,
}

impl ToolHarnessConfig {
    pub fn new() -> Self {
        Self { max_rounds: 32 }
    }
}

/// 工作区路径解析器。读写类工具共享同一套边界检查，避免各自实现后出现遗漏。
#[derive(Debug, Clone)]
pub struct WorkspaceGuard {
    root: PathBuf,
}

impl WorkspaceGuard {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn resolve_existing_file(&self, path: &str) -> Result<PathBuf, ToolError> {
        let candidate = self.candidate(path);
        let canonical = candidate.canonicalize().map_err(|e| {
            ToolError::Execution(format!("invalid path {}: {e}", candidate.display()))
        })?;
        self.ensure_inside(&canonical)?;
        if !canonical.is_file() {
            return Err(ToolError::InvalidArguments(format!(
                "{} is not a file",
                canonical.display()
            )));
        }
        Ok(canonical)
    }

    pub fn resolve_for_write(&self, path: &str) -> Result<PathBuf, ToolError> {
        let candidate = self.candidate(path);
        if candidate.exists() {
            let canonical = candidate.canonicalize().map_err(|e| {
                ToolError::Execution(format!("invalid path {}: {e}", candidate.display()))
            })?;
            self.ensure_inside(&canonical)?;
            return Ok(canonical);
        }

        let parent = candidate
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(&self.root);
        let parent = if parent.is_absolute() {
            parent.to_path_buf()
        } else {
            self.root.join(parent)
        };
        if parent.exists() {
            let parent = parent.canonicalize().map_err(|e| {
                ToolError::Execution(format!("invalid parent path {}: {e}", parent.display()))
            })?;
            self.ensure_inside(&parent)?;
        }
        Ok(candidate)
    }

    fn candidate(&self, path: &str) -> PathBuf {
        if Path::new(path).is_absolute() {
            PathBuf::from(path)
        } else {
            self.root.join(path)
        }
    }

    fn ensure_inside(&self, path: &Path) -> Result<(), ToolError> {
        let root = self.root.canonicalize().map_err(|e| {
            ToolError::Execution(format!("invalid workspace {}: {e}", self.root.display()))
        })?;
        if !path.starts_with(&root) {
            return Err(ToolError::InvalidArguments(format!(
                "path {} is outside workspace {}",
                path.display(),
                root.display()
            )));
        }
        Ok(())
    }
}

/// 工具注册表，负责生成 API 定义并分发调用
pub struct ToolRegistry {
    tools: HashMap<String, Box<dyn Tool>>,
    config: ToolHarnessConfig,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            tools: HashMap::new(),
            config: ToolHarnessConfig::new(),
        }
    }

    pub fn max_rounds(&self) -> usize {
        self.config.max_rounds
    }

    pub fn register(&mut self, tool: impl Tool + 'static) {
        self.tools.insert(tool.name(), Box::new(tool));
    }

    pub fn definitions(&self) -> Vec<Value> {
        let mut definitions: Vec<Value> = self
            .tools
            .values()
            .map(|t| t.metadata().to_api_definition())
            .collect();
        definitions.sort_by(|a, b| {
            let a = a["function"]["name"].as_str().unwrap_or_default();
            let b = b["function"]["name"].as_str().unwrap_or_default();
            a.cmp(b)
        });
        definitions
    }

    pub fn execute(&self, name: &str, arguments: &str) -> Result<ToolOutput, ToolError> {
        let tool = self
            .tools
            .get(name)
            .ok_or_else(|| ToolError::NotFound(name.to_string()))?;
        tool.execute(ToolInvocation { arguments })
    }
}
