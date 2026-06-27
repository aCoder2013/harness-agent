use std::path::{Path, PathBuf};
use std::process::Command;

const SKIP_DIRS: &[&str] = &["target", ".git", "node_modules", ".idea"];

/// 获取工作区根目录，默认为当前目录
pub fn workspace_root(dir: Option<PathBuf>) -> PathBuf {
    dir.or_else(|| std::env::current_dir().ok())
        .expect("failed to resolve workspace directory")
}

/// 递归列出工作区内的文件（相对路径）
pub fn list_files(root: &Path) -> Result<Vec<PathBuf>, std::io::Error> {
    let mut files = Vec::new();
    collect_files(root, root, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), std::io::Error> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        if path.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            collect_files(root, &path, out)?;
        } else {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            out.push(rel);
        }
    }
    Ok(())
}

/// 将目录结构格式化为可注入 system prompt 的上下文
pub fn build_context(root: &Path) -> String {
    match list_files(root) {
        Ok(files) => {
            let listing: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
            format!(
                "Current workspace directory: {}\n\nFiles ({} total):\n{}",
                root.display(),
                listing.len(),
                listing.join("\n")
            )
        }
        Err(e) => format!(
            "Current workspace directory: {}\n(failed to list files: {e})",
            root.display()
        ),
    }
}

/// 用于 statusline 展示的短路径（优先 ~ 前缀）
pub fn display_path(root: &Path) -> String {
    if let Ok(home) = std::env::var("HOME") {
        let home = PathBuf::from(home);
        if let Ok(stripped) = root.strip_prefix(&home) {
            return format!("~/{}", stripped.display());
        }
    }
    root.display().to_string()
}

/// 当前 git 分支名（非 git 仓库返回 None）
pub fn git_branch(root: &Path) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["branch", "--show-current"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let branch = String::from_utf8(output.stdout).ok()?.trim().to_string();
    if branch.is_empty() {
        None
    } else {
        Some(branch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_project_files() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let files = list_files(&root).unwrap();
        assert!(files.iter().any(|p| p == Path::new("src/main.rs")));
        assert!(!files.iter().any(|p| p.starts_with("target")));
    }
}
