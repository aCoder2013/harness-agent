/// 斜杠命令注册表 — 元数据、补全、退出识别的唯一来源

/// 命令种类（用于分发，避免字符串匹配漂移）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    Help,
    Models,
    Model,
    Thinking,
    Quit,
}

pub struct CommandDef {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub summary: &'static str,
    pub usage: &'static str,
    pub kind: CommandKind,
    /// Tab 补全到命令名后是否自动追加空格
    pub accepts_args: bool,
    pub arg_options: Option<&'static [&'static str]>,
}

/// `/thinking` 的可补全参数（与 handlers 校验共用）
pub const THINKING_ARGS: &[&str] = &["on", "off", "high", "max", "enable", "disable"];

/// 无斜杠前缀的退出词（与 `/quit` 别名互补）
pub const PLAIN_QUIT_TOKENS: &[&str] = &["quit", "exit", "q"];

pub const REGISTRY: &[CommandDef] = &[
    CommandDef {
        name: "/help",
        aliases: &["/?"],
        summary: "显示帮助",
        usage: "/help",
        kind: CommandKind::Help,
        accepts_args: false,
        arg_options: None,
    },
    CommandDef {
        name: "/models",
        aliases: &[],
        summary: "列出可用模型",
        usage: "/models",
        kind: CommandKind::Models,
        accepts_args: false,
        arg_options: None,
    },
    CommandDef {
        name: "/model",
        aliases: &[],
        summary: "显示或切换模型",
        usage: "/model [id]",
        kind: CommandKind::Model,
        accepts_args: true,
        arg_options: None,
    },
    CommandDef {
        name: "/thinking",
        aliases: &[],
        summary: "思考模式开关与强度",
        usage: "/thinking [on|off|high|max]",
        kind: CommandKind::Thinking,
        accepts_args: true,
        arg_options: Some(THINKING_ARGS),
    },
    CommandDef {
        name: "/quit",
        aliases: &["/exit", "/q"],
        summary: "退出 REPL",
        usage: "/quit",
        kind: CommandKind::Quit,
        accepts_args: false,
        arg_options: None,
    },
];

pub fn is_quit_input(input: &str) -> bool {
    let token = input.trim();
    if lookup(token).is_some_and(|cmd| cmd.kind == CommandKind::Quit) {
        return true;
    }
    PLAIN_QUIT_TOKENS
        .iter()
        .any(|&t| token.eq_ignore_ascii_case(t))
}

pub fn lookup(token: &str) -> Option<&'static CommandDef> {
    REGISTRY.iter().find(|cmd| {
        cmd.name == token || cmd.aliases.iter().any(|alias| *alias == token)
    })
}

pub fn match_by_prefix(input: &str) -> Vec<&'static CommandDef> {
    if !input.starts_with('/') {
        return Vec::new();
    }
    REGISTRY
        .iter()
        .filter(|cmd| cmd.name.starts_with(input))
        .collect()
}

pub fn complete(input: &str) -> Option<String> {
    let input = input.trim_start();
    if !input.starts_with('/') {
        return None;
    }
    if let Some(space_idx) = input.find(' ') {
        return complete_args(input, space_idx);
    }
    complete_command_name(input)
}

pub fn suggest_trailing_space(buffer: &str) -> bool {
    let trimmed = buffer.trim_start();
    if trimmed.contains(' ') {
        return false;
    }
    lookup(trimmed).is_some_and(|cmd| cmd.accepts_args)
}

fn complete_command_name(input: &str) -> Option<String> {
    let matches: Vec<_> = REGISTRY
        .iter()
        .filter(|cmd| cmd.name.starts_with(input))
        .collect();
    match matches.len() {
        0 => None,
        1 => Some(matches[0].name.to_string()),
        _ => longest_common_prefix(matches.iter().map(|cmd| cmd.name)),
    }
}

fn complete_args(input: &str, space_idx: usize) -> Option<String> {
    let cmd_part = input[..space_idx].trim();
    let arg_part = input[space_idx..].trim_start();
    let options = lookup(cmd_part)?.arg_options?;

    let matches: Vec<&str> = options
        .iter()
        .copied()
        .filter(|opt| opt.starts_with(arg_part))
        .collect();
    match matches.len() {
        0 => None,
        1 => Some(format!("{cmd_part} {}", matches[0])),
        _ => {
            let prefix = longest_common_prefix(matches.into_iter())?;
            if prefix.len() > arg_part.len() {
                Some(format!("{cmd_part} {prefix}"))
            } else {
                None
            }
        }
    }
}

fn longest_common_prefix<'a, I>(strings: I) -> Option<String>
where
    I: Iterator<Item = &'a str>,
{
    let mut iter = strings;
    let first = iter.next()?;
    let mut prefix = first.to_string();
    for s in iter {
        while !s.starts_with(prefix.as_str()) {
            prefix.pop();
            if prefix.is_empty() {
                return None;
            }
        }
    }
    if prefix.len() > first.len() {
        None
    } else {
        Some(prefix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_matches_slash_and_plain() {
        for token in ["/quit", "/exit", "/q", "quit", "QUIT", " exit ", "q"] {
            assert!(is_quit_input(token), "{token}");
        }
        assert!(!is_quit_input("query"));
        assert!(!is_quit_input("/help"));
    }

    #[test]
    fn lookup_resolves_aliases() {
        assert!(lookup("/help").is_some());
        assert!(lookup("/?").is_some());
        assert!(lookup("/exit").is_some());
    }

    #[test]
    fn complete_command_name_extends_prefix() {
        assert_eq!(complete("/mod").as_deref(), Some("/model"));
        assert_eq!(complete("/help").as_deref(), Some("/help"));
    }

    #[test]
    fn complete_thinking_args() {
        assert_eq!(
            complete("/thinking hi").as_deref(),
            Some("/thinking high")
        );
        assert_eq!(
            complete("/thinking of").as_deref(),
            Some("/thinking off")
        );
        assert_eq!(complete("/thinking o"), None);
    }
}
