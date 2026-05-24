# agent-demo-01

DeepSeek Agent 命令行工具（CLI），在本地工作区中与 DeepSeek 模型交互，支持代码阅读、编辑与 shell 命令执行。

## 功能

- **REPL 交互** — 终端中与模型持续对话，每轮自动注入工作区上下文
- **三种工具** — `read`（按行读取文件）、`edit`（乐观锁编辑+冲突重试）、`bash`（受限只读 shell）
- **思考模式** — 支持 DeepSeek reasoning_content，可在运行时开关或切换思考强度（high / max）
- **斜杠命令** — `/models` 列出可用模型、`/model <id>` 切换模型、`/thinking on|off|high|max` 控制思考模式
- **会话日志** — 每轮对话记录为 `.jsonl` 文件，含 LLM 输出、推理过程与工具调用
- **状态栏** — Cursor 风格底部状态栏，显示模型、上下文占比、分支、工作区路径
- **安全执行** — `bash` 工具严格限制：禁止管道/重定向/shell 操作符、仅允许只读 git/cargo 子命令、拦截 rm/curl 等危险命令
- **中文兼容** — 自动检测并修复终端→IME→PTY 链路中 UTF-8 被误按 GBK 解码产生的乱码

## 依赖

- [Rust](https://www.rust-lang.org/) 1.85+（edition 2024）
- [DeepSeek API Key](https://platform.deepseek.com/api_keys)

## 安装

```bash
git clone <repo-url>
cd agent-demo-01
cargo build --release
```

## 配置

无需配置文件。所有配置通过环境变量和 CLI 参数传入：

| 变量 / 参数 | 必需 | 说明 |
|-------------|------|------|
| `DEEPSEEK_API_KEY` | **是** | DeepSeek API 密钥 |
| `HTTPS_PROXY` / `https_proxy` | 否 | HTTP 代理（自动检测） |
| `--dir` | 否 | 工作区目录（默认当前目录） |
| `--log-dir` | 否 | 日志目录（默认 `logs/`） |
| `--no-thinking` | 否 | 关闭思考过程展示 |
| `--reasoning-effort` | 否 | 思考强度：`high`（默认）或 `max` |
| `--expand-tools` | 否 | 默认展开工具调用详情 |

## 使用

```bash
export DEEPSEEK_API_KEY="sk-..."
cargo run -- --dir /path/to/your/project
```

启动后进入 REPL 交互界面，直接输入问题或指令即可。例如：

```
> 请帮我看看 src/main.rs 的结构
> 解释 Cargo.toml 中每个依赖的作用
> 给 example 函数加个单元测试
```

### 快捷键

| 按键 | 行为 |
|------|------|
| `Ctrl+C`（单次） | 取消当前输入 / 中断模型回答 |
| `Ctrl+C`×2（2 秒内） | 退出程序 |
| `Ctrl+D` | 退出（EOF） |
| `quit` / `exit` / `/quit` | 退出 |

### 斜杠命令

| 命令 | 说明 |
|------|------|
| `/help` | 显示帮助 |
| `/models` | 列出可用模型 |
| `/model` | 显示当前模型 |
| `/model <id>` | 切换模型 |
| `/thinking` | 显示当前思考模式 |
| `/thinking on\|off` | 开关思考模式 |
| `/thinking high\|max` | 设置思考强度 |

## 工具概览

模型可自主调用以下三种工具：

### read

按行号范围读取文件，返回内容与 `content_hash`（用于 edit 的乐观锁）。

```
read("src/main.rs", start_line=1, end_line=50)
```

### edit

带乐观锁的编辑工具。必须先调用 `read` 获取 `content_hash`，再提交编辑。

支持两种模式：
- **replace_lines** — 按行号范围替换（需提供 `old_content` 作为冲突检测锚点）
- **search_replace** — 精确字符串查找替换（支持 `replace_all` 全量替换）

冲突时自动重试（默认 3 次）。

### bash

执行受限的只读 shell 命令：

- **允许**：`ls`、`cat`、`grep`、`find`、`git status/diff/log`、`cargo check/clippy` 等
- **拦截**：管道 `|`、重定向 `>`、Shell 操作符 `&&`、`rm`、`mv`、`curl`、`git commit/push` 等

## 项目结构

```
src/
├── main.rs              # 入口 + CLI + REPL 主循环 + GBK 乱码修复
├── client/
│   ├── deepseek.rs      # DeepSeek API 接入 + 流式 SSE + tool-call 循环
│   ├── events.rs        # AgentEvent 事件定义
│   ├── stream.rs        # SSE 解析 + StreamChunk → AssistantMessage
│   ├── tool.rs          # Tool trait + ToolRegistry
│   └── tools/
│       ├── bash.rs      # 受限 shell 执行
│       ├── edit.rs      # 乐观锁编辑 + 冲突重试
│       ├── read.rs      # 按行读取文件
│       └── file_hash.rs # SHA-256 内容哈希
├── session_log.rs       # 会话日志（.jsonl）
├── session_stats.rs     # Token 统计 + 思考强度
├── slash_commands/     # 斜杠命令注册表、补全与处理
│   ├── registry.rs     # 元数据、Tab 补全、退出识别
│   └── handlers.rs     # 命令执行逻辑
├── status_line.rs       # Cursor 风格状态栏
├── terminal_ui.rs       # 终端输出格式化（流式思考/工具折叠）
└── workspace.rs         # 工作区文件列表 + git 分支
```

## License

MIT