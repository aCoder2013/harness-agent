# agent-demo-01

A DeepSeek-powered coding agent CLI that reads, edits, and runs shell commands within your local workspace.

## Features

- **REPL interface** — continuous conversation with the model; workspace context (file listing + git branch) injected into every turn
- **Three built-in tools** — `read` (line-range file reader), `edit` (optimistic-lock editing with conflict retry), `bash` (restricted read-only shell)
- **Thinking mode** — streaming `reasoning_content` display; toggle on/off or switch effort level (`high` / `max`) at runtime
- **Slash commands** — `/models`, `/model <id>`, `/thinking on|off|high|max`, `/help`
- **Session logging** — each turn saved as a `.jsonl` file including LLM output, reasoning, and tool calls
- **Cursor-style status line** — shows model, context usage %, git branch, and workspace path
- **Secure execution** — `bash` tool blocks pipes, redirects, shell operators; only allows read-only git/cargo subcommands; rejects `rm`, `curl`, `git commit`, etc.
- **CJK input recovery** — auto-detects and repairs UTF-8 text that was mistakenly decoded as GBK through terminal/IME/PTY pipelines (e.g. `"褳撳墠"` → `"当前"`)

## Requirements

- [Rust](https://www.rust-lang.org/) 1.85+ (edition 2024)
- [DeepSeek API Key](https://platform.deepseek.com/api_keys)

## Installation

```bash
git clone <repo-url>
cd agent-demo-01
cargo build --release
```

## Configuration

No config files needed. Everything is passed via environment variables and CLI flags:

| Variable / Flag | Required | Description |
|-----------------|----------|-------------|
| `DEEPSEEK_API_KEY` | **Yes** | DeepSeek API key |
| `HTTPS_PROXY` / `https_proxy` | No | HTTP proxy (auto-detected) |
| `--dir` | No | Workspace directory (default: current dir) |
| `--log-dir` | No | Session log directory (default: `logs/`) |
| `--no-thinking` | No | Disable thinking display |
| `--reasoning-effort` | No | Thinking effort: `high` (default) or `max` |
| `--expand-tools` | No | Expand tool call details by default |

## Usage

```bash
export DEEPSEEK_API_KEY="sk-..."
cargo run -- --dir /path/to/your/project
```

You'll enter a REPL. Just type your questions or instructions:

```
> Take a look at the structure of src/main.rs
> Explain what each dependency in Cargo.toml does
> Add a unit test for the parse_args function
```

### Key bindings

| Key | Action |
|-----|--------|
| `Ctrl+C` (once) | Cancel current input / interrupt model response |
| `Ctrl+C` ×2 (within 2 s) | Exit the program |
| `Ctrl+D` | Exit (EOF) |
| `quit` / `exit` / `/quit` | Exit |

### Slash commands

| Command | Description |
|---------|-------------|
| `/help` | Show help |
| `/models` | List available models |
| `/model` | Show current model |
| `/model <id>` | Switch to a different model |
| `/thinking` | Show thinking mode status |
| `/thinking on\|off` | Toggle thinking |
| `/thinking high\|max` | Set thinking effort level |

## Tools

The model can invoke three tools autonomously:

### read

Read files by line range (1-based, inclusive). Returns a `content_hash` for the edit tool's optimistic-lock workflow.

```
read("src/main.rs", start_line=1, end_line=50)
```

### edit

Optimistic-concurrency file editing. Always `read` first to obtain `content_hash` and anchor content, then submit your edit.

Two modes:
- **replace_lines** — replace a line range; provide `old_content` as an anchor for conflict detection
- **search_replace** — exact-string find-and-replace; set `replace_all: true` for global replacements

Auto-retries on conflict (default 3 attempts).

### bash

Run a single read-only shell command in the workspace:

- **Allowed**: `ls`, `cat`, `grep`, `find`, `git status/diff/log`, `cargo check/clippy`, etc.
- **Blocked**: pipes `|`, redirects `>`, shell operators `&&`, `rm`, `mv`, `curl`, `git commit/push`, etc.

## Project structure

```
src/
├── main.rs              # Entry point, CLI parsing, REPL loop, GBK mojibake recovery
├── client/
│   ├── deepseek.rs      # DeepSeek API client, streaming SSE, tool-call loop
│   ├── events.rs        # AgentEvent enum
│   ├── stream.rs        # SSE parsing, StreamChunk → AssistantMessage
│   ├── tool.rs          # Tool trait + ToolRegistry
│   └── tools/
│       ├── bash.rs      # Restricted shell execution
│       ├── edit.rs      # Optimistic-lock editing with conflict retry
│       ├── read.rs      # Line-range file reader
│       └── file_hash.rs # SHA-256 content hashing
├── session_log.rs       # Session logging (.jsonl)
├── session_stats.rs     # Token tracking + reasoning effort
├── slash_commands/      # Slash command registry, completion, dispatch
│   ├── registry.rs      # Metadata, tab completion, quit detection
│   └── handlers.rs      # Command execution
├── status_line.rs       # Cursor-style bottom status bar
├── terminal_ui.rs       # Terminal output formatting (streaming think/tool folding)
└── workspace.rs         # Workspace file listing + git branch detection
```

## License

MIT