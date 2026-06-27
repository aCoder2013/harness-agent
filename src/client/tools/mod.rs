mod bash;
mod edit;
mod file_hash;
mod read;

use std::path::PathBuf;

use crate::client::tool::ToolRegistry;

pub use bash::BashTool;
pub use edit::EditTool;
pub use read::ReadTool;

pub fn workspace_tool_registry(workspace: PathBuf) -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register(ReadTool::new(workspace.clone()));
    registry.register(BashTool::new(workspace.clone()));
    registry.register(EditTool::new(workspace));
    registry
}
