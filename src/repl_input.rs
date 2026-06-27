use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

use crossterm::ExecutableCommand;
use crossterm::cursor::{MoveDown, MoveToColumn, MoveUp};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::style::Print;
use crossterm::terminal::{Clear, ClearType, disable_raw_mode, enable_raw_mode, size};
use tokio::sync::mpsc;

use crate::session_stats::{SessionStats, display_width, truncate_display};
use crate::slash_commands::{self, CommandDef};

const INPUT_PROMPT: &str = "\x1b[1;38;5;39m>\x1b[0m \x1b[38;5;252m";
const VISIBLE_PROMPT: &str = "> ";
const EXIT_WINDOW: Duration = Duration::from_secs(2);

pub enum InputAction {
    Submit(String),
    Cancelled,
    Exit,
}

enum InputEvent {
    Submitted(String),
    Cancelled,
    Exit,
}

enum InputRequest {
    Read { suffix: String, path_line: String },
}

enum EditorOutcome {
    Continue,
    Exit,
}

/// REPL 输入：TTY 下支持斜杠命令提示与 Tab 补全；非 TTY 回退到 read_line。
pub struct ReplInput {
    request_tx: mpsc::UnboundedSender<InputRequest>,
    response_rx: mpsc::UnboundedReceiver<InputEvent>,
}

impl ReplInput {
    pub fn new() -> Self {
        let (request_tx, mut request_rx) = mpsc::unbounded_channel();
        let (response_tx, response_rx) = mpsc::unbounded_channel();
        std::thread::Builder::new()
            .name("repl-input".into())
            .spawn(move || {
                let result = if io::stdin().is_terminal() && io::stdout().is_terminal() {
                    run_interactive_editor(&mut request_rx, &response_tx)
                } else {
                    run_plain_reader(&mut request_rx, &response_tx)
                };
                if let Err(e) = result {
                    eprintln!("\n\x1b[1;31m输入错误\x1b[0m: {e}");
                }
            })
            .expect("failed to spawn repl input thread");
        Self {
            request_tx,
            response_rx,
        }
    }

    pub async fn read_line_cancellable(&mut self, stats: &SessionStats) -> io::Result<InputAction> {
        let [suffix, path_line] = stats.format_footer_lines();
        self.request_tx
            .send(InputRequest::Read { suffix, path_line })
            .map_err(|_| io::Error::other("repl input thread stopped"))?;

        match self.response_rx.recv().await {
            Some(InputEvent::Submitted(text)) => Ok(InputAction::Submit(text)),
            Some(InputEvent::Cancelled) => Ok(InputAction::Cancelled),
            Some(InputEvent::Exit) | None => Ok(InputAction::Exit),
        }
    }
}

fn run_plain_reader(
    request_rx: &mut mpsc::UnboundedReceiver<InputRequest>,
    response_tx: &mpsc::UnboundedSender<InputEvent>,
) -> io::Result<()> {
    let stdin = io::stdin();
    loop {
        let InputRequest::Read { suffix, path_line } = request_rx
            .blocking_recv()
            .ok_or_else(|| io::Error::other("repl input channel closed"))?;

        print!("\n{INPUT_PROMPT}\x1b[38;5;245m  {suffix}  {path_line}\x1b[0m ");
        io::stdout().flush()?;

        let mut line = String::new();
        match stdin.read_line(&mut line) {
            Ok(0) => {
                let _ = response_tx.send(InputEvent::Exit);
                break;
            }
            Ok(_) => {
                let _ = response_tx.send(InputEvent::Submitted(line));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn run_interactive_editor(
    request_rx: &mut mpsc::UnboundedReceiver<InputRequest>,
    response_tx: &mpsc::UnboundedSender<InputEvent>,
) -> io::Result<()> {
    let mut ctrl_c_streak = 0u32;
    let mut last_ctrl_c = None::<Instant>;

    loop {
        let InputRequest::Read { suffix, path_line } = request_rx
            .blocking_recv()
            .ok_or_else(|| io::Error::other("repl input channel closed"))?;

        match read_one_line(
            response_tx,
            &suffix,
            &path_line,
            &mut ctrl_c_streak,
            &mut last_ctrl_c,
        )? {
            EditorOutcome::Continue => {}
            EditorOutcome::Exit => break,
        }
    }
    Ok(())
}

fn read_one_line(
    tx: &mpsc::UnboundedSender<InputEvent>,
    suffix: &str,
    path_line: &str,
    ctrl_c_streak: &mut u32,
    last_ctrl_c: &mut Option<Instant>,
) -> io::Result<EditorOutcome> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    let mut buffer = String::new();
    let mut hint_lines = 0u16;
    let mut first_draw = true;

    if let Err(e) = redraw_footer(
        &mut stdout,
        &buffer,
        suffix,
        path_line,
        &mut hint_lines,
        &mut first_draw,
    ) {
        let _ = disable_raw_mode();
        return Err(e);
    }

    let outcome = loop {
        let event = event::read()?;
        let Event::Key(key) = event else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }

        let mut changed = false;
        match key.code {
            KeyCode::Enter => {
                clear_hints(&mut stdout, &mut hint_lines)?;
                clear_footer(&mut stdout)?;
                disable_raw_mode()?;
                stdout.execute(Print("\x1b[0m"))?;
                stdout.flush()?;
                *ctrl_c_streak = 0;
                *last_ctrl_c = None;
                let _ = tx.send(InputEvent::Submitted(buffer));
                break EditorOutcome::Continue;
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                clear_hints(&mut stdout, &mut hint_lines)?;
                clear_footer(&mut stdout)?;
                disable_raw_mode()?;

                let now = Instant::now();
                if last_ctrl_c.is_some_and(|t| now.duration_since(t) < EXIT_WINDOW) {
                    *ctrl_c_streak += 1;
                } else {
                    *ctrl_c_streak = 1;
                }
                *last_ctrl_c = Some(now);

                if *ctrl_c_streak >= 2 {
                    let _ = tx.send(InputEvent::Exit);
                    break EditorOutcome::Exit;
                }
                eprintln!("\x1b[38;5;245m[cancelled] press Ctrl+C again to quit\x1b[0m");
                let _ = tx.send(InputEvent::Cancelled);
                break EditorOutcome::Continue;
            }
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                clear_hints(&mut stdout, &mut hint_lines)?;
                disable_raw_mode()?;
                let _ = tx.send(InputEvent::Exit);
                break EditorOutcome::Exit;
            }
            KeyCode::Tab => {
                if let Some(completed) = slash_commands::complete_command(&buffer) {
                    buffer = completed;
                    if slash_commands::suggest_trailing_space(&buffer) {
                        buffer.push(' ');
                    }
                    changed = true;
                }
            }
            KeyCode::Backspace => {
                changed = pop_last_char(&mut buffer);
            }
            KeyCode::Char('\x7f') | KeyCode::Char('\x08')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                changed = pop_last_char(&mut buffer);
            }
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                buffer.push(ch);
                changed = true;
            }
            _ => continue,
        }

        if changed {
            redraw_footer(
                &mut stdout,
                &buffer,
                suffix,
                path_line,
                &mut hint_lines,
                &mut first_draw,
            )?;
        }
    };

    Ok(outcome)
}

fn redraw_footer(
    stdout: &mut io::Stdout,
    buffer: &str,
    suffix: &str,
    path_line: &str,
    hint_lines: &mut u16,
    first_draw: &mut bool,
) -> io::Result<()> {
    clear_hints(stdout, hint_lines)?;

    if !*first_draw {
        clear_footer_lines(stdout)?;
    } else {
        *first_draw = false;
    }

    let term_width = terminal_width();

    let matches = slash_commands::match_commands(buffer);
    if buffer.starts_with('/') && !matches.is_empty() && should_show_hints(buffer, &matches) {
        *hint_lines = draw_command_hints_above(stdout, &matches, term_width)?;
    } else {
        *hint_lines = 0;
    }

    draw_input_line(stdout, buffer, suffix, term_width)?;
    draw_path_line(stdout, path_line, term_width)?;

    position_input_cursor(stdout, buffer)?;
    stdout.flush()?;
    Ok(())
}

/// 在输入行上方绘制斜杠命令提示，避免在 path 行下方追加行导致终端滚屏、命令列表被顶出视口
fn draw_command_hints_above(
    stdout: &mut io::Stdout,
    matches: &[&CommandDef],
    term_width: u16,
) -> io::Result<u16> {
    const INDENT: usize = 2;
    const CMD_COL: usize = 10;
    let summary_budget = term_width as usize - INDENT - CMD_COL - 1;
    let total = u16::try_from(matches.len() + 1).unwrap_or(u16::MAX);

    stdout.execute(MoveUp(total))?;

    for cmd in matches {
        stdout.execute(MoveToColumn(0))?;
        stdout.execute(Clear(ClearType::CurrentLine))?;
        let summary = truncate_display(cmd.summary, summary_budget.max(8));
        let cmd_padded = pad_display(cmd.name, CMD_COL);
        stdout.execute(Print(format!(
            "  \x1b[38;5;252m{cmd_padded}\x1b[0m \x1b[2m{summary}\x1b[0m",
        )))?;
        stdout.execute(MoveDown(1))?;
    }

    stdout.execute(MoveToColumn(0))?;
    stdout.execute(Clear(ClearType::CurrentLine))?;
    stdout.execute(Print(
        "\x1b[38;5;238m  Tab 补全  ·  Enter 提交  ·  Ctrl+C 取消\x1b[0m",
    ))?;
    stdout.execute(MoveDown(1))?;

    Ok(total)
}

/// 按终端显示宽度右填充（ASCII 命令名与 CJK 说明对齐用）
fn pad_display(text: &str, width: usize) -> String {
    let w = display_width(text);
    if w >= width {
        text.to_string()
    } else {
        format!("{text}{}", " ".repeat(width - w))
    }
}

fn draw_input_line(
    stdout: &mut io::Stdout,
    buffer: &str,
    suffix: &str,
    term_width: u16,
) -> io::Result<()> {
    stdout.execute(MoveToColumn(0))?;
    stdout.execute(Print(INPUT_PROMPT))?;
    stdout.execute(Print(buffer))?;
    stdout.execute(Print("\x1b[0m"))?;

    let left_width = display_width(VISIBLE_PROMPT) + display_width(buffer);
    let suffix_styled = format!("\x1b[38;5;245m{suffix}\x1b[0m");
    let pad = right_pad(left_width, display_width(suffix), term_width);
    stdout.execute(Print(pad))?;
    stdout.execute(Print(suffix_styled))?;
    stdout.execute(Print("\n"))?;
    Ok(())
}

fn draw_path_line(stdout: &mut io::Stdout, path_line: &str, term_width: u16) -> io::Result<()> {
    stdout.execute(MoveToColumn(0))?;
    let styled = format!("\x1b[38;5;245m{path_line}\x1b[0m");
    let pad = right_pad(0, display_width(path_line), term_width);
    stdout.execute(Print(pad))?;
    stdout.execute(Print(styled))?;
    Ok(())
}

fn clear_footer_lines(stdout: &mut io::Stdout) -> io::Result<()> {
    stdout.execute(MoveToColumn(0))?;
    stdout.execute(Clear(ClearType::CurrentLine))?;
    stdout.execute(MoveDown(1))?;
    stdout.execute(MoveToColumn(0))?;
    stdout.execute(Clear(ClearType::CurrentLine))?;
    stdout.execute(MoveUp(1))?;
    Ok(())
}

fn clear_footer(stdout: &mut io::Stdout) -> io::Result<()> {
    clear_footer_lines(stdout)
}

fn position_input_cursor(stdout: &mut io::Stdout, buffer: &str) -> io::Result<()> {
    let col = visible_prompt_width() + display_width(buffer) as u16;
    stdout.execute(MoveUp(1))?;
    stdout.execute(MoveToColumn(col))?;
    Ok(())
}

fn terminal_width() -> u16 {
    size().map(|(w, _)| w.max(40)).unwrap_or(80)
}

fn right_pad(left_width: usize, right_width: usize, term_width: u16) -> String {
    let total = term_width as usize;
    if left_width + right_width + 1 >= total {
        " ".to_string()
    } else {
        " ".repeat(total - left_width - right_width)
    }
}

/// 删除最后一个 Unicode 字符（`String::pop` 只删字节，中文会删不干净）
fn pop_last_char(buffer: &mut String) -> bool {
    let last = match buffer.chars().next_back() {
        Some(ch) => ch,
        None => return false,
    };
    buffer.truncate(buffer.len() - last.len_utf8());
    true
}

fn should_show_hints(buffer: &str, matches: &[&CommandDef]) -> bool {
    if buffer == "/" || matches.len() > 1 {
        return true;
    }
    matches
        .first()
        .is_some_and(|cmd| buffer != cmd.name && !buffer.starts_with(&format!("{} ", cmd.name)))
}

fn clear_hints(stdout: &mut io::Stdout, hint_lines: &mut u16) -> io::Result<()> {
    if *hint_lines == 0 {
        return Ok(());
    }
    stdout.execute(MoveUp(*hint_lines))?;
    for _ in 0..*hint_lines {
        stdout.execute(MoveToColumn(0))?;
        stdout.execute(Clear(ClearType::CurrentLine))?;
        stdout.execute(MoveDown(1))?;
    }
    *hint_lines = 0;
    Ok(())
}

fn visible_prompt_width() -> u16 {
    display_width(VISIBLE_PROMPT) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_show_hints_for_partial_slash() {
        let matches = slash_commands::match_commands("/mod");
        assert!(should_show_hints("/mod", &matches));
    }

    #[test]
    fn should_show_hints_for_bare_slash() {
        let matches = slash_commands::match_commands("/");
        assert!(!matches.is_empty());
        assert!(should_show_hints("/", &matches));
    }

    #[test]
    fn should_hide_hints_for_exact_help() {
        let matches = slash_commands::match_commands("/help");
        assert!(!should_show_hints("/help", &matches));
    }

    #[test]
    fn pop_last_char_removes_whole_unicode_scalar() {
        let mut buf = "hello世界".to_string();
        assert!(pop_last_char(&mut buf));
        assert_eq!(buf, "hello世");
        assert!(pop_last_char(&mut buf));
        assert_eq!(buf, "hello");
        while pop_last_char(&mut buf) {}
        assert!(buf.is_empty());
    }

    #[test]
    fn pad_display_aligns_command_column() {
        assert_eq!(pad_display("/help", 10), "/help     ");
        assert_eq!(display_width(&pad_display("/thinking", 10)), 10);
    }

    #[test]
    fn right_pad_leaves_room_for_suffix() {
        let pad = right_pad(20, 30, 80);
        assert_eq!(pad.len(), 30);
    }
}
