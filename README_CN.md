# harness-agent

本地 DeepSeek 编程 Agent CLI — REPL 对话、工作区工具、流式思考展示。

[English](README.md)

## 快速开始

```bash
git clone https://github.com/aCoder2013/harness-agent.git
cd harness-agent
export DEEPSEEK_API_KEY="sk-..."
cargo run -- --dir /path/to/your/project
```

## 功能

| 模块 | 说明 |
|------|------|
| **REPL** | 持续对话；每轮注入工作区文件列表与 git 分支 |
| **工具** | `read` · `edit`（乐观锁）· `bash`（只读、命令白名单） |
| **Harness runtime** | LLM 回合与工具调用使用异步 submit / receive queue 驱动 |
| **思考模式** | 流式展示 `reasoning_content`；运行时 `/thinking` 切换 |
| **斜杠命令** | Tab 补全 + 输入 `/` 时内联提示 |
| **状态栏** | 模型、上下文占比、分支、路径（Cursor 风格底部栏） |
| **会话日志** | 传入 `--log-dir` 时按 session 写入 `.jsonl` 明文记录 |
| **中文输入** | 自动修复终端/IME/PTY 链路 GBK 误解码乱码 |

## 配置

无需配置文件，通过环境变量与 CLI 参数：

| 变量 / 参数 | 必需 | 说明 |
|-------------|------|------|
| `DEEPSEEK_API_KEY` | **是** | [DeepSeek API 密钥](https://platform.deepseek.com/api_keys) |
| `HTTPS_PROXY` / `https_proxy` | 否 | HTTP 代理（reqwest 自动读取） |
| `--dir` | 否 | 工作区根目录（默认当前目录） |
| `--log-dir <dir>` | 否 | 启用明文会话日志并写入指定目录 |
| `--no-thinking` | 否 | 关闭思考模式 |
| `--reasoning-effort` | 否 | `high`（默认）或 `max` |
| `--expand-tools` | 否 | 默认展开工具调用详情 |

**依赖：** Rust 1.85+（edition 2024）

## 使用

在 REPL 中直接输入任务：

```
> 看看 src/main.rs 的结构
> 解释 Cargo.toml 里每个依赖的作用
> 给参数解析函数加个单元测试
```

### 快捷键

| 按键 | 行为 |
|------|------|
| `Tab` | 补全斜杠命令 / 参数 |
| `Ctrl+C`（单次） | 取消输入或中断模型回答 |
| `Ctrl+C`×2（2 秒内） | 退出 |
| `Ctrl+D` | 退出（EOF） |
| `quit` / `exit` / `q` / `/quit` | 退出 |

### 斜杠命令

输入 `/` 弹出命令列表；前缀过滤（如 `/m` 匹配 `/model`、`/models`）。

| 命令 | 说明 |
|------|------|
| `/help` | 显示全部命令 |
| `/models` | 从 API 列出可用模型 |
| `/model` | 显示当前模型 |
| `/model <id>` | 切换模型 |
| `/thinking` | 查看思考模式状态 |
| `/thinking on\|off` | 开关思考 |
| `/thinking high\|max` | 设置思考强度 |
| `/quit` | 退出 |

## 工具

模型在对话中自主调用以下工具。

内部 agent loop 已改为队列驱动：LLM completion 和 tool call 通过 `LoopSubmit` 投递，assistant message 或 tool result 通过 `LoopReceive` 回传。当前执行策略仍保持串行，便于确定性编辑；harness 边界已经为并行工具 worker、审批、MCP adapter、远程 sandbox 留出扩展点。

### `read`

按 1-based 行号范围读取工作区文件，返回 `content_hash` 供 edit 使用。工作区外路径会被拒绝。

### `edit`

乐观锁编辑 — 先 `read` 获取 hash，再带 `expected_hash` 提交。

| 模式 | 用途 |
|------|------|
| `replace_lines` | 按行替换；`old_content` 作冲突锚点 |
| `search_replace` | 精确查找替换；可选 `replace_all` |

hash 冲突自动重试（默认 3 次）。路径限制在工作区内。

### `bash`

在工作区目录执行单条只读命令：

- **允许：** `ls`、`cat`、`grep`、`find`、`git status/diff/log`、`cargo check/clippy` 等
- **拦截：** `\|`、`>`、`&&`、`$`、`rm`、`curl`、`git commit` 等

## 隐私与安全

> **使用前请知悉：** 本工具会将数据发送至 [DeepSeek API](https://api.deepseek.com)。

| 数据 | 去向 |
|------|------|
| 用户输入、模型回复、思考链 | DeepSeek 服务端 |
| 工作区文件**名**（完整列表） | 每轮 system prompt |
| 工具输出（文件内容、命令 stdout） | 对话上下文 → API |
| 会话记录 | 仅在传入 `--log-dir <dir>` 时写入本地明文 `.jsonl` 文件 |

**建议：**

- 不要在含 `.env`、密钥、私钥的目录直接使用，除非你接受相应风险。
- `DEEPSEEK_API_KEY` 仅通过环境变量配置，切勿提交到 Git。
- 仅在确实需要本地转录时启用 `--log-dir`。日志包含 prompt、工具输出与模型回复，均为明文。

`read` 和 `edit` 强制工作区路径边界。`bash` 在工作区内执行，并限制为单条只读白名单命令，但命令输出仍会进入模型上下文；敏感项目建议使用独立工作区目录。

## 项目结构

```
src/
├── main.rs                 # CLI、REPL 主循环、GBK 乱码修复
├── repl_input.rs           # TTY 输入、斜杠命令提示、状态栏
├── terminal_ui.rs          # 流式输出（思考 / 工具）
├── workspace.rs            # 文件列表 + git 分支上下文
├── session_log.rs          # JSONL 会话日志
├── session_stats.rs        # Token / 上下文统计
├── slash_commands/         # 注册表驱动的斜杠命令
│   ├── registry.rs         # 元数据、补全、退出识别
│   └── handlers.rs           # 命令处理
└── client/
    ├── deepseek.rs         # API 客户端、SSE 流式、异步队列驱动工具循环
    ├── stream.rs           # SSE 解析
    ├── tool.rs             # Tool harness、元数据、分发、工作区路径边界
    └── tools/              # 工作区工具注册表；read、edit、bash
```

## 开发

```bash
cargo test          # 单元测试（无 API Key 时跳过集成测试）
cargo build --release
```

## License

MIT
