# agent-demo-01

A local-first DeepSeek coding agent CLI — REPL conversation, workspace-aware tools, and streaming thinking display.

[中文文档](README_CN.md)

## Quick start

```bash
git clone https://github.com/aCoder2013/agent-demo-01.git
cd agent-demo-01
export DEEPSEEK_API_KEY="sk-..."
cargo run -- --dir /path/to/your/project
```

## Features

| Area | What you get |
|------|----------------|
| **REPL** | Continuous chat; workspace file list + git branch injected each turn |
| **Tools** | `read` · `edit` (optimistic lock) · `bash` (read-only, sandboxed commands) |
| **Thinking** | Stream `reasoning_content`; toggle at runtime via `/thinking` |
| **Slash commands** | Tab completion + inline hints for `/models`, `/model`, `/thinking`, `/help`, `/quit` |
| **Status bar** | Model, context %, git branch, workspace path (Cursor-style footer) |
| **Session logs** | Per-session `.jsonl` under `logs/` (gitignored by default) |
| **CJK input** | Auto-fix UTF-8 mis-decoded as GBK through terminal/IME/PTY chains |

## Configuration

No config files. Use environment variables and CLI flags:

| Variable / Flag | Required | Description |
|-----------------|----------|-------------|
| `DEEPSEEK_API_KEY` | **Yes** | [DeepSeek API key](https://platform.deepseek.com/api_keys) |
| `HTTPS_PROXY` / `https_proxy` | No | HTTP proxy (auto-detected by reqwest) |
| `--dir` | No | Workspace root (default: current directory) |
| `--log-dir` | No | Session log directory (default: `logs/`) |
| `--no-thinking` | No | Disable thinking mode |
| `--reasoning-effort` | No | `high` (default) or `max` |
| `--expand-tools` | No | Expand tool call details by default |

**Requirements:** Rust 1.85+ (edition 2024)

## Usage

Type natural-language tasks in the REPL:

```
> Review the structure of src/main.rs
> Explain each dependency in Cargo.toml
> Add a unit test for the argument parser
```

### Key bindings

| Key | Action |
|-----|--------|
| `Tab` | Complete slash command / argument |
| `Ctrl+C` (once) | Cancel input or interrupt model response |
| `Ctrl+C` ×2 (within 2 s) | Exit |
| `Ctrl+D` | Exit (EOF) |
| `quit` / `exit` / `q` / `/quit` | Exit |

### Slash commands

Type `/` to open the hint menu. Partial names filter the list (e.g. `/m` → `/model`, `/models`).

| Command | Description |
|---------|-------------|
| `/help` | Show all commands |
| `/models` | List models from DeepSeek API |
| `/model` | Show current model |
| `/model <id>` | Switch model (e.g. `deepseek-reasoner`) |
| `/thinking` | Show thinking status |
| `/thinking on\|off` | Enable / disable thinking |
| `/thinking high\|max` | Set reasoning effort |
| `/quit` | Exit REPL |

## Tools

The model invokes tools autonomously during a turn.

### `read`

Read a file by 1-based inclusive line range. Returns `content_hash` for the edit workflow.

### `edit`

Optimistic-concurrency editing — always `read` first, then edit with `expected_hash`.

| Mode | Purpose |
|------|---------|
| `replace_lines` | Replace a line range; `old_content` anchors conflict detection |
| `search_replace` | Exact find-and-replace; optional `replace_all` |

Auto-retries on hash conflict (default 3 attempts). Paths are confined to the workspace.

### `bash`

Single read-only command in the workspace directory:

- **Allowed:** `ls`, `cat`, `grep`, `find`, `git status/diff/log`, `cargo check/clippy`, …
- **Blocked:** `\|`, `>`, `&&`, `$`, `rm`, `curl`, `git commit`, …

## Privacy & security

> **Read before use.** This tool sends data to [DeepSeek API](https://api.deepseek.com).

| Data | Where it goes |
|------|----------------|
| Your prompts, model replies, reasoning | DeepSeek servers |
| Workspace file **names** (full listing) | System prompt each turn |
| Tool output (file contents, command stdout) | Chat context → API |
| Session transcripts | Local `logs/*.jsonl` (plaintext) |

**Recommendations:**

- Do not run against directories containing `.env`, credentials, or private keys unless you accept the risk.
- Keep `DEEPSEEK_API_KEY` in environment variables only — never commit it.
- `logs/` is in `.gitignore`; do not share log files publicly.

`edit` enforces workspace path boundaries. `read` and `bash` can still access sensitive paths if the model requests them — use a dedicated workspace directory.

## Project structure

```
src/
├── main.rs                 # CLI, REPL loop, GBK mojibake recovery
├── repl_input.rs           # TTY input, slash-command hints, status footer
├── terminal_ui.rs          # Streaming output (thinking / tools)
├── workspace.rs            # File listing + git branch for context
├── session_log.rs          # JSONL session logger
├── session_stats.rs        # Token / context tracking
├── slash_commands/         # Registry-driven slash commands
│   ├── registry.rs         # Metadata, completion, quit detection
│   └── handlers.rs         # Command handlers
└── client/
    ├── deepseek.rs         # API client, SSE streaming, tool loop
    ├── stream.rs           # SSE → AssistantMessage
    └── tools/              # read, edit, bash
```

## Development

```bash
cargo test          # unit tests (integration test skips without API key)
cargo build --release
```

## License

MIT
