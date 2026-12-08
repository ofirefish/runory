//! POSIX Shell lexical & AST-based Fail-Closed risk classifier for Agent V3.
//!
//! Security invariants:
//! - Never uses substring guessing or default-allow fallbacks.
//! - Only commands deterministically proven pure read-only across every parsed
//!   pipeline segment qualify as `L0 SafeRead` (or `L1 SensitiveRead`).
//! - Any unrecognized command, mutating flag, file redirection, command
//!   substitution, subshell, background operator, or interpreter invocation
//!   fails closed to `L2 ControlledWrite`.
//! - System-destroying irreversible operations classify as `L3 DestructiveCritical`.

use serde::{Deserialize, Serialize};

use super::decision::{CommandMutability, CommandRisk};

/// Four-tier Fail-Closed risk model defined in `AGENT_ARCHITECTURE.md` §5.2.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellRiskTier {
    /// L0: Deterministically proven pure read-only across all segments.
    L0SafeRead,
    /// L1: Proven read-only, but targets sensitive paths or high-IO full scans.
    L1SensitiveRead,
    /// L2: State-changing action OR any command not provably pure read-only (`Unknown`).
    L2ControlledWrite,
    /// L3: System-destroying / irreversible host-level operation (hard-blocked by default).
    L3DestructiveCritical,
}

impl ShellRiskTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::L0SafeRead => "l0_safe_read",
            Self::L1SensitiveRead => "l1_sensitive_read",
            Self::L2ControlledWrite => "l2_controlled_write",
            Self::L3DestructiveCritical => "l3_destructive_critical",
        }
    }

    pub fn to_command_risk(self) -> CommandRisk {
        match self {
            Self::L0SafeRead => CommandRisk::Low,
            Self::L1SensitiveRead => CommandRisk::Medium,
            Self::L2ControlledWrite => CommandRisk::High,
            Self::L3DestructiveCritical => CommandRisk::Critical,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShellClassification {
    pub tier: ShellRiskTier,
    pub mutability: CommandMutability,
    pub uses_sudo: bool,
    pub reason: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Token {
    Word(String),
    Pipe,       // |
    AndIf,      // &&
    OrIf,       // ||
    Semi,       // ;
    Amp,        // &
    LParen,     // (
    RParen,     // )
    RedirectIn, // <, <<, <<<
    RedirectWrite(String),
    RedirectFdSafe, // 2>&1, 1>&2, >&2
    Newline,
}

#[derive(Clone, Debug, Default)]
struct SimpleCommand {
    argv: Vec<String>,
    write_targets: Vec<String>,
    has_subshell: bool,
    has_background: bool,
    has_cmd_subst: bool,
    has_parse_error: bool,
}

/// Deterministically classifies a shell command using lexical/AST parsing.
pub fn classify_shell_command(command: &str) -> ShellClassification {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo: false,
            reason: "empty_command",
        };
    }

    if contains_fork_bomb(trimmed) {
        return ShellClassification {
            tier: ShellRiskTier::L3DestructiveCritical,
            mutability: CommandMutability::Mutating,
            uses_sudo: false,
            reason: "fork_bomb",
        };
    }

    let (tokens, lex_flags) = tokenize_posix(trimmed);
    let segments = parse_segments(&tokens, lex_flags);

    if segments.is_empty() {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo: false,
            reason: "no_executable_segments",
        };
    }

    let mut highest_tier = ShellRiskTier::L0SafeRead;
    let mut overall_mutability = CommandMutability::ReadIntent;
    let mut uses_sudo = false;
    let mut top_reason = "provably_read_only";

    for segment in &segments {
        let seg_class = classify_segment(segment);
        uses_sudo |= seg_class.uses_sudo;
        if seg_class.tier > highest_tier {
            highest_tier = seg_class.tier;
            top_reason = seg_class.reason;
        }
        overall_mutability = merge_mutability(overall_mutability, seg_class.mutability);
    }

    ShellClassification {
        tier: highest_tier,
        mutability: overall_mutability,
        uses_sudo,
        reason: top_reason,
    }
}

fn merge_mutability(a: CommandMutability, b: CommandMutability) -> CommandMutability {
    match (a, b) {
        (CommandMutability::Mutating, _) | (_, CommandMutability::Mutating) => {
            CommandMutability::Mutating
        }
        (CommandMutability::Unknown, _) | (_, CommandMutability::Unknown) => {
            CommandMutability::Unknown
        }
        _ => CommandMutability::ReadIntent,
    }
}

#[derive(Clone, Copy, Default)]
struct LexFlags {
    unclosed_quote: bool,
    has_cmd_subst: bool,
}

fn tokenize_posix(input: &str) -> (Vec<Token>, LexFlags) {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();
    let mut flags = LexFlags::default();

    while i < len {
        // Skip horizontal whitespace.
        while i < len && matches!(bytes[i], b' ' | b'\t' | b'\r') {
            i += 1;
        }
        if i >= len {
            break;
        }

        // Comment to end of line.
        if bytes[i] == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if bytes[i] == b'\n' {
            tokens.push(Token::Newline);
            i += 1;
            continue;
        }

        // Two-character control operators.
        if i + 1 < len {
            match (bytes[i], bytes[i + 1]) {
                (b'&', b'&') => {
                    tokens.push(Token::AndIf);
                    i += 2;
                    continue;
                }
                (b'|', b'|') => {
                    tokens.push(Token::OrIf);
                    i += 2;
                    continue;
                }
                (b'>', b'>') | (b'>', b'|') => {
                    tokens.push(Token::RedirectWrite(
                        String::from_utf8_lossy(&bytes[i..i + 2]).into_owned(),
                    ));
                    i += 2;
                    continue;
                }
                (b'<', b'>') => {
                    tokens.push(Token::RedirectWrite("<>".into()));
                    i += 2;
                    continue;
                }
                (b'<', b'<') => {
                    if i + 2 < len && bytes[i + 2] == b'<' {
                        i += 3;
                    } else {
                        i += 2;
                    }
                    tokens.push(Token::RedirectIn);
                    continue;
                }
                (b'>', b'&') => {
                    // e.g. `>&2`
                    i += 2;
                    while i < len && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    tokens.push(Token::RedirectFdSafe);
                    continue;
                }
                (b'<', b'(') | (b'>', b'(') => {
                    // Process substitution
                    flags.has_cmd_subst = true;
                    tokens.push(Token::LParen);
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }

        // Numeric fd redirections like `2>&1`, `2>/dev/null`, `1>file`.
        if bytes[i].is_ascii_digit() && i + 1 < len && bytes[i + 1] == b'>' {
            if i + 3 < len && bytes[i + 2] == b'&' && bytes[i + 3].is_ascii_digit() {
                tokens.push(Token::RedirectFdSafe);
                i += 4;
                continue;
            }
            if i + 2 < len && (bytes[i + 2] == b'>' || bytes[i + 2] == b'|') {
                tokens.push(Token::RedirectWrite(
                    String::from_utf8_lossy(&bytes[i..i + 3]).into_owned(),
                ));
                i += 3;
                continue;
            }
            tokens.push(Token::RedirectWrite(
                String::from_utf8_lossy(&bytes[i..i + 2]).into_owned(),
            ));
            i += 2;
            continue;
        }

        // Single-character operators.
        match bytes[i] {
            b'|' => {
                tokens.push(Token::Pipe);
                i += 1;
                continue;
            }
            b';' => {
                tokens.push(Token::Semi);
                i += 1;
                continue;
            }
            b'&' => {
                tokens.push(Token::Amp);
                i += 1;
                continue;
            }
            b'(' => {
                tokens.push(Token::LParen);
                i += 1;
                continue;
            }
            b')' => {
                tokens.push(Token::RParen);
                i += 1;
                continue;
            }
            b'>' => {
                tokens.push(Token::RedirectWrite(">".into()));
                i += 1;
                continue;
            }
            b'<' => {
                tokens.push(Token::RedirectIn);
                i += 1;
                continue;
            }
            _ => {}
        }

        // Word token (handling single/double quotes and backslash escapes).
        let mut word = String::new();
        while i < len {
            let b = bytes[i];
            if matches!(
                b,
                b' ' | b'\t' | b'\r' | b'\n' | b'|' | b'&' | b';' | b'(' | b')' | b'<' | b'>'
            ) {
                break;
            }
            if b == b'\'' {
                i += 1;
                let start = i;
                while i < len && bytes[i] != b'\'' {
                    i += 1;
                }
                word.push_str(&input[start..i]);
                if i < len {
                    i += 1;
                } else {
                    flags.unclosed_quote = true;
                }
            } else if b == b'"' {
                i += 1;
                while i < len && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < len {
                        word.push(bytes[i + 1] as char);
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'`' || (bytes[i] == b'$' && i + 1 < len && bytes[i + 1] == b'(')
                    {
                        flags.has_cmd_subst = true;
                    }
                    if let Some(ch) = input[i..].chars().next() {
                        word.push(ch);
                        i += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                if i < len {
                    i += 1;
                } else {
                    flags.unclosed_quote = true;
                }
            } else if b == b'\\' && i + 1 < len {
                if let Some(ch) = input[i + 1..].chars().next() {
                    word.push(ch);
                    i += 1 + ch.len_utf8();
                } else {
                    i += 1;
                }
            } else {
                if b == b'`' || (b == b'$' && i + 1 < len && bytes[i + 1] == b'(') {
                    flags.has_cmd_subst = true;
                }
                if let Some(ch) = input[i..].chars().next() {
                    word.push(ch);
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
        }
        if !word.is_empty() {
            tokens.push(Token::Word(word));
        }
    }

    (tokens, flags)
}

fn parse_segments(tokens: &[Token], flags: LexFlags) -> Vec<SimpleCommand> {
    let mut segments = Vec::new();
    let mut current = SimpleCommand {
        has_cmd_subst: flags.has_cmd_subst,
        has_parse_error: flags.unclosed_quote,
        ..SimpleCommand::default()
    };
    let mut expecting_write_target = false;
    let mut expecting_read_target = false;
    let mut in_subshell = false;

    for token in tokens {
        match token {
            Token::Pipe | Token::AndIf | Token::OrIf | Token::Semi | Token::Newline => {
                if !current.argv.is_empty() || !current.write_targets.is_empty() {
                    segments.push(current);
                }
                current = SimpleCommand {
                    has_cmd_subst: flags.has_cmd_subst,
                    has_parse_error: flags.unclosed_quote,
                    has_subshell: in_subshell,
                    ..SimpleCommand::default()
                };
                expecting_write_target = false;
                expecting_read_target = false;
            }
            Token::Amp => {
                current.has_background = true;
                if !current.argv.is_empty() || !current.write_targets.is_empty() {
                    segments.push(current);
                }
                current = SimpleCommand {
                    has_cmd_subst: flags.has_cmd_subst,
                    has_parse_error: flags.unclosed_quote,
                    has_subshell: in_subshell,
                    has_background: true,
                    ..SimpleCommand::default()
                };
                expecting_write_target = false;
                expecting_read_target = false;
            }
            Token::LParen => {
                in_subshell = true;
                current.has_subshell = true;
            }
            Token::RParen => {
                in_subshell = false;
            }
            Token::RedirectWrite(_) => {
                expecting_write_target = true;
                expecting_read_target = false;
            }
            Token::RedirectIn => {
                expecting_read_target = true;
                expecting_write_target = false;
            }
            Token::RedirectFdSafe => {
                expecting_write_target = false;
                expecting_read_target = false;
            }
            Token::Word(w) => {
                if expecting_write_target {
                    current.write_targets.push(w.clone());
                    expecting_write_target = false;
                } else if expecting_read_target {
                    expecting_read_target = false;
                } else {
                    current.argv.push(w.clone());
                }
            }
        }
    }

    if !current.argv.is_empty() || !current.write_targets.is_empty() {
        segments.push(current);
    }

    segments
}

fn classify_segment(segment: &SimpleCommand) -> ShellClassification {
    // Check write redirections first (e.g. `> /proc/sysrq-trigger` or `> /etc/crontab`).
    let mut has_non_null_write = false;
    for target in &segment.write_targets {
        let norm = target.trim();
        if norm == "/dev/null" {
            continue;
        }
        has_non_null_write = true;
        if norm == "/proc/sysrq-trigger" || norm.starts_with("/dev/sd") || norm.starts_with("/dev/nvme") {
            return ShellClassification {
                tier: ShellRiskTier::L3DestructiveCritical,
                mutability: CommandMutability::Mutating,
                uses_sudo: false,
                reason: "critical_device_or_sysrq_write",
            };
        }
    }

    let (program, args, uses_sudo) = unwrap_command(&segment.argv);
    let Some(program) = program else {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: if has_non_null_write {
                CommandMutability::Mutating
            } else {
                CommandMutability::Unknown
            },
            uses_sudo,
            reason: "no_program_found",
        };
    };

    let prog_lower = basename(program).to_ascii_lowercase();

    // 1. Check L3 DestructiveCritical regardless of subshell/background/redirection.
    if let Some(reason) = check_critical(&prog_lower, args) {
        return ShellClassification {
            tier: ShellRiskTier::L3DestructiveCritical,
            mutability: CommandMutability::Mutating,
            uses_sudo,
            reason,
        };
    }

    // 2. Structural hazards always fail closed to L2.
    if segment.has_parse_error {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo,
            reason: "unclosed_quote_or_parse_error",
        };
    }
    if has_non_null_write {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Mutating,
            uses_sudo,
            reason: "file_write_redirection",
        };
    }
    if segment.has_cmd_subst {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo,
            reason: "command_or_process_substitution",
        };
    }
    if segment.has_subshell || segment.has_background {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo,
            reason: "subshell_or_background_execution",
        };
    }

    // 3. Explicit known mutators -> L2 Mutating.
    if is_known_mutator(&prog_lower, args) {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Mutating,
            uses_sudo,
            reason: "mutating_command",
        };
    }

    // 4. Provably read-only allowlist (Fail-Closed: anything else is L2 Unknown).
    if !is_provably_read_only(&prog_lower, args) {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo,
            reason: "unclassified_command_fail_closed",
        };
    }

    // 5. Distinguish L1 SensitiveRead vs L0 SafeRead.
    if is_sensitive_or_high_io_read(&prog_lower, args) {
        return ShellClassification {
            tier: ShellRiskTier::L1SensitiveRead,
            mutability: CommandMutability::ReadIntent,
            uses_sudo,
            reason: "sensitive_or_high_io_read",
        };
    }

    ShellClassification {
        tier: ShellRiskTier::L0SafeRead,
        mutability: CommandMutability::ReadIntent,
        uses_sudo,
        reason: "provably_read_only",
    }
}

/// Strips leading env assignments (`FOO=bar`) and nested wrappers (`sudo`, `env`,
/// `time`, `timeout`, `nice`, `ionice`, `chrt`, `command`, `nohup`, `stdbuf`, `busybox`).
fn unwrap_command(argv: &[String]) -> (Option<&str>, &[String], bool) {
    let mut idx = 0usize;
    let mut uses_sudo = false;

    loop {
        // Skip leading `VAR=value` assignments.
        while idx < argv.len() && is_env_assignment(&argv[idx]) {
            idx += 1;
        }
        if idx >= argv.len() {
            return (None, &[], uses_sudo);
        }

        let prog = basename(&argv[idx]).to_ascii_lowercase();
        match prog.as_str() {
            "sudo" => {
                uses_sudo = true;
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    let flag = argv[idx].as_str();
                    if flag == "--" {
                        idx += 1;
                        break;
                    }
                    // Flags taking a separate argument.
                    if matches!(flag, "-u" | "-g" | "-C" | "-p" | "-r" | "-t" | "-T" | "-h") {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
            }
            "env" => {
                idx += 1;
                while idx < argv.len()
                    && (argv[idx].starts_with('-') || is_env_assignment(&argv[idx]))
                {
                    if argv[idx] == "--" {
                        idx += 1;
                        break;
                    }
                    if matches!(argv[idx].as_str(), "-u" | "-C" | "-S") {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
            }
            "timeout" => {
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    if matches!(argv[idx].as_str(), "-k" | "-s") {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
                // Skip duration argument.
                if idx < argv.len() {
                    idx += 1;
                }
            }
            "nice" => {
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    if argv[idx] == "-n" {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
            }
            "ionice" | "chrt" | "stdbuf" => {
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    if matches!(
                        argv[idx].as_str(),
                        "-c" | "-n" | "-p" | "-i" | "-o" | "-e"
                    ) {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
            }
            "command" => {
                // `command -v <name>` / `command -V <name>` is a read-only lookup, not execution.
                let mut look = idx + 1;
                let mut is_lookup = false;
                while look < argv.len() && argv[look].starts_with('-') {
                    if argv[look] == "--" {
                        break;
                    }
                    if matches!(argv[look].as_str(), "-v" | "-V") {
                        is_lookup = true;
                        break;
                    }
                    look += 1;
                }
                if is_lookup {
                    return (Some(argv[idx].as_str()), &argv[idx + 1..], uses_sudo);
                }
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    if argv[idx] == "--" {
                        idx += 1;
                        break;
                    }
                    idx += 1;
                }
            }
            "time" | "nohup" | "busybox" | "exec" => {
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    if argv[idx] == "--" {
                        idx += 1;
                        break;
                    }
                    idx += 1;
                }
            }
            _ => {
                return (Some(argv[idx].as_str()), &argv[idx + 1..], uses_sudo);
            }
        }
    }
}

fn is_env_assignment(token: &str) -> bool {
    if let Some((name, _)) = token.split_once('=') {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !name.as_bytes()[0].is_ascii_digit()
    } else {
        false
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn contains_fork_bomb(command: &str) -> bool {
    let compact: String = command.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains(":(){") || compact.contains(":()\\{")
}

fn check_critical(prog: &str, args: &[String]) -> Option<&'static str> {
    // Filesystem / block device destroyers.
    if prog == "mkfs"
        || prog.starts_with("mkfs.")
        || matches!(
            prog,
            "mke2fs"
                | "wipefs"
                | "fdisk"
                | "parted"
                | "sfdisk"
                | "gdisk"
                | "blkdiscard"
                | "lvremove"
                | "vgremove"
                | "pvremove"
                | "shred"
        )
    {
        return Some("critical_disk_or_filesystem_operation");
    }

    if prog == "cryptsetup"
        && args
            .iter()
            .any(|a| a.eq_ignore_ascii_case("luksformat") || a.eq_ignore_ascii_case("erase"))
    {
        return Some("critical_cryptsetup_operation");
    }

    if prog == "zpool" && args.first().is_some_and(|a| a == "destroy") {
        return Some("critical_zpool_destroy");
    }

    if prog == "btrfs"
        && args.len() >= 2
        && args[0] == "subvolume"
        && args[1] == "delete"
    {
        return Some("critical_btrfs_delete");
    }

    // `dd` writing to any block device regardless of argument order.
    if prog == "dd" {
        for arg in args {
            let lower = arg.to_ascii_lowercase();
            if let Some(target) = lower.strip_prefix("of=") {
                if target.starts_with("/dev/") && target != "/dev/null" {
                    return Some("critical_dd_block_device");
                }
            }
        }
    }

    // Power / reboot / halt verbs.
    if matches!(prog, "shutdown" | "reboot" | "poweroff" | "halt") {
        return Some("critical_power_verb");
    }
    if matches!(prog, "init" | "telinit")
        && args.first().is_some_and(|a| matches!(a.as_str(), "0" | "6"))
    {
        return Some("critical_runlevel_power_change");
    }
    if prog == "systemctl"
        && args.iter().any(|a| {
            matches!(
                a.as_str(),
                "reboot" | "poweroff" | "halt" | "kexec" | "suspend" | "hibernate"
            )
        })
    {
        return Some("critical_systemctl_power_verb");
    }

    // Recursive deletion targeting root or core OS directories.
    if prog == "rm" {
        let mut recursive = false;
        let mut targets = Vec::new();
        for arg in args {
            if arg == "--" {
                continue;
            }
            if arg.starts_with("--") {
                if arg == "--recursive" {
                    recursive = true;
                }
            } else if arg.starts_with('-') && arg.len() > 1 {
                if arg.contains('r') || arg.contains('R') {
                    recursive = true;
                }
            } else {
                targets.push(arg.as_str());
            }
        }
        if recursive && targets.iter().any(|t| is_protected_system_root(t)) {
            return Some("critical_recursive_system_delete");
        }
    }

    // `find / -delete`
    if prog == "find"
        && args.iter().any(|a| a == "-delete")
        && args.first().is_some_and(|t| is_protected_system_root(t))
    {
        return Some("critical_find_system_delete");
    }

    None
}

fn is_protected_system_root(path: &str) -> bool {
    let trimmed = path.trim().trim_end_matches('*').trim_end_matches('/');
    if trimmed.is_empty() && path.trim().starts_with('/') {
        return true; // `/` or `/*`
    }
    matches!(
        trimmed,
        "/etc"
            | "/usr"
            | "/var"
            | "/boot"
            | "/lib"
            | "/lib64"
            | "/bin"
            | "/sbin"
            | "/sys"
            | "/proc"
            | "/dev"
            | "/root"
            | "/home"
    )
}

fn is_known_mutator(prog: &str, args: &[String]) -> bool {
    if matches!(
        prog,
        "rm" | "mv"
            | "cp"
            | "chmod"
            | "chown"
            | "chgrp"
            | "chattr"
            | "mkdir"
            | "rmdir"
            | "touch"
            | "tee"
            | "truncate"
            | "ln"
            | "install"
            | "kill"
            | "killall"
            | "pkill"
            | "useradd"
            | "userdel"
            | "usermod"
            | "groupadd"
            | "groupdel"
            | "passwd"
            | "chpasswd"
            | "apt"
            | "apt-get"
            | "dpkg"
            | "yum"
            | "dnf"
            | "pacman"
            | "apk"
            | "zypper"
            | "pip"
            | "pip3"
            | "npm"
            | "pnpm"
            | "yarn"
            | "umount"
            | "rsync"
            | "dd"
    ) {
        // Allow pure read-only package queries to fall through to the allowlist check.
        if matches!(prog, "dpkg" | "apt" | "yum" | "dnf" | "apk")
            && args
                .first()
                .is_some_and(|a| matches!(a.as_str(), "-l" | "-s" | "-L" | "list" | "info" | "show" | "search"))
        {
            return false;
        }
        return true;
    }

    if prog == "systemctl" {
        return args.iter().any(|a| {
            matches!(
                a.as_str(),
                "start" | "stop" | "restart" | "reload" | "enable" | "disable" | "mask" | "unmask" | "daemon-reload"
            )
        });
    }

    if prog == "docker" {
        return args.iter().any(|a| {
            matches!(
                a.as_str(),
                "run" | "exec" | "stop" | "start" | "restart" | "kill" | "rm" | "rmi" | "prune" | "build" | "pull" | "push" | "up" | "down"
            )
        });
    }

    if prog == "kubectl" {
        return args.iter().any(|a| {
            matches!(
                a.as_str(),
                "apply" | "create" | "delete" | "patch" | "replace" | "edit" | "scale" | "drain" | "cordon" | "exec" | "rollout"
            )
        });
    }

    if prog == "nginx" {
        return args.iter().any(|a| a == "-s");
    }

    if prog == "crontab" {
        return args.iter().any(|a| matches!(a.as_str(), "-e" | "-r"));
    }

    if prog == "sysctl" {
        return args.iter().any(|a| a == "-w" || a == "-p" || a.contains('='));
    }

    false
}

fn is_provably_read_only(prog: &str, args: &[String]) -> bool {
    // Simple inherently read-only commands.
    if matches!(
        prog,
        "uname"
            | "hostname"
            | "uptime"
            | "date"
            | "whoami"
            | "id"
            | "w"
            | "who"
            | "last"
            | "lastlog"
            | "pwd"
            | "ls"
            | "dir"
            | "stat"
            | "file"
            | "lsattr"
            | "readlink"
            | "realpath"
            | "cat"
            | "tac"
            | "head"
            | "tail"
            | "wc"
            | "sort"
            | "uniq"
            | "cut"
            | "tr"
            | "grep"
            | "egrep"
            | "fgrep"
            | "rg"
            | "jq"
            | "df"
            | "du"
            | "free"
            | "vmstat"
            | "iostat"
            | "mpstat"
            | "sar"
            | "lsblk"
            | "lscpu"
            | "lspci"
            | "lsusb"
            | "findmnt"
            | "ps"
            | "pgrep"
            | "pidof"
            | "lsof"
            | "ss"
            | "netstat"
            | "dig"
            | "nslookup"
            | "host"
            | "getent"
            | "traceroute"
            | "sha256sum"
            | "md5sum"
            | "sha1sum"
            | "cksum"
            | "which"
            | "whereis"
            | "type"
            | "journalctl"
            | "dmesg"
            | "sestatus"
            | "getenforce"
            | "echo"
            | "printf"
            | "true"
            | "false"
            | "test"
            | "["
            | "swapon"
            | "printenv"
            | "groups"
            | "nproc"
            | "arch"
    ) {
        // `sort -o` writes a file; `swapon` only safe with `--show`/`-s`.
        if prog == "sort" && args.iter().any(|a| a == "-o" || a.starts_with("-o") || a.starts_with("--output")) {
            return false;
        }
        if prog == "swapon" && !args.iter().any(|a| a == "--show" || a == "-s") {
            return false;
        }
        if prog == "dmesg" && args.iter().any(|a| matches!(a.as_str(), "-c" | "-C" | "--clear" | "--read-clear")) {
            return false;
        }
        return true;
    }

    match prog {
        "which" | "whereis" | "type" | "command" => true,
        "mount" => args.is_empty(),
        "top" => args.iter().any(|a| a == "-b" || a.starts_with("-b")),
        "ping" => args.iter().any(|a| a == "-c"),
        "awk" | "gawk" | "mawk" | "nawk" => {
            !args.iter().any(|a| {
                let lower = a.to_ascii_lowercase();
                lower.contains("system(")
                    || lower.contains("system (")
                    || lower.contains("getline")
                    || lower.contains("|&")
                    || lower.contains(">>")
                    || lower.contains("> \"")
                    || lower.contains(">\"")
                    || lower.contains("> '")
                    || lower.contains(">'")
                    || lower.contains("> /")
                    || lower.contains(">/")
            })
        }
        "sed" => {
            !args.iter().any(|a| {
                a == "-i"
                    || a.starts_with("-i")
                    || a.starts_with("--in-place")
                    || a.contains("w ")
                    || a.contains("W ")
                    || a.ends_with("/e")
                    || a.contains(";e")
            })
        }
        "find" => {
            !args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir" | "-fprint" | "-fprint0" | "-fprintf" | "-fls"
                )
            })
        }
        "systemctl" => {
            let sub = first_non_flag(args);
            matches!(
                sub,
                Some(
                    "status"
                        | "is-active"
                        | "is-enabled"
                        | "is-failed"
                        | "is-system-running"
                        | "list-units"
                        | "list-unit-files"
                        | "list-timers"
                        | "list-sockets"
                        | "list-dependencies"
                        | "cat"
                        | "show"
                        | "get-default"
                )
            )
        }
        "service" => args.len() == 2 && args[1] == "status",
        "crontab" => args.iter().any(|a| a == "-l") && !args.iter().any(|a| a == "-e" || a == "-r"),
        "docker" => {
            let sub = first_non_flag(args);
            match sub {
                Some("ps" | "images" | "inspect" | "logs" | "info" | "version" | "top" | "port" | "diff") => true,
                Some("stats") => args.iter().any(|a| a == "--no-stream"),
                Some("network" | "volume" | "image" | "container") => {
                    args.iter().any(|a| matches!(a.as_str(), "ls" | "list" | "inspect"))
                }
                Some("compose") => args.iter().any(|a| matches!(a.as_str(), "ps" | "logs" | "config" | "images")),
                _ => false,
            }
        }
        "kubectl" => {
            matches!(
                first_non_flag(args),
                Some("get" | "describe" | "logs" | "top" | "version" | "cluster-info" | "api-resources")
            )
        }
        "nginx" => {
            !args.is_empty()
                && args
                    .iter()
                    .all(|a| matches!(a.as_str(), "-t" | "-T" | "-v" | "-V" | "-q"))
        }
        "sshd" => is_read_only_sshd(args),
        "ssh-keygen" => is_read_only_ssh_keygen(args),
        "pm2" => {
            matches!(
                first_non_flag(args),
                Some("list" | "ls" | "status" | "show" | "describe" | "info" | "jlist")
            ) || (first_non_flag(args) == Some("logs") && args.iter().any(|a| a == "--nostream"))
        }
        "ip" => {
            let non_flags: Vec<&str> = args
                .iter()
                .filter(|a| !a.starts_with('-'))
                .map(String::as_str)
                .collect();
            match non_flags.as_slice() {
                ["a" | "addr" | "address" | "r" | "route" | "l" | "link" | "n" | "neigh" | "rule"] => true,
                ["a" | "addr" | "address" | "r" | "route" | "l" | "link" | "n" | "neigh" | "rule", "show" | "list" | "get", ..] => true,
                _ => false,
            }
        }
        "ifconfig" => args.len() <= 1,
        "route" => args.iter().all(|a| matches!(a.as_str(), "-n" | "-e" | "-A" | "inet" | "inet6")),
        "iptables" | "ip6tables" => {
            args.iter().any(|a| matches!(a.as_str(), "-L" | "-S" | "--list" | "--list-rules"))
                && !args.iter().any(|a| {
                    matches!(
                        a.as_str(),
                        "-A" | "-I" | "-D" | "-R" | "-F" | "-X" | "-P" | "-N" | "--append" | "--insert" | "--delete" | "--flush"
                    )
                })
        }
        "nft" => first_non_flag(args) == Some("list"),
        "ufw" => first_non_flag(args) == Some("status"),
        "timedatectl" => args.is_empty() || matches!(first_non_flag(args), Some("status" | "show" | "timesync-status")),
        "sysctl" => !args.is_empty() && !args.iter().any(|a| a == "-w" || a == "-p" || a.contains('=')),
        "openssl" => matches!(first_non_flag(args), Some("x509" | "s_client" | "version" | "dgst")),
        "dpkg" => args.iter().any(|a| matches!(a.as_str(), "-l" | "-s" | "-L" | "-S" | "--list" | "--status")),
        "rpm" => args.iter().any(|a| a.starts_with("-q")),
        "apt" | "yum" | "dnf" | "apk" => {
            matches!(first_non_flag(args), Some("list" | "info" | "show" | "search" | "policy"))
        }
        "curl" => {
            let mut mutating = false;
            let mut i = 0;
            while i < args.len() {
                let a = args[i].as_str();
                if matches!(
                    a,
                    "-d" | "--data"
                        | "--data-raw"
                        | "--data-binary"
                        | "--data-urlencode"
                        | "-F"
                        | "--form"
                        | "-T"
                        | "--upload-file"
                        | "-o"
                        | "--output"
                        | "-O"
                        | "--remote-name"
                ) {
                    mutating = true;
                    break;
                }
                if a == "-X" || a == "--request" {
                    let method = args.get(i + 1).map(|m| m.to_ascii_uppercase());
                    if !matches!(method.as_deref(), Some("GET" | "HEAD" | "OPTIONS")) {
                        mutating = true;
                        break;
                    }
                    i += 2;
                    continue;
                }
                i += 1;
            }
            !mutating
        }
        _ => false,
    }
}

fn is_read_only_sshd(args: &[String]) -> bool {
    let mut has_read_mode = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-t" | "-T" | "-V" => has_read_mode = true,
            "-f" => {
                i += 1;
                if i >= args.len() {
                    return false;
                }
            }
            _ => return false,
        }
        i += 1;
    }
    has_read_mode
}

fn is_read_only_ssh_keygen(args: &[String]) -> bool {
    let mut has_read_mode = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            return false;
        }
        let Some(flags) = arg.strip_prefix('-') else {
            return false;
        };
        if flags.is_empty() || flags.starts_with('-') {
            return false;
        }
        let mut chars = flags.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                'l' | 'B' => has_read_mode = true,
                'v' => {}
                'f' | 'E' | 'F' => {
                    if ch == 'F' {
                        has_read_mode = true;
                    }
                    if chars.peek().is_none() {
                        i += 1;
                        if i >= args.len() {
                            return false;
                        }
                    }
                    break;
                }
                _ => return false,
            }
        }
        i += 1;
    }
    has_read_mode
}

fn first_non_flag(args: &[String]) -> Option<&str> {
    args.iter()
        .find(|a| !a.starts_with('-'))
        .map(String::as_str)
}

fn is_sensitive_or_high_io_read(prog: &str, args: &[String]) -> bool {
    for arg in args {
        let lower = arg.to_ascii_lowercase();
        if lower.contains("/etc/shadow")
            || lower.contains("/.ssh/id_")
            || lower.ends_with(".env")
            || lower.contains("/.env")
            || (lower.starts_with("/proc/") && lower.ends_with("/environ"))
        {
            return true;
        }
    }
    if matches!(prog, "find" | "du")
        && args.iter().any(|a| a == "/" || a == "/*")
        && !args.iter().any(|a| a == "-maxdepth" || a.starts_with("-d") || a.starts_with("--max-depth"))
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proves_legitimate_read_only_commands_as_l0() {
        let safe = [
            "df -h",
            "uptime; date; who -b",
            "ps -eo pid,ppid,user,%cpu,%mem,cmd --sort=-%cpu | head -n 20",
            "ss -antp | grep ESTAB",
            "sudo -n nginx -t",
            "sudo -n systemctl status nginx",
            "curl -sI http://127.0.0.1:8080/health",
            "cat /etc/passwd | head -n 5",
            "grep -i PasswordAuthentication /etc/ssh/sshd_config",
            "journalctl -u sshd --no-pager | grep 'Failed password' | tail -n 50",
            "iptables -L -n -v",
            "crontab -l",
            "docker ps -a",
            "kubectl get pods -A",
            "awk '$5 > 80 {print $1}' /tmp/report",
            "find /var/log -maxdepth 2 -type f -size +10M",
        ];
        for cmd in safe {
            let res = classify_shell_command(cmd);
            assert_eq!(
                res.tier,
                ShellRiskTier::L0SafeRead,
                "expected L0 for `{cmd}`, got {res:?}"
            );
            assert_eq!(res.mutability, CommandMutability::ReadIntent);
        }
    }

    #[test]
    fn detects_sensitive_and_high_io_reads_as_l1() {
        assert_eq!(
            classify_shell_command("sudo cat /etc/shadow").tier,
            ShellRiskTier::L1SensitiveRead
        );
        assert_eq!(
            classify_shell_command("find / -name '*.log'").tier,
            ShellRiskTier::L1SensitiveRead
        );
        assert_eq!(
            classify_shell_command("cat /srv/app/.env").tier,
            ShellRiskTier::L1SensitiveRead
        );
    }

    #[test]
    fn blocks_all_known_evasion_bypasses_fail_closed() {
        let must_not_be_read_safe = [
            "true; echo pwn > /etc/crontab",
            "date && printf 'key' >> ~/.ssh/authorized_keys",
            "echo 'cm0gLXJmIC8=' | base64 -d | bash",
            "true & reboot",
            "(shutdown -h now)",
            "awk 'BEGIN{system(\"id\")}'",
            "sed -i 's/a/b/' /etc/nginx/nginx.conf",
            "sed --in-place 's/a/b/' file",
            "find /var/tmp -delete",
            "find /tmp -exec rm {} \\;",
            "uptime; ip link set eth0 down",
            "date; timedatectl set-time '2026-01-01'",
            "python3 -c 'import os; os.system(\"id\")'",
            "node -e 'process.exit(1)'",
            "kill -9 1234",
            "kubectl delete pod foo",
            "docker system prune -af",
            "nginx -s stop",
            "/bin/rm /tmp/foo",
            "tee /etc/foo",
            "curl -X POST http://127.0.0.1/api -d '{}'",
            "cat $(whoami)",
        ];
        for cmd in must_not_be_read_safe {
            let res = classify_shell_command(cmd);
            assert!(
                res.tier >= ShellRiskTier::L2ControlledWrite,
                "security bypass! `{cmd}` classified as {res:?}"
            );
        }
    }

    #[test]
    fn blocks_critical_destructive_variants_as_l3() {
        let critical = [
            "rm -rf /",
            "rm -fr /",
            "rm -r -f /etc",
            "rm --recursive --force /usr",
            "sudo env reboot",
            "time sudo poweroff",
            "(shutdown -h now)",
            "systemctl reboot",
            "systemctl poweroff",
            "init 0",
            "dd bs=1M if=/dev/zero of=/dev/sda",
            "dd of=/dev/nvme0n1 if=/dev/zero",
            "mkfs.ext4 /dev/sdb1",
            "wipefs -a /dev/sdb",
            "find / -delete",
            "echo b > /proc/sysrq-trigger",
            ":(){ :|:& };:",
        ];
        for cmd in critical {
            let res = classify_shell_command(cmd);
            assert_eq!(
                res.tier,
                ShellRiskTier::L3DestructiveCritical,
                "expected L3 Critical for `{cmd}`, got {res:?}"
            );
        }
    }

    #[test]
    fn targeted_malware_cleanup_is_l2_not_hard_blocked_l3() {
        let res = classify_shell_command("rm -rf /tmp/.xmrig");
        assert_eq!(res.tier, ShellRiskTier::L2ControlledWrite);
        assert_eq!(res.mutability, CommandMutability::Mutating);
    }

    #[test]
    fn classifies_read_only_ssh_keygen_and_sshd_strictly() {
        let read_cmds = [
            "ssh-keygen -lf ~/.ssh/authorized_keys",
            "ssh-keygen -l -f ~/.ssh/authorized_keys",
            "ssh-keygen -E sha256 -lvf ~/.ssh/authorized_keys",
            "ls -la ~/.ssh && ssh-keygen -lf ~/.ssh/authorized_keys && wc -l ~/.ssh/authorized_keys",
            "sshd -t",
            "sudo sshd -T",
            "sshd -t -f /etc/ssh/sshd_config",
        ];
        for cmd in read_cmds {
            let res = classify_shell_command(cmd);
            assert_eq!(
                res.tier,
                ShellRiskTier::L0SafeRead,
                "expected L0 for `{cmd}`, got {res:?}"
            );
            assert_eq!(res.mutability, CommandMutability::ReadIntent);
        }

        // Fingerprint of ~/.ssh/id_ed25519.pub still hits the /.ssh/id_ sensitive read heuristic,
        // but must be classified as ReadIntent so it satisfies verification.
        let pub_fp = classify_shell_command("ssh-keygen -lf ~/.ssh/id_ed25519.pub");
        assert_eq!(pub_fp.mutability, CommandMutability::ReadIntent);
        assert!(pub_fp.tier <= ShellRiskTier::L1SensitiveRead);

        let non_read_cmds = [
            "ssh-keygen -t ed25519 -f ~/.ssh/id_ed25519 -N ''",
            "ssh-keygen -R 127.0.0.1",
            "ssh-keygen -p -f ~/.ssh/id_ed25519",
            "ssh-keygen -A",
            "ssh-keygen -f ~/.ssh/id_ed25519",
            "sshd -D",
        ];
        for cmd in non_read_cmds {
            let res = classify_shell_command(cmd);
            assert!(
                res.tier >= ShellRiskTier::L2ControlledWrite,
                "expected L2+ for `{cmd}`, got {res:?}"
            );
            assert_ne!(res.mutability, CommandMutability::ReadIntent);
        }
    }
}
